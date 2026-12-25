#!/usr/bin/env python3
"""OpenDST v0.4 unified workspace build, test, Linux musl cross-compile,
N0 5-gate isolation audit, and schema migration verification runner.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, List, Tuple


WARNING_RE = re.compile(r"^warning(?:\[[^\]]+\])?:", re.MULTILINE)
TEST_RESULT_RE = re.compile(
    r"test result:\s+(ok|FAILED)\.\s+(\d+)\s+passed;\s+(\d+)\s+failed;\s+(\d+)\s+ignored;"
)


def run_step(cmd: List[str], cwd: Path, timeout_s: int = 900) -> Tuple[int, str, str, float]:
    t0 = time.perf_counter()
    proc = subprocess.run(
        cmd,
        cwd=str(cwd),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout_s,
    )
    elapsed = round(time.perf_counter() - t0, 3)
    return proc.returncode, proc.stdout, proc.stderr, elapsed


def count_compiler_warnings(stderr: str) -> int:
    count = 0
    for line in stderr.splitlines():
        s = line.strip()
        if s.startswith("warning:") or s.startswith("warning["):
            if "generated" in s and "warning" in s:
                continue
            count += 1
    return count


def parse_test_counts(stdout: str) -> Tuple[int, int, int]:
    passed = failed = ignored = 0
    for m in TEST_RESULT_RE.finditer(stdout):
        passed += int(m.group(2))
        failed += int(m.group(3))
        ignored += int(m.group(4))
    return passed, failed, ignored


def main() -> int:
    ap = argparse.ArgumentParser(description="OpenDST v0.4 full build, test & isolation audit")
    ap.add_argument("--repo", default=".", help="Path to opendst repo")
    ap.add_argument("--clean", action="store_true", help="Run cargo clean before building")
    ap.add_argument("--skip-linux", action="store_true", help="Skip Linux musl cross-build")
    ap.add_argument("--out-json", default="docs/bench/build_audit.json", help="Output JSON report path")
    args = ap.parse_args()

    repo = Path(args.repo).resolve()
    cargo_ps1 = repo / "tools" / "cargo_run.ps1"
    ps = ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(cargo_ps1)]

    report: Dict[str, Any] = {
        "schema": "opendst.build_audit.v1",
        "generated_at_utc": datetime.now(timezone.utc).isoformat(),
        "repo": str(repo),
        "clean_requested": bool(args.clean),
        "steps": {},
    }

    total_warnings = 0

    if args.clean:
        rc, out, err, dur = run_step(ps + ["clean"], repo)
        report["steps"]["cargo_clean"] = {"rc": rc, "elapsed_s": dur}
        if rc != 0:
            print(err[-1500:], file=sys.stderr)
            return rc

    # 1. Release workspace test
    rc, out, err, dur = run_step(ps + ["test", "--workspace", "--release"], repo)
    passed, failed, ignored = parse_test_counts(out)
    warns = count_compiler_warnings(err)
    total_warnings += warns
    report["steps"]["cargo_test_release"] = {
        "rc": rc,
        "elapsed_s": dur,
        "passed": passed,
        "failed": failed,
        "ignored": ignored,
        "warnings": warns,
    }
    print(f"[1/5] cargo test --workspace --release: rc={rc} passed={passed} failed={failed} warns={warns} ({dur}s)")
    if rc != 0 or failed != 0:
        print(out[-1500:], file=sys.stderr)
        print(err[-1500:], file=sys.stderr)
        return 1

    # 2. Release workspace build (Windows)
    rc, out, err, dur = run_step(ps + ["build", "--workspace", "--release"], repo)
    warns = count_compiler_warnings(err)
    total_warnings += warns
    report["steps"]["cargo_build_win_release"] = {"rc": rc, "elapsed_s": dur, "warnings": warns}
    print(f"[2/5] cargo build --workspace --release: rc={rc} warns={warns} ({dur}s)")
    if rc != 0:
        print(err[-1500:], file=sys.stderr)
        return rc

    # 3. Release Linux musl static build (server + bench)
    if not args.skip_linux:
        rc, out, err, dur = run_step(
            ps + [
                "build", "-p", "opendst-server", "-p", "opendst-bench",
                "--release", "--target", "x86_64-unknown-linux-musl",
            ],
            repo,
        )
        warns = count_compiler_warnings(err)
        total_warnings += warns
        report["steps"]["cargo_build_linux_musl"] = {"rc": rc, "elapsed_s": dur, "warnings": warns}
        print(f"[3/5] cargo build linux-musl (server+bench): rc={rc} warns={warns} ({dur}s)")
        if rc != 0:
            print(err[-1500:], file=sys.stderr)
            return rc

    # 4. N0 5-gate isolation audit
    iso_out = repo / "docs" / "verify_report_n0.json"
    iso_cmd = [
        sys.executable,
        str(repo / "tools" / "n0_isolation_audit.py"),
        "--repo", str(repo),
        "--run-cargo-tree",
        "--win-bins",
        "target/release/opendst-server.exe,target/release/opendst-client.exe,target/release/opendst-bench.exe",
        "--win-server", "target/release/opendst-server.exe",
        "--out-json", str(iso_out),
    ]
    if not args.skip_linux:
        iso_cmd += [
            "--linux-bin",
            "target/x86_64-unknown-linux-musl/release/opendst-server,target/x86_64-unknown-linux-musl/release/opendst-bench",
        ]
    rc, out, err, dur = run_step(iso_cmd, repo)
    iso_data = json.loads(iso_out.read_text(encoding="utf-8")) if iso_out.is_file() else {}
    gates = iso_data.get("gates") or []
    gate_items = gates.values() if isinstance(gates, dict) else gates
    iso_passed = sum(1 for g in gate_items if isinstance(g, dict) and g.get("status") == "PASS")
    iso_total = len(gates)
    report["steps"]["n0_isolation_audit"] = {
        "rc": rc,
        "elapsed_s": dur,
        "overall": iso_data.get("overall", "UNKNOWN"),
        "passed": iso_passed,
        "total": iso_total,
    }
    print(f"[4/5] n0_isolation_audit: rc={rc} overall={iso_data.get('overall')} {iso_passed}/{iso_total} ({dur}s)")
    if rc != 0 or iso_data.get("overall") != "PASS":
        print(out[-1500:], file=sys.stderr)
        print(err[-1500:], file=sys.stderr)
        return 1

    # 5. Schema migration & rollback check via compiled server binary
    srv_bin = repo / "target" / "release" / "opendst-server.exe"
    rc, out, err, dur = run_step([str(srv_bin), "--verify-schema-migration", "--json"], repo)
    mig_data = json.loads(out) if rc == 0 and out.strip().startswith("{") else {"error": err[-500:]}
    report["steps"]["schema_migration"] = {"rc": rc, "elapsed_s": dur, "result": mig_data}
    print(
        f"[5/5] schema migration v1<->v2: rc={rc} migration_ok={mig_data.get('migration_ok')} "
        f"rollback_ok={mig_data.get('rollback_ok')} ({dur}s)"
    )
    if rc != 0 or not mig_data.get("migration_ok") or not mig_data.get("rollback_ok"):
        print(err[-1500:], file=sys.stderr)
        return 1

    report["summary"] = {
        "clean_build_ok": True,
        "cargo_test_passed": passed,
        "cargo_test_failed": failed,
        "cargo_warnings": total_warnings,
        "isolation_audit_passed": iso_passed,
        "isolation_audit_total": iso_total,
        "isolation_audit_overall": iso_data.get("overall", "UNKNOWN"),
        "schema_migration": mig_data,
    }

    out_path = repo / args.out_json
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"ALL BUILD & AUDIT CHECKS PASSED -> {out_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
