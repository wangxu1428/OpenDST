#!/usr/bin/env python3
"""OpenDST v0.4 N4 native multiplayer verification harness.

Python 3.12 stdlib only. Verifies v0.4 section 6 N4 requirements:
  - Orchestrates `opendst-server --net-verify` across both modes
    (`host_play_loopback`, `dedicated_server`) and all 5 profiles:
      clean, lossy_jitter, slow_client_backpressure, disconnect_reconnect,
      concurrent_conflict.
  - Asserts state convergence (server + all client world_digests bit-exact),
    0 duplicate commits (and single winner on last-resource conflicts),
    bounded slow-client queue without dragging server tick p99 over threshold,
    and per-client bandwidth (KB/s) + server tick tail latency (us).
  - Generates docs/bench/n4_net.json and docs/N4_REPORT.md with honest
    separation of N4 engine verdict vs vanilla gameplay parity (unverified).

License: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import json
import math
import os
import platform
import subprocess
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

DEFAULT_MODES: Tuple[str, ...] = ("host_play_loopback", "dedicated_server")
DEFAULT_PROFILES: Tuple[str, ...] = (
    "clean",
    "lossy_jitter",
    "slow_client_backpressure",
    "disconnect_reconnect",
    "concurrent_conflict",
)
DEFAULT_TICK_P99_MAX_US = 16_666.0  # 1/60s server budget
DEFAULT_MAX_QUEUE_DEPTH = 256
HEX_CHARS = set("0123456789abcdefABCDEF")


def _parse_csv(raw: str) -> List[str]:
    vals = [x.strip() for x in raw.split(",") if x.strip()]
    if not vals:
        raise ValueError(f"Expected non-empty CSV list, got: {raw!r}")
    return vals


def _is_valid_digest(val: Any) -> bool:
    return isinstance(val, str) and len(val) >= 8 and all(ch in HEX_CHARS for ch in val)


def _is_finite_number(val: Any) -> bool:
    return isinstance(val, (int, float)) and not isinstance(val, bool) and math.isfinite(float(val))


def _round_header(round_num: int, now: Optional[datetime] = None) -> str:
    dt = now if now is not None else datetime.now(timezone.utc)
    return f"Round {round_num} | {dt.strftime('%Y-%m-%d %H:%M')}"


def _parse_last_json_obj(stdout: str) -> Dict[str, Any]:
    text = stdout.strip()
    if not text:
        raise ValueError("Empty stdout; expected JSON object")
    try:
        parsed = json.loads(text)
        if isinstance(parsed, dict):
            return parsed
    except json.JSONDecodeError:
        pass
    decoder = json.JSONDecoder()
    best: Optional[Dict[str, Any]] = None
    for idx, ch in enumerate(text):
        if ch != "{":
            continue
        try:
            obj, _ = decoder.raw_decode(text[idx:])
        except json.JSONDecodeError:
            continue
        if isinstance(obj, dict):
            best = obj
    if best is None:
        raise ValueError(f"No valid JSON object found in stdout (len={len(text)})")
    return best


def _build_cmd(binary: Path, args: Sequence[str]) -> List[str]:
    if binary.suffix.lower() == ".py":
        return [sys.executable, str(binary), *args]
    return [str(binary), *args]


# ---------------------------------------------------------------------------
# Orchestration
# ---------------------------------------------------------------------------

def run_n4_net_harness(
    server_bin: Path,
    modes: Sequence[str],
    profiles: Sequence[str],
    tick_p99_max_us: float,
    max_queue_depth: int,
    timeout_s: float = 600.0,
) -> Dict[str, Any]:
    if not server_bin.is_file():
        raise FileNotFoundError(f"Server binary not found: {server_bin}")
    scenarios: List[Dict[str, Any]] = []
    for mode in modes:
        for profile in profiles:
            cmd = _build_cmd(server_bin, [
                "--net-verify",
                "--mode", mode,
                "--profile", profile,
                "--json",
            ])
            proc = subprocess.run(
                cmd,
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=timeout_s,
            )
            if proc.returncode != 0:
                scenarios.append({
                    "mode": mode,
                    "profile": profile,
                    "exit_code": proc.returncode,
                    "error": proc.stderr.strip()[:400],
                })
                continue
            raw = _parse_last_json_obj(proc.stdout)
            raw.setdefault("mode", mode)
            raw.setdefault("profile", profile)
            raw["exit_code"] = 0
            scenarios.append(raw)

    return {
        "schema": "opendst.n4_net.v1",
        "generated_at_utc": datetime.now(timezone.utc).isoformat(),
        "host": {
            "os": platform.system(),
            "release": platform.release(),
            "machine": platform.machine(),
            "cpu_count": os.cpu_count(),
            "python": platform.python_version(),
        },
        "config": {
            "server_bin": str(server_bin),
            "required_modes": list(modes),
            "required_profiles": list(profiles),
            "tick_p99_max_us": tick_p99_max_us,
            "max_queue_depth": max_queue_depth,
        },
        "scenarios": scenarios,
    }


# ---------------------------------------------------------------------------
# Strict evaluation
# ---------------------------------------------------------------------------

def _check_tick_latency(obj: Any, p99_max_us: float) -> Tuple[bool, str]:
    if not isinstance(obj, dict):
        return False, "missing_tick_latency_us"
    keys = ("p50", "p95", "p99", "max")
    vals: List[float] = []
    for k in keys:
        v = obj.get(k)
        if not _is_finite_number(v) or float(v) < 0.0:
            return False, f"invalid_{k}={v}"
        vals.append(float(v))
    if not (vals[0] <= vals[1] <= vals[2] <= vals[3]):
        return False, f"non_monotonic={vals}"
    if vals[2] > p99_max_us:
        return False, f"p99={vals[2]:.1f}us > max={p99_max_us:.1f}us"
    return True, f"p50={vals[0]:.1f}, p95={vals[1]:.1f}, p99={vals[2]:.1f}, max={vals[3]:.1f} us"


def evaluate_n4(data: Dict[str, Any]) -> Dict[str, Any]:
    cfg = data.get("config") or {}
    req_modes = list(cfg.get("required_modes") or DEFAULT_MODES)
    req_profiles = list(cfg.get("required_profiles") or DEFAULT_PROFILES)
    p99_max = float(cfg.get("tick_p99_max_us", DEFAULT_TICK_P99_MAX_US))
    max_q = int(cfg.get("max_queue_depth", DEFAULT_MAX_QUEUE_DEPTH))

    scenarios = data.get("scenarios") or []
    seen: Dict[Tuple[str, str], Dict[str, Any]] = {}
    for sc in scenarios:
        if isinstance(sc, dict) and sc.get("mode") and sc.get("profile"):
            seen[(str(sc["mode"]), str(sc["profile"]))] = sc

    failures: List[str] = []
    cell_results: List[Dict[str, Any]] = []

    for mode in req_modes:
        for profile in req_profiles:
            key = (mode, profile)
            sc = seen.get(key)
            cell_fails: List[str] = []
            if sc is None:
                cell_fails.append("missing_scenario_result")
            elif sc.get("exit_code", 0) != 0:
                cell_fails.append(f"non_zero_exit={sc.get('exit_code')}: {sc.get('error', '')}")
            else:
                # 1. Convergence across server + all clients
                srv_dig = sc.get("server_digest")
                clients = sc.get("clients") or []
                if not _is_valid_digest(srv_dig):
                    cell_fails.append(f"invalid_server_digest={srv_dig}")
                if not isinstance(clients, list) or len(clients) < 1:
                    cell_fails.append("no_clients_reported")
                else:
                    for idx, cl in enumerate(clients):
                        cid = cl.get("id", f"client_{idx}")
                        cdig = cl.get("world_digest")
                        if not _is_valid_digest(cdig) or cdig != srv_dig:
                            cell_fails.append(f"digest_divergence:{cid}={cdig}!={srv_dig}")
                        bw_rx = cl.get("rx_kbps")
                        bw_tx = cl.get("tx_kbps")
                        if not (_is_finite_number(bw_rx) and float(bw_rx) >= 0.0 and _is_finite_number(bw_tx) and float(bw_tx) >= 0.0):
                            cell_fails.append(f"invalid_bandwidth:{cid}")

                # 2. Zero duplicate commits
                dups = sc.get("duplicate_commits")
                if not isinstance(dups, int) or dups != 0:
                    cell_fails.append(f"duplicate_commits={dups}")

                # 3. Profile-specific checks
                if profile == "concurrent_conflict":
                    winners = sc.get("conflict_winners")
                    if not isinstance(winners, int) or winners != 1:
                        cell_fails.append(f"conflict_winners={winners} (expected 1)")

                if profile == "slow_client_backpressure":
                    q_peak = sc.get("slow_client_queue_peak")
                    q_bounded = sc.get("bounded_queue")
                    if q_bounded is not True:
                        cell_fails.append(f"bounded_queue={q_bounded}")
                    if not isinstance(q_peak, int) or q_peak < 0 or q_peak > max_q:
                        cell_fails.append(f"slow_client_queue_peak={q_peak} (max={max_q})")

                if profile == "disconnect_reconnect":
                    if sc.get("reconnect_converged") is not True:
                        cell_fails.append(f"reconnect_converged={sc.get('reconnect_converged')}")

                # 4. Server tick tail latency
                lat_ok, lat_detail = _check_tick_latency(sc.get("tick_latency_us"), p99_max)
                if not lat_ok:
                    cell_fails.append(f"tick_latency:{lat_detail}")

            status = "PASS" if not cell_fails else "FAIL"
            if cell_fails:
                failures.append(f"{mode}/{profile}: " + "; ".join(cell_fails))
            cell_results.append({
                "mode": mode,
                "profile": profile,
                "status": status,
                "issues": cell_fails,
            })

    return {
        "verdict": "PASS" if not failures else "FAIL",
        "vanilla_parity": "未测",
        "passed_cells": sum(1 for c in cell_results if c["status"] == "PASS"),
        "total_cells": len(cell_results),
        "cells": cell_results,
        "failures": failures,
    }


def render_n4_report(
    data: Dict[str, Any],
    evaluation: Dict[str, Any],
    round_num: int,
    now: Optional[datetime] = None,
) -> str:
    cfg = data.get("config") or {}
    scenarios = {(str(s.get("mode")), str(s.get("profile"))): s for s in (data.get("scenarios") or []) if isinstance(s, dict)}
    lines: List[str] = [
        _round_header(round_num, now=now),
        "",
        "# OpenDST v0.4 N4 Report -- Native Multiplayer Verification",
        "",
        f"- **N4 Engine Verdict**: **{evaluation['verdict']}** ({evaluation['passed_cells']}/{evaluation['total_cells']} cells PASS)",
        f"- **Vanilla Gameplay Parity**: **{evaluation['vanilla_parity']}** (NOT VERIFIED -- N4 evaluates transport/convergence/backpressure only)",
        f"- **Thresholds**: server tick p99 <= {cfg.get('tick_p99_max_us')} us, slow-client queue peak <= {cfg.get('max_queue_depth')}",
        "",
        "## 1. Scenario Matrix (Convergence, Duplicate Commits & Tail Latency)",
        "",
        "| Mode | Profile | Status | Clients | Duplicate Commits | Tick p50/p95/p99/max (us) | Avg BW (KB/s rx+tx) | Notes |",
        "|---|---|---|---|---|---|---|---|",
    ]
    for cell in evaluation["cells"]:
        sc = scenarios.get((cell["mode"], cell["profile"])) or {}
        lat = sc.get("tick_latency_us") or {}
        lat_str = f"{lat.get('p50')}/{lat.get('p95')}/{lat.get('p99')}/{lat.get('max')}" if lat else "-"
        clients = sc.get("clients") or []
        if clients:
            avg_bw = sum(float(c.get("rx_kbps", 0)) + float(c.get("tx_kbps", 0)) for c in clients) / len(clients)
            bw_str = f"{avg_bw:.2f}"
        else:
            bw_str = "-"
        note = "; ".join(cell["issues"]) if cell["issues"] else "-"
        if cell["profile"] == "slow_client_backpressure" and not cell["issues"]:
            note = f"queue_peak={sc.get('slow_client_queue_peak')}, bounded={sc.get('bounded_queue')}"
        elif cell["profile"] == "concurrent_conflict" and not cell["issues"]:
            note = f"winners={sc.get('conflict_winners')}"
        elif cell["profile"] == "disconnect_reconnect" and not cell["issues"]:
            note = f"reconnected={sc.get('reconnect_converged')}"
        lines.append(
            f"| `{cell['mode']}` | `{cell['profile']}` | **{cell['status']}** | {len(clients)} | {sc.get('duplicate_commits', '-')} | {lat_str} | {bw_str} | {note} |"
        )

    lines += [
        "",
        "## 2. Evidence Index",
        "",
        "- Raw JSON: `docs/bench/n4_net.json`",
        "- Report: `docs/N4_REPORT.md`",
        "",
    ]
    if evaluation["failures"]:
        lines += ["## Failure Reasons", ""]
        for fail in evaluation["failures"]:
            lines.append(f"- {fail}")
        lines.append("")
    return "\n".join(lines)


# ---------------------------------------------------------------------------
# Self-test
# ---------------------------------------------------------------------------

def _write_mock_server(path: Path, diverge: bool = False, dup_commit: bool = False, slow_p99: float = 1800.0, unbounded: bool = False, double_winner: bool = False) -> None:
    code = f"""
import json, sys
args = sys.argv[1:]
mode = args[args.index("--mode") + 1]
profile = args[args.index("--profile") + 1]
dig = "0123456789abcdef0123456789abcdef"
c1_dig = "fedcba9876543210fedcba9876543210" if ({diverge!r} and profile == "lossy_jitter") else dig
dups = 1 if ({dup_commit!r} and profile == "concurrent_conflict") else 0
winners = 2 if ({double_winner!r} and profile == "concurrent_conflict") else 1
p99 = {slow_p99} if profile == "slow_client_backpressure" else 1450.0
bounded = False if ({unbounded!r} and profile == "slow_client_backpressure") else True
print(json.dumps({{
    "mode": mode,
    "profile": profile,
    "server_digest": dig,
    "duplicate_commits": dups,
    "conflict_winners": winners,
    "slow_client_queue_peak": 128 if bounded else 4096,
    "bounded_queue": bounded,
    "reconnect_converged": True,
    "tick_latency_us": {{"p50": 420.0, "p95": 980.0, "p99": p99, "max": max(p99 + 300.0, 2200.0)}},
    "clients": [
        {{"id": "c0", "world_digest": dig, "rx_kbps": 18.4, "tx_kbps": 4.2}},
        {{"id": "c1", "world_digest": c1_dig, "rx_kbps": 17.9, "tx_kbps": 4.1}},
    ],
}}))
"""
    path.write_text(code, encoding="utf-8")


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

    with tempfile.TemporaryDirectory(prefix="n4_selftest_") as td:
        root = Path(td)
        # 1. Positive E2E across all modes & profiles
        m_ok = root / "ok.py"
        _write_mock_server(m_ok)
        data_ok = run_n4_net_harness(m_ok, DEFAULT_MODES, DEFAULT_PROFILES, DEFAULT_TICK_P99_MAX_US, DEFAULT_MAX_QUEUE_DEPTH, timeout_s=30.0)
        ev_ok = evaluate_n4(data_ok)
        rep_ok = render_n4_report(data_ok, ev_ok, round_num=1, now=datetime(2026, 12, 25, 15, 0, tzinfo=timezone.utc))
        check("e2e_positive_pass", ev_ok["verdict"] == "PASS" and ev_ok["passed_cells"] == 10, str(ev_ok["failures"]))
        check("report_format", rep_ok.startswith("Round 1 | 2026-12-25 15:00") and "未测" in rep_ok and "Avg BW" in rep_ok)

        # 2. Negative: state divergence
        m_div = root / "div.py"
        _write_mock_server(m_div, diverge=True)
        ev_div = evaluate_n4(run_n4_net_harness(m_div, DEFAULT_MODES, DEFAULT_PROFILES, DEFAULT_TICK_P99_MAX_US, DEFAULT_MAX_QUEUE_DEPTH, timeout_s=30.0))
        check("neg_digest_divergence", ev_div["verdict"] == "FAIL" and any("digest_divergence" in f for f in ev_div["failures"]))

        # 3. Negative: duplicate commit
        m_dup = root / "dup.py"
        _write_mock_server(m_dup, dup_commit=True)
        ev_dup = evaluate_n4(run_n4_net_harness(m_dup, DEFAULT_MODES, DEFAULT_PROFILES, DEFAULT_TICK_P99_MAX_US, DEFAULT_MAX_QUEUE_DEPTH, timeout_s=30.0))
        check("neg_duplicate_commit", ev_dup["verdict"] == "FAIL" and any("duplicate_commits=1" in f for f in ev_dup["failures"]))

        # 4. Negative: double conflict winner
        m_win = root / "win.py"
        _write_mock_server(m_win, double_winner=True)
        ev_win = evaluate_n4(run_n4_net_harness(m_win, DEFAULT_MODES, DEFAULT_PROFILES, DEFAULT_TICK_P99_MAX_US, DEFAULT_MAX_QUEUE_DEPTH, timeout_s=30.0))
        check("neg_double_winner", ev_win["verdict"] == "FAIL" and any("conflict_winners=2" in f for f in ev_win["failures"]))

        # 5. Negative: slow client drags server p99 over threshold
        m_p99 = root / "p99.py"
        _write_mock_server(m_p99, slow_p99=25000.0)
        ev_p99 = evaluate_n4(run_n4_net_harness(m_p99, DEFAULT_MODES, DEFAULT_PROFILES, DEFAULT_TICK_P99_MAX_US, DEFAULT_MAX_QUEUE_DEPTH, timeout_s=30.0))
        check("neg_slow_client_p99", ev_p99["verdict"] == "FAIL" and any("tick_latency" in f for f in ev_p99["failures"]))

        # 6. Negative: unbounded slow client queue
        m_q = root / "q.py"
        _write_mock_server(m_q, unbounded=True)
        ev_q = evaluate_n4(run_n4_net_harness(m_q, DEFAULT_MODES, DEFAULT_PROFILES, DEFAULT_TICK_P99_MAX_US, DEFAULT_MAX_QUEUE_DEPTH, timeout_s=30.0))
        check("neg_unbounded_queue", ev_q["verdict"] == "FAIL" and any("bounded_queue" in f for f in ev_q["failures"]))

        # 7. Negative: missing required profile
        partial = json.loads(json.dumps(data_ok))
        partial["scenarios"] = [s for s in partial["scenarios"] if s["profile"] != "disconnect_reconnect"]
        ev_part = evaluate_n4(partial)
        check("neg_missing_profile", ev_part["verdict"] == "FAIL" and any("missing_scenario_result" in f for f in ev_part["failures"]))

    print(f"n4_net_harness self-test: {passed}/{total} PASS")
    return 0 if passed == total else 1


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="OpenDST v0.4 N4 native multiplayer verification harness")
    parser.add_argument("--server-bin", type=Path, default=Path("target/release/opendst-server.exe"))
    parser.add_argument("--modes", type=str, default=",".join(DEFAULT_MODES))
    parser.add_argument("--profiles", type=str, default=",".join(DEFAULT_PROFILES))
    parser.add_argument("--tick-p99-max-us", type=float, default=DEFAULT_TICK_P99_MAX_US)
    parser.add_argument("--max-queue-depth", type=int, default=DEFAULT_MAX_QUEUE_DEPTH)
    parser.add_argument("--timeout", type=float, default=600.0)
    parser.add_argument("--out-json", type=Path, default=Path("docs/bench/n4_net.json"))
    parser.add_argument("--out-report", type=Path, default=Path("docs/N4_REPORT.md"))
    parser.add_argument("--round", type=int, default=1)
    parser.add_argument("--from-json", type=Path, default=None)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    if args.from_json is not None:
        data = json.loads(args.from_json.read_text(encoding="utf-8"))
    else:
        data = run_n4_net_harness(
            server_bin=args.server_bin,
            modes=_parse_csv(args.modes),
            profiles=_parse_csv(args.profiles),
            tick_p99_max_us=args.tick_p99_max_us,
            max_queue_depth=args.max_queue_depth,
            timeout_s=args.timeout,
        )
        args.out_json.parent.mkdir(parents=True, exist_ok=True)
        args.out_json.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    evaluation = evaluate_n4(data)
    data["evaluation"] = evaluation
    if args.from_json is None:
        args.out_json.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    report = render_n4_report(data, evaluation, round_num=args.round)
    args.out_report.parent.mkdir(parents=True, exist_ok=True)
    args.out_report.write_text(report, encoding="utf-8")

    print(
        f"N4 verdict: {evaluation['verdict']} "
        f"({evaluation['passed_cells']}/{evaluation['total_cells']} cells, "
        f"vanilla_parity={evaluation['vanilla_parity']})"
    )
    for fail in evaluation["failures"]:
        print(f"  FAIL: {fail}", file=sys.stderr)
    return 0 if evaluation["verdict"] == "PASS" else 1


if __name__ == "__main__":
    raise SystemExit(main())
