#!/usr/bin/env python3
# SPDX-License-Identifier: LicenseRef-Freeware-Non-Commercial
"""Unified Phase 2 full regression and release-gate runner for OpenDST.

Runs workspace unit tests, ODSV schema v1..v9 compatibility verification,
historical E2E harnesses (v05..v10), Phase 2 E2E harnesses (v20, v21..v23),
Linux headless musl build/ELF verification, and N0 isolation auditing
sequentially to avoid GPU and UDP port contention.

Uses Python 3.12 standard library only.
"""

from __future__ import annotations

import argparse
import csv
import importlib.util
import io
import json
import os
import platform
import re
import subprocess
import sys
import tempfile
import time
from dataclasses import asdict, dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Sequence, Tuple

SUITE_CHOICES: Tuple[str, ...] = ("all", "unit", "historical", "phase2", "n0", "linux")
VALID_STATUSES: Tuple[str, ...] = ("PASS", "FAIL", "SKIPPED", "UNKNOWN")

TARGET_PROCESS_NAMES: Tuple[str, ...] = (
    "opendst-server.exe",
    "opendst-client.exe",
)

ODSV_EXPECTED_SCHEMA_MARKERS: Dict[str, Tuple[str, ...]] = {
    "v1": ("schema_one_snapshot_migrates", "v1_migration_and_v2_rollback"),
    "v2": ("v1_migration_and_v2_rollback",),
    "v3": ("day1_save_loads_real_legacy_v3_file",),
    "v4": ("day1_save_loads_real_legacy_v4_file",),
    "v5": ("v07_world_schema_v5_roundtrip", "day1_save_loads_real_legacy_v5_file"),
    "v6": ("v08_raid_coop_schema_v6_roundtrip", "day1_save_loads_real_legacy_v6_file"),
    "v7": ("v09_caves_dual_shard_schema_v7_roundtrip", "day1_save_loads_real_legacy_v7_file"),
    "v8": ("v10_parity_schema_v8_roundtrip",),
    "v9": ("phase2_schema_v9_roundtrip",),
}

CARGO_TEST_SUMMARY_RE = re.compile(
    r"test result:\s*(\w+)\.\s*(\d+)\s+passed;\s*(\d+)\s+failed;\s*(\d+)\s+ignored",
    re.IGNORECASE,
)
CARGO_TEST_LINE_RE = re.compile(r"^test\s+([^\s]+)\s+\.\.\.\s+(\w+)\s*$", re.MULTILINE)
WARNING_COUNT_RE = re.compile(r"^warning(?:\[[^\]]+\])?:", re.MULTILINE)
NETSTAT_ADDR_RE = re.compile(r"^\s*(TCP|UDP)\s+(\S+)\s+(\S+)\s+(?:(\S+)\s+)?(\d+)\s*$", re.IGNORECASE)


@dataclass
class GateSpec:
    gate_id: str
    group: str
    title: str
    command: List[str]
    cwd: str
    required_files: List[str] = field(default_factory=list)
    report_json: Optional[str] = None
    parser_kind: str = "generic_exit"
    check_process_cleanup: bool = False
    timeout_s: int = 600
    notes: str = ""


@dataclass
class CleanupSnapshot:
    checked: bool
    platform: str
    lingering_processes: List[Dict[str, Any]] = field(default_factory=list)
    bound_endpoints: List[Dict[str, Any]] = field(default_factory=list)
    status: str = "SKIPPED"
    error: Optional[str] = None


@dataclass
class GateResult:
    gate_id: str
    group: str
    title: str
    status: str  # PASS | FAIL | SKIPPED | UNKNOWN
    command: List[str]
    started_utc: str
    duration_s: float
    returncode: Optional[int]
    reason: str
    stdout_tail: str = ""
    stderr_tail: str = ""
    report_json: Optional[str] = None
    details: Dict[str, Any] = field(default_factory=dict)
    pre_cleanup: Optional[Dict[str, Any]] = None
    post_cleanup: Optional[Dict[str, Any]] = None


def _utc_now_iso() -> str:
    return datetime.now(timezone.utc).isoformat()


def _tail_text(text: str, max_lines: int = 40, max_chars: int = 4000) -> str:
    if not text:
        return ""
    lines = text.splitlines()
    clipped = "\n".join(lines[-max_lines:]) if len(lines) > max_lines else text
    if len(clipped) > max_chars:
        clipped = clipped[-max_chars:]
    return clipped.strip()


def _default_repo_root() -> Path:
    return Path(__file__).resolve().parent.parent


def _resolve_win_binaries(repo_root: Path) -> Tuple[Path, Path]:
    return (
        repo_root / "target" / "release" / "opendst-server.exe",
        repo_root / "target" / "release" / "opendst-client.exe",
    )


def _resolve_linux_binary(repo_root: Path) -> Path:
    return repo_root / "target" / "x86_64-unknown-linux-musl" / "release" / "opendst-server"


def _powershell_prefix() -> List[str]:
    return ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]


def build_execution_plan(
    repo_root: Path,
    suite: str,
    report_dir: Path,
    round_num: int = 1,
    include_odsv_compat: bool = False,
    step_timeout: int = 600,
    python_exe: Optional[str] = None,
) -> List[GateSpec]:
    """Build the ordered sequential execution plan for the chosen suite."""
    repo = repo_root.resolve()
    rep = report_dir.resolve()
    tools = repo / "tools"
    py = python_exe or sys.executable
    cargo_run = tools / "cargo_run.ps1"
    win_server, win_client = _resolve_win_binaries(repo)
    linux_bin = _resolve_linux_binary(repo)
    oracle_tuning = repo / ".cache" / "dst_oracle" / "tuning_evaluated.json"

    groups: List[str]
    if suite == "all":
        groups = ["unit", "historical", "phase2", "linux", "n0"]
    elif suite == "none":
        groups = []
    else:
        groups = [suite]

    plan: List[GateSpec] = []

    def add_odsv_gate() -> None:
        if any(g.gate_id == "odsv_compat_v1_v9" for g in plan):
            return
        plan.append(
            GateSpec(
                gate_id="odsv_compat_v1_v9",
                group="unit",
                title="ODSV schema v1..v9 backward compatibility (opendst-persistence)",
                command=[
                    *_powershell_prefix(),
                    str(cargo_run),
                    "test",
                    "-p",
                    "opendst-persistence",
                    "--release",
                ],
                cwd=str(repo),
                required_files=[str(cargo_run)],
                parser_kind="odsv_compat",
                timeout_s=step_timeout,
                notes="Verifies ODSV v1..v9 migration and roundtrip tests pass.",
            )
        )

    if "unit" in groups:
        plan.append(
            GateSpec(
                gate_id="unit_workspace_tests",
                group="unit",
                title="Workspace release unit & integration tests",
                command=[
                    *_powershell_prefix(),
                    str(cargo_run),
                    "test",
                    "--workspace",
                    "--release",
                ],
                cwd=str(repo),
                required_files=[str(cargo_run)],
                parser_kind="cargo_test",
                timeout_s=step_timeout,
            )
        )
        add_odsv_gate()
        hub_script = tools / "oracle_parity_hub.py"
        plan.append(
            GateSpec(
                gate_id="oracle_parity_summary",
                group="unit",
                title="Oracle parity summary",
                command=[py, str(hub_script), "--repo", str(repo), "parity-summary", "--json"],
                cwd=str(repo),
                required_files=[str(hub_script)],
                parser_kind="oracle_summary",
                timeout_s=120,
            )
        )

    if include_odsv_compat:
        add_odsv_gate()

    if "historical" in groups:
        # v05 does not accept --repo; pass explicit paths.
        v05_script = tools / "v05_e2e_verify.py"
        v05_json = rep / "v05_e2e.json"
        plan.append(
            GateSpec(
                gate_id="v05_e2e",
                group="historical",
                title="Historical E2E regression: v0.5",
                command=[
                    py,
                    str(v05_script),
                    "--server-bin",
                    str(win_server),
                    "--client-bin",
                    str(win_client),
                    "--oracle-json",
                    str(oracle_tuning),
                    "--out-json",
                    str(v05_json),
                    "--out-report",
                    str(rep / "V05_REPORT.md"),
                    "--preview-out",
                    str(rep / "opendst_v05_preview.png"),
                    "--screenshots-dir",
                    str(rep / "screenshots_v05"),
                    "--round",
                    str(round_num),
                ],
                cwd=str(repo),
                required_files=[str(v05_script), str(win_server), str(win_client)],
                report_json=str(v05_json),
                parser_kind="e2e_json",
                check_process_cleanup=True,
                timeout_s=step_timeout,
            )
        )

        for ver in ("v06", "v07", "v08", "v09"):
            script = tools / f"{ver}_e2e_verify.py"
            out_json = rep / f"{ver}_e2e.json"
            plan.append(
                GateSpec(
                    gate_id=f"{ver}_e2e",
                    group="historical",
                    title=f"Historical E2E regression: {ver[0]}.{ver[1:]}",
                    command=[
                        py,
                        str(script),
                        "--repo",
                        str(repo),
                        "--server-bin",
                        str(win_server),
                        "--client-bin",
                        str(win_client),
                        "--out-json",
                        str(out_json),
                        "--out-report",
                        str(rep / f"{ver.upper()}_REPORT.md"),
                        "--preview-out",
                        str(rep / f"opendst_{ver}_preview.png"),
                        "--screenshots-dir",
                        str(rep / f"screenshots_{ver}"),
                        "--round",
                        str(round_num),
                    ],
                    cwd=str(repo),
                    required_files=[str(script), str(win_server), str(win_client)],
                    report_json=str(out_json),
                    parser_kind="e2e_json",
                    check_process_cleanup=True,
                    timeout_s=step_timeout,
                )
            )

        # v10 uses --json-out / --report-out rather than --out-json / --out-report.
        v10_script = tools / "v10_e2e_verify.py"
        v10_json = rep / "v10_e2e.json"
        plan.append(
            GateSpec(
                gate_id="v10_e2e",
                group="historical",
                title="Historical E2E regression: v1.0",
                command=[
                    py,
                    str(v10_script),
                    "--repo",
                    str(repo),
                    "--server-bin",
                    str(win_server),
                    "--client-bin",
                    str(win_client),
                    "--json-out",
                    str(v10_json),
                    "--report-out",
                    str(rep / "V10_REPORT.md"),
                    "--preview-out",
                    str(rep / "opendst_v10_preview.png"),
                    "--screenshots-dir",
                    str(rep / "screenshots_v10"),
                    "--round",
                    str(round_num),
                ],
                cwd=str(repo),
                required_files=[str(v10_script), str(win_server), str(win_client)],
                report_json=str(v10_json),
                parser_kind="e2e_json",
                check_process_cleanup=True,
                timeout_s=step_timeout,
            )
        )

    if "phase2" in groups:
        # Both Phase 2 harnesses are mandatory; missing scripts MUST yield FAIL.
        for gate_id, script_name, title, shot_dir in (
            ("v20_e2e", "v20_e2e_verify.py", "Phase 2 E2E: v2.0", "screenshots_v20"),
            ("v21_v23_e2e", "v21_v23_e2e_verify.py", "Phase 2 E2E: v2.1..v2.3", "screenshots_v21_v23"),
        ):
            script = tools / script_name
            out_json = rep / f"{gate_id}_report.json"
            preview = rep / f"opendst_{gate_id.replace('_e2e', '')}_preview.png"
            plan.append(
                GateSpec(
                    gate_id=gate_id,
                    group="phase2",
                    title=title,
                    command=[
                        py,
                        str(script),
                        "--repo",
                        str(repo),
                        "--server-bin",
                        str(win_server),
                        "--client-bin",
                        str(win_client),
                        "--out",
                        str(out_json),
                        "--preview-out",
                        str(preview),
                        "--screenshot-dir",
                        str(rep / shot_dir),
                        "--round",
                        str(round_num),
                    ],
                    cwd=str(repo),
                    required_files=[str(script), str(win_server), str(win_client)],
                    report_json=str(out_json),
                    parser_kind="e2e_json",
                    check_process_cleanup=True,
                    timeout_s=step_timeout,
                    notes=f"Required Phase 2 harness ({script_name}). Reports FAIL if missing.",
                )
            )

    if "linux" in groups:
        lhv_script = tools / "linux_headless_verify.py"
        lhv_target_json = rep / "linux_target_check.json"
        lhv_elf_json = rep / "linux_elf_audit.json"
        plan.append(
            GateSpec(
                gate_id="linux_target_check",
                group="linux",
                title="Linux musl target toolchain check",
                command=[py, str(lhv_script), "--check-target", "--out-json", str(lhv_target_json)],
                cwd=str(repo),
                required_files=[str(lhv_script)],
                report_json=str(lhv_target_json),
                parser_kind="generic_exit",
                timeout_s=120,
            )
        )
        plan.append(
            GateSpec(
                gate_id="linux_musl_build",
                group="linux",
                title="Linux static musl server build (opendst-server)",
                command=[
                    *_powershell_prefix(),
                    str(cargo_run),
                    "build",
                    "--release",
                    "--target",
                    "x86_64-unknown-linux-musl",
                    "-p",
                    "opendst-server",
                ],
                cwd=str(repo),
                required_files=[str(cargo_run)],
                parser_kind="cargo_build",
                timeout_s=step_timeout,
            )
        )
        plan.append(
            GateSpec(
                gate_id="linux_elf_audit",
                group="linux",
                title="Linux ELF64 static import audit",
                command=[py, str(lhv_script), "--elf", str(linux_bin), "--out-json", str(lhv_elf_json)],
                cwd=str(repo),
                required_files=[str(lhv_script), str(linux_bin)],
                report_json=str(lhv_elf_json),
                parser_kind="linux_elf_json",
                timeout_s=120,
            )
        )

    if "n0" in groups:
        n0_script = tools / "n0_isolation_audit.py"
        n0_json = rep / "n0_isolation_audit.json"
        n0_md = rep / "n0_isolation_audit.md"
        plan.append(
            GateSpec(
                gate_id="n0_isolation_audit",
                group="n0",
                title="N0 isolation & clean-room release gate (strict 5-gate)",
                command=[
                    py,
                    str(n0_script),
                    "--repo",
                    str(repo),
                    "--win-server",
                    str(win_server),
                    "--win-bins",
                    str(win_server),
                    str(win_client),
                    "--linux-bin",
                    str(linux_bin),
                    "--out-json",
                    str(n0_json),
                    "--out-md",
                    str(n0_md),
                ],
                cwd=str(repo),
                required_files=[str(n0_script), str(win_server), str(win_client), str(linux_bin)],
                report_json=str(n0_json),
                parser_kind="n0_json",
                timeout_s=step_timeout,
                notes="Strict mode (does not allow skipped gates).",
            )
        )

    return plan


def inspect_process_and_ports() -> CleanupSnapshot:
    """Inspect lingering OpenDST processes and any network endpoints owned by them."""
    sys_name = platform.system()
    if sys_name != "Windows":
        return CleanupSnapshot(
            checked=False,
            platform=sys_name,
            status="SKIPPED",
            error="Process/port snapshot via tasklist/netstat is only implemented on Windows.",
        )

    lingering: List[Dict[str, Any]] = []
    bound: List[Dict[str, Any]] = []
    try:
        proc = subprocess.run(
            ["tasklist", "/FO", "CSV", "/NH"],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=15,
        )
        if proc.returncode != 0:
            return CleanupSnapshot(
                checked=False,
                platform=sys_name,
                status="UNKNOWN",
                error=f"tasklist exited {proc.returncode}: {_tail_text(proc.stderr, 5, 300)}",
            )
        target_lower = {n.lower() for n in TARGET_PROCESS_NAMES}
        reader = csv.reader(io.StringIO(proc.stdout))
        target_pids: set[int] = set()
        for row in reader:
            if len(row) < 2:
                continue
            image_name = row[0].strip()
            pid_raw = row[1].strip()
            if image_name.lower() in target_lower:
                pid_val: Optional[int] = int(pid_raw) if pid_raw.isdigit() else None
                lingering.append({"image": image_name, "pid": pid_val})
                if pid_val is not None:
                    target_pids.add(pid_val)

        if target_pids:
            ns = subprocess.run(
                ["netstat", "-ano"],
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=15,
            )
            if ns.returncode == 0:
                for line in ns.stdout.splitlines():
                    m = NETSTAT_ADDR_RE.match(line)
                    if not m:
                        continue
                    proto, local_addr, _foreign, state, pid_str = m.groups()
                    if pid_str.isdigit() and int(pid_str) in target_pids:
                        bound.append(
                            {
                                "proto": proto.upper(),
                                "local": local_addr,
                                "state": state or "",
                                "pid": int(pid_str),
                            }
                        )
    except Exception as exc:
        return CleanupSnapshot(
            checked=False,
            platform=sys_name,
            status="UNKNOWN",
            error=str(exc),
        )

    status = "FAIL" if lingering else "PASS"
    return CleanupSnapshot(
        checked=True,
        platform=sys_name,
        lingering_processes=lingering,
        bound_endpoints=bound,
        status=status,
    )


def parse_cargo_test_output(stdout: str, stderr: str) -> Dict[str, Any]:
    combined = stdout + "\n" + stderr
    passed = 0
    failed = 0
    ignored = 0
    blocks = 0
    for m in CARGO_TEST_SUMMARY_RE.finditer(combined):
        blocks += 1
        passed += int(m.group(2))
        failed += int(m.group(3))
        ignored += int(m.group(4))
    warnings = len(WARNING_COUNT_RE.findall(combined))
    return {
        "summary_blocks": blocks,
        "passed": passed,
        "failed": failed,
        "ignored": ignored,
        "warnings": warnings,
    }


def parse_odsv_compat_output(stdout: str, stderr: str, returncode: int) -> Tuple[str, str, Dict[str, Any]]:
    stats = parse_cargo_test_output(stdout, stderr)
    combined = stdout + "\n" + stderr
    seen_tests: Dict[str, str] = {}
    for m in CARGO_TEST_LINE_RE.finditer(combined):
        seen_tests[m.group(1)] = m.group(2).lower()

    version_coverage: Dict[str, Dict[str, Any]] = {}
    missing_versions: List[str] = []
    failed_versions: List[str] = []

    for ver, markers in ODSV_EXPECTED_SCHEMA_MARKERS.items():
        matched: Dict[str, str] = {}
        for tname, tstate in seen_tests.items():
            if any(mk in tname for mk in markers):
                matched[tname] = tstate
        if not matched:
            version_coverage[ver] = {"status": "MISSING", "tests": matched}
            missing_versions.append(ver)
        elif all(st == "ok" for st in matched.values()):
            version_coverage[ver] = {"status": "PASS", "tests": matched}
        else:
            version_coverage[ver] = {"status": "FAIL", "tests": matched}
            failed_versions.append(ver)

    details: Dict[str, Any] = {
        **stats,
        "odsv_versions": version_coverage,
        "missing_versions": missing_versions,
        "failed_versions": failed_versions,
    }

    if returncode != 0 or stats["failed"] > 0 or failed_versions:
        return "FAIL", f"ODSV compat failed (rc={returncode}, failed={stats['failed']}, versions_failed={failed_versions})", details
    if stats["summary_blocks"] == 0:
        return "UNKNOWN", "No cargo test summary detected in output", details
    if missing_versions:
        return "FAIL", f"ODSV compat missing expected tests for versions: {', '.join(missing_versions)}", details
    return (
        "PASS",
        f"ODSV v1..v9 verified ({stats['passed']} passed, {stats['warnings']} warnings)",
        details,
    )


def evaluate_e2e_report(report_path: Optional[str], returncode: int) -> Tuple[str, str, Dict[str, Any]]:
    details: Dict[str, Any] = {}
    if not report_path:
        if returncode == 0:
            return "UNKNOWN", "No report JSON path configured to verify E2E verdict", details
        return "FAIL", f"Non-zero exit code ({returncode})", details

    p = Path(report_path)
    if not p.is_file():
        return "FAIL", f"Expected E2E JSON report missing: {p}", details

    try:
        data = json.loads(p.read_text(encoding="utf-8", errors="replace"))
    except Exception as exc:
        return "FAIL", f"Invalid E2E JSON report ({p.name}): {exc}", details

    if not isinstance(data, dict):
        return "FAIL", f"E2E JSON report root is not an object ({p.name})", details

    ev = data.get("evaluation") if isinstance(data.get("evaluation"), dict) else {}
    verdict = data.get("verdict") or ev.get("verdict")
    status_val = data.get("status") or ev.get("status")
    ok_flag: Optional[bool] = None
    for candidate in (data.get("overall_ok"), data.get("ok"), ev.get("overall_ok"), ev.get("ok"), data.get("passed")):
        if isinstance(candidate, bool):
            ok_flag = candidate
            break

    failed_gates = data.get("failed_gates") or ev.get("failed_gates") or []
    gates_obj = data.get("gates") or ev.get("gates") or data.get("checks") or ev.get("checks")
    details["verdict"] = verdict
    details["report_status"] = status_val
    details["ok_flag"] = ok_flag
    if isinstance(failed_gates, list):
        details["failed_gates"] = failed_gates
    if isinstance(gates_obj, list):
        passed_n = sum(
            1
            for g in gates_obj
            if isinstance(g, dict)
            and (g.get("ok") is True or g.get("passed") is True or str(g.get("status", "")).upper() == "PASS")
        )
        details["gates_passed"] = passed_n
        details["gates_total"] = len(gates_obj)
    elif isinstance(gates_obj, dict):
        passed_n = sum(
            1
            for g in gates_obj.values()
            if (g is True)
            or (
                isinstance(g, dict)
                and (g.get("ok") is True or g.get("passed") is True or str(g.get("status", "")).upper() == "PASS")
            )
        )
        details["gates_passed"] = passed_n
        details["gates_total"] = len(gates_obj)

    if returncode != 0:
        return "FAIL", f"Exited {returncode} (verdict={verdict or status_val or 'none'})", details

    if isinstance(verdict, str) and verdict.upper() == "PASS":
        return "PASS", f"PASS ({details.get('gates_passed', '?')}/{details.get('gates_total', '?')} gates)", details
    if isinstance(verdict, str) and verdict.upper() in ("FAIL", "FAILED"):
        return "FAIL", f"Report verdict={verdict} (failed_gates={len(failed_gates) if isinstance(failed_gates, list) else '?'})", details
    if isinstance(status_val, str) and status_val.upper() == "PASS":
        return "PASS", f"PASS ({details.get('gates_passed', '?')}/{details.get('gates_total', '?')} gates)", details
    if isinstance(status_val, str) and status_val.upper() in ("FAIL", "FAILED"):
        return "FAIL", f"Report status={status_val}", details
    if ok_flag is True:
        return "PASS", f"PASS ({details.get('gates_passed', '?')}/{details.get('gates_total', '?')} gates)", details
    if ok_flag is False:
        return "FAIL", f"Report ok=false (failed_gates={len(failed_gates) if isinstance(failed_gates, list) else '?'})", details
    return "UNKNOWN", f"Exited 0 but report JSON lacks recognizable PASS/FAIL verdict ({p.name})", details


def evaluate_n0_report(report_path: Optional[str], returncode: int) -> Tuple[str, str, Dict[str, Any]]:
    details: Dict[str, Any] = {}
    if not report_path or not Path(report_path).is_file():
        return "FAIL" if returncode != 0 else "UNKNOWN", f"N0 report missing (rc={returncode})", details
    try:
        data = json.loads(Path(report_path).read_text(encoding="utf-8", errors="replace"))
    except Exception as exc:
        return "FAIL", f"Invalid N0 JSON report: {exc}", details
    overall = str(data.get("overall", "UNKNOWN")).upper()
    gates = data.get("gates", [])
    gate_statuses: Dict[str, str] = {}
    if isinstance(gates, list):
        for g in gates:
            if isinstance(g, dict):
                gate_statuses[str(g.get("gate", "unknown"))] = str(g.get("status", "UNKNOWN")).upper()
    details["overall"] = overall
    details["gates"] = gate_statuses
    if returncode == 0 and overall == "PASS" and all(s == "PASS" for s in gate_statuses.values()) and len(gate_statuses) >= 5:
        return "PASS", f"All {len(gate_statuses)} N0 gates PASS", details
    if overall == "INCOMPLETE" or any(s == "SKIPPED" for s in gate_statuses.values()):
        return "UNKNOWN", f"N0 audit incomplete (rc={returncode}, overall={overall})", details
    return "FAIL", f"N0 audit failed (rc={returncode}, overall={overall})", details


def evaluate_linux_elf_report(report_path: Optional[str], returncode: int) -> Tuple[str, str, Dict[str, Any]]:
    details: Dict[str, Any] = {}
    if returncode != 0:
        return "FAIL", f"ELF audit exited {returncode}", details
    if not report_path or not Path(report_path).is_file():
        return "UNKNOWN", "ELF audit report JSON missing", details
    try:
        data = json.loads(Path(report_path).read_text(encoding="utf-8", errors="replace"))
    except Exception as exc:
        return "FAIL", f"Invalid ELF audit JSON: {exc}", details
    if isinstance(data, dict):
        elf_obj = data.get("elf") if isinstance(data.get("elf"), dict) else data
        details.update({k: elf_obj[k] for k in ("format", "elf_class", "is_x86_64", "is_static_musl", "pt_interp", "dt_needed", "size_bytes", "pass") if k in elf_obj})
        if elf_obj.get("is_static_musl") is True and elf_obj.get("is_x86_64") is True:
            return "PASS", "Static x86_64 ELF64 musl binary verified", details
        if elf_obj.get("is_static_musl") is False or elf_obj.get("is_x86_64") is False:
            return "FAIL", f"ELF is not static x86_64 musl (static={elf_obj.get('is_static_musl')}, x86_64={elf_obj.get('is_x86_64')})", details
    return "UNKNOWN", "ELF audit JSON missing static/arch fields", details


def evaluate_gate_outcome(
    spec: GateSpec,
    returncode: int,
    stdout: str,
    stderr: str,
) -> Tuple[str, str, Dict[str, Any]]:
    if spec.parser_kind == "odsv_compat":
        return parse_odsv_compat_output(stdout, stderr, returncode)
    if spec.parser_kind == "cargo_test":
        stats = parse_cargo_test_output(stdout, stderr)
        if returncode != 0 or stats["failed"] > 0:
            return "FAIL", f"cargo test failed (rc={returncode}, failed={stats['failed']})", stats
        if stats["summary_blocks"] == 0:
            return "UNKNOWN", "cargo test exited 0 without recognizable summary", stats
        return "PASS", f"{stats['passed']} passed, {stats['failed']} failed, {stats['warnings']} warnings", stats
    if spec.parser_kind == "cargo_build":
        warnings = len(WARNING_COUNT_RE.findall(stdout + "\n" + stderr))
        if returncode != 0:
            return "FAIL", f"cargo build failed (rc={returncode})", {"warnings": warnings}
        return "PASS", f"Build succeeded ({warnings} warnings)", {"warnings": warnings}
    if spec.parser_kind == "e2e_json":
        return evaluate_e2e_report(spec.report_json, returncode)
    if spec.parser_kind == "n0_json":
        return evaluate_n0_report(spec.report_json, returncode)
    if spec.parser_kind == "linux_elf_json":
        return evaluate_linux_elf_report(spec.report_json, returncode)
    if spec.parser_kind == "oracle_summary":
        if returncode != 0:
            return "FAIL", f"oracle_parity_hub exited {returncode}", {}
        try:
            data = json.loads(stdout)
            return "PASS", "Oracle parity summary collected", {"keys": sorted(data.keys()) if isinstance(data, dict) else []}
        except Exception as exc:
            return "UNKNOWN", f"Could not parse oracle summary JSON: {exc}", {}
    if returncode != 0:
        return "FAIL", f"Exited with code {returncode}", {}
    return "PASS", "Exited 0", {}


def run_single_gate(
    spec: GateSpec,
    build_jobs: Optional[int],
    tail_lines: int,
    runner: Optional[Callable[..., subprocess.CompletedProcess[str]]] = None,
    cleanup_fn: Callable[[], CleanupSnapshot] = inspect_process_and_ports,
) -> GateResult:
    started_utc = _utc_now_iso()
    t0 = time.monotonic()

    missing = [f for f in spec.required_files if not Path(f).is_file()]
    if missing:
        return GateResult(
            gate_id=spec.gate_id,
            group=spec.group,
            title=spec.title,
            status="FAIL",
            command=list(spec.command),
            started_utc=started_utc,
            duration_s=round(time.monotonic() - t0, 3),
            returncode=None,
            reason=f"Missing required file(s): {', '.join(missing)}",
            report_json=spec.report_json,
            details={"missing_files": missing},
        )

    pre_snap: Optional[CleanupSnapshot] = None
    if spec.check_process_cleanup:
        pre_snap = cleanup_fn()

    env = os.environ.copy()
    if build_jobs is not None and build_jobs > 0:
        env["CARGO_BUILD_JOBS"] = str(build_jobs)

    exec_fn = runner or subprocess.run
    try:
        proc = exec_fn(
            spec.command,
            cwd=spec.cwd,
            env=env,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=spec.timeout_s,
        )
    except subprocess.TimeoutExpired as exc:
        post_snap = cleanup_fn() if spec.check_process_cleanup else None
        out_s = exc.stdout if isinstance(exc.stdout, str) else ""
        err_s = exc.stderr if isinstance(exc.stderr, str) else ""
        return GateResult(
            gate_id=spec.gate_id,
            group=spec.group,
            title=spec.title,
            status="FAIL",
            command=list(spec.command),
            started_utc=started_utc,
            duration_s=round(time.monotonic() - t0, 3),
            returncode=None,
            reason=f"Timed out after {spec.timeout_s}s",
            stdout_tail=_tail_text(out_s, tail_lines),
            stderr_tail=_tail_text(err_s, tail_lines),
            report_json=spec.report_json,
            pre_cleanup=asdict(pre_snap) if pre_snap else None,
            post_cleanup=asdict(post_snap) if post_snap else None,
        )
    except Exception as exc:
        post_snap = cleanup_fn() if spec.check_process_cleanup else None
        return GateResult(
            gate_id=spec.gate_id,
            group=spec.group,
            title=spec.title,
            status="FAIL",
            command=list(spec.command),
            started_utc=started_utc,
            duration_s=round(time.monotonic() - t0, 3),
            returncode=None,
            reason=f"Failed to launch command: {exc}",
            report_json=spec.report_json,
            pre_cleanup=asdict(pre_snap) if pre_snap else None,
            post_cleanup=asdict(post_snap) if post_snap else None,
        )

    duration_s = round(time.monotonic() - t0, 3)
    status, reason, details = evaluate_gate_outcome(spec, proc.returncode, proc.stdout or "", proc.stderr or "")

    post_snap: Optional[CleanupSnapshot] = None
    if spec.check_process_cleanup:
        post_snap = cleanup_fn()
        if post_snap.status == "FAIL" and status == "PASS":
            status = "FAIL"
            reason = f"{reason}; lingering processes after exit: {post_snap.lingering_processes}"
        elif post_snap.status == "FAIL":
            reason = f"{reason}; lingering processes after exit: {post_snap.lingering_processes}"

    return GateResult(
        gate_id=spec.gate_id,
        group=spec.group,
        title=spec.title,
        status=status,
        command=list(spec.command),
        started_utc=started_utc,
        duration_s=duration_s,
        returncode=proc.returncode,
        reason=reason,
        stdout_tail=_tail_text(proc.stdout or "", tail_lines),
        stderr_tail=_tail_text(proc.stderr or "", tail_lines),
        report_json=spec.report_json,
        details=details,
        pre_cleanup=asdict(pre_snap) if pre_snap else None,
        post_cleanup=asdict(post_snap) if post_snap else None,
    )


def compute_overall_status(results: Sequence[GateResult]) -> Tuple[str, int]:
    if not results:
        return "UNKNOWN", 2
    statuses = {r.status for r in results}
    if "FAIL" in statuses:
        return "FAIL", 1
    if "UNKNOWN" in statuses:
        return "UNKNOWN", 2
    if "SKIPPED" in statuses:
        return "SKIPPED", 2
    if statuses == {"PASS"}:
        return "PASS", 0
    return "UNKNOWN", 2


def render_markdown_report(report: Dict[str, Any]) -> str:
    lines: List[str] = [
        "# OpenDST Phase 2 Full Regression Report",
        "",
        f"- **Overall**: `{report['overall']}`",
        f"- **Suite**: `{report['suite']}`",
        f"- **Repo Root**: `{report['repo_root']}`",
        f"- **Build Jobs**: `{report.get('build_jobs')}`",
        f"- **Timestamp (UTC)**: `{report['timestamp_utc']}`",
        f"- **Total Duration**: `{report['total_duration_s']:.3f}s`",
        "",
        "## Summary",
        "",
        "| Metric | Count |",
        "| --- | ---: |",
    ]
    counts = report.get("counts", {})
    for key in ("PASS", "FAIL", "SKIPPED", "UNKNOWN"):
        lines.append(f"| {key} | {counts.get(key, 0)} |")

    lines.extend(
        [
            "",
            "## Gate Results",
            "",
            "| Gate | Group | Status | Exit | Duration | Reason |",
            "| --- | --- | --- | ---: | ---: | --- |",
        ]
    )
    for g in report.get("gates", []):
        rc = "-" if g.get("returncode") is None else str(g["returncode"])
        reason = str(g.get("reason", "")).replace("|", "\\|")
        lines.append(
            f"| `{g['gate_id']}` | {g['group']} | **{g['status']}** | {rc} | {g['duration_s']:.3f}s | {reason} |"
        )

    failures = [g for g in report.get("gates", []) if g.get("status") != "PASS"]
    if failures:
        lines.extend(["", "## Non-Passing Gate Diagnostics", ""])
        for g in failures:
            lines.append(f"### `{g['gate_id']}` ({g['status']})")
            lines.append(f"- **Command**: `{' '.join(g.get('command', []))}`")
            lines.append(f"- **Reason**: {g.get('reason', '')}")
            if g.get("stdout_tail"):
                lines.extend(["", "```text", "# stdout tail", g["stdout_tail"], "```"])
            if g.get("stderr_tail"):
                lines.extend(["", "```text", "# stderr tail", g["stderr_tail"], "```"])
            lines.append("")

    return "\n".join(lines).rstrip() + "\n"


def check_file_against_n0(target_file: Path, audit_script: Path) -> Tuple[bool, List[Dict[str, Any]]]:
    """Dynamically load tools/n0_isolation_audit.py patterns and scan target_file."""
    if not audit_script.is_file():
        return False, [{"kind": "missing_audit_script", "path": str(audit_script)}]
    spec = importlib.util.spec_from_file_location("_n0_audit_mod", str(audit_script))
    if spec is None or spec.loader is None:
        return False, [{"kind": "load_error", "path": str(audit_script)}]
    mod = importlib.util.module_from_spec(spec)
    sys.modules["_n0_audit_mod"] = mod
    try:
        spec.loader.exec_module(mod)
    except Exception as exc:
        return False, [{"kind": "exec_error", "error": str(exc)}]
    finally:
        sys.modules.pop("_n0_audit_mod", None)

    dep_tokens = tuple(getattr(mod, "FORBIDDEN_DEP_TOKENS", ()))
    src_tokens = tuple(getattr(mod, "FORBIDDEN_SOURCE_TOKENS", ()))
    lic_patterns = tuple(getattr(mod, "FORBIDDEN_LICENSE_PATTERNS", ()))
    all_tokens = tuple(dict.fromkeys(list(dep_tokens) + list(src_tokens)))

    text = target_file.read_text(encoding="utf-8", errors="replace")
    findings: List[Dict[str, Any]] = []
    for line_no, line in enumerate(text.splitlines(), 1):
        low = line.lower()
        for tok in all_tokens:
            if tok and tok in low:
                findings.append({"kind": "forbidden_token", "line": line_no, "token": tok, "snippet": line.strip()[:120]})
        for pat_name, pat in lic_patterns:
            if pat.search(line):
                findings.append({"kind": "forbidden_license_pattern", "line": line_no, "pattern": pat_name})
    return len(findings) == 0, findings


def run_self_test(repo_root: Path) -> int:
    failures: List[str] = []

    def check(name: str, ok: bool, detail: str = "") -> None:
        if ok:
            print(f"  PASS: {name}")
        else:
            print(f"  FAIL: {name} ({detail})")
            failures.append(f"{name}: {detail}")

    print("[self-test] tools/phase2_full_regression.py")

    # 1. Self N0 compliance check (zero forbidden tokens or license patterns).
    self_path = Path(__file__).resolve()
    audit_path = repo_root / "tools" / "n0_isolation_audit.py"
    n0_ok, n0_findings = check_file_against_n0(self_path, audit_path)
    check("self_n0_zero_violations", n0_ok, str(n0_findings[:5]))

    # 2. Dry-run plan generation for every suite.
    with tempfile.TemporaryDirectory() as tmpdir:
        tmp = Path(tmpdir)
        for s in SUITE_CHOICES:
            plan = build_execution_plan(repo_root, s, tmp / "rep", round_num=2)
            check(f"plan_nonempty_{s}", len(plan) > 0, f"got {len(plan)} gates")

        # 3. Verify v05 has no --repo, v10 uses --json-out, phase2 has v20 & v21_v23.
        hist = build_execution_plan(repo_root, "historical", tmp / "rep")
        v05 = next((g for g in hist if g.gate_id == "v05_e2e"), None)
        v10 = next((g for g in hist if g.gate_id == "v10_e2e"), None)
        check("v05_no_repo_flag", v05 is not None and "--repo" not in v05.command, str(v05.command if v05 else None))
        check("v10_uses_json_out", v10 is not None and "--json-out" in v10.command, str(v10.command if v10 else None))

        p2 = build_execution_plan(repo_root, "phase2", tmp / "rep")
        p2_ids = [g.gate_id for g in p2]
        check("phase2_contains_v20_and_v21_v23", p2_ids == ["v20_e2e", "v21_v23_e2e"], str(p2_ids))

        # 4. Missing Phase 2 script MUST produce FAIL (never PASS or SKIPPED).
        fake_repo = tmp / "fake_repo"
        (fake_repo / "tools").mkdir(parents=True)
        fake_p2 = build_execution_plan(fake_repo, "phase2", tmp / "out")
        res_missing = run_single_gate(
            fake_p2[0],
            build_jobs=4,
            tail_lines=20,
            cleanup_fn=lambda: CleanupSnapshot(checked=True, platform="Mock", status="PASS"),
        )
        check("missing_v20_fails_strictly", res_missing.status == "FAIL", res_missing.reason)

        # 5. Overall status never treats UNKNOWN or SKIPPED as PASS.
        ov_skip, rc_skip = compute_overall_status([
            GateResult("g1", "unit", "G1", "SKIPPED", [], _utc_now_iso(), 0.0, None, "skipped")
        ])
        ov_unk, rc_unk = compute_overall_status([
            GateResult("g1", "unit", "G1", "UNKNOWN", [], _utc_now_iso(), 0.0, 0, "unknown")
        ])
        ov_ok, rc_ok = compute_overall_status([
            GateResult("g1", "unit", "G1", "PASS", [], _utc_now_iso(), 0.1, 0, "ok")
        ])
        check("overall_never_false_pass", ov_skip == "SKIPPED" and rc_skip != 0 and ov_unk == "UNKNOWN" and rc_unk != 0 and ov_ok == "PASS" and rc_ok == 0)

        # 6. Non-zero exit capture preserves stderr tail and forwards CARGO_BUILD_JOBS.
        req_file = tmp / "dummy.py"
        req_file.write_text("print('hi')\n", encoding="utf-8")
        captured_env: Dict[str, str] = {}

        def fake_fail_runner(cmd: Sequence[str], **kwargs: Any) -> subprocess.CompletedProcess[str]:
            captured_env.update(kwargs.get("env", {}))
            return subprocess.CompletedProcess(list(cmd), 3, stdout="line1\nline2", stderr="boom_err")

        spec_fail = GateSpec("fail_step", "unit", "Fail step", ["python", str(req_file)], str(tmp), required_files=[str(req_file)])
        res_fail = run_single_gate(spec_fail, build_jobs=6, tail_lines=10, runner=fake_fail_runner)
        check(
            "nonzero_exit_and_build_jobs",
            res_fail.status == "FAIL"
            and res_fail.returncode == 3
            and "boom_err" in res_fail.stderr_tail
            and captured_env.get("CARGO_BUILD_JOBS") == "6",
            f"status={res_fail.status}, rc={res_fail.returncode}, jobs={captured_env.get('CARGO_BUILD_JOBS')}",
        )

        # 7. ODSV v1..v9 parser positive & negative checks.
        odsv_lines = []
        for markers in ODSV_EXPECTED_SCHEMA_MARKERS.values():
            for mk in markers:
                odsv_lines.append(f"test tests::{mk}_case ... ok")
        odsv_lines.append("test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out")
        st_ok, _r_ok, _d_ok = parse_odsv_compat_output("\n".join(odsv_lines), "", 0)
        check("odsv_parser_positive_v1_v9", st_ok == "PASS", _r_ok)

        odsv_missing = "\n".join(ln for ln in odsv_lines if "v9" not in ln)
        st_miss, _r_miss, _d_miss = parse_odsv_compat_output(odsv_missing, "", 0)
        check("odsv_parser_negative_missing_v9", st_miss == "FAIL", _r_miss)

        # 8. E2E JSON parser negative check (missing report -> FAIL).
        st_e2e, _r_e2e, _ = evaluate_e2e_report(str(tmp / "nonexistent.json"), 0)
        check("e2e_missing_json_fails", st_e2e == "FAIL", _r_e2e)

        # 9. Post-step lingering process check converts PASS -> FAIL.
        def fake_ok_runner(cmd: Sequence[str], **kwargs: Any) -> subprocess.CompletedProcess[str]:
            return subprocess.CompletedProcess(list(cmd), 0, stdout="ok", stderr="")

        e2e_json = tmp / "ok.json"
        e2e_json.write_text(json.dumps({"verdict": "PASS", "gates": [{"ok": True}]}), encoding="utf-8")
        spec_linger = GateSpec(
            "linger_test",
            "phase2",
            "Linger test",
            ["python", str(req_file)],
            str(tmp),
            required_files=[str(req_file)],
            report_json=str(e2e_json),
            parser_kind="e2e_json",
            check_process_cleanup=True,
        )
        res_linger = run_single_gate(
            spec_linger,
            build_jobs=None,
            tail_lines=10,
            runner=fake_ok_runner,
            cleanup_fn=lambda: CleanupSnapshot(
                checked=True,
                platform="Mock",
                lingering_processes=[{"image": "opendst-server.exe", "pid": 4242}],
                status="FAIL",
            ),
        )
        check("lingering_process_fails_gate", res_linger.status == "FAIL", res_linger.reason)

        # 10. Markdown report rendering.
        sample_report = {
            "overall": "FAIL",
            "suite": "phase2",
            "repo_root": str(repo_root),
            "build_jobs": 4,
            "timestamp_utc": _utc_now_iso(),
            "total_duration_s": 1.25,
            "counts": {"PASS": 0, "FAIL": 1, "SKIPPED": 0, "UNKNOWN": 0},
            "gates": [asdict(res_missing)],
        }
        md = render_markdown_report(sample_report)
        check("markdown_report_contains_gate", "v20_e2e" in md and "**FAIL**" in md, "missing gate row")

    if failures:
        print(f"[self-test] FAILED ({len(failures)} failures)")
        return 1
    print("[self-test] ALL CHECKS PASSED")
    return 0


def parse_args(argv: Optional[Sequence[str]] = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="OpenDST Phase 2 full regression & release-gate runner (stdlib-only)."
    )
    parser.add_argument(
        "--repo-root",
        type=Path,
        default=_default_repo_root(),
        help="Repository root path (defaults to parent of tools/).",
    )
    parser.add_argument(
        "--suite",
        choices=SUITE_CHOICES,
        default=None,
        help="Gate suite to execute sequentially: all|unit|historical|phase2|n0|linux.",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Print the exact ordered execution plan as JSON without running commands.",
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Run offline validation, plan generation, negative-gate, and N0 compliance tests.",
    )
    parser.add_argument(
        "--check-odsv-compat",
        action="store_true",
        help="Run opendst-persistence release tests to verify ODSV v1..v9 backward compatibility.",
    )
    parser.add_argument(
        "--build-jobs",
        type=int,
        default=None,
        help="Value forwarded via CARGO_BUILD_JOBS to all executed steps.",
    )
    parser.add_argument(
        "--round",
        type=int,
        default=1,
        help="Round number forwarded to E2E harnesses (default: 1).",
    )
    parser.add_argument(
        "--report-dir",
        type=Path,
        default=None,
        help="Directory for per-gate artifacts (default: <repo-root>/.cache/phase2_regression).",
    )
    parser.add_argument(
        "--out-json",
        type=Path,
        default=None,
        help="Write structured JSON regression report to path.",
    )
    parser.add_argument(
        "--out-md",
        type=Path,
        default=None,
        help="Write Markdown regression report to path.",
    )
    parser.add_argument(
        "--tail-lines",
        type=int,
        default=40,
        help="Number of stdout/stderr tail lines to keep per gate (default: 40).",
    )
    parser.add_argument(
        "--step-timeout",
        type=int,
        default=600,
        help="Per-gate timeout in seconds (default: 600).",
    )
    return parser.parse_args(argv)


def main(argv: Optional[Sequence[str]] = None) -> int:
    args = parse_args(argv)
    repo_root = args.repo_root.resolve()
    report_dir = (args.report_dir or (repo_root / ".cache" / "phase2_regression")).resolve()

    if args.self_test:
        return run_self_test(repo_root)

    if args.build_jobs is not None and args.build_jobs <= 0:
        print("Error: --build-jobs must be a positive integer.", file=sys.stderr)
        return 2

    if args.suite is None and args.check_odsv_compat:
        selected_suite = "none"
        effective_label = "odsv-compat"
    elif args.suite is None:
        selected_suite = "all"
        effective_label = "all"
    else:
        selected_suite = args.suite
        effective_label = args.suite

    plan = build_execution_plan(
        repo_root=repo_root,
        suite=selected_suite,
        report_dir=report_dir,
        round_num=args.round,
        include_odsv_compat=args.check_odsv_compat,
        step_timeout=args.step_timeout,
    )

    if args.dry_run:
        payload = {
            "tool": "phase2_full_regression.py",
            "mode": "dry_run",
            "suite": effective_label,
            "repo_root": str(repo_root),
            "report_dir": str(report_dir),
            "build_jobs": args.build_jobs,
            "timestamp_utc": _utc_now_iso(),
            "gate_count": len(plan),
            "plan": [
                {
                    **asdict(spec),
                    "required_files_present": {f: Path(f).is_file() for f in spec.required_files},
                }
                for spec in plan
            ],
        }
        text = json.dumps(payload, indent=2, ensure_ascii=False) + "\n"
        if args.out_json:
            args.out_json.parent.mkdir(parents=True, exist_ok=True)
            args.out_json.write_text(text, encoding="utf-8")
        print(text, end="")
        return 0

    report_dir.mkdir(parents=True, exist_ok=True)
    results: List[GateResult] = []
    t_start = time.monotonic()
    for spec in plan:
        res = run_single_gate(
            spec,
            build_jobs=args.build_jobs,
            tail_lines=args.tail_lines,
        )
        results.append(res)
        print(f"[{res.status}] {res.gate_id} ({res.duration_s:.3f}s): {res.reason}")

    total_duration_s = round(time.monotonic() - t_start, 3)
    overall, exit_code = compute_overall_status(results)
    counts = {s: sum(1 for r in results if r.status == s) for s in VALID_STATUSES}

    report: Dict[str, Any] = {
        "tool": "phase2_full_regression.py",
        "overall": overall,
        "suite": effective_label,
        "repo_root": str(repo_root),
        "report_dir": str(report_dir),
        "build_jobs": args.build_jobs,
        "timestamp_utc": _utc_now_iso(),
        "total_duration_s": total_duration_s,
        "counts": counts,
        "gates": [asdict(r) for r in results],
    }

    if args.out_json:
        args.out_json.parent.mkdir(parents=True, exist_ok=True)
        args.out_json.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    if args.out_md:
        args.out_md.parent.mkdir(parents=True, exist_ok=True)
        args.out_md.write_text(render_markdown_report(report), encoding="utf-8")

    print(
        f"Phase 2 Regression ({effective_label}): {overall} "
        f"[PASS={counts['PASS']} FAIL={counts['FAIL']} SKIPPED={counts['SKIPPED']} UNKNOWN={counts['UNKNOWN']}] "
        f"in {total_duration_s:.3f}s"
    )
    return exit_code


if __name__ == "__main__":
    raise SystemExit(main())
