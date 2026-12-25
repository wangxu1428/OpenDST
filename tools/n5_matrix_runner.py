#!/usr/bin/env python3
"""OpenDST v0.4 N5 capacity matrix, clean rebuild, and handover generator.

Python 3.12 stdlib only. Verifies v0.4 sections 6 N5 & 7 requirements:
  - Evaluates 20k / 70k / 200k x 3 distributions sustainable capacity matrix,
    honestly recording highest passing tier AND first failing tier (never hides
    failures!). Explicitly notes timed window vs 30-min (1800 s) reference target.
  - Strictly separates local Windows (i7-12700KF / RTX 4060) section from
    headless zero-GPU Linux cloud section (hard FAIL on mixed env data!).
  - Verifies clean-from-source rebuild + 5/5 isolation audit + release test pass.
  - Verifies persistence schema migration and rollback bit-exact digest parity.
  - Generates docs/bench/n5_matrix.json, docs/N5_REPORT.md, and docs/Full_Handover.md.

License: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import json
import math
import platform
import subprocess
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

DEFAULT_TIERS: Tuple[int, ...] = (20_000, 70_000, 200_000)
DEFAULT_SCENARIOS: Tuple[str, ...] = ("sparse", "dense_zone", "cross_zone_motion")
REFERENCE_SUSTAIN_SECS = 1800.0  # 30 minutes
DEFAULT_DEADLINE_MISS_MAX_PCT = 1.0
HEX_CHARS = set("0123456789abcdefABCDEF")

LOCAL_FORBIDDEN_MARKERS = ("linux", "xeon", "headless", "no_gpu", "cloud", "display=null", "musl")
CLOUD_FORBIDDEN_MARKERS = ("windows", "rtx 4060", "rtx4060", "12700kf", "win32", "win64")


def _parse_int_csv(raw: str) -> List[int]:
    vals = [int(x.strip()) for x in raw.split(",") if x.strip()]
    if not vals:
        raise ValueError(f"Expected non-empty integer CSV, got: {raw!r}")
    return vals


def _parse_str_csv(raw: str) -> List[str]:
    vals = [x.strip() for x in raw.split(",") if x.strip()]
    if not vals:
        raise ValueError(f"Expected non-empty string CSV, got: {raw!r}")
    return vals


def _is_valid_digest(val: Any) -> bool:
    return isinstance(val, str) and len(val) >= 8 and all(ch in HEX_CHARS for ch in val)


def _is_finite_number(val: Any) -> bool:
    return isinstance(val, (int, float)) and not isinstance(val, bool) and math.isfinite(float(val))


def _round_header(round_num: int, now: Optional[datetime] = None) -> str:
    dt = now if now is not None else datetime.now(timezone.utc)
    return f"Round {round_num} | {dt.strftime('%Y-%m-%d %H:%M')}"


def _contains_any_marker(text: str, markers: Sequence[str]) -> Optional[str]:
    low = text.lower()
    for m in markers:
        if m in low:
            return m
    return None


# ---------------------------------------------------------------------------
# Strict evaluation
# ---------------------------------------------------------------------------

def _check_env_section_purity(
    section_name: str,
    section: Dict[str, Any],
    forbidden_markers: Sequence[str],
    expected_env_class: str,
) -> List[str]:
    issues: List[str] = []
    if not isinstance(section, dict):
        return [f"{section_name}: missing_or_invalid_object"]
    env_class = str(section.get("env_class", ""))
    if env_class != expected_env_class:
        issues.append(f"{section_name}: env_class={env_class!r} != {expected_env_class!r}")
    hw_desc = json.dumps(section.get("host", {}), ensure_ascii=False)
    hit = _contains_any_marker(hw_desc, forbidden_markers)
    if hit is not None:
        issues.append(f"{section_name}: mixed_env_host_marker={hit!r}")
    for idx, cell in enumerate(section.get("cells") or []):
        cell_env = str(cell.get("env_class", expected_env_class))
        if cell_env != expected_env_class:
            issues.append(f"{section_name}: cell[{idx}] mixed env_class={cell_env!r}")
        cell_os = str(cell.get("os", "")) + " " + str(cell.get("host_label", ""))
        chit = _contains_any_marker(cell_os, forbidden_markers)
        if chit is not None:
            issues.append(f"{section_name}: cell[{idx}] mixed_env_marker={chit!r}")
    return issues


def _evaluate_capacity_matrix(
    local_section: Dict[str, Any],
    tiers: Sequence[int],
    scenarios: Sequence[str],
    miss_max_pct: float,
) -> Dict[str, Any]:
    issues: List[str] = []
    cell_map: Dict[Tuple[int, str], Dict[str, Any]] = {}
    for cell in local_section.get("cells") or []:
        if isinstance(cell, dict) and isinstance(cell.get("entities"), int) and cell.get("scenario"):
            cell_map[(int(cell["entities"]), str(cell["scenario"]))] = cell

    evaluated_cells: List[Dict[str, Any]] = []
    tier_pass_map: Dict[int, bool] = {}

    for tier in sorted(tiers):
        all_tier_ok = True
        for scenario in scenarios:
            cell = cell_map.get((tier, scenario))
            reasons: List[str] = []
            if cell is None:
                reasons.append("missing_matrix_cell")
            else:
                miss = cell.get("deadline_miss_rate_pct")
                p99 = cell.get("tick_p99_ms")
                if not (_is_finite_number(miss) and 0.0 <= float(miss) < miss_max_pct):
                    reasons.append(f"deadline_miss_rate_pct={miss} (req < {miss_max_pct})")
                if not (_is_finite_number(p99) and float(p99) > 0.0):
                    reasons.append(f"invalid_tick_p99_ms={p99}")
                if cell.get("digest_ok") is not True:
                    reasons.append(f"digest_ok={cell.get('digest_ok')}")
                if cell.get("rss_ok") is not True:
                    reasons.append(f"rss_ok={cell.get('rss_ok')}")
                if cell.get("status") == "FAIL" and not reasons:
                    reasons.append("reported_status_FAIL")
            passed = len(reasons) == 0
            if not passed:
                all_tier_ok = False
                if "missing_matrix_cell" in reasons:
                    issues.append(f"hidden_or_missing_cell:{tier}/{scenario}")
            evaluated_cells.append({
                "entities": tier,
                "scenario": scenario,
                "status": "PASS" if passed else "FAIL",
                "deadline_miss_rate_pct": cell.get("deadline_miss_rate_pct") if cell else None,
                "tick_p99_ms": cell.get("tick_p99_ms") if cell else None,
                "reasons": reasons,
            })
        tier_pass_map[tier] = all_tier_ok

    highest_passing: Optional[int] = None
    first_failing: Optional[int] = None
    for tier in sorted(tiers):
        if tier_pass_map[tier] and first_failing is None:
            highest_passing = tier
        elif not tier_pass_map[tier] and first_failing is None:
            first_failing = tier

    # Anti-hide assertion: if caller included claimed summary fields, they MUST match truth!
    claimed_hi = local_section.get("claimed_highest_passing_tier")
    if claimed_hi is not None and claimed_hi != highest_passing:
        issues.append(
            f"hidden_failure_tier: claimed_highest_passing_tier={claimed_hi} != actual={highest_passing}"
        )
    claimed_fail = local_section.get("claimed_first_failing_tier")
    if claimed_fail is not None and claimed_fail != first_failing:
        issues.append(
            f"hidden_failure_tier: claimed_first_failing_tier={claimed_fail} != actual={first_failing}"
        )

    sustain_secs = float(local_section.get("sustain_secs") or 0.0)
    short_window = sustain_secs < REFERENCE_SUSTAIN_SECS

    return {
        "ok": len(issues) == 0 and highest_passing is not None,
        "issues": issues,
        "cells": evaluated_cells,
        "highest_passing_tier": highest_passing,
        "first_failing_tier": first_failing,
        "full_matrix_passed": first_failing is None and len(issues) == 0,
        "sustain_secs": sustain_secs,
        "reference_sustain_secs": REFERENCE_SUSTAIN_SECS,
        "short_window_warning": short_window,
    }


def evaluate_n5(data: Dict[str, Any]) -> Dict[str, Any]:
    cfg = data.get("config") or {}
    tiers = [int(t) for t in (cfg.get("tiers") or DEFAULT_TIERS)]
    scenarios = [str(s) for s in (cfg.get("scenarios") or DEFAULT_SCENARIOS)]
    miss_max = float(cfg.get("deadline_miss_max_pct", DEFAULT_DEADLINE_MISS_MAX_PCT))

    local_sec = data.get("windows_local") or {}
    cloud_sec = data.get("linux_headless_cloud")
    rebuild = data.get("clean_rebuild") or {}
    migration = data.get("schema_migration") or {}

    failures: List[str] = []
    checks: Dict[str, Dict[str, Any]] = {}

    # 1. Strict local vs cloud separation
    env_issues = _check_env_section_purity(
        "windows_local", local_sec, LOCAL_FORBIDDEN_MARKERS, "windows_local"
    )
    if cloud_sec is not None:
        env_issues.extend(
            _check_env_section_purity(
                "linux_headless_cloud", cloud_sec, CLOUD_FORBIDDEN_MARKERS, "linux_headless_cloud"
            )
        )
    ok_env = len(env_issues) == 0
    checks["env_separation"] = {
        "pass": ok_env,
        "detail": "windows_local and linux_headless_cloud strictly separated" if ok_env else "; ".join(env_issues),
    }
    if not ok_env:
        failures.extend(f"env_separation: {e}" for e in env_issues)

    # 2. Capacity matrix honesty (records highest passing + first failing tier)
    matrix = _evaluate_capacity_matrix(local_sec, tiers, scenarios, miss_max)
    checks["capacity_matrix"] = {
        "pass": matrix["ok"],
        "detail": (
            f"highest_passing={matrix['highest_passing_tier']}, "
            f"first_failing={matrix['first_failing_tier']}, "
            f"sustain_secs={matrix['sustain_secs']} vs ref={REFERENCE_SUSTAIN_SECS}"
            + (f", issues={matrix['issues']}" if matrix["issues"] else "")
        ),
    }
    if not matrix["ok"]:
        failures.append(f"capacity_matrix: {checks['capacity_matrix']['detail']}")

    # 3. Clean-from-source rebuild + 5/5 isolation audit + cargo release tests
    iso_passed = rebuild.get("isolation_audit_passed")
    iso_total = rebuild.get("isolation_audit_total")
    iso_overall = rebuild.get("isolation_audit_overall")
    tests_passed = rebuild.get("cargo_test_passed")
    tests_failed = rebuild.get("cargo_test_failed")
    warnings = rebuild.get("cargo_warnings")
    ok_rebuild = (
        rebuild.get("clean_build_ok") is True
        and iso_passed == 5
        and iso_total == 5
        and iso_overall == "PASS"
        and isinstance(tests_passed, int)
        and tests_passed > 0
        and isinstance(tests_failed, int)
        and tests_failed == 0
        and isinstance(warnings, int)
        and warnings == 0
    )
    checks["clean_rebuild_and_isolation"] = {
        "pass": ok_rebuild,
        "detail": (
            f"clean_build={rebuild.get('clean_build_ok')}, "
            f"isolation={iso_passed}/{iso_total} ({iso_overall}), "
            f"tests={tests_passed} passed/{tests_failed} failed, warnings={warnings}"
        ),
    }
    if not ok_rebuild:
        failures.append(f"clean_rebuild_and_isolation: {checks['clean_rebuild_and_isolation']['detail']}")

    # 4. Persistence schema migration & rollback parity
    pre_dig = migration.get("pre_migration_digest")
    post_rb_dig = migration.get("post_rollback_digest")
    s_from = migration.get("schema_from")
    s_to = migration.get("schema_to")
    ok_mig = (
        migration.get("migration_ok") is True
        and migration.get("rollback_ok") is True
        and bool(s_from) and bool(s_to) and s_from != s_to
        and _is_valid_digest(pre_dig)
        and _is_valid_digest(post_rb_dig)
        and pre_dig == post_rb_dig
    )
    checks["schema_migration_rollback"] = {
        "pass": ok_mig,
        "detail": (
            f"{s_from}->{s_to}, migration_ok={migration.get('migration_ok')}, "
            f"rollback_ok={migration.get('rollback_ok')}, digest_match={pre_dig == post_rb_dig}"
        ),
    }
    if not ok_mig:
        failures.append(f"schema_migration_rollback: {checks['schema_migration_rollback']['detail']}")

    return {
        "verdict": "PASS" if not failures else "FAIL",
        "vanilla_parity": "未测",
        "matrix": matrix,
        "checks": checks,
        "failures": failures,
    }


# ---------------------------------------------------------------------------
# Report & Handover Generators
# ---------------------------------------------------------------------------

def render_n5_report(
    data: Dict[str, Any],
    evaluation: Dict[str, Any],
    round_num: int,
    now: Optional[datetime] = None,
) -> str:
    local_sec = data.get("windows_local") or {}
    cloud_sec = data.get("linux_headless_cloud")
    rebuild = data.get("clean_rebuild") or {}
    mig = data.get("schema_migration") or {}
    matrix = evaluation["matrix"]

    sustain_note = (
        f"SHORT WINDOW WARNING: measured {matrix['sustain_secs']}s vs 30-min ({matrix['reference_sustain_secs']}s) reference target -- NOT a full 30-min soak."
        if matrix["short_window_warning"]
        else f"Full sustain window met: {matrix['sustain_secs']}s >= {matrix['reference_sustain_secs']}s."
    )

    lines: List[str] = [
        _round_header(round_num, now=now),
        "",
        "# OpenDST v0.4 N5 Report -- Capacity Matrix, Clean Rebuild & Handover",
        "",
        f"- **N5 Engine Verdict**: **{evaluation['verdict']}**",
        f"- **Highest Passing Tier (local Windows)**: `{matrix['highest_passing_tier']}`",
        f"- **First Failing Tier (local Windows)**: `{matrix['first_failing_tier']}`",
        f"- **Full Matrix Passed**: `{matrix['full_matrix_passed']}`",
        f"- **Sustain Window Note**: {sustain_note}",
        f"- **Vanilla Gameplay Parity**: **{evaluation['vanilla_parity']}** (NOT VERIFIED -- N5 closes engineering verification only)",
        "",
        "## 1. Local Windows Capacity Matrix (i7-12700KF / RTX 4060 -- Separate Section)",
        "",
        f"- Host: `{json.dumps(local_sec.get('host', {}), ensure_ascii=False)}`",
        "",
        "| Entities | Scenario | Status | Deadline Miss (%) | Tick p99 (ms) | Notes |",
        "|---|---|---|---|---|---|",
    ]
    for cell in matrix["cells"]:
        note = "; ".join(cell["reasons"]) if cell["reasons"] else "-"
        lines.append(
            f"| {cell['entities']} | `{cell['scenario']}` | **{cell['status']}** | {cell['deadline_miss_rate_pct']} | {cell['tick_p99_ms']} | {note} |"
        )

    lines += [
        "",
        "## 2. Headless Zero-GPU Linux Cloud Verification (Strictly Separate -- Do Not Mix)",
        "",
    ]
    if cloud_sec is None:
        lines.append("- Status: **未测** (no cloud JSON ingested for this round)")
    else:
        lines.append(f"- Host: `{json.dumps(cloud_sec.get('host', {}), ensure_ascii=False)}`")
        lines.append(f"- Static ELF Verified: `{cloud_sec.get('is_static_musl')}`")
        lines.append(f"- Digest Parity Match: `{cloud_sec.get('digest_parity_match')}`")
        for c in cloud_sec.get("cells") or []:
            lines.append(f"- Cell `{c.get('entities')}/{c.get('scenario')}`: **{c.get('status')}** (miss={c.get('deadline_miss_rate_pct')}%, p99={c.get('tick_p99_ms')}ms)")

    lines += [
        "",
        "## 3. Clean Rebuild, Isolation Audit & Schema Migration",
        "",
        "| Gate | Status | Detail |",
        "|---|---|---|",
    ]
    for name, info in evaluation["checks"].items():
        status = "PASS" if info["pass"] else "FAIL"
        lines.append(f"| `{name}` | **{status}** | {info['detail']} |")

    lines += [
        "",
        f"- Clean rebuild command/ref: `{rebuild.get('build_ref', 'cargo build --workspace --release')}`",
        f"- Schema migration: `{mig.get('schema_from')}` -> `{mig.get('schema_to')}` (rollback digest `{mig.get('post_rollback_digest')}`)",
        "",
    ]
    if evaluation["failures"]:
        lines += ["## Failure Reasons", ""]
        for fail in evaluation["failures"]:
            lines.append(f"- {fail}")
        lines.append("")
    lines += [
        "## Evidence Index",
        "",
        "- Raw JSON: `docs/bench/n5_matrix.json`",
        "- Report: `docs/N5_REPORT.md`",
        "- Handover Index: `docs/Full_Handover.md`",
        "",
    ]
    return "\n".join(lines)


def render_full_handover(
    data: Dict[str, Any],
    evaluation: Dict[str, Any],
    round_num: int,
    now: Optional[datetime] = None,
) -> str:
    matrix = evaluation["matrix"]
    stages = data.get("stage_summary") or {}
    lines: List[str] = [
        _round_header(round_num, now=now),
        "",
        "# OpenDST v0.4 Full Handover Index",
        "",
        f"- **Overall N5 Verdict**: **{evaluation['verdict']}**",
        f"- **Highest Passing Tier**: `{matrix['highest_passing_tier']}` | **First Failing Tier**: `{matrix['first_failing_tier']}`",
        f"- **Vanilla Gameplay Parity**: **{evaluation['vanilla_parity']}**",
        "- **License**: `LicenseRef-Freeware-Non-Commercial`",
        "",
        "## Stage Reports & Raw Evidence",
        "",
        "| Stage | Report | Raw JSON | Recorded Status |",
        "|---|---|---|---|",
        f"| N0 (Zero-Lua Isolation) | `docs/N0_REPORT.md` | `docs/verify_report_n0.json` | {stages.get('N0', 'see report')} |",
        f"| N1 (Single-World Parallel) | `docs/N1_REPORT.md` | `docs/bench/n1/` | {stages.get('N1', 'see report')} |",
        f"| N2 (Soak & Persistence) | `docs/N2_REPORT.md` | `docs/bench/n2_soak.json` | {stages.get('N2', 'see report')} |",
        f"| N3 (Vulkan Presentation) | `docs/N3_REPORT.md` | `docs/bench/n3_vulkan.json` | {stages.get('N3', 'see report')} |",
        f"| N4 (Native Multiplayer) | `docs/N4_REPORT.md` | `docs/bench/n4_net.json` | {stages.get('N4', 'see report')} |",
        f"| N5 (Matrix & Handover) | `docs/N5_REPORT.md` | `docs/bench/n5_matrix.json` | {evaluation['verdict']} |",
        "",
        "## Key Artifacts",
        "",
        "- Visual Preview: `docs/screenshots/opendst_N3_preview.png` (<= 2 MiB)",
        "- Dependency Graph: `docs/N0_DEPENDENCY_GRAPH.md`",
        "- Migration Record: `docs/N0_MIGRATION_RECORD.md`",
        "- Linux Headless Proof (separate cloud env): `docs/n0_linux_headless_proof.json`",
        "",
        "## Known Limits & Unverified Scope",
        "",
        "- Vanilla DST gameplay parity: **未测** (engine milestones do NOT imply vanilla rule completion).",
        f"- Sustain window comparison: `{matrix['sustain_secs']}s` measured vs `{matrix['reference_sustain_secs']}s` (30-min reference).",
        f"- First failing capacity tier: `{matrix['first_failing_tier']}` (never omitted from summary).",
        "",
    ]
    return "\n".join(lines)


# ---------------------------------------------------------------------------
# Optional live audit runner
# ---------------------------------------------------------------------------

def _run_live_isolation_audit(repo_root: Path) -> Dict[str, Any]:
    audit_script = repo_root / "tools" / "n0_isolation_audit.py"
    cmd = [
        sys.executable, str(audit_script),
        "--repo", str(repo_root),
        "--run-cargo-tree",
        "--win-bins", "target/release/opendst-server.exe,target/release/opendst-client.exe,target/release/opendst-bench.exe",
        "--linux-bin", "target/x86_64-unknown-linux-musl/release/opendst-server,target/x86_64-unknown-linux-musl/release/opendst-bench",
        "--win-server", "target/release/opendst-server.exe",
    ]
    proc = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=300)
    report_path = repo_root / "docs" / "verify_report_n0.json"
    if not report_path.is_file():
        return {"overall": "FAIL", "passed": 0, "total": 5, "exit_code": proc.returncode}
    raw = json.loads(report_path.read_text(encoding="utf-8"))
    gates = raw.get("gates") or []
    passed = sum(1 for g in gates if isinstance(g, dict) and g.get("status") == "PASS")
    return {
        "overall": raw.get("overall", "FAIL"),
        "passed": passed,
        "total": len(gates),
        "exit_code": proc.returncode,
    }


# ---------------------------------------------------------------------------
# Self-test
# ---------------------------------------------------------------------------

def _make_sample_n5_data() -> Dict[str, Any]:
    cells = []
    for tier in DEFAULT_TIERS:
        for sc in DEFAULT_SCENARIOS:
            fail_cell = tier == 200_000 and sc == "dense_zone"
            cells.append({
                "entities": tier,
                "scenario": sc,
                "env_class": "windows_local",
                "os": "Windows 11",
                "host_label": "i7-12700KF RTX 4060",
                "status": "FAIL" if fail_cell else "PASS",
                "deadline_miss_rate_pct": 2.4 if fail_cell else 0.15,
                "tick_p99_ms": 21.8 if fail_cell else 6.4,
                "digest_ok": True,
                "rss_ok": True,
            })
    return {
        "schema": "opendst.n5_matrix.v1",
        "config": {
            "tiers": list(DEFAULT_TIERS),
            "scenarios": list(DEFAULT_SCENARIOS),
            "deadline_miss_max_pct": 1.0,
        },
        "windows_local": {
            "env_class": "windows_local",
            "host": {"os": "Windows", "cpu": "i7-12700KF", "gpu": "RTX 4060 8GB"},
            "sustain_secs": 60.0,
            "claimed_highest_passing_tier": 70_000,
            "claimed_first_failing_tier": 200_000,
            "cells": cells,
        },
        "linux_headless_cloud": {
            "env_class": "linux_headless_cloud",
            "host": {"os": "Linux", "cpu": "Xeon 2.20GHz", "gpu": "none"},
            "is_static_musl": True,
            "digest_parity_match": True,
            "cells": [
                {"entities": 20_000, "scenario": "sparse", "env_class": "linux_headless_cloud", "status": "PASS", "deadline_miss_rate_pct": 0.2, "tick_p99_ms": 9.1},
            ],
        },
        "clean_rebuild": {
            "clean_build_ok": True,
            "isolation_audit_passed": 5,
            "isolation_audit_total": 5,
            "isolation_audit_overall": "PASS",
            "cargo_test_passed": 96,
            "cargo_test_failed": 0,
            "cargo_warnings": 0,
        },
        "schema_migration": {
            "schema_from": "v1",
            "schema_to": "v2",
            "migration_ok": True,
            "rollback_ok": True,
            "pre_migration_digest": "0123456789abcdef0123456789abcdef",
            "post_rollback_digest": "0123456789abcdef0123456789abcdef",
        },
        "stage_summary": {"N0": "PASS", "N1": "PASS", "N2": "PASS", "N3": "PASS", "N4": "PASS"},
    }


def run_self_test() -> int:
    passed = 0
    total = 0

    def check(name: str, cond: bool, detail: str = "") -> None:
        nonlocal passed, total
        total += 1
        if cond:
            passed += 1
            print(f"[PASS] {name}")
        else:
            print(f"[FAIL] {name}: {detail}")

    # 1. Positive: honest 200k failure tier + separated cloud + 5/5 isolation + migration
    good = _make_sample_n5_data()
    ev = evaluate_n5(good)
    now = datetime(2026, 12, 25, 15, 0, tzinfo=timezone.utc)
    rep = render_n5_report(good, ev, round_num=1, now=now)
    ho = render_full_handover(good, ev, round_num=1, now=now)
    check("positive_pass", ev["verdict"] == "PASS" and not ev["failures"], str(ev["failures"]))
    check("records_highest_and_failing_tier", ev["matrix"]["highest_passing_tier"] == 70_000 and ev["matrix"]["first_failing_tier"] == 200_000)
    check("short_window_note", "SHORT WINDOW WARNING" in rep and "1800.0" in rep)
    check("report_and_handover_ok", rep.startswith("Round 1 | 2026-12-25 15:00") and ho.startswith("Round 1 | 2026-12-25 15:00") and "未测" in rep and "未测" in ho)

    # 2. Negative: hidden failure tier (claimed 200k passing despite real 200k dense_zone FAIL)
    bad_hide = _make_sample_n5_data()
    bad_hide["windows_local"]["claimed_highest_passing_tier"] = 200_000
    ev_hide = evaluate_n5(bad_hide)
    check("neg_hidden_failure_tier", ev_hide["verdict"] == "FAIL" and any("hidden_failure_tier" in f for f in ev_hide["failures"]))

    # 3. Negative: missing matrix cell (trying to drop failing cell)
    bad_drop = _make_sample_n5_data()
    bad_drop["windows_local"]["cells"] = [c for c in bad_drop["windows_local"]["cells"] if not (c["entities"] == 200_000 and c["scenario"] == "dense_zone")]
    ev_drop = evaluate_n5(bad_drop)
    check("neg_dropped_matrix_cell", ev_drop["verdict"] == "FAIL" and any("hidden_or_missing_cell" in f for f in ev_drop["failures"]))

    # 4. Negative: mixed local/cloud contamination
    bad_mix = _make_sample_n5_data()
    bad_mix["windows_local"]["cells"][0]["os"] = "Linux headless Xeon"
    ev_mix = evaluate_n5(bad_mix)
    check("neg_mixed_local_cloud", ev_mix["verdict"] == "FAIL" and any("mixed_env" in f for f in ev_mix["failures"]))

    # 5. Negative: failed isolation gate (4/5)
    bad_iso = _make_sample_n5_data()
    bad_iso["clean_rebuild"]["isolation_audit_passed"] = 4
    bad_iso["clean_rebuild"]["isolation_audit_overall"] = "FAIL"
    ev_iso = evaluate_n5(bad_iso)
    check("neg_failed_isolation_gate", ev_iso["verdict"] == "FAIL" and any("clean_rebuild_and_isolation" in f for f in ev_iso["failures"]))

    # 6. Negative: schema rollback digest mismatch
    bad_mig = _make_sample_n5_data()
    bad_mig["schema_migration"]["post_rollback_digest"] = "ffffffffffffffffffffffffffffffff"
    ev_mig = evaluate_n5(bad_mig)
    check("neg_migration_rollback_mismatch", ev_mig["verdict"] == "FAIL" and any("schema_migration_rollback" in f for f in ev_mig["failures"]))

    # 7. Negative: cloud section contaminated with Windows/RTX 4060
    bad_cloud = _make_sample_n5_data()
    bad_cloud["linux_headless_cloud"]["host"]["gpu"] = "RTX 4060"
    ev_cloud = evaluate_n5(bad_cloud)
    check("neg_cloud_contaminated", ev_cloud["verdict"] == "FAIL" and any("mixed_env_host_marker" in f for f in ev_cloud["failures"]))

    # 8. End-to-end --from-json CLI smoke in tempdir
    with tempfile.TemporaryDirectory(prefix="n5_selftest_") as td:
        root = Path(td)
        in_j = root / "in.json"
        out_r = root / "N5_REPORT.md"
        out_h = root / "Full_Handover.md"
        in_j.write_text(json.dumps(good), encoding="utf-8")
        rc = main(["--from-json", str(in_j), "--out-report", str(out_r), "--out-handover", str(out_h), "--round", "2"])
        check("cli_from_json_ok", rc == 0 and out_r.is_file() and out_h.is_file() and out_r.read_text(encoding="utf-8").startswith("Round 2 |"))

    print(f"n5_matrix_runner self-test: {passed}/{total} PASS")
    return 0 if passed == total else 1


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="OpenDST v0.4 N5 capacity matrix & handover runner")
    parser.add_argument("--tiers", type=str, default=",".join(str(t) for t in DEFAULT_TIERS))
    parser.add_argument("--scenarios", type=str, default=",".join(DEFAULT_SCENARIOS))
    parser.add_argument("--sustain-secs", type=float, default=60.0)
    parser.add_argument("--deadline-miss-max-pct", type=float, default=DEFAULT_DEADLINE_MISS_MAX_PCT)
    parser.add_argument("--ingest-local-json", type=Path, default=None)
    parser.add_argument("--ingest-cloud-json", type=Path, default=None)
    parser.add_argument("--ingest-rebuild-json", type=Path, default=None)
    parser.add_argument("--ingest-migration-json", type=Path, default=None)
    parser.add_argument("--run-live-checks", action="store_true")
    parser.add_argument("--repo", type=Path, default=Path("."))
    parser.add_argument("--out-json", type=Path, default=Path("docs/bench/n5_matrix.json"))
    parser.add_argument("--out-report", type=Path, default=Path("docs/N5_REPORT.md"))
    parser.add_argument("--out-handover", type=Path, default=Path("docs/Full_Handover.md"))
    parser.add_argument("--round", type=int, default=1)
    parser.add_argument("--from-json", type=Path, default=None)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    if args.from_json is not None:
        data = json.loads(args.from_json.read_text(encoding="utf-8"))
    else:
        local_sec = json.loads(args.ingest_local_json.read_text(encoding="utf-8")) if args.ingest_local_json else {
            "env_class": "windows_local",
            "host": {"os": platform.system(), "machine": platform.machine()},
            "sustain_secs": args.sustain_secs,
            "cells": [],
        }
        cloud_sec = json.loads(args.ingest_cloud_json.read_text(encoding="utf-8")) if args.ingest_cloud_json else None
        rebuild = json.loads(args.ingest_rebuild_json.read_text(encoding="utf-8")) if args.ingest_rebuild_json else {}
        migration = json.loads(args.ingest_migration_json.read_text(encoding="utf-8")) if args.ingest_migration_json else {}
        if args.run_live_checks:
            iso = _run_live_isolation_audit(args.repo)
            rebuild.update({
                "isolation_audit_passed": iso["passed"],
                "isolation_audit_total": iso["total"],
                "isolation_audit_overall": iso["overall"],
            })
        data = {
            "schema": "opendst.n5_matrix.v1",
            "generated_at_utc": datetime.now(timezone.utc).isoformat(),
            "config": {
                "tiers": _parse_int_csv(args.tiers),
                "scenarios": _parse_str_csv(args.scenarios),
                "deadline_miss_max_pct": args.deadline_miss_max_pct,
            },
            "windows_local": local_sec,
            "linux_headless_cloud": cloud_sec,
            "clean_rebuild": rebuild,
            "schema_migration": migration,
        }
        args.out_json.parent.mkdir(parents=True, exist_ok=True)
        args.out_json.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    evaluation = evaluate_n5(data)
    data["evaluation"] = evaluation
    if args.from_json is None:
        args.out_json.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    report = render_n5_report(data, evaluation, round_num=args.round)
    handover = render_full_handover(data, evaluation, round_num=args.round)
    args.out_report.parent.mkdir(parents=True, exist_ok=True)
    args.out_report.write_text(report, encoding="utf-8")
    args.out_handover.parent.mkdir(parents=True, exist_ok=True)
    args.out_handover.write_text(handover, encoding="utf-8")

    print(
        f"N5 verdict: {evaluation['verdict']} | "
        f"highest_passing={evaluation['matrix']['highest_passing_tier']} | "
        f"first_failing={evaluation['matrix']['first_failing_tier']} | "
        f"vanilla_parity={evaluation['vanilla_parity']}"
    )
    for fail in evaluation["failures"]:
        print(f"  FAIL: {fail}", file=sys.stderr)
    return 0 if evaluation["verdict"] == "PASS" else 1


if __name__ == "__main__":
    raise SystemExit(main())
