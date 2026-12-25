#!/usr/bin/env python3
"""Pure-Python ELF64 static/dynamic analyzer & remote headless Linux verifier emitter.

Supports OpenDST v0.4 N0/N5 headless Linux dedicated-server verification using
Python 3.12 stdlib only:
  - Inspects ELF64 magic, architecture (EM_X86_64=62), PT_INTERP, PT_DYNAMIC, DT_NEEDED,
    static-musl status, forbidden Lua/GPU/X11/Wayland/ALSA libs, SHA-256, and file size.
  - Checks/builds the `x86_64-unknown-linux-musl` Rust target (`--check-target`, `--build`).
  - Emits a self-contained remote verification Python script (`--emit-runner <out.py>`)
    suitable for Colab CPU or headless Linux servers.

License: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

ELF_PT_LOAD = 1
ELF_PT_DYNAMIC = 2
ELF_PT_INTERP = 3
ELF_DT_NULL = 0
ELF_DT_NEEDED = 1
ELF_DT_STRTAB = 5
ELF_EM_X86_64 = 62
LINUX_MUSL_TARGET = "x86_64-unknown-linux-musl"

FORBIDDEN_LUA_RE = re.compile(r"luajit|lua(?:5[0-9._-]*)?(?:[^a-z]|$)", re.IGNORECASE)
FORBIDDEN_GUI_RE = re.compile(
    r"^(?:libvulkan|libx11|libwayland|libasound|libegl|libgl)(?:[-_.0-9x]|$)",
    re.IGNORECASE,
)


def _read_cstr(data: bytes, offset: int) -> str:
    if offset < 0 or offset >= len(data):
        return ""
    end = data.find(b"\x00", offset)
    if end == -1:
        end = min(len(data), offset + 512)
    return data[offset:end].decode("ascii", errors="replace")


def analyze_elf64(path: Path) -> Dict[str, Any]:
    data = path.read_bytes()
    if len(data) < 64 or data[:4] != b"\x7fELF":
        raise ValueError("Invalid ELF binary: missing \\x7fELF magic")
    ei_class = data[4]
    ei_data = data[5]
    if ei_class != 2:
        raise ValueError(f"Expected ELF64 (EI_CLASS=2), got {ei_class}")
    endian = "<" if ei_data == 1 else ">" if ei_data == 2 else None
    if endian is None:
        raise ValueError(f"Unsupported EI_DATA endianness: {ei_data}")

    (
        e_type,
        e_machine,
        e_version,
        e_entry,
        e_phoff,
        _e_shoff,
        _e_flags,
        _e_ehsize,
        e_phentsize,
        e_phnum,
    ) = struct.unpack_from(f"{endian}HHIQQQIHHH", data, 16)

    loads: List[Tuple[int, int, int, int]] = []
    interp: Optional[str] = None
    dyn_range: Optional[Tuple[int, int]] = None
    ph_count_by_type: Dict[int, int] = {}

    for i in range(e_phnum):
        po = e_phoff + i * e_phentsize
        if po + 56 > len(data):
            raise ValueError(f"Truncated program header {i}")
        p_type, _p_flags, p_offset, p_vaddr, _p_paddr, p_filesz, p_memsz, _p_align = struct.unpack_from(
            f"{endian}IIQQQQQQ", data, po
        )
        ph_count_by_type[p_type] = ph_count_by_type.get(p_type, 0) + 1
        if p_type == ELF_PT_LOAD:
            loads.append((p_vaddr, p_memsz, p_offset, p_filesz))
        elif p_type == ELF_PT_INTERP:
            raw = data[p_offset : p_offset + p_filesz]
            interp = raw.split(b"\x00", 1)[0].decode("ascii", errors="replace")
        elif p_type == ELF_PT_DYNAMIC:
            dyn_range = (p_offset, p_filesz)

    def vaddr_to_off(va: int) -> Optional[int]:
        for p_vaddr, p_memsz, p_offset, p_filesz in loads:
            if p_vaddr <= va < p_vaddr + max(p_memsz, p_filesz):
                delta = va - p_vaddr
                if delta < p_filesz and p_offset + delta < len(data):
                    return p_offset + delta
        if 0 <= va < len(data):
            return va
        return None

    needed_offsets: List[int] = []
    strtab_va: Optional[int] = None
    if dyn_range is not None:
        d_off, d_sz = dyn_range
        if d_off + d_sz > len(data):
            raise ValueError("Truncated PT_DYNAMIC segment")
        pos = d_off
        while pos + 16 <= d_off + d_sz:
            d_tag, d_val = struct.unpack_from(f"{endian}qQ", data, pos)
            pos += 16
            if d_tag == ELF_DT_NULL:
                break
            if d_tag == ELF_DT_NEEDED:
                needed_offsets.append(d_val)
            elif d_tag == ELF_DT_STRTAB:
                strtab_va = d_val

    dt_needed: List[str] = []
    if needed_offsets and strtab_va is not None:
        strtab_off = vaddr_to_off(strtab_va)
        if strtab_off is None:
            raise ValueError(f"Unmappable DT_STRTAB address: {hex(strtab_va)}")
        for off in needed_offsets:
            dt_needed.append(_read_cstr(data, strtab_off + off))

    forbidden_lua = [lib for lib in dt_needed if FORBIDDEN_LUA_RE.search(lib)]
    forbidden_gui = [lib for lib in dt_needed if FORBIDDEN_GUI_RE.search(lib)]
    is_static_musl = interp is None and len(dt_needed) == 0
    is_x86_64 = e_machine == ELF_EM_X86_64
    ok = is_x86_64 and not forbidden_lua and not forbidden_gui

    return {
        "path": str(path),
        "size_bytes": len(data),
        "sha256": hashlib.sha256(data).hexdigest(),
        "elf_class": "ELF64",
        "endianness": "little" if endian == "<" else "big",
        "e_type": e_type,
        "e_version": e_version,
        "e_machine": e_machine,
        "is_x86_64": is_x86_64,
        "entry": hex(e_entry),
        "pt_interp": interp,
        "has_pt_dynamic": dyn_range is not None,
        "dt_needed": dt_needed,
        "is_static_musl": is_static_musl,
        "forbidden_lua_libs": forbidden_lua,
        "forbidden_gui_libs": forbidden_gui,
        "pass": ok,
    }


def _find_rust_tool(name: str) -> Optional[str]:
    found = shutil.which(name)
    if found:
        return found
    candidate = Path.home() / ".cargo" / "bin" / (name + (".exe" if os.name == "nt" else ""))
    if candidate.is_file():
        return str(candidate)
    return None


def check_musl_target() -> Dict[str, Any]:
    rustup = _find_rust_tool("rustup")
    cargo = _find_rust_tool("cargo")
    zig = shutil.which("zig")
    installed: List[str] = []
    target_ok = False
    error: Optional[str] = None
    if rustup:
        try:
            proc = subprocess.run([rustup, "target", "list", "--installed"], capture_output=True, text=True, timeout=20)
            if proc.returncode == 0:
                installed = [ln.strip() for ln in proc.stdout.splitlines() if ln.strip()]
                target_ok = LINUX_MUSL_TARGET in installed
            else:
                error = proc.stderr.strip()
        except Exception as exc:
            error = str(exc)
    else:
        error = "rustup not found"

    return {
        "target": LINUX_MUSL_TARGET,
        "target_installed": target_ok,
        "installed_targets": installed,
        "rustup": rustup,
        "cargo": cargo,
        "zig": zig,
        "install_cmd": f"rustup target add {LINUX_MUSL_TARGET}",
        "error": error,
    }


def build_linux_server(repo: Path, package: str = "opendst-server") -> int:
    info = check_musl_target()
    if not info["target_installed"]:
        print(f"ERROR: Target {LINUX_MUSL_TARGET} is not installed. Run: {info['install_cmd']}", file=sys.stderr)
        return 2
    cargo = info["cargo"]
    if not cargo:
        print("ERROR: cargo not found", file=sys.stderr)
        return 2
    cmd = [cargo, "build", "--release", "-p", package, "--target", LINUX_MUSL_TARGET]
    print(f"Building: {' '.join(cmd)}")
    proc = subprocess.run(cmd, cwd=str(repo))
    return proc.returncode


RUNNER_TEMPLATE = r'''#!/usr/bin/env python3
"""Self-contained headless Linux verification runner for OpenDST opendst-server.

Generated by tools/linux_headless_verify.py. Runs on a headless Linux host (e.g. Colab CPU)
to collect host info, verify static/clean linkage via ldd, execute `--check-boot --ticks N`,
and print structured JSON proof.

License: LicenseRef-Freeware-Non-Commercial
"""
import argparse
import base64
import hashlib
import json
import os
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

EMBEDDED_B64_CHUNKS = __EMBEDDED_CHUNKS__


def run_cmd(cmd, timeout=30):
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        return {"cmd": cmd, "returncode": p.returncode, "stdout": p.stdout.strip(), "stderr": p.stderr.strip()}
    except Exception as exc:
        return {"cmd": cmd, "returncode": -1, "stdout": "", "stderr": str(exc)}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin-path", type=Path, default=None, help="Existing opendst-server ELF binary")
    ap.add_argument("--b64-file", type=Path, default=None, help="File containing base64-encoded ELF binary")
    ap.add_argument("--ticks", type=int, default=10, help="Ticks to run in --check-boot")
    ap.add_argument("--out-json", type=Path, default=None)
    args = ap.parse_args()

    tmp_dir = None
    try:
        if args.bin_path:
            bin_path = args.bin_path.resolve()
        elif args.b64_file:
            tmp_dir = tempfile.TemporaryDirectory(prefix="opendst_linux_verify_")
            bin_path = Path(tmp_dir.name) / "opendst-server"
            bin_path.write_bytes(base64.b64decode(args.b64_file.read_text(encoding="ascii")))
        elif EMBEDDED_B64_CHUNKS:
            tmp_dir = tempfile.TemporaryDirectory(prefix="opendst_linux_verify_")
            bin_path = Path(tmp_dir.name) / "opendst-server"
            bin_path.write_bytes(base64.b64decode("".join(EMBEDDED_B64_CHUNKS)))
        else:
            print(json.dumps({"pass": False, "error": "Supply --bin-path or --b64-file (no embedded binary)"}))
            return 2

        if not bin_path.is_file():
            print(json.dumps({"pass": False, "error": f"Binary not found: {bin_path}"}))
            return 2

        mode = bin_path.stat().st_mode
        bin_path.chmod(mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
        raw = bin_path.read_bytes()
        sha256 = hashlib.sha256(raw).hexdigest()

        uname = run_cmd(["uname", "-a"])
        lscpu = run_cmd(["lscpu"])
        if lscpu["returncode"] != 0 and Path("/proc/cpuinfo").is_file():
            lscpu = {"cmd": ["cat", "/proc/cpuinfo"], "returncode": 0, "stdout": Path("/proc/cpuinfo").read_text(errors="replace")[:2000], "stderr": ""}
        ldd = run_cmd(["ldd", str(bin_path)])
        ldd_text = (ldd["stdout"] + "\n" + ldd["stderr"]).lower()
        is_static = ("not a dynamic executable" in ldd_text) or ("statically linked" in ldd_text)
        forbidden_hits = [
            tok for tok in ("liblua", "luajit", "libvulkan", "libx11", "libwayland", "libasound", "libegl", "libgl.")
            if tok in ldd_text
        ]

        boot = run_cmd([str(bin_path), "--check-boot", "--ticks", str(args.ticks)], timeout=60)
        boot_json = None
        if boot["stdout"]:
            try:
                boot_json = json.loads(boot["stdout"])
            except Exception:
                for line in reversed(boot["stdout"].splitlines()):
                    s = line.strip()
                    if s.startswith("{") and s.endswith("}"):
                        try:
                            boot_json = json.loads(s)
                            break
                        except Exception:
                            pass

        passed = (boot["returncode"] == 0) and not forbidden_hits and (boot_json is not None)
        result = {
            "pass": passed,
            "binary": str(bin_path),
            "size_bytes": len(raw),
            "sha256": sha256,
            "uname": uname["stdout"],
            "cpu_info_head": lscpu["stdout"][:1200],
            "ldd": ldd,
            "is_static": is_static,
            "forbidden_ldd_hits": forbidden_hits,
            "boot": boot,
            "boot_json": boot_json,
        }
        out_str = json.dumps(result, indent=2, ensure_ascii=False)
        if args.out_json:
            args.out_json.write_text(out_str + "\n", encoding="utf-8")
        print(out_str)
        return 0 if passed else 1
    finally:
        if tmp_dir is not None:
            tmp_dir.cleanup()


if __name__ == "__main__":
    raise SystemExit(main())
'''


def emit_runner(out_path: Path, embed_elf: Optional[Path] = None, chunk_size: int = 76) -> None:
    chunks: List[str] = []
    if embed_elf is not None:
        encoded = base64.b64encode(embed_elf.read_bytes()).decode("ascii")
        chunks = [encoded[i : i + chunk_size] for i in range(0, len(encoded), chunk_size)]
    chunk_literal = json.dumps(chunks, indent=2)
    content = RUNNER_TEMPLATE.replace("__EMBEDDED_CHUNKS__", chunk_literal)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(content, encoding="utf-8")


def _build_synthetic_elf64(dt_needed: Sequence[str], pt_interp: Optional[str] = None, e_machine: int = ELF_EM_X86_64) -> bytes:
    header_size = 64
    ph_size = 56
    num_ph = 1 + (1 if pt_interp else 0) + (1 if dt_needed else 0)
    cursor = header_size + ph_size * num_ph

    interp_bytes = (pt_interp.encode("ascii") + b"\x00") if pt_interp else b""
    interp_off = cursor
    cursor += len(interp_bytes)

    strtab = b"\x00"
    needed_offs: List[int] = []
    for lib in dt_needed:
        needed_offs.append(len(strtab))
        strtab += lib.encode("ascii") + b"\x00"
    strtab_off = cursor
    strtab_va = 0x400000 + strtab_off
    cursor += len(strtab)
    pad = (8 - (cursor % 8)) % 8
    cursor += pad

    dyn_entries: List[Tuple[int, int]] = []
    if dt_needed:
        for off in needed_offs:
            dyn_entries.append((ELF_DT_NEEDED, off))
        dyn_entries.append((ELF_DT_STRTAB, strtab_va))
        dyn_entries.append((ELF_DT_NULL, 0))
    dyn_bytes = b"".join(struct.pack("<qQ", t, v) for t, v in dyn_entries)
    dyn_off = cursor
    total_size = cursor + len(dyn_bytes)

    ph_entries = [(ELF_PT_LOAD, 5, 0, 0x400000, 0x400000, total_size, total_size, 0x1000)]
    if pt_interp:
        ph_entries.append((ELF_PT_INTERP, 4, interp_off, 0x400000 + interp_off, 0x400000 + interp_off, len(interp_bytes), len(interp_bytes), 1))
    if dt_needed:
        ph_entries.append((ELF_PT_DYNAMIC, 6, dyn_off, 0x400000 + dyn_off, 0x400000 + dyn_off, len(dyn_bytes), len(dyn_bytes), 8))

    ehdr = struct.pack(
        "<16sHHIQQQIHHHHHH",
        b"\x7fELF\x02\x01\x01" + b"\x00" * 9,
        2,
        e_machine,
        1,
        0x400000,
        header_size,
        0,
        0,
        header_size,
        ph_size,
        len(ph_entries),
        0,
        0,
        0,
    )
    phdrs = b"".join(struct.pack("<IIQQQQQQ", *e) for e in ph_entries)
    return ehdr + phdrs + interp_bytes + strtab + (b"\x00" * pad) + dyn_bytes


def run_self_test() -> int:
    print("[self-test] Running linux_headless_verify.py tests...")
    failures: List[str] = []

    def check(name: str, ok: bool, detail: str = "") -> None:
        if ok:
            print(f"  PASS: {name}")
        else:
            msg = f"  FAIL: {name}" + (f" ({detail})" if detail else "")
            print(msg)
            failures.append(msg)

    with tempfile.TemporaryDirectory(prefix="linux_verify_test_") as td:
        base = Path(td)

        # Static musl ELF64
        static_elf = base / "server_static"
        static_elf.write_bytes(_build_synthetic_elf64([], pt_interp=None))
        res = analyze_elf64(static_elf)
        check("static_musl_pass", res["pass"] and res["is_static_musl"] and res["is_x86_64"], str(res))

        # Clean dynamic ELF64
        dyn_clean = base / "server_dyn_clean"
        dyn_clean.write_bytes(_build_synthetic_elf64(["libc.so.6", "libm.so.6"], pt_interp="/lib64/ld-linux-x86-64.so.2"))
        res = analyze_elf64(dyn_clean)
        check("dynamic_clean_pass", res["pass"] and not res["is_static_musl"] and res["dt_needed"] == ["libc.so.6", "libm.so.6"], str(res))

        # Forbidden lua lib
        dyn_lua = base / "server_dyn_lua"
        dyn_lua.write_bytes(_build_synthetic_elf64(["libc.so.6", "liblua5.1.so"], pt_interp="/lib64/ld-linux-x86-64.so.2"))
        res = analyze_elf64(dyn_lua)
        check("dynamic_lua_rejected", not res["pass"] and "liblua5.1.so" in res["forbidden_lua_libs"], str(res))

        # Forbidden GUI lib
        dyn_x11 = base / "server_dyn_x11"
        dyn_x11.write_bytes(_build_synthetic_elf64(["libc.so.6", "libX11.so.6"], pt_interp="/lib64/ld-linux-x86-64.so.2"))
        res = analyze_elf64(dyn_x11)
        check("dynamic_x11_rejected", not res["pass"] and "libX11.so.6" in res["forbidden_gui_libs"], str(res))

        # Emit runner & compile-check (both plain and embedded)
        runner = base / "remote_runner.py"
        emit_runner(runner, embed_elf=static_elf)
        src = runner.read_text(encoding="utf-8")
        compile(src, str(runner), "exec")
        check("emit_runner_compiles", "EMBEDDED_B64_CHUNKS" in src and "ldd" in src)

    if failures:
        print(f"[self-test] FAILED ({len(failures)} failures)")
        return 1
    print("[self-test] ALL CHECKS PASSED (5/5)")
    return 0


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="OpenDST v0.4 Linux headless ELF64 analyzer & runner emitter")
    parser.add_argument("--elf", type=Path, default=None, help="Inspect an ELF64 binary")
    parser.add_argument("--out-json", type=Path, default=None, help="Write JSON analysis result")
    parser.add_argument("--check-target", action="store_true", help="Check x86_64-unknown-linux-musl target installation")
    parser.add_argument("--build", action="store_true", help="Build opendst-server for x86_64-unknown-linux-musl")
    parser.add_argument("--repo", type=Path, default=Path(__file__).resolve().parent.parent, help="Repo root for --build")
    parser.add_argument("--emit-runner", type=Path, default=None, help="Emit standalone Linux verification runner script")
    parser.add_argument("--embed-elf", type=Path, default=None, help="Optional ELF binary to embed as chunked base64 in runner")
    parser.add_argument("--self-test", action="store_true", help="Run synthetic ELF64 & emitter self-tests")
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    did_action = False
    rc = 0
    payload: Dict[str, Any] = {}

    if args.check_target:
        did_action = True
        tinfo = check_musl_target()
        payload["target"] = tinfo
        print(json.dumps(tinfo, indent=2, ensure_ascii=False))
        if not tinfo["target_installed"]:
            rc = 1

    if args.build:
        did_action = True
        brc = build_linux_server(args.repo.resolve())
        if brc != 0:
            rc = brc

    if args.elf:
        did_action = True
        if not args.elf.is_file():
            print(f"ERROR: ELF binary not found: {args.elf}", file=sys.stderr)
            return 2
        info = analyze_elf64(args.elf)
        payload["elf"] = info
        print(json.dumps(info, indent=2, ensure_ascii=False))
        if not info["pass"]:
            rc = 1

    if args.emit_runner:
        did_action = True
        embed = args.embed_elf if args.embed_elf else None
        if embed is not None and not embed.is_file():
            print(f"ERROR: --embed-elf file not found: {embed}", file=sys.stderr)
            return 2
        emit_runner(args.emit_runner, embed_elf=embed)
        print(f"Emitted Linux headless runner: {args.emit_runner}")

    if args.out_json and payload:
        args.out_json.parent.mkdir(parents=True, exist_ok=True)
        args.out_json.write_text(json.dumps(payload, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    if not did_action:
        parser.print_help()
        return 2
    return rc


if __name__ == "__main__":
    raise SystemExit(main())
