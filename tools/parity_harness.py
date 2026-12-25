#!/usr/bin/env python3
"""OpenDST v0.3 parity & cross-platform cleanliness verification harness.

Runs two automated gates:
1. LuaJIT 2.1 vs Lua 5.1 official DST core parity via `tools/cargo_run.ps1`:
   - `test -p opendst-lua --release -- --nocapture` (default `luajit`)
   - `test -p opendst-lua --release --no-default-features --features lua51 -- --nocapture`
   Extracts `OFFICIAL_CORE_JSON:` / `OFFICIAL_CORE_SUMMARY:` payloads and
   asserts exact parity on `class_loaded`, `world_tiles_count`, and
   `tuning_entries_count`.
2. Headless cross-platform `opendst-server` dependency & source audit:
   - `tree -p opendst-server --edges normal`
   - Asserts ZERO forbidden GPU/GUI/windowing/Win32-UI crates and ZERO
     hard `#[cfg(windows)]` or GPU/Win32 imports in `opendst-server/src`.

License: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path
from typing import Dict, List, Optional, Sequence, Set, Tuple

# Crates strictly forbidden anywhere in `opendst-server` dependency tree.
FORBIDDEN_SERVER_CRATES: Tuple[str, ...] = (
    "wgpu",
    "wgpu-core",
    "wgpu-hal",
    "wgpu-types",
    "naga",
    "winit",
    "ash",
    "khronos",
    "khronos-egl",
    "d3d12",
    "raw-window-handle",
    "winsafe",
    "windows-core",
    "windows",
    "winapi",
    "glutin",
    "glow",
    "vulkano",
    "cocoa",
    "metal",
    "wayland-client",
    "x11-dl",
    "x11rb",
    "xcb",
    "opendst-client",
    "opendst-viewer",
    "opendst-sim",
    "opendst-modcompat",
)

# Direct Cargo.toml dependencies forbidden in headless cross-platform crates.
FORBIDDEN_DIRECT_DEPS: Tuple[str, ...] = FORBIDDEN_SERVER_CRATES + (
    "windows-sys",
    "windows-targets",
)

# Informational Windows-only transitive shims that third-party CLI crates (e.g. clap/env_logger)
# may pull in only when building on a Windows host.
TRANSITIVE_WIN_SHIMS: Set[str] = {
    "windows-sys",
    "windows-targets",
    "windows_x86_64_gnu",
    "windows_x86_64_msvc",
    "windows_x86_64_gnullvm",
    "windows_i686_gnu",
    "windows_i686_msvc",
    "windows_aarch64_msvc",
    "anstyle-wincon",
}

OFFICIAL_CORE_PREFIX_RE = re.compile(r"(?:OFFICIAL_CORE_JSON|OFFICIAL_CORE_SUMMARY)\s*:\s*(\{.*\})")
CARGO_TREE_CRATE_RE = re.compile(r"([A-Za-z0-9_-]+)\s+v\d+\.\d+\.\d+")

FORBIDDEN_SRC_PATTERNS: Tuple[Tuple[str, re.Pattern[str]], ...] = (
    ("cfg_windows", re.compile(r'#\s*\[\s*cfg\s*\(\s*(?:windows|target_os\s*=\s*"windows")\s*\)\s*\]')),
    ("wgpu_use", re.compile(r"\bwgpu\s*::")),
    ("winit_use", re.compile(r"\bwinit\s*::")),
    ("winapi_use", re.compile(r"\bwinapi\s*::")),
    ("windows_sys_use", re.compile(r"\bwindows_sys\s*::")),
    ("windows_core_use", re.compile(r"\bwindows_core\s*::")),
)


def extract_official_core_summaries(output: str) -> List[Dict[str, object]]:
    """Extract all `OFFICIAL_CORE_JSON:` or `OFFICIAL_CORE_SUMMARY:` JSON payloads."""
    found: List[Dict[str, object]] = []
    for line in output.splitlines():
        m = OFFICIAL_CORE_PREFIX_RE.search(line)
        if not m:
            continue
        raw_json = m.group(1).strip()
        try:
            obj = json.loads(raw_json)
            if isinstance(obj, dict):
                found.append(obj)
        except json.JSONDecodeError:
            continue
    return found


def compare_lua_parity(
    luajit_summary: Dict[str, object], lua51_summary: Dict[str, object]
) -> Dict[str, object]:
    """Assert field-by-field parity between LuaJIT 2.1 and Lua 5.1 official core boot."""
    errors: List[str] = []

    # Verify engine identity & GC64 state
    jit_ver = luajit_summary.get("jit_version")
    if not isinstance(jit_ver, str) or not jit_ver.strip():
        errors.append(f"LuaJIT run missing non-empty jit_version (got {jit_ver!r})")

    luajit_kind = str(luajit_summary.get("engine_kind", ""))
    if "luajit" not in luajit_kind.lower():
        errors.append(f"LuaJIT run reported unexpected engine_kind: {luajit_kind!r}")

    if luajit_summary.get("gc64") is not True:
        errors.append(f"LuaJIT run expected gc64 == true, got {luajit_summary.get('gc64')!r}")

    lua51_kind = str(lua51_summary.get("engine_kind", ""))
    if "lua51" not in lua51_kind.lower():
        errors.append(f"Lua51 run reported unexpected engine_kind: {lua51_kind!r}")

    if lua51_summary.get("jit_version") is not None:
        errors.append(
            f"Lua51 run unexpectedly reported non-null jit_version: {lua51_summary.get('jit_version')!r}"
        )

    if lua51_summary.get("gc64") is not False:
        errors.append(f"Lua51 run expected gc64 == false, got {lua51_summary.get('gc64')!r}")

    # Parity assertions
    parity_fields = ("class_loaded", "world_tiles_count", "tuning_entries_count")
    field_diffs: Dict[str, Dict[str, object]] = {}
    for field in parity_fields:
        v_jit = luajit_summary.get(field)
        v_51 = lua51_summary.get(field)
        if v_jit != v_51:
            msg = f"Field '{field}' mismatch: luajit={v_jit!r} vs lua51={v_51!r}"
            errors.append(msg)
            field_diffs[field] = {"luajit": v_jit, "lua51": v_51}

    if luajit_summary.get("class_loaded") is not True:
        errors.append(f"Expected class_loaded == true, got {luajit_summary.get('class_loaded')!r}")

    tiles = luajit_summary.get("world_tiles_count")
    if not isinstance(tiles, int) or tiles < 50:
        errors.append(f"Expected world_tiles_count >= 50, got {tiles!r}")

    tuning = luajit_summary.get("tuning_entries_count")
    if not isinstance(tuning, int) or tuning < 1000:
        errors.append(f"Expected tuning_entries_count >= 1000, got {tuning!r}")

    if "loaded_scripts" in luajit_summary and "loaded_scripts" in lua51_summary:
        if luajit_summary["loaded_scripts"] != lua51_summary["loaded_scripts"]:
            errors.append("Field 'loaded_scripts' differs between LuaJIT and Lua 5.1")

    return {
        "passed": len(errors) == 0,
        "luajit": luajit_summary,
        "lua51": lua51_summary,
        "field_diffs": field_diffs,
        "errors": errors,
    }


def parse_cargo_tree_crates(tree_output: str) -> Set[str]:
    """Parse unique crate names from `cargo tree` stdout."""
    crates: Set[str] = set()
    for line in tree_output.splitlines():
        m = CARGO_TREE_CRATE_RE.search(line)
        if m:
            crates.add(m.group(1))
    return crates


def audit_cargo_tree(tree_output: str) -> Dict[str, object]:
    """Verify `cargo tree -p opendst-server --edges normal` has zero GPU/GUI/Win32-UI crates."""
    crates = parse_cargo_tree_crates(tree_output)
    forbidden_set = set(FORBIDDEN_SERVER_CRATES)
    violations = sorted(crates & forbidden_set)
    transitive_shims = sorted(crates & TRANSITIVE_WIN_SHIMS)
    return {
        "passed": len(violations) == 0,
        "total_crates": len(crates),
        "violations": violations,
        "transitive_windows_shims_info": transitive_shims,
    }


def audit_toml_direct_deps(toml_path: Path) -> List[str]:
    """Inspect a Cargo.toml `[dependencies]` section for forbidden direct dependencies."""
    if not toml_path.is_file():
        return []
    text = toml_path.read_text(encoding="utf-8", errors="replace")
    violations: List[str] = []
    in_deps = False
    forbidden_direct = set(FORBIDDEN_DIRECT_DEPS)
    for raw_line in text.splitlines():
        line = raw_line.split("#", 1)[0].strip()
        if not line:
            continue
        if line.startswith("["):
            in_deps = line in ("[dependencies]", "[build-dependencies]") or (
                line.startswith("[target.") and ".dependencies]" in line
            )
            continue
        if in_deps and "=" in line:
            dep_name = line.split("=", 1)[0].strip().strip('"').strip("'")
            if dep_name in forbidden_direct or dep_name.startswith("windows"):
                violations.append(dep_name)
    return sorted(set(violations))


def audit_server_sources(repo_root: Path) -> Dict[str, object]:
    """Static check on `opendst-server` (and `opendst-engine`) manifests and Rust source files."""
    manifest_violations: Dict[str, List[str]] = {}
    for rel in ("crates/opendst-server/Cargo.toml", "crates/opendst-engine/Cargo.toml"):
        p = repo_root / rel
        if p.is_file():
            bad = audit_toml_direct_deps(p)
            if bad:
                manifest_violations[rel] = bad

    source_violations: List[Dict[str, object]] = []
    server_src = repo_root / "crates" / "opendst-server" / "src"
    files_scanned = 0
    if server_src.is_dir():
        for rs_file in sorted(server_src.rglob("*.rs")):
            files_scanned += 1
            text = rs_file.read_text(encoding="utf-8", errors="replace")
            rel = rs_file.relative_to(repo_root).as_posix()
            for rule, pat in FORBIDDEN_SRC_PATTERNS:
                for m in pat.finditer(text):
                    ln = text.count("\n", 0, m.start()) + 1
                    source_violations.append(
                        {"file": rel, "line": ln, "rule": rule, "snippet": m.group(0)}
                    )

    return {
        "passed": len(manifest_violations) == 0 and len(source_violations) == 0,
        "server_src_present": server_src.is_dir(),
        "server_files_scanned": files_scanned,
        "manifest_violations": manifest_violations,
        "source_violations": source_violations,
    }


def _build_cargo_cmd(repo_root: Path, cargo_args: Sequence[str]) -> List[str]:
    cargo_ps1 = repo_root / "tools" / "cargo_run.ps1"
    if sys.platform == "win32" and cargo_ps1.is_file():
        return [
            "powershell",
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            str(cargo_ps1),
            *cargo_args,
        ]
    return ["cargo", *cargo_args]


def _run_cmd(cmd: Sequence[str], cwd: Path) -> Tuple[int, str]:
    proc = subprocess.run(
        list(cmd),
        cwd=str(cwd),
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    return proc.returncode, proc.stdout


def run_self_test() -> int:
    """Deterministic unit tests verifying all parity & tree-audit rules."""
    # 1. Extract both OFFICIAL_CORE_JSON and OFFICIAL_CORE_SUMMARY formats
    sample_jit_log = (
        "running 3 tests\n"
        'OFFICIAL_CORE_SUMMARY: {"engine_kind":"LuaJit21","lua_version":"Lua 5.1",'
        '"jit_version":"LuaJIT 2.1.1741730670","gc64":true,"world_tiles_count":78,'
        '"tuning_entries_count":2450,"class_loaded":true,'
        '"loaded_scripts":["scripts/class.lua","scripts/constants.lua","scripts/tuning.lua"]}\n'
        "test result: ok.\n"
    )
    sample_lua51_log = (
        'OFFICIAL_CORE_JSON: {"engine_kind":"Lua51","lua_version":"Lua 5.1",'
        '"jit_version":null,"gc64":false,"world_tiles_count":78,'
        '"tuning_entries_count":2450,"class_loaded":true,'
        '"loaded_scripts":["scripts/class.lua","scripts/constants.lua","scripts/tuning.lua"]}\n'
    )
    jit_list = extract_official_core_summaries(sample_jit_log)
    l51_list = extract_official_core_summaries(sample_lua51_log)
    assert len(jit_list) == 1 and len(l51_list) == 1

    pass_parity = compare_lua_parity(jit_list[0], l51_list[0])
    assert pass_parity["passed"], f"Expected parity pass, got {pass_parity['errors']}"

    # 2. Verify mismatch & engine-identity / GC64 negative regressions
    bad_l51 = dict(l51_list[0])
    bad_l51["tuning_entries_count"] = 2449
    fail_parity = compare_lua_parity(jit_list[0], bad_l51)
    assert not fail_parity["passed"]
    assert "tuning_entries_count" in fail_parity["field_diffs"]

    # 2a. Lua51 run claiming engine_kind=Lua51 but leaking non-null jit_version must fail
    bad_l51_jit_leak = dict(l51_list[0])
    bad_l51_jit_leak["jit_version"] = "LuaJIT 2.1.ROLLING"
    res_leak = compare_lua_parity(jit_list[0], bad_l51_jit_leak)
    assert not res_leak["passed"], "Lua51 with non-null jit_version must fail"

    # 2b. Lua51 run claiming engine_kind=LuaJit21 even with jit_version=None must fail
    bad_l51_kind = dict(l51_list[0])
    bad_l51_kind["engine_kind"] = "LuaJit21"
    res_kind = compare_lua_parity(jit_list[0], bad_l51_kind)
    assert not res_kind["passed"], "Lua51 with engine_kind=LuaJit21 must fail"

    # 2c. LuaJIT run with gc64=False must fail
    bad_jit_gc64 = dict(jit_list[0])
    bad_jit_gc64["gc64"] = False
    res_jit_gc64 = compare_lua_parity(bad_jit_gc64, l51_list[0])
    assert not res_jit_gc64["passed"], "LuaJIT with gc64=False must fail"

    # 2d. Lua51 run with gc64=True must fail
    bad_l51_gc64 = dict(l51_list[0])
    bad_l51_gc64["gc64"] = True
    res_l51_gc64 = compare_lua_parity(jit_list[0], bad_l51_gc64)
    assert not res_l51_gc64["passed"], "Lua51 with gc64=True must fail"

    # 2e. LuaJIT run missing jit_version must fail
    bad_jit_ver = dict(jit_list[0])
    bad_jit_ver["jit_version"] = None
    res_jit_ver = compare_lua_parity(bad_jit_ver, l51_list[0])
    assert not res_jit_ver["passed"], "LuaJIT with jit_version=None must fail"

    # 3. Verify cargo tree audit (clean vs tainted)
    clean_tree = "\n".join(
        [
            "opendst-server v0.3.0 (C:\\repo\\crates\\opendst-server)",
            "├── clap v4.5.20",
            "│   └── anstyle-wincon v3.0.6",
            "│       └── windows-sys v0.59.0",
            "├── opendst-engine v0.3.0",
            "│   └── rayon v1.10.0",
            "├── opendst-lua v0.3.0",
            "│   └── mlua v0.10.3",
            "└── opendst-net v0.3.0",
        ]
    )
    clean_res = audit_cargo_tree(clean_tree)
    assert clean_res["passed"], f"Clean tree should pass: {clean_res}"
    assert "windows-sys" in clean_res["transitive_windows_shims_info"]

    dirty_tree = clean_tree + "\n└── wgpu v24.0.1\n    └── raw-window-handle v0.6.2\n"
    dirty_res = audit_cargo_tree(dirty_tree)
    assert not dirty_res["passed"]
    assert dirty_res["violations"] == ["raw-window-handle", "wgpu"]

    print(
        json.dumps(
            {
                "self_test": "PASS",
                "checks_verified": [
                    "extract_official_core_summaries (OFFICIAL_CORE_JSON & OFFICIAL_CORE_SUMMARY)",
                    "compare_lua_parity (pass + mismatch detection)",
                    "audit_cargo_tree (clean pass + GPU/GUI violation catch)",
                ],
            },
            indent=2,
        )
    )
    return 0


def parse_args(argv: Optional[Sequence[str]] = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="OpenDST v0.3 LuaJIT vs Lua5.1 parity & cross-platform server harness."
    )
    parser.add_argument(
        "--repo-root",
        default=str(Path(__file__).resolve().parent.parent),
        help="OpenDST repository root (default: auto-detected).",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Validate layout, print planned cargo commands, and run static manifest/source audits without invoking cargo.",
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Run built-in deterministic unit tests on parity & cargo-tree audit logic.",
    )
    parser.add_argument(
        "--skip-lua-parity",
        action="store_true",
        help="Skip LuaJIT vs Lua 5.1 cargo test comparison.",
    )
    parser.add_argument(
        "--skip-server-tree",
        action="store_true",
        help="Skip cargo tree -p opendst-server check.",
    )
    parser.add_argument(
        "--format",
        choices=("text", "json"),
        default="text",
        help="Stdout output format (default: text).",
    )
    parser.add_argument(
        "--json",
        dest="json_out",
        default=None,
        help="Write full harness report JSON to this path.",
    )
    return parser.parse_args(argv)


def render_text_report(report: Dict[str, object]) -> str:
    lines: List[str] = [
        f"OpenDST Parity Harness | mode={report['mode']} | overall={'PASS' if report['passed'] else 'FAIL'}",
        f"repo_root: {report['repo_root']}",
    ]
    if "planned_commands" in report:
        lines.append("Planned commands:")
        for label, cmd in report["planned_commands"].items():  # type: ignore[union-attr]
            lines.append(f"  - {label}: {' '.join(cmd)}")

    src_audit = report.get("server_source_audit")
    if isinstance(src_audit, dict):
        status = "PASS" if src_audit["passed"] else "FAIL"
        lines.append(
            f"[Server Source/Manifest Audit] {status} "
            f"(server_src_present={src_audit['server_src_present']}, "
            f"files_scanned={src_audit['server_files_scanned']})"
        )
        if src_audit["manifest_violations"]:
            lines.append(f"  Manifest violations: {src_audit['manifest_violations']}")
        if src_audit["source_violations"]:
            lines.append(f"  Source violations: {src_audit['source_violations']}")

    lua_parity = report.get("lua_parity")
    if isinstance(lua_parity, dict):
        status = "PASS" if lua_parity["passed"] else "FAIL"
        lines.append(f"[LuaJIT vs Lua 5.1 Parity] {status}")
        if lua_parity.get("luajit") and lua_parity.get("lua51"):
            j = lua_parity["luajit"]
            l = lua_parity["lua51"]
            lines.append(
                f"  LuaJIT: kind={j.get('engine_kind')} jit={j.get('jit_version')} "
                f"tiles={j.get('world_tiles_count')} tuning={j.get('tuning_entries_count')}"
            )
            lines.append(
                f"  Lua5.1: kind={l.get('engine_kind')} "
                f"tiles={l.get('world_tiles_count')} tuning={l.get('tuning_entries_count')}"
            )
        for err in lua_parity.get("errors", []):
            lines.append(f"  ERROR: {err}")

    tree_audit = report.get("server_tree_audit")
    if isinstance(tree_audit, dict):
        status = "PASS" if tree_audit["passed"] else "FAIL"
        lines.append(
            f"[Server Cargo Tree Audit] {status} "
            f"(crates={tree_audit.get('total_crates', 0)}, "
            f"violations={tree_audit.get('violations', [])})"
        )
        shims = tree_audit.get("transitive_windows_shims_info", [])
        if shims:
            lines.append(f"  Info (Windows host transitive CLI shims): {', '.join(shims)}")
        if tree_audit.get("error"):
            lines.append(f"  ERROR: {tree_audit['error']}")

    return "\n".join(lines)


def main(argv: Optional[Sequence[str]] = None) -> int:
    args = parse_args(argv)
    if args.self_test:
        return run_self_test()

    repo_root = Path(args.repo_root).resolve()
    cmd_luajit = _build_cargo_cmd(
        repo_root, ["test", "-p", "opendst-lua", "--release", "--", "--nocapture"]
    )
    cmd_lua51 = _build_cargo_cmd(
        repo_root,
        [
            "test",
            "-p",
            "opendst-lua",
            "--release",
            "--no-default-features",
            "--features",
            "lua51",
            "--",
            "--nocapture",
        ],
    )
    cmd_tree = _build_cargo_cmd(repo_root, ["tree", "-p", "opendst-server", "--edges", "normal"])

    source_audit = audit_server_sources(repo_root)

    if args.dry_run:
        report: Dict[str, object] = {
            "mode": "dry-run",
            "repo_root": str(repo_root),
            "passed": bool(source_audit["passed"]),
            "planned_commands": {
                "luajit_test": cmd_luajit,
                "lua51_test": cmd_lua51,
                "server_tree": cmd_tree,
            },
            "server_source_audit": source_audit,
        }
    else:
        overall_passed = bool(source_audit["passed"])
        report = {
            "mode": "live",
            "repo_root": str(repo_root),
            "passed": overall_passed,
            "server_source_audit": source_audit,
        }

        if not args.skip_lua_parity:
            rc_jit, out_jit = _run_cmd(cmd_luajit, repo_root)
            rc_51, out_51 = _run_cmd(cmd_lua51, repo_root)
            jit_summaries = extract_official_core_summaries(out_jit)
            l51_summaries = extract_official_core_summaries(out_51)
            errors: List[str] = []
            if rc_jit != 0:
                errors.append(f"LuaJIT cargo test failed with exit code {rc_jit}")
            if rc_51 != 0:
                errors.append(f"Lua 5.1 cargo test failed with exit code {rc_51}")
            if not jit_summaries:
                errors.append("No OFFICIAL_CORE_JSON/OFFICIAL_CORE_SUMMARY line found in LuaJIT output")
            if not l51_summaries:
                errors.append("No OFFICIAL_CORE_JSON/OFFICIAL_CORE_SUMMARY line found in Lua 5.1 output")

            if not errors:
                parity_res = compare_lua_parity(jit_summaries[-1], l51_summaries[-1])
            else:
                parity_res = {
                    "passed": False,
                    "luajit": jit_summaries[-1] if jit_summaries else None,
                    "lua51": l51_summaries[-1] if l51_summaries else None,
                    "field_diffs": {},
                    "errors": errors,
                }
            parity_res["luajit_exit_code"] = rc_jit
            parity_res["lua51_exit_code"] = rc_51
            report["lua_parity"] = parity_res
            overall_passed = overall_passed and bool(parity_res["passed"])

        if not args.skip_server_tree:
            rc_tree, out_tree = _run_cmd(cmd_tree, repo_root)
            if rc_tree != 0:
                tree_res: Dict[str, object] = {
                    "passed": False,
                    "exit_code": rc_tree,
                    "error": f"cargo tree exited {rc_tree}: {out_tree.strip().splitlines()[-1] if out_tree.strip() else ''}",
                    "violations": [],
                }
            else:
                tree_res = audit_cargo_tree(out_tree)
                tree_res["exit_code"] = rc_tree
            report["server_tree_audit"] = tree_res
            overall_passed = overall_passed and bool(tree_res["passed"])

        report["passed"] = overall_passed

    if args.json_out:
        out_p = Path(args.json_out)
        out_p.parent.mkdir(parents=True, exist_ok=True)
        out_p.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    if args.format == "json":
        print(json.dumps(report, indent=2, ensure_ascii=False))
    else:
        print(render_text_report(report))

    return 0 if report["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
