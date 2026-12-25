#!/usr/bin/env python3
"""OpenDST v0.4 §7 interleaved benchmark harness with authoritative digest verification.

Implements the v0.4 §7 performance protocol using Python 3.12 stdlib only:
  - Interleaves thread counts across >= N alternating rounds after warmup
    (even rounds forward, odd rounds reversed) to cancel thermal/boost drift.
  - Compares authoritative `world_digest` across every thread count against the
    1-thread baseline; on mismatch, optionally probes `--trace-digests` to report
    exact `first_divergence_tick` and exits non-zero.
  - Preserves ALL raw per-round samples (never discards worst round!), computes
    median, p95, p99, max, min, mean, CV%, same-world speedup (`median_1t / median_nt`),
    fastest vs default config, and slowest-tick phase breakdown.
  - Captures full host metadata (OS, CPU, logical cores, RAM GB, Python, timestamp, SHA-256).

License: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import ctypes
import hashlib
import json
import math
import os
import platform
import statistics
import subprocess
import sys
import tempfile
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

PHASE_KEYS: Tuple[str, ...] = (
    "compute_us",
    "queue_wait_us",
    "lock_us",
    "barrier_us",
    "serial_commit_us",
)

MODE_DEFAULTS: Dict[str, Dict[str, Any]] = {
    "smoke": {
        "threads": [1, 2],
        "entities": [2000],
        "scenarios": ["dense_zone"],
        "rounds": 2,
        "warmup": 1,
        "ticks": 50,
    },
    "n1": {
        "threads": [1, 2, 4, 8, 12, 16, 20],
        "entities": [20000],
        "scenarios": ["dense_zone", "cross_zone_motion"],
        "rounds": 5,
        "warmup": 1,
        "ticks": 200,
    },
    "full": {
        "threads": [1, 2, 4, 8, 12, 16, 20],
        "entities": [20000, 70000, 200000],
        "scenarios": ["sparse", "dense_zone", "cross_zone_motion"],
        "rounds": 5,
        "warmup": 1,
        "ticks": 200,
    },
}


def percentile(samples: Sequence[float], q: float) -> float:
    """Linear-interpolated percentile (0 <= q <= 100)."""
    if not samples:
        raise ValueError("samples must not be empty")
    xs = sorted(samples)
    if len(xs) == 1:
        return float(xs[0])
    pos = (q / 100.0) * (len(xs) - 1)
    lo = math.floor(pos)
    hi = math.ceil(pos)
    if lo == hi:
        return float(xs[lo])
    frac = pos - lo
    return float(xs[lo] + (xs[hi] - xs[lo]) * frac)


def summarize_samples(samples: Sequence[float]) -> Dict[str, float]:
    mean_v = float(statistics.fmean(samples))
    stdev_v = float(statistics.stdev(samples)) if len(samples) >= 2 else 0.0
    cv_pct = (stdev_v / mean_v * 100.0) if mean_v > 0 else 0.0
    return {
        "n": len(samples),
        "min_ms": float(min(samples)),
        "median_ms": float(statistics.median(samples)),
        "mean_ms": mean_v,
        "p95_ms": percentile(samples, 95.0),
        "p99_ms": percentile(samples, 99.0),
        "max_ms": float(max(samples)),
        "cv_pct": cv_pct,
    }


def _sha256_file(path: Path) -> Optional[str]:
    if not path.is_file():
        return None
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def _detect_cpu_name() -> str:
    proc = platform.processor()
    if os.name == "nt":
        try:
            out = subprocess.run(
                ["powershell", "-NoProfile", "-Command", "(Get-CimInstance Win32_Processor | Select-Object -First 1 -ExpandProperty Name)"],
                capture_output=True,
                text=True,
                timeout=10,
            )
            if out.returncode == 0 and out.stdout.strip():
                return out.stdout.strip()
        except Exception:
            pass
    elif Path("/proc/cpuinfo").is_file():
        for line in Path("/proc/cpuinfo").read_text(errors="replace").splitlines():
            if line.lower().startswith("model name"):
                parts = line.split(":", 1)
                if len(parts) == 2 and parts[1].strip():
                    return parts[1].strip()
    return proc or "unknown"


def _detect_ram_gb() -> Optional[float]:
    if os.name == "nt":
        try:
            class MEMORYSTATUSEX(ctypes.Structure):
                _fields_ = [
                    ("dwLength", ctypes.c_ulong),
                    ("dwMemoryLoad", ctypes.c_ulong),
                    ("ullTotalPhys", ctypes.c_ulonglong),
                    ("ullAvailPhys", ctypes.c_ulonglong),
                    ("ullTotalPageFile", ctypes.c_ulonglong),
                    ("ullAvailPageFile", ctypes.c_ulonglong),
                    ("ullTotalVirtual", ctypes.c_ulonglong),
                    ("ullAvailVirtual", ctypes.c_ulonglong),
                    ("ullAvailExtendedVirtual", ctypes.c_ulonglong),
                ]
            st = MEMORYSTATUSEX()
            st.dwLength = ctypes.sizeof(MEMORYSTATUSEX)
            if ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(st)):
                return round(st.ullTotalPhys / (1024 ** 3), 2)
        except Exception:
            return None
    elif Path("/proc/meminfo").is_file():
        for line in Path("/proc/meminfo").read_text(errors="replace").splitlines():
            if line.startswith("MemTotal:"):
                parts = line.split()
                if len(parts) >= 2 and parts[1].isdigit():
                    return round(int(parts[1]) / (1024 ** 2), 2)
    return None


def collect_host_metadata(bench_bin: Path) -> Dict[str, Any]:
    return {
        "os": platform.platform(),
        "machine": platform.machine(),
        "cpu_name": _detect_cpu_name(),
        "logical_cores": os.cpu_count(),
        "ram_gb": _detect_ram_gb(),
        "python_version": platform.python_version(),
        "timestamp_utc": datetime.now(timezone.utc).isoformat(),
        "bench_bin": str(bench_bin),
        "bench_bin_sha256": _sha256_file(bench_bin),
    }


def _parse_last_json_obj(stdout: str) -> Dict[str, Any]:
    text = stdout.strip()
    if not text:
        raise ValueError("Empty stdout from benchmark binary")
    try:
        obj = json.loads(text)
        if isinstance(obj, dict):
            return obj
    except json.JSONDecodeError:
        pass
    for line in reversed(text.splitlines()):
        s = line.strip()
        if s.startswith("{") and s.endswith("}"):
            try:
                obj = json.loads(s)
                if isinstance(obj, dict):
                    return obj
            except json.JSONDecodeError:
                pass
    raise ValueError(f"Could not parse JSON object from benchmark stdout: {text[-300:]}")


def _extract_total_ms(payload: Dict[str, Any]) -> float:
    for key in ("total_ms", "wall_ms", "elapsed_ms"):
        if key in payload and isinstance(payload[key], (int, float)):
            return float(payload[key])
    if "total_elapsed_us" in payload and isinstance(payload["total_elapsed_us"], (int, float)):
        return float(payload["total_elapsed_us"]) / 1000.0
    raise ValueError(f"Benchmark JSON missing total_ms/wall_ms/elapsed_ms/total_elapsed_us: {list(payload.keys())}")


def _extract_digest(payload: Dict[str, Any]) -> str:
    for key in ("world_digest", "final_digest"):
        if key in payload and payload[key] is not None:
            return str(payload[key])
    raise ValueError(f"Benchmark JSON missing world_digest/final_digest: {list(payload.keys())}")


def _extract_slowest_tick_phases(payload: Dict[str, Any]) -> Optional[Dict[str, Any]]:
    top = payload.get("slowest_tick_phases")
    if isinstance(top, dict) and top:
        return top
    samples = payload.get("tick_samples")
    if isinstance(samples, list) and samples:
        def _tick_cost(entry: Any) -> float:
            if not isinstance(entry, dict):
                return -1.0
            for k in ("total_us", "elapsed_us", "tick_us"):
                v = entry.get(k)
                if isinstance(v, (int, float)):
                    return float(v)
            ph = entry.get("phases") if isinstance(entry.get("phases"), dict) else entry
            return float(sum(ph.get(pk, 0.0) for pk in PHASE_KEYS if isinstance(ph.get(pk), (int, float))))

        slowest = max(samples, key=_tick_cost)
        if isinstance(slowest, dict):
            ph = slowest.get("phases") if isinstance(slowest.get("phases"), dict) else slowest
            extracted = {k: ph.get(k) for k in PHASE_KEYS if k in ph}
            if extracted:
                return extracted
    return None


def _run_one(
    base_cmd: Sequence[str],
    threads: int,
    entities: int,
    scenario: str,
    ticks: int,
    seed: int,
    extra_args: Sequence[str],
    trace_digests: bool = False,
    timeout: int = 300,
) -> Dict[str, Any]:
    extra_list = [a for a in extra_args if a != "--no-json"]
    cmd = list(base_cmd) + [
        "--threads", str(threads),
        "--entities", str(entities),
        "--scenario", scenario,
        "--ticks", str(ticks),
        "--seed", str(seed),
    ] + extra_list
    if "--json" not in cmd and "--no-json" not in extra_args:
        cmd.append("--json")
    if trace_digests:
        cmd.append("--trace-digests")
    proc = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=timeout)
    if proc.returncode != 0:
        raise RuntimeError(f"Bench command failed (rc={proc.returncode}): {' '.join(cmd)}\nstderr: {proc.stderr[-800:]}")
    return _parse_last_json_obj(proc.stdout)


def _find_first_divergence_tick(
    base_cmd: Sequence[str],
    base_threads: int,
    bad_threads: int,
    entities: int,
    scenario: str,
    ticks: int,
    seed: int,
    extra_args: Sequence[str],
) -> Optional[int]:
    try:
        ref = _run_one(base_cmd, base_threads, entities, scenario, ticks, seed, extra_args, trace_digests=True, timeout=120)
        cand = _run_one(base_cmd, bad_threads, entities, scenario, ticks, seed, extra_args, trace_digests=True, timeout=120)
    except Exception:
        return None
    ref_trace = ref.get("tick_digests")
    cand_trace = cand.get("tick_digests")
    if isinstance(ref_trace, list) and isinstance(cand_trace, list):
        limit = min(len(ref_trace), len(cand_trace))
        for idx in range(limit):
            if str(ref_trace[idx]) != str(cand_trace[idx]):
                return idx
        if len(ref_trace) != len(cand_trace):
            return limit
    if isinstance(ref_trace, dict) and isinstance(cand_trace, dict):
        all_keys = sorted(set(ref_trace.keys()) | set(cand_trace.keys()), key=lambda k: int(k) if str(k).isdigit() else str(k))
        for k in all_keys:
            if str(ref_trace.get(k)) != str(cand_trace.get(k)):
                return int(k) if str(k).isdigit() else None
    return None


def run_benchmark_suite(
    base_cmd: Sequence[str],
    bench_bin_for_meta: Path,
    threads: Sequence[int],
    entities_list: Sequence[int],
    scenarios: Sequence[str],
    rounds: int,
    warmup: int,
    ticks: int,
    seed: int,
    extra_args: Sequence[str] = (),
) -> Tuple[Dict[str, Any], int]:
    if not threads:
        raise ValueError("threads must not be empty")
    if rounds < 1:
        raise ValueError("rounds must be >= 1")
    baseline_threads = 1 if 1 in threads else min(threads)

    cells: List[Dict[str, Any]] = []
    mismatches: List[Dict[str, Any]] = []

    for scenario in scenarios:
        for entities in entities_list:
            # Warmup (excluded from statistics)
            for t in threads:
                for _ in range(warmup):
                    _run_one(base_cmd, t, entities, scenario, ticks, seed, extra_args)

            raw_by_thread: Dict[int, List[Dict[str, Any]]] = {t: [] for t in threads}
            execution_order: List[List[int]] = []

            for r in range(rounds):
                order = list(threads) if (r % 2 == 0) else list(reversed(threads))
                execution_order.append(order)
                for t in order:
                    payload = _run_one(base_cmd, t, entities, scenario, ticks, seed, extra_args)
                    total_ms = _extract_total_ms(payload)
                    digest = _extract_digest(payload)
                    raw_by_thread[t].append({
                        "round": r,
                        "total_ms": total_ms,
                        "world_digest": digest,
                        "slowest_tick_phases": _extract_slowest_tick_phases(payload),
                        "active_entities": payload.get("active_entities"),
                        "visible_entities": payload.get("visible_entities"),
                        "query_count": payload.get("query_count"),
                        "candidate_pairs": payload.get("candidate_pairs"),
                        "event_count": payload.get("event_count"),
                    })

            # Digest gate against baseline thread count
            baseline_digests = {s["world_digest"] for s in raw_by_thread[baseline_threads]}
            if len(baseline_digests) != 1:
                mismatches.append({
                    "scenario": scenario,
                    "entities": entities,
                    "threads": baseline_threads,
                    "kind": "baseline_nondeterminism",
                    "digests": sorted(baseline_digests),
                    "first_divergence_tick": None,
                })
            ref_digest = raw_by_thread[baseline_threads][0]["world_digest"]

            thread_stats: Dict[str, Any] = {}
            base_median: Optional[float] = None
            for t in threads:
                samples = [s["total_ms"] for s in raw_by_thread[t]]
                st = summarize_samples(samples)
                if t == baseline_threads:
                    base_median = st["median_ms"]
                digests = {s["world_digest"] for s in raw_by_thread[t]}
                digest_ok = digests == {ref_digest}
                if not digest_ok:
                    first_tick = _find_first_divergence_tick(
                        base_cmd, baseline_threads, t, entities, scenario, ticks, seed, extra_args
                    )
                    mismatches.append({
                        "scenario": scenario,
                        "entities": entities,
                        "baseline_threads": baseline_threads,
                        "threads": t,
                        "baseline_digest": ref_digest,
                        "observed_digests": sorted(digests),
                        "first_divergence_tick": first_tick,
                    })
                slowest_round = max(raw_by_thread[t], key=lambda s: s["total_ms"])
                phases = slowest_round.get("slowest_tick_phases") or {}
                thread_stats[str(t)] = {
                    "threads": t,
                    "raw_samples_ms": samples,
                    "stats": st,
                    "digest_ok": digest_ok,
                    "world_digest": sorted(digests)[0] if len(digests) == 1 else sorted(digests),
                    "slowest_round": slowest_round["round"],
                    "slowest_tick_phases": {k: phases.get(k) for k in PHASE_KEYS} if phases else None,
                }

            assert base_median is not None
            for t_key, info in thread_stats.items():
                med = info["stats"]["median_ms"]
                info["speedup_vs_baseline"] = (base_median / med) if med > 0 else None

            fastest = min(thread_stats.values(), key=lambda x: x["stats"]["median_ms"])
            default_cfg = thread_stats[str(baseline_threads)]
            cells.append({
                "scenario": scenario,
                "entities": entities,
                "ticks": ticks,
                "seed": seed,
                "baseline_threads": baseline_threads,
                "execution_order": execution_order,
                "thread_results": thread_stats,
                "fastest_config": {
                    "threads": fastest["threads"],
                    "median_ms": fastest["stats"]["median_ms"],
                    "speedup_vs_baseline": fastest["speedup_vs_baseline"],
                },
                "default_config": {
                    "threads": default_cfg["threads"],
                    "median_ms": default_cfg["stats"]["median_ms"],
                    "speedup_vs_baseline": default_cfg["speedup_vs_baseline"],
                },
            })

    overall = "PASS" if not mismatches else "FAIL"
    report = {
        "tool": "bench_harness.py",
        "overall": overall,
        "host": collect_host_metadata(bench_bin_for_meta),
        "config": {
            "threads": list(threads),
            "entities": list(entities_list),
            "scenarios": list(scenarios),
            "rounds": rounds,
            "warmup": warmup,
            "ticks": ticks,
            "seed": seed,
        },
        "digest_mismatches": mismatches,
        "cells": cells,
    }
    return report, (0 if overall == "PASS" else 1)


def render_markdown(report: Dict[str, Any]) -> str:
    h = report["host"]
    lines = [
        "# OpenDST v0.4 Performance Benchmark Report",
        "",
        f"- **Overall (Digest Gate)**: `{report['overall']}`",
        f"- **Host**: `{h['os']}` | CPU: `{h['cpu_name']}` ({h['logical_cores']} logical cores) | RAM: `{h['ram_gb']} GB`",
        f"- **Binary SHA-256**: `{h['bench_bin_sha256']}`",
        f"- **Timestamp (UTC)**: `{h['timestamp_utc']}`",
        f"- **Protocol**: warmup={report['config']['warmup']}, rounds={report['config']['rounds']} interleaved, ticks={report['config']['ticks']}, seed={report['config']['seed']}",
        "",
    ]
    if report["digest_mismatches"]:
        lines.extend(["## Digest Mismatches (FAIL)", ""])
        for m in report["digest_mismatches"]:
            lines.append(f"- `{json.dumps(m, ensure_ascii=False)}`")
        lines.append("")

    for cell in report["cells"]:
        lines.extend([
            f"## Scenario `{cell['scenario']}` -- `{cell['entities']}` entities",
            "",
            f"- Fastest: **{cell['fastest_config']['threads']}T** ({cell['fastest_config']['median_ms']:.3f} ms, {cell['fastest_config']['speedup_vs_baseline']:.2f}x vs {cell['baseline_threads']}T)",
            f"- Default ({cell['default_config']['threads']}T): {cell['default_config']['median_ms']:.3f} ms",
            "",
            "| Threads | Digest | Median ms | p95 ms | p99 ms | Max ms | CV% | Speedup | Raw rounds ms |",
            "|---:|---|---:|---:|---:|---:|---:|---:|---|",
        ])
        for t in report["config"]["threads"]:
            info = cell["thread_results"][str(t)]
            st = info["stats"]
            raw_s = ", ".join(f"{x:.2f}" for x in info["raw_samples_ms"])
            sp = f"{info['speedup_vs_baseline']:.2f}x" if info["speedup_vs_baseline"] is not None else "n/a"
            lines.append(
                f"| {t} | {'OK' if info['digest_ok'] else 'MISMATCH'} | {st['median_ms']:.3f} | {st['p95_ms']:.3f} | "
                f"{st['p99_ms']:.3f} | {st['max_ms']:.3f} | {st['cv_pct']:.1f}% | {sp} | [{raw_s}] |"
            )
        lines.append("")
    return "\n".join(lines) + "\n"


def _parse_int_list(raw: str) -> List[int]:
    return [int(x.strip()) for x in raw.split(",") if x.strip()]


def _parse_str_list(raw: str) -> List[str]:
    return [x.strip() for x in raw.split(",") if x.strip()]


def run_self_test() -> int:
    print("[self-test] Running bench_harness.py positive & negative regression suite...")
    failures: List[str] = []

    def check(name: str, ok: bool, detail: str = "") -> None:
        if ok:
            print(f"  PASS: {name}")
        else:
            msg = f"  FAIL: {name}" + (f" ({detail})" if detail else "")
            print(msg)
            failures.append(msg)

    mock_script = r'''
import argparse, json, sys
ap = argparse.ArgumentParser()
ap.add_argument("--threads", type=int, required=True)
ap.add_argument("--entities", type=int, required=True)
ap.add_argument("--scenario", required=True)
ap.add_argument("--ticks", type=int, required=True)
ap.add_argument("--seed", type=int, required=True)
ap.add_argument("--json", action="store_true")
ap.add_argument("--trace-digests", action="store_true")
ap.add_argument("--break-thread", type=int, default=0)
args = ap.parse_args()
ms_map = {1: 100.0, 2: 50.0, 4: 25.0}
total = ms_map.get(args.threads, 100.0 / args.threads)
digest = "deadbeef"
if args.break_thread and args.threads == args.break_thread:
    digest = "badc0ffee"
out = {
    "total_ms": total,
    "world_digest": digest,
    "slowest_tick_phases": {
        "compute_us": total * 7.0,
        "queue_wait_us": total * 0.5,
        "lock_us": total * 0.3,
        "barrier_us": total * 1.2,
        "serial_commit_us": total * 1.0,
    },
}
if args.trace_digests:
    out["tick_digests"] = [
        f"bad_{i}" if (args.break_thread and args.threads == args.break_thread and i >= 7) else f"ok_{i}"
        for i in range(12)
    ]
print(json.dumps(out))
'''

    with tempfile.TemporaryDirectory(prefix="bench_harness_test_") as td:
        mock_path = Path(td) / "mock_bench.py"
        mock_path.write_text(mock_script, encoding="utf-8")
        base_cmd = [sys.executable, str(mock_path)]

        # Positive test: alternating order + exact math + phases
        rep, rc = run_benchmark_suite(
            base_cmd=base_cmd,
            bench_bin_for_meta=mock_path,
            threads=[1, 2, 4],
            entities_list=[2000],
            scenarios=["dense_zone"],
            rounds=3,
            warmup=1,
            ticks=20,
            seed=42,
        )
        cell = rep["cells"][0]
        check("pos_exit_zero", rc == 0 and rep["overall"] == "PASS")
        check("pos_interleaved_order", cell["execution_order"] == [[1, 2, 4], [4, 2, 1], [1, 2, 4]], str(cell["execution_order"]))
        check("pos_speedup_math", abs(cell["thread_results"]["4"]["speedup_vs_baseline"] - 4.0) < 1e-6)
        check("pos_median_p95_p99", cell["thread_results"]["2"]["stats"]["median_ms"] == 50.0 and cell["thread_results"]["2"]["stats"]["p99_ms"] == 50.0)
        check("pos_raw_samples_preserved", len(cell["thread_results"]["1"]["raw_samples_ms"]) == 3)
        check("pos_slowest_phases_present", cell["thread_results"]["1"]["slowest_tick_phases"]["serial_commit_us"] == 100.0)
        md = render_markdown(rep)
        check("pos_markdown_renders", "Scenario `dense_zone`" in md and "4.00x" in md)

        # Negative test: digest mismatch on 4T -> non-zero exit & exact divergence tick 7
        bad_rep, bad_rc = run_benchmark_suite(
            base_cmd=base_cmd,
            bench_bin_for_meta=mock_path,
            threads=[1, 2, 4],
            entities_list=[2000],
            scenarios=["dense_zone"],
            rounds=2,
            warmup=0,
            ticks=20,
            seed=42,
            extra_args=["--break-thread", "4"],
        )
        mm = bad_rep["digest_mismatches"]
        check("neg_digest_mismatch_fails", bad_rc != 0 and bad_rep["overall"] == "FAIL")
        check("neg_exact_divergence_tick", len(mm) == 1 and mm[0]["first_divergence_tick"] == 7, str(mm))

        # Percentile edge math check
        check("percentile_math", abs(percentile([10.0, 20.0, 30.0, 40.0, 50.0], 95.0) - 48.0) < 1e-6)

        # Fallback keys check (opendst-bench v0.4 schema)
        fb_payload = {
            "total_elapsed_us": 42500,
            "final_digest": "abcd1234",
            "tick_samples": [
                {"total_us": 1000, "compute_us": 600, "queue_wait_us": 100, "lock_us": 50, "barrier_us": 100, "serial_commit_us": 150},
                {"total_us": 5000, "compute_us": 3000, "queue_wait_us": 500, "lock_us": 200, "barrier_us": 700, "serial_commit_us": 600},
            ],
        }
        check(
            "fallback_schema_keys",
            abs(_extract_total_ms(fb_payload) - 42.5) < 1e-6
            and _extract_digest(fb_payload) == "abcd1234"
            and (_extract_slowest_tick_phases(fb_payload) or {}).get("compute_us") == 3000,
            str(fb_payload),
        )

    if failures:
        print(f"[self-test] FAILED ({len(failures)} failures)")
        return 1
    print("[self-test] ALL CHECKS PASSED (11/11)")
    return 0


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="OpenDST v0.4 §7 interleaved benchmark harness")
    parser.add_argument("--bench-bin", type=Path, default=None, help="Path to benchmark executable")
    parser.add_argument("--mode", choices=sorted(MODE_DEFAULTS.keys()), default="n1", help="Preset mode (smoke, n1, full)")
    parser.add_argument("--threads", type=str, default=None, help="Comma-separated worker thread counts")
    parser.add_argument("--entities", type=str, default=None, help="Comma-separated entity counts")
    parser.add_argument("--scenarios", type=str, default=None, help="Comma-separated scenario names")
    parser.add_argument("--rounds", type=int, default=None, help="Number of interleaved rounds after warmup")
    parser.add_argument("--warmup", type=int, default=None, help="Warmup runs per config (excluded from stats)")
    parser.add_argument("--ticks", type=int, default=None, help="Tick count per run")
    parser.add_argument("--seed", type=int, default=1337, help="Fixed deterministic seed")
    parser.add_argument("--extra-arg", action="append", default=[], help="Extra argument forwarded to bench binary")
    parser.add_argument("--out-json", type=Path, default=None, help="Write JSON report")
    parser.add_argument("--out-md", type=Path, default=None, help="Write Markdown report")
    parser.add_argument("--self-test", action="store_true", help="Run deterministic mock self-tests")
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    if args.bench_bin is None or not args.bench_bin.is_file():
        print(f"ERROR: Valid --bench-bin is required (got: {args.bench_bin})", file=sys.stderr)
        return 2

    defaults = MODE_DEFAULTS[args.mode]
    threads = _parse_int_list(args.threads) if args.threads else defaults["threads"]
    entities = _parse_int_list(args.entities) if args.entities else defaults["entities"]
    scenarios = _parse_str_list(args.scenarios) if args.scenarios else defaults["scenarios"]
    rounds = args.rounds if args.rounds is not None else defaults["rounds"]
    warmup = args.warmup if args.warmup is not None else defaults["warmup"]
    ticks = args.ticks if args.ticks is not None else defaults["ticks"]

    rep, rc = run_benchmark_suite(
        base_cmd=[str(args.bench_bin)],
        bench_bin_for_meta=args.bench_bin,
        threads=threads,
        entities_list=entities,
        scenarios=scenarios,
        rounds=rounds,
        warmup=warmup,
        ticks=ticks,
        seed=args.seed,
        extra_args=args.extra_arg,
    )
    if args.out_json:
        args.out_json.parent.mkdir(parents=True, exist_ok=True)
        args.out_json.write_text(json.dumps(rep, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    if args.out_md:
        args.out_md.parent.mkdir(parents=True, exist_ok=True)
        args.out_md.write_text(render_markdown(rep), encoding="utf-8")

    print(f"Bench Harness ({args.mode}): {rep['overall']} ({len(rep['cells'])} cells)")
    if rep["digest_mismatches"]:
        for m in rep["digest_mismatches"]:
            print(f"  DIGEST MISMATCH: {json.dumps(m, ensure_ascii=False)}", file=sys.stderr)
    return rc


if __name__ == "__main__":
    raise SystemExit(main())
