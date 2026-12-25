#!/usr/bin/env python3
"""OpenDST v0.4 N2 soak and crash-safe persistence verification harness.

Python 3.12 stdlib only. Verifies v0.4 section 6 N2 requirements:
  - Continuous soak >= 100,000 ticks (baseline) vs mid-run atomic snapshot,
    fresh process restart, and remaining ticks with 100% bit-exact world_digest.
  - Truncated/corrupted write recovery: corrupts temp/latest snapshot copy and
    asserts last good snapshot is preserved and cleanly recovered.
  - Sleep/wake expiry correctness and multi-world shared thread-budget contention
    (recording slowest world timeout and deadline miss rate < 1%).
  - Process RSS memory sampling across the soak (start / mid / end / peak /
    slope MB per 10k ticks).
  - Generates docs/bench/n2_soak.json and docs/N2_REPORT.md with honest
    separation of N2 engine verdict vs vanilla gameplay parity (unverified).

License: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import ctypes
import ctypes.wintypes
import json
import math
import os
import platform
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

MIN_SOAK_TICKS = 100_000
DEFAULT_DEADLINE_MISS_MAX_PCT = 1.0
DEFAULT_RSS_SLOPE_MAX_MB_PER_10K = 5.0
HEX_CHARS = set("0123456789abcdefABCDEF")


def _is_valid_digest(val: Any) -> bool:
    return (
        isinstance(val, str)
        and len(val) >= 8
        and all(ch in HEX_CHARS for ch in val)
    )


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
# Cross-platform process RSS sampling (stdlib only)
# ---------------------------------------------------------------------------

class _PROCESS_MEMORY_COUNTERS(ctypes.Structure):
    _fields_ = [
        ("cb", ctypes.wintypes.DWORD),
        ("PageFaultCount", ctypes.wintypes.DWORD),
        ("PeakWorkingSetSize", ctypes.c_size_t),
        ("WorkingSetSize", ctypes.c_size_t),
        ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
        ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
        ("PagefileUsage", ctypes.c_size_t),
        ("PeakPagefileUsage", ctypes.c_size_t),
    ]


def _sample_pid_rss_mb(pid: int) -> Optional[float]:
    if os.name == "nt":
        PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
        PROCESS_VM_READ = 0x0010
        kernel32 = ctypes.windll.kernel32  # type: ignore[attr-defined]
        psapi = ctypes.windll.psapi  # type: ignore[attr-defined]
        handle = kernel32.OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, False, pid
        )
        if not handle:
            return None
        try:
            counters = _PROCESS_MEMORY_COUNTERS()
            counters.cb = ctypes.sizeof(counters)
            ok = psapi.GetProcessMemoryInfo(
                handle, ctypes.byref(counters), counters.cb
            )
            if not ok:
                return None
            return counters.WorkingSetSize / (1024.0 * 1024.0)
        finally:
            kernel32.CloseHandle(handle)
    status_path = Path(f"/proc/{pid}/status")
    if status_path.is_file():
        try:
            for line in status_path.read_text(encoding="utf-8", errors="ignore").splitlines():
                if line.startswith("VmRSS:"):
                    parts = line.split()
                    if len(parts) >= 2:
                        return int(parts[1]) / 1024.0
        except OSError:
            return None
    return None


def _run_with_rss_sampling(
    cmd: List[str],
    timeout_s: float = 1800.0,
    interval_s: float = 0.05,
) -> Tuple[int, str, str, List[float], float]:
    t0 = time.perf_counter()
    proc = subprocess.Popen(
        cmd,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    samples: List[float] = []
    stop_evt = threading.Event()

    def _sampler() -> None:
        while not stop_evt.is_set() and proc.poll() is None:
            rss = _sample_pid_rss_mb(proc.pid)
            if rss is not None and math.isfinite(rss):
                samples.append(round(rss, 3))
            stop_evt.wait(interval_s)

    thread = threading.Thread(target=_sampler, daemon=True)
    thread.start()
    try:
        stdout, stderr = proc.communicate(timeout=timeout_s)
    except subprocess.TimeoutExpired:
        proc.kill()
        stdout, stderr = proc.communicate()
        stop_evt.set()
        thread.join(timeout=2.0)
        raise TimeoutError(f"Command timed out after {timeout_s}s: {cmd}")
    finally:
        stop_evt.set()
        thread.join(timeout=2.0)
    elapsed_s = time.perf_counter() - t0
    return proc.returncode, stdout, stderr, samples, elapsed_s


def _summarize_rss(
    samples: List[float],
    ticks: int,
    fallback_rss: Optional[Dict[str, Any]] = None,
) -> Dict[str, Any]:
    if fallback_rss and isinstance(fallback_rss, dict):
        start = fallback_rss.get("start_mb")
        mid = fallback_rss.get("mid_mb")
        end = fallback_rss.get("end_mb")
        peak = fallback_rss.get("peak_mb")
        slope = fallback_rss.get("slope_mb_per_10k")
        if all(_is_finite_number(x) for x in (start, mid, end, peak)):
            computed_slope = (
                float(slope)
                if _is_finite_number(slope)
                else ((float(end) - float(start)) / max(ticks / 10_000.0, 1e-9))
            )
            return {
                "source": "binary_reported",
                "sample_count": int(fallback_rss.get("sample_count", len(samples))),
                "start_mb": round(float(start), 3),
                "mid_mb": round(float(mid), 3),
                "end_mb": round(float(end), 3),
                "peak_mb": round(float(peak), 3),
                "slope_mb_per_10k": round(computed_slope, 4),
            }
    if not samples:
        return {
            "source": "unavailable",
            "sample_count": 0,
            "start_mb": None,
            "mid_mb": None,
            "end_mb": None,
            "peak_mb": None,
            "slope_mb_per_10k": None,
        }
    start = samples[0]
    mid = samples[len(samples) // 2]
    end = samples[-1]
    peak = max(samples)
    slope = (end - start) / max(ticks / 10_000.0, 1e-9)
    return {
        "source": "harness_polled",
        "sample_count": len(samples),
        "start_mb": round(start, 3),
        "mid_mb": round(mid, 3),
        "end_mb": round(end, 3),
        "peak_mb": round(peak, 3),
        "slope_mb_per_10k": round(slope, 4),
    }


def _extract_shards(obj: Dict[str, Any]) -> Dict[str, str]:
    shards_raw = obj.get("shards")
    out: Dict[str, str] = {}
    if isinstance(shards_raw, list):
        for item in shards_raw:
            if isinstance(item, dict):
                sid = str(item.get("id", item.get("name", "")))
                dig = item.get("digest", item.get("world_digest", ""))
                if sid and isinstance(dig, str):
                    out[sid] = dig
    elif isinstance(shards_raw, dict):
        for k, v in shards_raw.items():
            if isinstance(v, str):
                out[str(k)] = v
    return out


# ---------------------------------------------------------------------------
# Orchestration
# ---------------------------------------------------------------------------

def run_n2_soak(
    binary: Path,
    soak_ticks: int,
    split_tick: int,
    threads: int,
    worlds: int,
    seed: int,
    deadline_miss_max_pct: float,
    rss_slope_max_mb_per_10k: float,
    timeout_s: float = 1800.0,
) -> Dict[str, Any]:
    if not binary.is_file():
        raise FileNotFoundError(f"Binary not found: {binary}")
    if split_tick <= 0 or split_tick >= soak_ticks:
        raise ValueError(f"split_tick ({split_tick}) must be in (0, soak_ticks={soak_ticks})")

    with tempfile.TemporaryDirectory(prefix="opendst_n2_soak_") as td:
        root = Path(td)
        base_snap = root / "baseline_snap"
        restart_snap = root / "restart_snap"
        corrupt_snap = root / "corrupt_snap"
        base_snap.mkdir()
        restart_snap.mkdir()

        # Phase A: Uninterrupted baseline soak
        cmd_base = _build_cmd(binary, [
            "--soak-ticks", str(soak_ticks),
            "--threads", str(threads),
            "--worlds", str(worlds),
            "--seed", str(seed),
            "--snapshot-dir", str(base_snap),
            "--json",
        ])
        rc_a, out_a, err_a, rss_samples_a, elapsed_a = _run_with_rss_sampling(
            cmd_base, timeout_s=timeout_s
        )
        if rc_a != 0:
            raise RuntimeError(f"Baseline soak failed (rc={rc_a}): {err_a.strip()[:500]}")
        base_json = _parse_last_json_obj(out_a)

        # Phase B1: Part 1 -> atomic snapshot
        cmd_p1 = _build_cmd(binary, [
            "--soak-ticks", str(split_tick),
            "--threads", str(threads),
            "--worlds", str(worlds),
            "--seed", str(seed),
            "--snapshot-out", str(restart_snap),
            "--json",
        ])
        rc_b1, out_b1, err_b1, _, elapsed_b1 = _run_with_rss_sampling(
            cmd_p1, timeout_s=timeout_s
        )
        if rc_b1 != 0:
            raise RuntimeError(f"Restart part-1 failed (rc={rc_b1}): {err_b1.strip()[:500]}")
        part1_json = _parse_last_json_obj(out_b1)

        # Ensure snapshot directory actually produced data
        snap_files = [p for p in restart_snap.rglob("*") if p.is_file() and p.stat().st_size > 0]
        snapshot_created = len(snap_files) > 0

        # Phase B2: Fresh process restart -> remaining ticks
        remaining = soak_ticks - split_tick
        cmd_p2 = _build_cmd(binary, [
            "--soak-ticks", str(remaining),
            "--threads", str(threads),
            "--worlds", str(worlds),
            "--seed", str(seed),
            "--resume-from", str(restart_snap),
            "--json",
        ])
        rc_b2, out_b2, err_b2, _, elapsed_b2 = _run_with_rss_sampling(
            cmd_p2, timeout_s=timeout_s
        )
        if rc_b2 != 0:
            raise RuntimeError(f"Restart part-2 failed (rc={rc_b2}): {err_b2.strip()[:500]}")
        part2_json = _parse_last_json_obj(out_b2)

        # Phase C: Truncated/corrupted temp write recovery check
        shutil.copytree(restart_snap, corrupt_snap)
        corrupt_tmp = corrupt_snap / "snapshot_latest.tmp"
        corrupt_tmp.write_bytes(b"CORRUPT_TRUNCATED_HEADER\x00\xff")

        cmd_rec = _build_cmd(binary, [
            "--verify-corrupt-recovery",
            "--snapshot-dir", str(corrupt_snap),
            "--seed", str(seed),
            "--json",
        ])
        rc_c, out_c, err_c, _, elapsed_c = _run_with_rss_sampling(
            cmd_rec, timeout_s=timeout_s
        )
        recovery_json: Dict[str, Any]
        if rc_c != 0:
            recovery_json = {
                "corrupted_rejected": False,
                "last_good_preserved": False,
                "pre_corrupt_digest": part1_json.get("world_digest", ""),
                "recovered_digest": "",
                "error": f"rc={rc_c}: {err_c.strip()[:300]}",
            }
        else:
            recovery_json = _parse_last_json_obj(out_c)

        rss_summary = _summarize_rss(
            rss_samples_a, soak_ticks, fallback_rss=base_json.get("rss")
        )
        sleep_wake = base_json.get("sleep_wake", {})
        multi_world = base_json.get("multi_world", {})

        return {
            "schema": "opendst.n2_soak.v1",
            "generated_at_utc": datetime.now(timezone.utc).isoformat(),
            "host": {
                "os": platform.system(),
                "release": platform.release(),
                "machine": platform.machine(),
                "cpu_count": os.cpu_count(),
                "python": platform.python_version(),
            },
            "config": {
                "binary": str(binary),
                "soak_ticks": soak_ticks,
                "split_tick": split_tick,
                "threads": threads,
                "worlds": worlds,
                "seed": seed,
                "deadline_miss_max_pct": deadline_miss_max_pct,
                "rss_slope_max_mb_per_10k": rss_slope_max_mb_per_10k,
            },
            "baseline": {
                "ticks_executed": base_json.get("ticks_executed"),
                "world_digest": base_json.get("world_digest", ""),
                "shards": _extract_shards(base_json),
                "elapsed_s": round(elapsed_a, 3),
                "deadline_miss_rate_pct": base_json.get("deadline_miss_rate_pct"),
            },
            "restart": {
                "snapshot_created": snapshot_created,
                "snapshot_file_count": len(snap_files),
                "part1_ticks": part1_json.get("ticks_executed"),
                "part1_digest": part1_json.get("world_digest", ""),
                "part2_ticks": part2_json.get("ticks_executed"),
                "world_digest": part2_json.get("world_digest", ""),
                "shards": _extract_shards(part2_json),
                "elapsed_part1_s": round(elapsed_b1, 3),
                "elapsed_part2_s": round(elapsed_b2, 3),
            },
            "corrupt_recovery": {
                "corrupted_file": "snapshot_latest.tmp",
                "corrupted_rejected": recovery_json.get("corrupted_rejected"),
                "last_good_preserved": recovery_json.get("last_good_preserved"),
                "pre_corrupt_digest": recovery_json.get(
                    "pre_corrupt_digest", part1_json.get("world_digest", "")
                ),
                "recovered_digest": recovery_json.get("recovered_digest", ""),
                "elapsed_s": round(elapsed_c, 3),
                "error": recovery_json.get("error"),
            },
            "rss": rss_summary,
            "sleep_wake": sleep_wake,
            "multi_world": multi_world,
        }


# ---------------------------------------------------------------------------
# Strict evaluation (anti-fake assertions)
# ---------------------------------------------------------------------------

def evaluate_n2(data: Dict[str, Any]) -> Dict[str, Any]:
    failures: List[str] = []
    checks: Dict[str, Dict[str, Any]] = {}

    cfg = data.get("config") or {}
    base = data.get("baseline") or {}
    rst = data.get("restart") or {}
    rec = data.get("corrupt_recovery") or {}
    rss = data.get("rss") or {}
    sw = data.get("sleep_wake") or {}
    mw = data.get("multi_world") or {}

    soak_ticks = int(cfg.get("soak_ticks") or 0)
    miss_max = float(cfg.get("deadline_miss_max_pct", DEFAULT_DEADLINE_MISS_MAX_PCT))
    slope_max = float(cfg.get("rss_slope_max_mb_per_10k", DEFAULT_RSS_SLOPE_MAX_MB_PER_10K))

    # 1. Minimum soak length & baseline ticks
    base_ticks = base.get("ticks_executed")
    ok_ticks = (
        soak_ticks >= MIN_SOAK_TICKS
        and isinstance(base_ticks, int)
        and base_ticks >= soak_ticks
    )
    checks["soak_length"] = {
        "pass": ok_ticks,
        "detail": f"configured={soak_ticks}, baseline_executed={base_ticks}, required>={MIN_SOAK_TICKS}",
    }
    if not ok_ticks:
        failures.append(f"soak_length: {checks['soak_length']['detail']}")

    # 2. Bit-exact world_digest across uninterrupted vs restart
    base_dig = base.get("world_digest")
    rst_dig = rst.get("world_digest")
    base_shards = base.get("shards") or {}
    rst_shards = rst.get("shards") or {}
    shards_ok = True
    if base_shards or rst_shards:
        shards_ok = base_shards == rst_shards and all(_is_valid_digest(v) for v in base_shards.values())
    ok_digest = (
        bool(rst.get("snapshot_created", False))
        and _is_valid_digest(base_dig)
        and _is_valid_digest(rst_dig)
        and base_dig == rst_dig
        and shards_ok
    )
    checks["restart_digest_parity"] = {
        "pass": ok_digest,
        "detail": (
            f"snapshot_created={rst.get('snapshot_created')}, "
            f"baseline={base_dig}, restart={rst_dig}, shards_match={shards_ok}"
        ),
    }
    if not ok_digest:
        failures.append(f"restart_digest_parity: {checks['restart_digest_parity']['detail']}")

    # 3. Truncated/corrupted write recovery proof
    pre_dig = rec.get("pre_corrupt_digest")
    rec_dig = rec.get("recovered_digest")
    ok_rec = (
        rec.get("corrupted_rejected") is True
        and rec.get("last_good_preserved") is True
        and _is_valid_digest(pre_dig)
        and _is_valid_digest(rec_dig)
        and pre_dig == rec_dig
    )
    checks["corrupt_write_recovery"] = {
        "pass": ok_rec,
        "detail": (
            f"corrupted_rejected={rec.get('corrupted_rejected')}, "
            f"last_good_preserved={rec.get('last_good_preserved')}, "
            f"pre={pre_dig}, recovered={rec_dig}"
        ),
    }
    if not ok_rec:
        failures.append(f"corrupt_write_recovery: {checks['corrupt_write_recovery']['detail']}")

    # 4. RSS memory stability & slope
    rss_start = rss.get("start_mb")
    rss_end = rss.get("end_mb")
    rss_peak = rss.get("peak_mb")
    rss_slope = rss.get("slope_mb_per_10k")
    ok_rss = (
        all(_is_finite_number(x) for x in (rss_start, rss_end, rss_peak, rss_slope))
        and float(rss_start) > 0
        and float(rss_peak) >= max(float(rss_start), float(rss_end))
        and float(rss_slope) <= slope_max
    )
    checks["rss_stability"] = {
        "pass": ok_rss,
        "detail": (
            f"start={rss_start}MB, end={rss_end}MB, peak={rss_peak}MB, "
            f"slope={rss_slope}MB/10k (max={slope_max})"
        ),
    }
    if not ok_rss:
        failures.append(f"rss_stability: {checks['rss_stability']['detail']}")

    # 5. Deadline miss rate (< 1% default)
    miss_rate = base.get("deadline_miss_rate_pct")
    if miss_rate is None:
        miss_rate = mw.get("deadline_miss_rate_pct")
    ok_miss = _is_finite_number(miss_rate) and 0.0 <= float(miss_rate) < miss_max
    checks["deadline_miss_rate"] = {
        "pass": ok_miss,
        "detail": f"miss_rate_pct={miss_rate} (required < {miss_max}%)",
    }
    if not ok_miss:
        failures.append(f"deadline_miss_rate: {checks['deadline_miss_rate']['detail']}")

    # 6. Sleep/wake expiry correctness
    expected_exp = sw.get("expected_timers")
    actual_exp = sw.get("expired_timers")
    missed_exp = sw.get("missed_expiries")
    ok_sw = (
        isinstance(expected_exp, int)
        and expected_exp > 0
        and isinstance(actual_exp, int)
        and actual_exp >= expected_exp
        and isinstance(missed_exp, int)
        and missed_exp == 0
    )
    checks["sleep_wake_expiry"] = {
        "pass": ok_sw,
        "detail": f"expected={expected_exp}, expired={actual_exp}, missed={missed_exp}",
    }
    if not ok_sw:
        failures.append(f"sleep_wake_expiry: {checks['sleep_wake_expiry']['detail']}")

    # 7. Multi-world shared thread-budget contention
    mw_worlds = mw.get("worlds")
    slow_id = mw.get("slowest_world_id")
    slow_to = mw.get("slowest_world_timeout_ms")
    mw_miss = mw.get("deadline_miss_rate_pct")
    ok_mw = (
        isinstance(mw_worlds, int)
        and mw_worlds >= 2
        and isinstance(slow_id, str)
        and bool(slow_id.strip())
        and _is_finite_number(slow_to)
        and float(slow_to) >= 0.0
        and _is_finite_number(mw_miss)
        and 0.0 <= float(mw_miss) < miss_max
    )
    checks["multi_world_contention"] = {
        "pass": ok_mw,
        "detail": (
            f"worlds={mw_worlds}, slowest_world={slow_id}, "
            f"slowest_timeout_ms={slow_to}, miss_rate_pct={mw_miss}"
        ),
    }
    if not ok_mw:
        failures.append(f"multi_world_contention: {checks['multi_world_contention']['detail']}")

    verdict = "PASS" if not failures else "FAIL"
    return {
        "verdict": verdict,
        "vanilla_parity": "未测",
        "checks": checks,
        "failures": failures,
    }


# ---------------------------------------------------------------------------
# Markdown Report Generator (ASCII-safe formatting, UTF-8)
# ---------------------------------------------------------------------------

def render_n2_report(
    data: Dict[str, Any],
    evaluation: Dict[str, Any],
    round_num: int,
    now: Optional[datetime] = None,
) -> str:
    cfg = data.get("config") or {}
    base = data.get("baseline") or {}
    rst = data.get("restart") or {}
    rec = data.get("corrupt_recovery") or {}
    rss = data.get("rss") or {}
    sw = data.get("sleep_wake") or {}
    mw = data.get("multi_world") or {}
    host = data.get("host") or {}
    checks = evaluation["checks"]

    lines: List[str] = [
        _round_header(round_num, now=now),
        "",
        "# OpenDST v0.4 N2 Report -- Authoritative Simulation & Crash-Safe Persistence",
        "",
        f"- **N2 Engine Verdict**: **{evaluation['verdict']}**",
        f"- **Vanilla Gameplay Parity**: **{evaluation['vanilla_parity']}** (NOT VERIFIED -- N2 validates engine persistence and soak stability only)",
        f"- **Host**: {host.get('os', 'unknown')} {host.get('release', '')} / {host.get('machine', '')} / {host.get('cpu_count', '?')} logical CPUs / Python {host.get('python', '?')}",
        f"- **Config**: ticks={cfg.get('soak_ticks')}, split={cfg.get('split_tick')}, threads={cfg.get('threads')}, worlds={cfg.get('worlds')}, seed={cfg.get('seed')}",
        "",
        "## 1. Gate Summary",
        "",
        "| Check | Status | Detail |",
        "|---|---|---|",
    ]
    for name, info in checks.items():
        status = "PASS" if info["pass"] else "FAIL"
        lines.append(f"| `{name}` | **{status}** | {info['detail']} |")

    lines += [
        "",
        "## 2. Digest & Crash-Safe Recovery",
        "",
        "| Run | Ticks | World Digest | Elapsed (s) |",
        "|---|---|---|---|",
        f"| Uninterrupted Baseline | {base.get('ticks_executed')} | `{base.get('world_digest')}` | {base.get('elapsed_s')} |",
        f"| Split Part 1 + Part 2 Restart | {rst.get('part1_ticks')} + {rst.get('part2_ticks')} | `{rst.get('world_digest')}` | {rst.get('elapsed_part1_s')} + {rst.get('elapsed_part2_s')} |",
        f"| Corrupt Temp Recovery | - | `{rec.get('recovered_digest')}` (pre: `{rec.get('pre_corrupt_digest')}`) | {rec.get('elapsed_s')} |",
        "",
        f"- `corrupted_rejected`: `{rec.get('corrupted_rejected')}`",
        f"- `last_good_preserved`: `{rec.get('last_good_preserved')}`",
        "",
        "## 3. Process RSS Memory & Contention",
        "",
        "| Metric | Value | Threshold |",
        "|---|---|---|",
        f"| RSS Start / Mid / End (MB) | {rss.get('start_mb')} / {rss.get('mid_mb')} / {rss.get('end_mb')} | finite, > 0 |",
        f"| RSS Peak (MB) | {rss.get('peak_mb')} | >= max(start, end) |",
        f"| RSS Slope (MB / 10k ticks) | {rss.get('slope_mb_per_10k')} | <= {cfg.get('rss_slope_max_mb_per_10k')} |",
        f"| Deadline Miss Rate (%) | {base.get('deadline_miss_rate_pct')} | < {cfg.get('deadline_miss_max_pct')}% |",
        f"| Sleep/Wake Expiry | {sw.get('expired_timers')} / {sw.get('expected_timers')} (missed={sw.get('missed_expiries')}) | missed == 0 |",
        f"| Slowest World (multi-world={mw.get('worlds')}) | `{mw.get('slowest_world_id')}` ({mw.get('slowest_world_timeout_ms')} ms, miss={mw.get('deadline_miss_rate_pct')}%) | miss < {cfg.get('deadline_miss_max_pct')}% |",
        "",
    ]
    if evaluation["failures"]:
        lines += ["## 4. Failure Reasons", ""]
        for item in evaluation["failures"]:
            lines.append(f"- {item}")
        lines.append("")
    lines += [
        "## Evidence Index",
        "",
        "- Raw JSON: `docs/bench/n2_soak.json`",
        "- Report: `docs/N2_REPORT.md`",
        "",
    ]
    return "\n".join(lines)


# ---------------------------------------------------------------------------
# Self-test (positive + negative + mock-binary E2E)
# ---------------------------------------------------------------------------

def _make_sample_n2_data() -> Dict[str, Any]:
    dig = "a1b2c3d4e5f60718293a4b5c6d7e8f90"
    return {
        "schema": "opendst.n2_soak.v1",
        "host": {"os": "Windows", "release": "10", "machine": "AMD64", "cpu_count": 20, "python": "3.12.7"},
        "config": {
            "binary": "mock-server",
            "soak_ticks": 100_000,
            "split_tick": 50_000,
            "threads": 4,
            "worlds": 2,
            "seed": 1337,
            "deadline_miss_max_pct": 1.0,
            "rss_slope_max_mb_per_10k": 5.0,
        },
        "baseline": {
            "ticks_executed": 100_000,
            "world_digest": dig,
            "shards": {"Master": dig, "Caves": "00112233445566778899aabbccddeeff"},
            "elapsed_s": 12.4,
            "deadline_miss_rate_pct": 0.12,
        },
        "restart": {
            "snapshot_created": True,
            "snapshot_file_count": 2,
            "part1_ticks": 50_000,
            "part1_digest": "11112222333344445555666677778888",
            "part2_ticks": 50_000,
            "world_digest": dig,
            "shards": {"Master": dig, "Caves": "00112233445566778899aabbccddeeff"},
            "elapsed_part1_s": 6.2,
            "elapsed_part2_s": 6.3,
        },
        "corrupt_recovery": {
            "corrupted_file": "snapshot_latest.tmp",
            "corrupted_rejected": True,
            "last_good_preserved": True,
            "pre_corrupt_digest": "11112222333344445555666677778888",
            "recovered_digest": "11112222333344445555666677778888",
            "elapsed_s": 0.4,
        },
        "rss": {
            "source": "binary_reported",
            "sample_count": 20,
            "start_mb": 42.0,
            "mid_mb": 44.5,
            "end_mb": 46.0,
            "peak_mb": 48.2,
            "slope_mb_per_10k": 0.4,
        },
        "sleep_wake": {"expected_timers": 250, "expired_timers": 250, "missed_expiries": 0},
        "multi_world": {
            "worlds": 2,
            "slowest_world_id": "Caves",
            "slowest_world_timeout_ms": 14.2,
            "deadline_miss_rate_pct": 0.18,
        },
    }


def _write_mock_server(path: Path, mismatch_restart: bool = False) -> None:
    code = f"""
import json, sys
from pathlib import Path
args = sys.argv[1:]
def opt(name, default=None):
    if name in args:
        return args[args.index(name) + 1]
    return default
good = "a1b2c3d4e5f60718293a4b5c6d7e8f90"
mid = "11112222333344445555666677778888"
if "--verify-corrupt-recovery" in args:
    snap_dir = Path(opt("--snapshot-dir"))
    tmp = snap_dir / "snapshot_latest.tmp"
    rejected = tmp.exists() and b"CORRUPT" in tmp.read_bytes()
    print(json.dumps({{
        "corrupted_rejected": rejected,
        "last_good_preserved": (snap_dir / "snap.ok").exists(),
        "pre_corrupt_digest": mid,
        "recovered_digest": mid,
    }}))
    raise SystemExit(0)
ticks = int(opt("--soak-ticks", "100000"))
snap_out = opt("--snapshot-out")
resume = opt("--resume-from")
if snap_out:
    d = Path(snap_out)
    d.mkdir(parents=True, exist_ok=True)
    (d / "snap.ok").write_text(mid, encoding="utf-8")
    print(json.dumps({{"ticks_executed": ticks, "world_digest": mid}}))
elif resume:
    dig = "deadbeefdeadbeefdeadbeefdeadbeef" if {mismatch_restart!r} else good
    print(json.dumps({{
        "ticks_executed": ticks,
        "world_digest": dig,
        "shards": {{"Master": dig, "Caves": "00112233445566778899aabbccddeeff"}},
    }}))
else:
    print(json.dumps({{
        "ticks_executed": ticks,
        "world_digest": good,
        "shards": {{"Master": good, "Caves": "00112233445566778899aabbccddeeff"}},
        "deadline_miss_rate_pct": 0.15,
        "rss": {{"start_mb": 40.0, "mid_mb": 41.5, "end_mb": 42.0, "peak_mb": 44.0, "slope_mb_per_10k": 0.2}},
        "sleep_wake": {{"expected_timers": 100, "expired_timers": 100, "missed_expiries": 0}},
        "multi_world": {{"worlds": 2, "slowest_world_id": "Caves", "slowest_world_timeout_ms": 11.4, "deadline_miss_rate_pct": 0.19}},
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

    # 1. Positive evaluation & report format
    good = _make_sample_n2_data()
    ev = evaluate_n2(good)
    report = render_n2_report(good, ev, round_num=1, now=datetime(2026, 12, 25, 15, 0, tzinfo=timezone.utc))
    check("positive_pass", ev["verdict"] == "PASS" and not ev["failures"], str(ev["failures"]))
    check("report_header_and_parity", report.startswith("Round 1 | 2026-12-25 15:00") and "未测" in report)

    # 2. Negative: digest mismatch after restart
    bad_dig = _make_sample_n2_data()
    bad_dig["restart"]["world_digest"] = "ffffffffffffffffffffffffffffffff"
    ev_dig = evaluate_n2(bad_dig)
    check("neg_digest_mismatch", ev_dig["verdict"] == "FAIL" and any("restart_digest_parity" in f for f in ev_dig["failures"]))

    # 3. Negative: RSS runaway
    bad_rss = _make_sample_n2_data()
    bad_rss["rss"]["slope_mb_per_10k"] = 18.5
    ev_rss = evaluate_n2(bad_rss)
    check("neg_rss_runaway", ev_rss["verdict"] == "FAIL" and any("rss_stability" in f for f in ev_rss["failures"]))

    # 4. Negative: missing recovery proof
    bad_rec = _make_sample_n2_data()
    bad_rec["corrupt_recovery"]["last_good_preserved"] = False
    ev_rec = evaluate_n2(bad_rec)
    check("neg_missing_recovery_proof", ev_rec["verdict"] == "FAIL" and any("corrupt_write_recovery" in f for f in ev_rec["failures"]))

    # 5. Negative: deadline miss >= 1%
    bad_miss = _make_sample_n2_data()
    bad_miss["baseline"]["deadline_miss_rate_pct"] = 1.25
    ev_miss = evaluate_n2(bad_miss)
    check("neg_deadline_miss", ev_miss["verdict"] == "FAIL" and any("deadline_miss_rate" in f for f in ev_miss["failures"]))

    # 6. Negative: short soak < 100k
    bad_short = _make_sample_n2_data()
    bad_short["config"]["soak_ticks"] = 5000
    bad_short["baseline"]["ticks_executed"] = 5000
    ev_short = evaluate_n2(bad_short)
    check("neg_short_soak", ev_short["verdict"] == "FAIL" and any("soak_length" in f for f in ev_short["failures"]))

    # 7. Negative: missed sleep/wake expiry
    bad_sw = _make_sample_n2_data()
    bad_sw["sleep_wake"]["missed_expiries"] = 2
    ev_sw = evaluate_n2(bad_sw)
    check("neg_sleep_wake_missed", ev_sw["verdict"] == "FAIL" and any("sleep_wake_expiry" in f for f in ev_sw["failures"]))

    # 8. Negative: multi-world contention high miss rate
    bad_mw = _make_sample_n2_data()
    bad_mw["multi_world"]["deadline_miss_rate_pct"] = 2.0
    ev_mw = evaluate_n2(bad_mw)
    check("neg_multi_world_contention", ev_mw["verdict"] == "FAIL" and any("multi_world_contention" in f for f in ev_mw["failures"]))

    # 9-10. End-to-end mock-binary orchestration (positive + negative restart mismatch)
    with tempfile.TemporaryDirectory(prefix="n2_selftest_") as td:
        mock_ok = Path(td) / "mock_ok.py"
        mock_bad = Path(td) / "mock_bad.py"
        _write_mock_server(mock_ok, mismatch_restart=False)
        _write_mock_server(mock_bad, mismatch_restart=True)

        data_ok = run_n2_soak(mock_ok, 100_000, 50_000, 4, 2, 1337, 1.0, 5.0, timeout_s=30.0)
        ev_e2e_ok = evaluate_n2(data_ok)
        check("e2e_mock_pass", ev_e2e_ok["verdict"] == "PASS", str(ev_e2e_ok["failures"]))

        data_bad = run_n2_soak(mock_bad, 100_000, 50_000, 4, 2, 1337, 1.0, 5.0, timeout_s=30.0)
        ev_e2e_bad = evaluate_n2(data_bad)
        check("e2e_mock_restart_mismatch_fail", ev_e2e_bad["verdict"] == "FAIL")

    print(f"n2_soak_harness self-test: {passed}/{total} PASS")
    return 0 if passed == total else 1


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="OpenDST v0.4 N2 soak & persistence harness")
    parser.add_argument("--server-bin", type=Path, default=Path("target/release/opendst-server.exe"))
    parser.add_argument("--bench-bin", type=Path, default=None, help="Optional opendst-bench binary for soak mode")
    parser.add_argument("--soak-ticks", type=int, default=MIN_SOAK_TICKS)
    parser.add_argument("--split-tick", type=int, default=None)
    parser.add_argument("--threads", type=int, default=4)
    parser.add_argument("--worlds", type=int, default=2)
    parser.add_argument("--seed", type=int, default=1337)
    parser.add_argument("--deadline-miss-max-pct", type=float, default=DEFAULT_DEADLINE_MISS_MAX_PCT)
    parser.add_argument("--rss-slope-max-mb-per-10k", type=float, default=DEFAULT_RSS_SLOPE_MAX_MB_PER_10K)
    parser.add_argument("--timeout", type=float, default=1800.0)
    parser.add_argument("--out-json", type=Path, default=Path("docs/bench/n2_soak.json"))
    parser.add_argument("--out-report", type=Path, default=Path("docs/N2_REPORT.md"))
    parser.add_argument("--round", type=int, default=1)
    parser.add_argument("--from-json", type=Path, default=None)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    if args.from_json is not None:
        data = json.loads(args.from_json.read_text(encoding="utf-8"))
    else:
        binary = args.bench_bin if args.bench_bin is not None else args.server_bin
        split = args.split_tick if args.split_tick is not None else args.soak_ticks // 2
        data = run_n2_soak(
            binary=binary,
            soak_ticks=args.soak_ticks,
            split_tick=split,
            threads=args.threads,
            worlds=args.worlds,
            seed=args.seed,
            deadline_miss_max_pct=args.deadline_miss_max_pct,
            rss_slope_max_mb_per_10k=args.rss_slope_max_mb_per_10k,
            timeout_s=args.timeout,
        )
        args.out_json.parent.mkdir(parents=True, exist_ok=True)
        args.out_json.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    evaluation = evaluate_n2(data)
    data["evaluation"] = evaluation
    if args.from_json is None:
        args.out_json.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    report = render_n2_report(data, evaluation, round_num=args.round)
    args.out_report.parent.mkdir(parents=True, exist_ok=True)
    args.out_report.write_text(report, encoding="utf-8")

    print(f"N2 verdict: {evaluation['verdict']} (vanilla_parity={evaluation['vanilla_parity']})")
    for fail in evaluation["failures"]:
        print(f"  FAIL: {fail}", file=sys.stderr)
    return 0 if evaluation["verdict"] == "PASS" else 1


if __name__ == "__main__":
    raise SystemExit(main())
