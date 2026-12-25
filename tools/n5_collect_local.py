#!/usr/bin/env python3
"""OpenDST v0.4 N5 local Windows sustained capacity matrix collector.

Runs compiled `opendst-bench.exe` across (20k, 70k, 200k) x (sparse, dense_zone,
cross_zone_motion) at the conservative thread cap, measures real per-tick p99,
30 Hz deadline miss rate (> 33.333 ms), Win32 RSS peak, and 1-thread vs N-thread
digest parity, and writes the strictly local `windows_local` JSON input for
`tools/n5_matrix_runner.py`.
"""

from __future__ import annotations

import argparse
import ctypes
import json
import os
import platform
import subprocess
import sys
import threading
import time
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, List, Tuple


TICK_BUDGET_US = 33_333  # 30 Hz authoritative simulation tick budget (33.333 ms)
DEFAULT_TIERS = [20_000, 70_000, 200_000]
DEFAULT_SCENARIOS = ["sparse", "dense_zone", "cross_zone_motion"]


class _PROCESS_MEMORY_COUNTERS(ctypes.Structure):
    _fields_ = [
        ("cb", ctypes.c_ulong),
        ("PageFaultCount", ctypes.c_ulong),
        ("PeakWorkingSetSize", ctypes.c_size_t),
        ("WorkingSetSize", ctypes.c_size_t),
        ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
        ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
        ("PagefileUsage", ctypes.c_size_t),
        ("PeakPagefileUsage", ctypes.c_size_t),
    ]


def _sample_pid_rss_mb(pid: int) -> float | None:
    if sys.platform != "win32":
        return None
    PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
    PROCESS_VM_READ = 0x0010
    k32 = ctypes.windll.kernel32
    psapi = ctypes.windll.psapi
    handle = k32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, False, pid)
    if not handle:
        return None
    try:
        pmc = _PROCESS_MEMORY_COUNTERS()
        pmc.cb = ctypes.sizeof(pmc)
        if psapi.GetProcessMemoryInfo(handle, ctypes.byref(pmc), pmc.cb):
            return pmc.WorkingSetSize / (1024.0 * 1024.0)
        return None
    finally:
        k32.CloseHandle(handle)


def _run_bench_with_rss(cmd: List[str], timeout_s: float = 600.0) -> Tuple[int, Dict[str, Any], List[float], float]:
    t0 = time.perf_counter()
    proc = subprocess.Popen(
        cmd,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    rss_samples: List[float] = []
    stop = threading.Event()

    def _poll() -> None:
        while not stop.is_set() and proc.poll() is None:
            mb = _sample_pid_rss_mb(proc.pid)
            if mb is not None and mb > 0:
                rss_samples.append(mb)
            stop.wait(0.05)

    th = threading.Thread(target=_poll, daemon=True)
    th.start()
    try:
        out, err = proc.communicate(timeout=timeout_s)
    finally:
        stop.set()
        th.join(timeout=2.0)
    elapsed = round(time.perf_counter() - t0, 3)
    if proc.returncode != 0:
        raise RuntimeError(f"bench failed (rc={proc.returncode}): {err.strip()[:400]}")
    data = json.loads(out)
    return proc.returncode, data, rss_samples, elapsed


def main() -> int:
    ap = argparse.ArgumentParser(description="Collect local Windows N5 capacity matrix")
    ap.add_argument("--bench-bin", type=Path, required=True)
    ap.add_argument("--threads", type=int, default=12)
    ap.add_argument("--ticks", type=int, default=300, help="Sustained ticks per matrix cell (300 ticks = 10s @ 30Hz)")
    ap.add_argument("--parity-ticks", type=int, default=10, help="Ticks for 1T vs NT digest parity verification")
    ap.add_argument("--seed", type=int, default=42)
    ap.add_argument("--rss-max-mb", type=float, default=4096.0)
    ap.add_argument("--out-json", type=Path, required=True)
    args = ap.parse_args()

    sustain_secs = round(args.ticks / 30.0, 2)
    cells: List[Dict[str, Any]] = []
    parity_digests: Dict[str, str] = {}

    for tier in DEFAULT_TIERS:
        for scenario in DEFAULT_SCENARIOS:
            # 1. Sustained run at target threads
            cmd_nt = [
                str(args.bench_bin),
                "--scenario", scenario,
                "--entities", str(tier),
                "--ticks", str(args.ticks),
                "--threads", str(args.threads),
                "--seed", str(args.seed),
                "--json",
            ]
            _, data_nt, rss_samples, elapsed_s = _run_bench_with_rss(cmd_nt)
            samples = data_nt.get("tick_samples") or []
            misses = sum(1 for s in samples if int((s.get("timings") or {}).get("total_us", 0)) > TICK_BUDGET_US)
            miss_pct = round((misses * 100.0 / len(samples)) if samples else 100.0, 4)
            p50_ms = round(float(data_nt.get("p50_tick_us", 0)) / 1000.0, 3)
            p95_ms = round(float(data_nt.get("p95_tick_us", 0)) / 1000.0, 3)
            p99_ms = round(float(data_nt.get("p99_tick_us", 0)) / 1000.0, 3)
            max_ms = round(float(data_nt.get("max_tick_us", 0)) / 1000.0, 3)
            rss_peak_mb = round(max(rss_samples), 2) if rss_samples else 0.0
            rss_ok = (len(rss_samples) == 0) or (0.0 < rss_peak_mb <= args.rss_max_mb)

            # 2. 1T vs NT deterministic digest parity check on parity_ticks
            cmd_1t_p = [
                str(args.bench_bin),
                "--scenario", scenario,
                "--entities", str(tier),
                "--ticks", str(args.parity_ticks),
                "--threads", "1",
                "--seed", str(args.seed),
                "--json",
            ]
            cmd_nt_p = [
                str(args.bench_bin),
                "--scenario", scenario,
                "--entities", str(tier),
                "--ticks", str(args.parity_ticks),
                "--threads", str(args.threads),
                "--seed", str(args.seed),
                "--json",
            ]
            _, p1, _, _ = _run_bench_with_rss(cmd_1t_p)
            _, pn, _, _ = _run_bench_with_rss(cmd_nt_p)
            d1 = p1.get("world_digest", "")
            dn = pn.get("world_digest", "")
            digest_ok = bool(d1) and (d1 == dn)
            parity_digests[f"{tier}_{scenario}_{args.parity_ticks}t"] = d1

            passed = (miss_pct < 1.0) and digest_ok and rss_ok
            status = "PASS" if passed else "FAIL"
            print(
                f"[N5-LOCAL] {tier:>6} {scenario:<18} | p50={p50_ms:>6.2f}ms p99={p99_ms:>6.2f}ms "
                f"max={max_ms:>6.2f}ms | miss={miss_pct:>6.2f}% | rss_peak={rss_peak_mb:>6.1f}MB | "
                f"digest_ok={digest_ok} | {status} ({elapsed_s}s)",
                flush=True,
            )
            cells.append({
                "entities": tier,
                "scenario": scenario,
                "env_class": "windows_local",
                "os": f"{platform.system()} {platform.release()}",
                "host_label": "i7-12700KF RTX 4060",
                "threads": args.threads,
                "ticks": args.ticks,
                "elapsed_s": elapsed_s,
                "status": status,
                "deadline_miss_rate_pct": miss_pct,
                "tick_p50_ms": p50_ms,
                "tick_p95_ms": p95_ms,
                "tick_p99_ms": p99_ms,
                "tick_max_ms": max_ms,
                "rss_peak_mb": rss_peak_mb,
                "rss_samples": len(rss_samples),
                "world_digest": data_nt.get("world_digest", ""),
                f"parity_digest_{args.parity_ticks}t": d1,
                "digest_ok": digest_ok,
                "rss_ok": rss_ok,
            })

    # Compute honest highest passing tier and first failing tier
    tier_ok = {}
    for tier in DEFAULT_TIERS:
        tier_cells = [c for c in cells if c["entities"] == tier]
        tier_ok[tier] = all(c["status"] == "PASS" for c in tier_cells)
    highest_passing = None
    first_failing = None
    for tier in sorted(DEFAULT_TIERS):
        if tier_ok[tier] and first_failing is None:
            highest_passing = tier
        elif not tier_ok[tier] and first_failing is None:
            first_failing = tier

    out = {
        "env_class": "windows_local",
        "generated_at_utc": datetime.now(timezone.utc).isoformat(),
        "host": {
            "os": f"{platform.system()} {platform.release()}",
            "machine": platform.machine(),
            "cpu": "Intel Core i7-12700KF (20 logical threads)",
            "gpu": "NVIDIA GeForce RTX 4060 8GB (Vulkan)",
            "cpu_count": os.cpu_count(),
        },
        "threads_used": args.threads,
        "ticks_per_cell": args.ticks,
        "tick_budget_ms": 33.333,
        "sustain_secs": sustain_secs,
        "claimed_highest_passing_tier": highest_passing,
        "claimed_first_failing_tier": first_failing,
        "parity_digests": parity_digests,
        "cells": cells,
    }
    args.out_json.parent.mkdir(parents=True, exist_ok=True)
    args.out_json.write_text(json.dumps(out, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"LOCAL MATRIX SAVED -> {args.out_json} (highest_passing={highest_passing}, first_failing={first_failing})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
