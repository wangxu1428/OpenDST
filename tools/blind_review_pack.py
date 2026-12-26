#!/usr/bin/env python3
"""OpenDST zero-context blind review pack builder.

Pure Python 3.12 stdlib-only tool that runs crate tests through
`tools/cargo_run.ps1` (with explicit toolchain PATH setup), executes
`tools/n0_isolation_audit.py`, summarizes git diff stats and largest-first
per-file line churn, writes chunked per-crate unified patches, and produces:
  - <out-dir>/review_pack.md
  - <out-dir>/review_pack.json
  - <out-dir>/diff_<crate>.patch

SPDX-License-Identifier: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

_TEST_SUMMARY_RE = re.compile(
    r"test result:\s*(ok|FAILED)\.\s*(\d+)\s+passed;\s*(\d+)\s+failed;\s*(\d+)\s+ignored;"
    r"\s*(\d+)\s+measured;\s*(\d+)\s+filtered out"
)
_RUNNING_CRATE_RE = re.compile(r"Running(?:\s+unittests|\s+tests)?\s+[^\r\n]*\(([^)]+)\)")


def _detect_repo_root(explicit: Optional[Path]) -> Path:
    if explicit is not None:
        return explicit.resolve()
    here = Path(__file__).resolve().parent.parent
    proc = subprocess.run(
        ["git", "rev-parse", "--show-toplevel"],
        cwd=str(here),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    if proc.returncode == 0 and proc.stdout.strip():
        return Path(proc.stdout.strip()).resolve()
    return here


def _run_cmd(
    cmd: Sequence[str],
    cwd: Path,
    timeout: int = 300,
    env: Optional[Dict[str, str]] = None,
) -> Dict[str, Any]:
    t0 = time.monotonic()
    try:
        proc = subprocess.run(
            list(cmd),
            cwd=str(cwd),
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=timeout,
            env=env,
        )
        return {
            "cmd": list(cmd),
            "returncode": proc.returncode,
            "duration_sec": round(time.monotonic() - t0, 2),
            "stdout": proc.stdout,
            "stderr": proc.stderr,
            "timed_out": False,
        }
    except subprocess.TimeoutExpired as exc:
        return {
            "cmd": list(cmd),
            "returncode": 124,
            "duration_sec": round(time.monotonic() - t0, 2),
            "stdout": exc.stdout if isinstance(exc.stdout, str) else "",
            "stderr": (exc.stderr if isinstance(exc.stderr, str) else "") + "\nTIMED OUT",
            "timed_out": True,
        }


def _git_verify_rev(repo: Path, rev: str) -> str:
    res = _run_cmd(["git", "rev-parse", "--verify", f"{rev}^{{commit}}"], cwd=repo, timeout=30)
    if res["returncode"] != 0:
        raise ValueError(f"Invalid git revision '{rev}': {res['stderr'].strip()}")
    return res["stdout"].strip()


def _bucket_for_path(rel_path: str) -> str:
    norm = rel_path.replace("\\", "/")
    parts = norm.split("/")
    if len(parts) >= 2 and parts[0] == "crates":
        return parts[1]
    if parts[0] == "tools":
        return "tools"
    return "root"


def _parse_numstat(numstat_out: str) -> List[Dict[str, Any]]:
    rows: List[Dict[str, Any]] = []
    for line in numstat_out.splitlines():
        parts = line.split("\t")
        if len(parts) < 3:
            continue
        add_raw, del_raw, rel_path = parts[0], parts[1], parts[2]
        binary = (add_raw == "-" or del_raw == "-")
        added = 0 if binary else int(add_raw)
        deleted = 0 if binary else int(del_raw)
        rows.append(
            {
                "path": rel_path.replace("\\", "/"),
                "bucket": _bucket_for_path(rel_path),
                "added": added,
                "deleted": deleted,
                "total_churn": added + deleted,
                "binary": binary,
            }
        )
    rows.sort(key=lambda r: (-r["total_churn"], -r["added"], r["path"]))
    return rows


def _parse_cargo_test_output(text: str) -> Dict[str, Any]:
    suites: List[Dict[str, Any]] = []
    current_label = "unknown"
    total_passed = 0
    total_failed = 0
    total_ignored = 0

    for line in text.splitlines():
        rm = _RUNNING_CRATE_RE.search(line)
        if rm:
            current_label = Path(rm.group(1)).name
        tm = _TEST_SUMMARY_RE.search(line)
        if tm:
            status, passed, failed, ignored, _measured, _filtered = tm.groups()
            p_i, f_i, ig_i = int(passed), int(failed), int(ignored)
            total_passed += p_i
            total_failed += f_i
            total_ignored += ig_i
            suites.append(
                {
                    "suite": current_label,
                    "status": status,
                    "passed": p_i,
                    "failed": f_i,
                    "ignored": ig_i,
                }
            )
    return {
        "suites": suites,
        "total_passed": total_passed,
        "total_failed": total_failed,
        "total_ignored": total_ignored,
    }


def _build_toolchain_env(repo: Path) -> Dict[str, str]:
    env = dict(os.environ)
    extra_paths: List[str] = [
        str(repo / "tools" / "bin"),
        str(Path.home() / ".cargo" / "bin"),
    ]
    current_path = env.get("PATH", "")
    env["PATH"] = os.pathsep.join([*extra_paths, current_path])
    return env


def _safe_filename(bucket: str) -> str:
    return re.sub(r"[^A-Za-z0-9._-]+", "_", bucket).strip("_") or "other"


def _tail_lines(text: str, max_lines: int = 60) -> str:
    lines = text.splitlines()
    if len(lines) <= max_lines:
        return text.strip()
    return "\n".join(lines[-max_lines:]).strip()


def _render_markdown(pack: Dict[str, Any]) -> str:
    lines: List[str] = [
        "# OpenDST Blind Review Pack",
        "",
        f"- **Generated (UTC):** `{pack['generated_at']}`",
        f"- **Repository:** `{pack['repo']}`",
        f"- **Range:** `{pack['base_ref']}` (`{pack['base_sha'][:10]}`) .. `{pack['head_ref']}` (`{pack['head_sha'][:10]}`)",
        f"- **Files changed:** `{pack['churn_summary']['files']}` "
        f"(+{pack['churn_summary']['added']} / -{pack['churn_summary']['deleted']} = {pack['churn_summary']['total_churn']} lines)",
        f"- **Overall test gate:** `{pack['tests']['status']}`",
        f"- **Overall N0 audit gate:** `{pack['n0_audit']['status']}`",
        "",
        "## Commits in Range",
        "",
    ]
    if pack["commits"]:
        for c in pack["commits"]:
            lines.append(f"- `{c}`")
    else:
        lines.append("- *(none)*")

    lines.extend(["", "## Commands & Exit Codes", "", "| Step | Exit | Duration (s) | Command |", "| :--- | :---: | :---: | :--- |"])
    for step in pack["commands"]:
        cmd_str = " ".join(step["cmd"]).replace("|", "\\|")
        lines.append(f"| {step['step']} | `{step['returncode']}` | `{step['duration_sec']}` | `{cmd_str}` |")

    lines.extend(["", "## Test Summary", ""])
    if pack["tests"]["skipped"]:
        lines.append("- Skipped via `--skip-tests`.")
    else:
        ts = pack["tests"]["parsed"]
        lines.append(
            f"- Totals: **{ts['total_passed']} passed**, **{ts['total_failed']} failed**, "
            f"**{ts['total_ignored']} ignored** (exit `{pack['tests']['returncode']}`)"
        )
        if ts["suites"]:
            lines.extend(["", "| Suite | Status | Passed | Failed | Ignored |", "| :--- | :---: | :---: | :---: | :---: |"])
            for s in ts["suites"]:
                lines.append(
                    f"| `{s['suite']}` | `{s['status']}` | {s['passed']} | {s['failed']} | {s['ignored']} |"
                )

    lines.extend(["", "## N0 Isolation Audit", ""])
    if pack["n0_audit"]["skipped"]:
        lines.append("- Skipped via `--skip-audit`.")
    else:
        lines.append(f"- Status: `{pack['n0_audit']['status']}` (exit `{pack['n0_audit']['returncode']}`)")
        if pack["n0_audit"]["gates"]:
            lines.extend(["", "| Gate | Status | Summary |", "| :--- | :---: | :--- |"])
            for g in pack["n0_audit"]["gates"]:
                lines.append(f"| `{g['gate']}` | `{g['status']}` | {g['summary']} |")

    lines.extend(["", "## Per-File Line Churn (Largest First)", "", "| File | Bucket | +Added | -Deleted | Total |", "| :--- | :--- | :---: | :---: | :---: |"])
    for row in pack["file_churn"]:
        churn_label = "binary" if row["binary"] else str(row["total_churn"])
        lines.append(
            f"| `{row['path']}` | `{row['bucket']}` | {row['added']} | {row['deleted']} | {churn_label} |"
        )

    lines.extend(["", "## Chunked Unified Patches", ""])
    for pf in pack["patch_files"]:
        lines.append(
            f"- `{pf['file']}` (bucket `{pf['bucket']}`, files={pf['file_count']}, lines={pf['line_count']}, bytes={pf['bytes']})"
        )

    lines.extend(["", "## `git diff --stat`", "", "```text", pack["diff_stat"].strip() or "(no changes)", "```", ""])
    return "\n".join(lines)


def build_review_pack(
    repo: Path,
    base_ref: str,
    head_ref: str,
    out_dir: Path,
    crates: Optional[Sequence[str]] = None,
    skip_tests: bool = False,
    skip_audit: bool = False,
    timeout: int = 300,
) -> Dict[str, Any]:
    base_sha = _git_verify_rev(repo, base_ref)
    head_sha = _git_verify_rev(repo, head_ref)
    out_dir.mkdir(parents=True, exist_ok=True)

    commands_log: List[Dict[str, Any]] = []
    commits_res = _run_cmd(["git", "log", "--oneline", f"{base_sha}..{head_sha}"], cwd=repo, timeout=30)
    commits = [ln.strip() for ln in commits_res["stdout"].splitlines() if ln.strip()]

    stat_res = _run_cmd(["git", "diff", "--stat", f"{base_sha}..{head_sha}"], cwd=repo, timeout=60)
    commands_log.append(
        {"step": "git_diff_stat", "cmd": stat_res["cmd"], "returncode": stat_res["returncode"], "duration_sec": stat_res["duration_sec"]}
    )

    numstat_res = _run_cmd(["git", "diff", "--numstat", f"{base_sha}..{head_sha}"], cwd=repo, timeout=60)
    file_churn = _parse_numstat(numstat_res["stdout"])
    total_added = sum(r["added"] for r in file_churn)
    total_deleted = sum(r["deleted"] for r in file_churn)

    # Group files by crate/bucket and write chunked diff_<bucket>.patch files.
    buckets: Dict[str, List[str]] = {}
    for row in file_churn:
        buckets.setdefault(row["bucket"], []).append(row["path"])

    patch_files: List[Dict[str, Any]] = []
    for bucket in sorted(buckets.keys()):
        paths = sorted(buckets[bucket])
        patch_res = _run_cmd(["git", "diff", f"{base_sha}..{head_sha}", "--", *paths], cwd=repo, timeout=60)
        fname = f"diff_{_safe_filename(bucket)}.patch"
        fpath = out_dir / fname
        patch_text = patch_res["stdout"]
        fpath.write_text(patch_text, encoding="utf-8", newline="\n")
        patch_files.append(
            {
                "bucket": bucket,
                "file": fname,
                "path": str(fpath),
                "file_count": len(paths),
                "line_count": len(patch_text.splitlines()),
                "bytes": len(patch_text.encode("utf-8")),
            }
        )

    # Tests via tools/cargo_run.ps1
    tests_info: Dict[str, Any]
    if skip_tests:
        tests_info = {"skipped": True, "status": "SKIPPED", "returncode": None, "parsed": {"suites": [], "total_passed": 0, "total_failed": 0, "total_ignored": 0}}
    else:
        cargo_ps1 = repo / "tools" / "cargo_run.ps1"
        if not cargo_ps1.is_file():
            raise FileNotFoundError(f"Missing toolchain wrapper: {cargo_ps1}")
        cmd = ["powershell", "-ExecutionPolicy", "Bypass", "-File", str(cargo_ps1), "test"]
        target_crates = [c.strip() for c in (crates or []) if c.strip()]
        if target_crates:
            for c in target_crates:
                cmd.extend(["-p", c])
        else:
            cmd.append("--workspace")
        env = _build_toolchain_env(repo)
        tres = _run_cmd(cmd, cwd=repo, timeout=timeout, env=env)
        commands_log.append(
            {"step": "cargo_test", "cmd": tres["cmd"], "returncode": tres["returncode"], "duration_sec": tres["duration_sec"]}
        )
        combined = tres["stdout"] + "\n" + tres["stderr"]
        parsed = _parse_cargo_test_output(combined)
        tests_info = {
            "skipped": False,
            "status": "PASS" if tres["returncode"] == 0 else "FAIL",
            "returncode": tres["returncode"],
            "duration_sec": tres["duration_sec"],
            "parsed": parsed,
            "stdout_tail": _tail_lines(tres["stdout"]),
            "stderr_tail": _tail_lines(tres["stderr"]),
        }

    # N0 isolation audit
    n0_info: Dict[str, Any]
    if skip_audit:
        n0_info = {"skipped": True, "status": "SKIPPED", "returncode": None, "gates": []}
    else:
        audit_script = repo / "tools" / "n0_isolation_audit.py"
        if not audit_script.is_file():
            raise FileNotFoundError(f"Missing N0 auditor: {audit_script}")
        audit_json = out_dir / "_n0_audit_raw.json"
        acmd = [sys.executable, str(audit_script), "--repo", str(repo), "--allow-skipped", "--out-json", str(audit_json)]
        ares = _run_cmd(acmd, cwd=repo, timeout=timeout)
        commands_log.append(
            {"step": "n0_audit", "cmd": ares["cmd"], "returncode": ares["returncode"], "duration_sec": ares["duration_sec"]}
        )
        gates: List[Dict[str, Any]] = []
        if audit_json.is_file():
            try:
                raw_audit = json.loads(audit_json.read_text(encoding="utf-8"))
                for g in raw_audit.get("gates", []):
                    gates.append(
                        {
                            "gate": g.get("gate"),
                            "status": g.get("status"),
                            "summary": g.get("summary"),
                            "finding_count": len(g.get("findings") or []),
                        }
                    )
            except Exception:
                pass
        n0_info = {
            "skipped": False,
            "status": "PASS" if ares["returncode"] == 0 else "FAIL",
            "returncode": ares["returncode"],
            "duration_sec": ares["duration_sec"],
            "gates": gates,
            "stdout_tail": _tail_lines(ares["stdout"]),
            "stderr_tail": _tail_lines(ares["stderr"]),
        }

    pack: Dict[str, Any] = {
        "schema_version": 1,
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "repo": str(repo),
        "base_ref": base_ref,
        "base_sha": base_sha,
        "head_ref": head_ref,
        "head_sha": head_sha,
        "commits": commits,
        "diff_stat": stat_res["stdout"],
        "churn_summary": {
            "files": len(file_churn),
            "added": total_added,
            "deleted": total_deleted,
            "total_churn": total_added + total_deleted,
        },
        "file_churn": file_churn,
        "patch_files": patch_files,
        "commands": commands_log,
        "tests": tests_info,
        "n0_audit": n0_info,
    }

    json_path = out_dir / "review_pack.json"
    md_path = out_dir / "review_pack.md"
    json_path.write_text(json.dumps(pack, indent=2, ensure_ascii=False), encoding="utf-8", newline="\n")
    md_path.write_text(_render_markdown(pack), encoding="utf-8", newline="\n")
    pack["artifacts"] = {"json": str(json_path), "md": str(md_path)}
    return pack


def run_self_test() -> int:
    checks: List[Dict[str, Any]] = []

    def assert_check(name: str, cond: bool, detail: str = "") -> None:
        checks.append({"name": name, "passed": bool(cond), "detail": detail})
        if not cond:
            raise AssertionError(f"Self-test failed [{name}]: {detail}")

    # 1. Test numstat sorting (largest churn first) and bucketing
    sample_numstat = (
        "5\t2\tcrates/opendst-sim/src/small.rs\n"
        "40\t10\tcrates/opendst-client/src/big.rs\n"
        "-\t-\ttools/logo.png\n"
        "12\t0\ttools/helper.py\n"
    )
    rows = _parse_numstat(sample_numstat)
    assert_check("numstat_sorted_largest_first", rows[0]["path"] == "crates/opendst-client/src/big.rs", str(rows))
    assert_check("numstat_bucket_client", rows[0]["bucket"] == "opendst-client", str(rows[0]))
    assert_check("numstat_bucket_tools", any(r["bucket"] == "tools" and r["binary"] for r in rows), str(rows))

    # 2. Test cargo test output parser
    sample_cargo = (
        "     Running unittests src/lib.rs (target/debug/deps/opendst_sim-abc123.exe)\n"
        "test result: ok. 14 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 0.04s\n"
        "     Running unittests src/lib.rs (target/debug/deps/opendst_client-def456.exe)\n"
        "test result: FAILED. 3 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s\n"
    )
    parsed = _parse_cargo_test_output(sample_cargo)
    assert_check(
        "cargo_parser_totals",
        parsed["total_passed"] == 17 and parsed["total_failed"] == 1 and parsed["total_ignored"] == 2,
        str(parsed),
    )
    assert_check("cargo_parser_suites", len(parsed["suites"]) == 2, str(parsed))

    # 3. End-to-end pack build on an isolated temporary git repo (--skip-tests --skip-audit)
    with tempfile.TemporaryDirectory(prefix="opendst_review_pack_") as tmp:
        tmp_path = Path(tmp)
        repo = tmp_path / "repo"
        out_dir = tmp_path / "out"
        repo.mkdir()
        _run_cmd(["git", "init", "-b", "main"], cwd=repo)
        _run_cmd(["git", "config", "user.name", "OpenDST Test"], cwd=repo)
        _run_cmd(["git", "config", "user.email", "test@opendst.local"], cwd=repo)

        sim_file = repo / "crates" / "opendst-sim" / "src" / "lib.rs"
        cli_file = repo / "crates" / "opendst-client" / "src" / "lib.rs"
        sim_file.parent.mkdir(parents=True)
        cli_file.parent.mkdir(parents=True)
        sim_file.write_text("pub fn a() -> u32 { 1 }\n", encoding="utf-8")
        cli_file.write_text("pub fn b() -> u32 { 2 }\n", encoding="utf-8")
        _run_cmd(["git", "add", "."], cwd=repo)
        _run_cmd(["git", "commit", "-m", "base"], cwd=repo)

        sim_file.write_text("pub fn a() -> u32 { 1 }\npub fn c() -> u32 { 3 }\n", encoding="utf-8")
        cli_file.write_text("pub fn b() -> u32 { 20 }\npub fn d() -> u32 { 4 }\npub fn e() -> u32 { 5 }\n", encoding="utf-8")
        _run_cmd(["git", "add", "."], cwd=repo)
        _run_cmd(["git", "commit", "-m", "head"], cwd=repo)

        pack = build_review_pack(
            repo=repo,
            base_ref="HEAD~1",
            head_ref="HEAD",
            out_dir=out_dir,
            skip_tests=True,
            skip_audit=True,
        )
        assert_check("pack_files_written", (out_dir / "review_pack.md").is_file() and (out_dir / "review_pack.json").is_file(), str(pack["artifacts"]))
        patch_names = {p["file"] for p in pack["patch_files"]}
        assert_check("chunked_patches_created", "diff_opendst-sim.patch" in patch_names and "diff_opendst-client.patch" in patch_names, str(patch_names))
        assert_check("churn_sorted_in_pack", pack["file_churn"][0]["bucket"] == "opendst-client", str(pack["file_churn"]))
        md_text = (out_dir / "review_pack.md").read_text(encoding="utf-8")
        assert_check("md_contains_sections", "## Per-File Line Churn" in md_text and "## Chunked Unified Patches" in md_text, "missing sections")

    # 4. Also verify toolchain env builder prepends tools/bin and .cargo/bin
    env = _build_toolchain_env(Path.cwd())
    path_head = env.get("PATH", "").split(os.pathsep)[0]
    assert_check("toolchain_env_prepends_tools_bin", path_head.endswith(str(Path("tools") / "bin")), path_head)

    print(f"PASS: blind_review_pack self-test ({len(checks)}/{len(checks)} checks)")
    for chk in checks:
        print(f"  [PASS] {chk['name']}")
    return 0


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="OpenDST zero-context blind review pack builder")
    parser.add_argument("--base", default=None, help="Base git revision")
    parser.add_argument("--head", default=None, help="Head git revision")
    parser.add_argument("--crates", default=None, help="Comma-separated crate names to test")
    parser.add_argument("--out-dir", type=Path, default=None, help="Output directory for review pack artifacts")
    parser.add_argument("--repo", type=Path, default=None, help="Repository root override")
    parser.add_argument("--skip-tests", action="store_true", help="Skip running cargo_run.ps1 test")
    parser.add_argument("--skip-audit", action="store_true", help="Skip running n0_isolation_audit.py")
    parser.add_argument("--timeout", type=int, default=300, help="Subprocess timeout in seconds")
    parser.add_argument("--self-test", action="store_true", help="Run isolated self-tests")
    return parser


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = _build_parser()
    args = parser.parse_args(argv)

    if args.self_test:
        try:
            return run_self_test()
        except Exception as exc:
            print(f"FAIL: {exc}")
            return 1

    if not args.base or not args.head:
        parser.error("--base and --head are required (unless --self-test is passed)")

    repo = _detect_repo_root(args.repo)
    out_dir = args.out_dir.resolve() if args.out_dir else (repo / "target" / "blind_review_pack")
    crates = [c.strip() for c in args.crates.split(",") if c.strip()] if args.crates else None

    pack = build_review_pack(
        repo=repo,
        base_ref=args.base,
        head_ref=args.head,
        out_dir=out_dir,
        crates=crates,
        skip_tests=args.skip_tests,
        skip_audit=args.skip_audit,
        timeout=args.timeout,
    )
    print(f"Review pack written to: {out_dir}")
    print(f"  - {pack['artifacts']['md']}")
    print(f"  - {pack['artifacts']['json']}")
    for pf in pack["patch_files"]:
        print(f"  - {pf['file']} ({pf['file_count']} file(s), {pf['line_count']} lines)")
    tests_ok = pack["tests"]["skipped"] or pack["tests"]["returncode"] == 0
    n0_ok = pack["n0_audit"]["skipped"] or pack["n0_audit"]["returncode"] == 0
    return 0 if (tests_ok and n0_ok) else 1


if __name__ == "__main__":
    sys.exit(main())
