#!/usr/bin/env python3
"""OpenDST v0.3 M0 Six-Gate Verification & Clean-Room Audit Script (pure Python 3 stdlib)."""

from __future__ import annotations

import json
import os
import re
import struct
import subprocess
import sys
import time
import zlib
from pathlib import Path
from typing import Any

if hasattr(sys.stdout, "reconfigure"):
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")

REPO_ROOT = Path(__file__).resolve().parent.parent
CARGO_RUN = REPO_ROOT / "tools" / "cargo_run.ps1"
SERVER_EXE = REPO_ROOT / "target" / "release" / "opendst-server.exe"
CLIENT_EXE = REPO_ROOT / "target" / "release" / "opendst-client.exe"
SCREENSHOT_PATH = REPO_ROOT / "docs" / "screenshots" / "m0_real_save_day.png"
API_COVERAGE_PATH = REPO_ROOT / "docs" / "api_coverage_m0.json"
REPORT_PATH = REPO_ROOT / "docs" / "verify_report_m0.json"

FORBIDDEN_EXTS = {".tex", ".ktex", ".fev", ".fsb", ".scml", ".bin", ".ksh"}
FORBIDDEN_NAMES = {
    "scripts.zip",
    "anim_dynamic.zip",
    "images.zip",
    "shaders.zip",
    "fonts.zip",
    "bigportraits.zip",
}
SECRET_PATTERNS = [
    re.compile(r"sk-[A-Za-z0-9_-]{20,}"),
    re.compile(r"ghp_[A-Za-z0-9]{20,}"),
    re.compile(r"AIza[0-9A-Za-z_-]{25,}"),
]
MIT_TEXT_PATTERNS = [
    re.compile(r"MIT License"),
    re.compile(r"Permission is hereby granted, free of charge"),
    re.compile(r'license\s*=\s*"MIT"', re.IGNORECASE),
]
SKIP_DIRS = {"target", ".git", "__pycache__", "scratch_out", "tmp", "saves"}
TEXT_EXTS = {".rs", ".toml", ".md", ".py", ".wgsl", ".ps1", ".bat", ".txt"}


def run_cmd(cmd: list[str], timeout: int = 600) -> tuple[int, str, float]:
    t0 = time.perf_counter()
    proc = subprocess.run(
        cmd,
        cwd=str(REPO_ROOT),
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
    )
    return proc.returncode, proc.stdout, time.perf_counter() - t0


def run_cmd_split(cmd: list[str], timeout: int = 300) -> tuple[int, str, str, float]:
    t0 = time.perf_counter()
    proc = subprocess.run(
        cmd,
        cwd=str(REPO_ROOT),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
    )
    return proc.returncode, proc.stdout, proc.stderr, time.perf_counter() - t0


def inspect_png(path: Path) -> dict[str, Any]:
    """Validate PNG header, dimensions, and non-blank pixel entropy using stdlib zlib."""
    if not path.is_file():
        return {"exists": False}
    raw = path.read_bytes()
    if len(raw) < 33 or raw[:8] != b"\x89PNG\r\n\x1a\n":
        return {"exists": True, "valid_png": False, "bytes": len(raw)}

    pos = 8
    width = height = bit_depth = color_type = 0
    idat_chunks: list[bytes] = []
    while pos + 8 <= len(raw):
        chunk_len = struct.unpack(">I", raw[pos : pos + 4])[0]
        chunk_type = raw[pos + 4 : pos + 8]
        chunk_data = raw[pos + 8 : pos + 8 + chunk_len]
        pos += 12 + chunk_len
        if chunk_type == b"IHDR" and len(chunk_data) >= 13:
            width, height, bit_depth, color_type = struct.unpack(">IIBB", chunk_data[:10])
        elif chunk_type == b"IDAT":
            idat_chunks.append(chunk_data)
        elif chunk_type == b"IEND":
            break

    non_blank = False
    unique_sample_bytes = 0
    if idat_chunks and width > 0 and height > 0:
        try:
            decompressed = zlib.decompress(b"".join(idat_chunks))
            # Sample stride across raw image buffer to confirm rich non-uniform image content
            step = max(1, len(decompressed) // 8192)
            sample = decompressed[::step]
            unique_sample_bytes = len(set(sample))
            non_blank = unique_sample_bytes >= 16 and len(raw) >= 20_000
        except zlib.error:
            non_blank = False

    return {
        "exists": True,
        "valid_png": width > 0 and height > 0,
        "bytes": len(raw),
        "width": width,
        "height": height,
        "bit_depth": bit_depth,
        "color_type": color_type,
        "unique_sample_bytes": unique_sample_bytes,
        "non_blank": non_blank,
    }


def gate1_clean_room() -> dict[str, Any]:
    issues: list[str] = []
    scanned = 0
    for root, dirs, files in os.walk(REPO_ROOT):
        dirs[:] = [d for d in dirs if d not in SKIP_DIRS]
        for fn in files:
            p = Path(root) / fn
            rel = p.relative_to(REPO_ROOT).as_posix()
            scanned += 1
            if p.suffix.lower() in FORBIDDEN_EXTS or fn.lower() in FORBIDDEN_NAMES:
                issues.append(f"Forbidden Klei asset in repo: {rel}")
                continue
            if p.suffix.lower() in TEXT_EXTS or fn == "LICENSE":
                try:
                    raw = p.read_bytes()
                except OSError as exc:
                    issues.append(f"Unreadable file {rel}: {exc}")
                    continue
                if raw.startswith((b"KTEX", b"BILD", b"ANIM")):
                    issues.append(f"Raw Klei binary header in {rel}")
                text = raw.decode("utf-8", errors="ignore")
                for pat in SECRET_PATTERNS:
                    if pat.search(text):
                        issues.append(f"Possible secret leak in {rel}")
                if rel != "tools/verify_opendst.py":
                    for pat in MIT_TEXT_PATTERNS:
                        if pat.search(text):
                            issues.append(f"Forbidden MIT license text in {rel}")

    lic_path = REPO_ROOT / "LICENSE"
    if not lic_path.is_file():
        issues.append("Missing LICENSE file")
    else:
        lic = lic_path.read_text(encoding="utf-8", errors="ignore")
        if "Non-Commercial" not in lic and "All Rights Reserved" not in lic:
            issues.append("LICENSE missing Non-Commercial / All Rights Reserved clause")

    rc_tag, out_tag, _ = run_cmd(["git", "tag", "-l", "archive/v0.2-prototype"], timeout=30)
    archive_tag_present = rc_tag == 0 and "archive/v0.2-prototype" in out_tag.splitlines()
    if not archive_tag_present:
        issues.append("Missing git tag archive/v0.2-prototype")

    return {
        "name": "Gate 1: Clean-Room & Non-Commercial Audit",
        "status": "PASS" if not issues else "FAIL",
        "scanned_files": scanned,
        "archive_tag_present": archive_tag_present,
        "issues": issues,
    }


def gate2_workspace_tests() -> dict[str, Any]:
    rc, out, sec = run_cmd(
        [
            "powershell",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            str(CARGO_RUN),
            "test",
            "--workspace",
            "--release",
        ],
        timeout=600,
    )
    passed = sum(int(m.group(1)) for m in re.finditer(r"test result: ok\. (\d+) passed;", out))
    failed = sum(int(m.group(1)) for m in re.finditer(r"(\d+) failed;", out))

    workspace_warning_lines: list[str] = []
    workspace_warnings = 0
    for line in out.splitlines():
        m_crate = re.match(
            r"^\s*warning:\s+`(opendst-[a-z0-9_-]+)`.*generated (\d+) warning", line
        )
        if m_crate:
            workspace_warnings += int(m_crate.group(2))
            workspace_warning_lines.append(line.strip())
            continue
        m_ws = re.match(r"^\s*warning:\s+workspace\s+\(manifest\)\s+generated (\d+) warning", line)
        if m_ws:
            workspace_warnings += int(m_ws.group(1))
            workspace_warning_lines.append(line.strip())

    ok = rc == 0 and failed == 0 and passed > 0 and workspace_warnings == 0
    return {
        "name": "Gate 2: 7-Crate Workspace Release Tests",
        "status": "PASS" if ok else "FAIL",
        "exit_code": rc,
        "elapsed_sec": round(sec, 2),
        "passed": passed,
        "failed": failed,
        "workspace_warnings": workspace_warnings,
        "warning_summaries": workspace_warning_lines,
        "tail": out.splitlines()[-15:],
    }


def gate3_parity_and_server_cleanliness() -> dict[str, Any]:
    rc, stdout, stderr, sec = run_cmd_split(
        [sys.executable, str(REPO_ROOT / "tools" / "parity_harness.py"), "--format", "json"],
        timeout=600,
    )
    parsed: dict[str, Any] | None = None
    parse_error: str | None = None
    try:
        parsed = json.loads(stdout)
    except json.JSONDecodeError as exc:
        parse_error = str(exc)

    lua_ok = bool(parsed and parsed.get("lua_parity", {}).get("passed"))
    tree_ok = bool(parsed and parsed.get("server_tree_audit", {}).get("passed"))
    src_ok = bool(parsed and parsed.get("server_source_audit", {}).get("passed"))
    ok = rc == 0 and parsed is not None and bool(parsed.get("passed")) and lua_ok and tree_ok and src_ok

    return {
        "name": "Gate 3: LuaJIT 2.1 GC64 vs Lua 5.1 Parity & Server Zero-GPU/Win32 Audit",
        "status": "PASS" if ok else "FAIL",
        "exit_code": rc,
        "elapsed_sec": round(sec, 2),
        "lua_parity_passed": lua_ok,
        "server_tree_passed": tree_ok,
        "server_source_passed": src_ok,
        "parse_error": parse_error,
        "details": parsed,
        "stderr_tail": stderr.splitlines()[-10:] if stderr else [],
    }


def gate4_server_check_boot() -> dict[str, Any]:
    rc_build, out_build, sec_build = run_cmd(
        [
            "powershell",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            str(CARGO_RUN),
            "build",
            "-p",
            "opendst-server",
            "--release",
        ],
        timeout=600,
    )
    binary_bytes = SERVER_EXE.stat().st_size if SERVER_EXE.is_file() else 0
    if rc_build != 0 or binary_bytes == 0:
        return {
            "name": "Gate 4: Build & Run opendst-server --check-boot (--release)",
            "status": "FAIL",
            "build_exit_code": rc_build,
            "build_elapsed_sec": round(sec_build, 2),
            "binary_bytes": binary_bytes,
            "build_tail": out_build.splitlines()[-15:],
        }

    rc_run, stdout, stderr, sec_run = run_cmd_split(
        [str(SERVER_EXE), "--check-boot", "--ticks", "5"], timeout=120
    )
    errors: list[str] = []
    boot_json: dict[str, Any] | None = None
    if rc_run != 0:
        errors.append(f"opendst-server exited with code {rc_run}")
    else:
        try:
            boot_json = json.loads(stdout)
        except json.JSONDecodeError as exc:
            errors.append(f"invalid JSON output: {exc}")

    if boot_json is not None:
        if boot_json.get("shard_count", 0) < 2:
            errors.append(f"expected shard_count >= 2, got {boot_json.get('shard_count')}")
        if boot_json.get("ticks_executed") != 5:
            errors.append(f"expected ticks_executed == 5, got {boot_json.get('ticks_executed')}")
        shards = boot_json.get("shards", [])
        by_kind = {s.get("shard_kind"): s for s in shards if isinstance(s, dict)}
        for kind in ("Master", "Caves"):
            shard = by_kind.get(kind)
            if not shard:
                errors.append(f"missing shard {kind}")
                continue
            core = shard.get("official_core", {})
            if core.get("class_loaded") is not True:
                errors.append(f"{kind}: class_loaded != true")
            if int(core.get("world_tiles_count", 0)) < 70:
                errors.append(f"{kind}: world_tiles_count={core.get('world_tiles_count')} < 70")
            if int(core.get("tuning_entries_count", 0)) < 5000:
                errors.append(
                    f"{kind}: tuning_entries_count={core.get('tuning_entries_count')} < 5000"
                )
            if core.get("gc64") is not True:
                errors.append(f"{kind}: gc64 != true")
            if not core.get("jit_version"):
                errors.append(f"{kind}: missing jit_version")
            last_tick = shard.get("last_tick")
            if not isinstance(last_tick, dict) or last_tick.get("tick") != 5:
                errors.append(f"{kind}: expected last_tick.tick == 5, got {last_tick}")

    return {
        "name": "Gate 4: Build & Run opendst-server --check-boot (--release)",
        "status": "PASS" if not errors and boot_json is not None else "FAIL",
        "build_exit_code": rc_build,
        "build_elapsed_sec": round(sec_build, 2),
        "binary_bytes": binary_bytes,
        "run_exit_code": rc_run,
        "run_elapsed_sec": round(sec_run, 2),
        "errors": errors,
        "boot_report": boot_json,
        "stderr_tail": stderr.splitlines()[-10:] if stderr else [],
    }


def gate5_client_real_save_screenshot() -> dict[str, Any]:
    rc_build, out_build, sec_build = run_cmd(
        [
            "powershell",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            str(CARGO_RUN),
            "build",
            "-p",
            "opendst-client",
            "--release",
        ],
        timeout=600,
    )
    binary_bytes = CLIENT_EXE.stat().st_size if CLIENT_EXE.is_file() else 0
    if rc_build != 0 or binary_bytes == 0:
        return {
            "name": "Gate 5: Build opendst-client (--release) & Real Steam Save Screenshot",
            "status": "FAIL",
            "build_exit_code": rc_build,
            "build_elapsed_sec": round(sec_build, 2),
            "binary_bytes": binary_bytes,
            "build_tail": out_build.splitlines()[-15:],
        }

    SCREENSHOT_PATH.parent.mkdir(parents=True, exist_ok=True)
    if SCREENSHOT_PATH.exists():
        SCREENSHOT_PATH.unlink()

    rc_run, out_run, sec_run = run_cmd(
        [
            str(CLIENT_EXE),
            "--camera-mode",
            "base",
            "--time",
            "day",
            "--width",
            "1280",
            "--height",
            "720",
            "--screenshot",
            str(SCREENSHOT_PATH),
        ],
        timeout=180,
    )
    png_info = inspect_png(SCREENSHOT_PATH)
    ok = (
        rc_run == 0
        and png_info.get("valid_png") is True
        and png_info.get("width") == 1280
        and png_info.get("height") == 720
        and png_info.get("non_blank") is True
    )
    return {
        "name": "Gate 5: Build opendst-client (--release) & Real Steam Save Screenshot",
        "status": "PASS" if ok else "FAIL",
        "build_exit_code": rc_build,
        "build_elapsed_sec": round(sec_build, 2),
        "binary_bytes": binary_bytes,
        "run_exit_code": rc_run,
        "run_elapsed_sec": round(sec_run, 2),
        "screenshot_path": str(SCREENSHOT_PATH.relative_to(REPO_ROOT).as_posix()),
        "png": png_info,
        "run_tail": out_run.splitlines()[-10:],
    }


def gate6_dev_tooling_smoke() -> dict[str, Any]:
    API_COVERAGE_PATH.parent.mkdir(parents=True, exist_ok=True)
    rc_audit, out_audit, sec_audit = run_cmd(
        [
            sys.executable,
            str(REPO_ROOT / "tools" / "audit_scripts_api.py"),
            "--target",
            "all",
            "--json",
            str(API_COVERAGE_PATH),
        ],
        timeout=120,
    )
    entity_info: dict[str, Any] = {}
    summary: dict[str, Any] = {}
    audit_errors: list[str] = []
    if rc_audit != 0:
        audit_errors.append(f"audit_scripts_api.py exited {rc_audit}")
    elif not API_COVERAGE_PATH.is_file():
        audit_errors.append("missing docs/api_coverage_m0.json")
    else:
        data = json.loads(API_COVERAGE_PATH.read_text(encoding="utf-8"))
        summary = data.get("summary", {})
        ent = data.get("targets", {}).get("Entity", {})
        entity_info = {
            "unique_in_scripts": ent.get("unique_in_scripts", 0),
            "implemented_count": ent.get("implemented_count", 0),
            "missing_count": ent.get("missing_count", -1),
            "coverage_pct": ent.get("coverage_pct", 0.0),
        }
        if entity_info["unique_in_scripts"] != 42 or entity_info["implemented_count"] != 42:
            audit_errors.append(
                f"Expected Entity 42/42, got {entity_info['implemented_count']}/{entity_info['unique_in_scripts']}"
            )

    rc_trace, out_trace, sec_trace = run_cmd(
        [sys.executable, str(REPO_ROOT / "tools" / "boot_trace.py"), "--self-test"],
        timeout=60,
    )
    if rc_trace != 0:
        audit_errors.append(f"boot_trace.py --self-test exited {rc_trace}")

    return {
        "name": "Gate 6: Dev Tooling Smoke (audit_scripts_api + boot_trace)",
        "status": "PASS" if not audit_errors else "FAIL",
        "audit_exit_code": rc_audit,
        "audit_elapsed_sec": round(sec_audit, 2),
        "api_coverage_path": str(API_COVERAGE_PATH.relative_to(REPO_ROOT).as_posix()),
        "entity_coverage": entity_info,
        "overall_summary": summary,
        "boot_trace_exit_code": rc_trace,
        "boot_trace_elapsed_sec": round(sec_trace, 2),
        "errors": audit_errors,
        "audit_tail": out_audit.splitlines()[-10:],
        "boot_trace_tail": out_trace.splitlines()[-10:],
    }


def main() -> int:
    t0 = time.perf_counter()
    gates = [
        gate1_clean_room(),
        gate2_workspace_tests(),
        gate3_parity_and_server_cleanliness(),
        gate4_server_check_boot(),
        gate5_client_real_save_screenshot(),
        gate6_dev_tooling_smoke(),
    ]
    passed_gates = sum(1 for g in gates if g["status"] == "PASS")
    overall = "PASS" if passed_gates == len(gates) else "FAIL"
    report = {
        "version": "0.3.0-m0",
        "overall": overall,
        "passed_gates": passed_gates,
        "total_gates": len(gates),
        "total_elapsed_sec": round(time.perf_counter() - t0, 2),
        "gates": gates,
    }
    REPORT_PATH.parent.mkdir(parents=True, exist_ok=True)
    REPORT_PATH.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    print(f"=== OpenDST v0.3 M0 Verification: {overall} ({passed_gates}/{len(gates)} gates) ===")
    for g in gates:
        print(f"  [{g['status']}] {g['name']}")
    print(f"Report written to: {REPORT_PATH.relative_to(REPO_ROOT).as_posix()}")
    return 0 if overall == "PASS" else 1


if __name__ == "__main__":
    raise SystemExit(main())
