#!/usr/bin/env python3
"""OpenDST v0.4 N1 benchmark orchestrator and zero-typo Markdown report generator.

Automates the complete v0.4 N1 verification pipeline using Python 3.12 stdlib only:
  - Step A: Runs `<bench-bin> --spatial-compare` across (scenario, entities) pairs,
    saves `<out-dir>/spatial_compare.json`, and asserts exact parity against naive
    oracle (`flat_matches_naive is True` and `hash_matches_naive is True`).
  - Step B: Invokes `tools/bench_harness.py` per entity tier (supporting optional
    `--ticks-map`, e.g. `20000:40,70000:20,200000:10`) and saves
    `<out-dir>/n1_scaling_<n>.json` and `<out-dir>/n1_scaling_<n>.md`.
  - Step C: Analyzes all raw JSON evidence per v0.4 §4.1, §6, §7.2, and §8:
      * Independent 100% cross-thread `world_digest` verification (1T == all NT)
      * Same-world parallel speedup (`median_1T / median_NT`)
      * Fastest median config vs p99-optimal config + high-thread p99 regression warning
      * Slowest-tick 5-phase breakdown and dominant bottleneck phase
      * Pure-ASCII scaling bar chart and Markdown tables
      * Honest §8 header (`Round N | YYYY-MM-DD HH:MM`) separating engine PASS/FAIL
        from vanilla gameplay parity (unverified)
      * Enforces §6 N1 rule: if `dense_zone` 20k/70k lacks repeatable parallel speedup
        (`best_speedup <= 1.05x`), verdict MUST be FAIL.
  - Supports `--from-json <dir>` to regenerate `N1_REPORT.md` deterministically from
    existing raw JSON files without re-running benchmarks.
  - Includes `--self-test` covering positive, negative, and mock-binary end-to-end runs.

License: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import re
import stat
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

DENSE_ZONE_REQUIRED_TIERS: Tuple[int, ...] = (20000, 70000)
DEFAULT_SPEEDUP_MIN_EXCLUSIVE: float = 1.05
P99_REGRESSION_RATIO: float = 1.05


def _parse_int_list(raw: str) -> List[int]:
    vals = [int(x.strip()) for x in raw.split(",") if x.strip()]
    if not vals:
        raise ValueError(f"Expected non-empty integer list, got: {raw!r}")
    return vals


def _parse_str_list(raw: str) -> List[str]:
    vals = [x.strip() for x in raw.split(",") if x.strip()]
    if not vals:
        raise ValueError(f"Expected non-empty string list, got: {raw!r}")
    return vals


def _parse_ticks_map(raw: Optional[str]) -> Dict[int, int]:
    if not raw:
        return {}
    mapping: Dict[int, int] = {}
    for item in raw.split(","):
        part = item.strip()
        if not part:
            continue
        if ":" not in part:
            raise ValueError(f"Invalid --ticks-map entry {part!r}; expected entities:ticks")
        k_s, v_s = part.split(":", 1)
        ent = int(k_s.strip())
        ticks = int(v_s.strip())
        if ent <= 0 or ticks <= 0:
            raise ValueError(f"Invalid non-positive value in --ticks-map entry {part!r}")
        mapping[ent] = ticks
    return mapping


def _sha256_file(path: Path) -> Optional[str]:
    if not path.is_file():
        return None
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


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
    raise ValueError(f"Could not parse JSON object from stdout: {text[-300:]}")


def _fmt_us(val: Any) -> str:
    if isinstance(val, (int, float)):
        if float(val).is_integer():
            return str(int(val))
        return f"{float(val):.1f}"
    return "n/a"


def _fmt_ms(val: Any) -> str:
    if isinstance(val, (int, float)):
        return f"{float(val):.3f}"
    return "n/a"


def _fmt_speedup(val: Optional[float]) -> str:
    if isinstance(val, (int, float)):
        return f"{float(val):.2f}x"
    return "n/a"


def _compute_dominant_phase(phases: Optional[Dict[str, Any]]) -> Tuple[str, float]:
    if not isinstance(phases, dict):
        return "n/a", 0.0
    numeric: List[Tuple[str, float]] = []
    for k in PHASE_KEYS:
        v = phases.get(k)
        if isinstance(v, (int, float)) and v >= 0:
            numeric.append((k, float(v)))
    if not numeric:
        return "n/a", 0.0
    total = sum(v for _, v in numeric)
    best_k, best_v = max(numeric, key=lambda kv: kv[1])
    if total <= 0.0:
        return "n/a", 0.0
    return best_k, (best_v / total) * 100.0


def _normalize_digest_set(raw_digest: Any) -> List[str]:
    if raw_digest is None:
        return []
    if isinstance(raw_digest, list):
        return sorted({str(x) for x in raw_digest})
    return [str(raw_digest)]


def run_spatial_compare_suite(
    bench_bin: Path,
    scenarios: Sequence[str],
    entities_list: Sequence[int],
    queries: int,
    seed: int,
    out_dir: Path,
    timeout: int = 300,
) -> Tuple[Dict[str, Any], List[str]]:
    """Step A: Run `--spatial-compare` for every (scenario, entities) pair."""
    out_dir.mkdir(parents=True, exist_ok=True)
    results: List[Dict[str, Any]] = []
    errors: List[str] = []

    for scenario in scenarios:
        for entities in entities_list:
            cmd = [
                str(bench_bin),
                "--spatial-compare",
                "--scenario", scenario,
                "--entities", str(entities),
                "--queries", str(queries),
                "--seed", str(seed),
                "--json",
            ]
            proc = subprocess.run(
                cmd,
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=timeout,
            )
            payload: Optional[Dict[str, Any]] = None
            if proc.stdout.strip():
                try:
                    payload = _parse_last_json_obj(proc.stdout)
                except ValueError as exc:
                    errors.append(
                        f"spatial-compare invalid JSON for ({scenario}, {entities}): {exc}"
                    )
            if proc.returncode != 0:
                stderr_tail = proc.stderr.strip()[-400:]
                errors.append(
                    f"spatial-compare exited rc={proc.returncode} for ({scenario}, {entities})"
                    + (f": {stderr_tail}" if stderr_tail else "")
                )
            if payload is not None:
                payload.setdefault("scenario", scenario)
                payload.setdefault("entities", entities)
                payload.setdefault("queries", queries)
                results.append(payload)
                if payload.get("flat_matches_naive") is not True:
                    errors.append(
                        f"spatial parity FAILED: flat_matches_naive={payload.get('flat_matches_naive')!r} "
                        f"for ({scenario}, {entities})"
                    )
                if payload.get("hash_matches_naive") is not True:
                    errors.append(
                        f"spatial parity FAILED: hash_matches_naive={payload.get('hash_matches_naive')!r} "
                        f"for ({scenario}, {entities})"
                    )
            elif proc.returncode == 0:
                errors.append(
                    f"spatial-compare produced no JSON for ({scenario}, {entities})"
                )

    envelope: Dict[str, Any] = {
        "tool": "n1_report_gen.py",
        "kind": "spatial_compare_suite",
        "seed": seed,
        "queries": queries,
        "scenarios": list(scenarios),
        "entities": list(entities_list),
        "bench_bin": str(bench_bin),
        "bench_bin_sha256": _sha256_file(bench_bin),
        "timestamp_utc": datetime.now(timezone.utc).isoformat(),
        "results": results,
    }
    out_path = out_dir / "spatial_compare.json"
    out_path.write_text(json.dumps(envelope, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    return envelope, errors


def run_scaling_suite(
    bench_bin: Path,
    harness_path: Path,
    threads: Sequence[int],
    entities_list: Sequence[int],
    scenarios: Sequence[str],
    rounds: int,
    warmup: int,
    default_ticks: int,
    ticks_map: Dict[int, int],
    seed: int,
    out_dir: Path,
    timeout: int = 1800,
) -> Tuple[List[Tuple[Path, Dict[str, Any]]], List[str]]:
    """Step B: Invoke `tools/bench_harness.py` per entity tier."""
    out_dir.mkdir(parents=True, exist_ok=True)
    reports: List[Tuple[Path, Dict[str, Any]]] = []
    errors: List[str] = []

    threads_csv = ",".join(str(t) for t in threads)
    scenarios_csv = ",".join(scenarios)

    for entities in entities_list:
        ticks = ticks_map.get(entities, default_ticks)
        out_json = out_dir / f"n1_scaling_{entities}.json"
        out_md = out_dir / f"n1_scaling_{entities}.md"
        cmd = [
            sys.executable,
            str(harness_path),
            "--bench-bin", str(bench_bin),
            "--threads", threads_csv,
            "--entities", str(entities),
            "--scenarios", scenarios_csv,
            "--rounds", str(rounds),
            "--warmup", str(warmup),
            "--ticks", str(ticks),
            "--seed", str(seed),
            "--out-json", str(out_json),
            "--out-md", str(out_md),
        ]
        proc = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=timeout,
        )
        if out_json.is_file():
            data = json.loads(out_json.read_text(encoding="utf-8"))
            reports.append((out_json, data))
            if proc.returncode != 0:
                stderr_tail = proc.stderr.strip()[-400:]
                errors.append(
                    f"bench_harness.py exited rc={proc.returncode} for entities={entities}"
                    + (f": {stderr_tail}" if stderr_tail else "")
                )
        else:
            stderr_tail = proc.stderr.strip()[-600:]
            errors.append(
                f"bench_harness.py failed without writing {out_json.name} "
                f"(rc={proc.returncode}): {stderr_tail}"
            )

    return reports, errors


def _extract_spatial_results(raw: Any) -> List[Dict[str, Any]]:
    if isinstance(raw, list):
        return [x for x in raw if isinstance(x, dict)]
    if isinstance(raw, dict):
        if isinstance(raw.get("results"), list):
            return [x for x in raw["results"] if isinstance(x, dict)]
        if "flat_matches_naive" in raw or "hash_matches_naive" in raw:
            return [raw]
    return []


def _tier_sort_key(path: Path) -> Tuple[int, str]:
    m = re.search(r"(\d+)", path.stem)
    if m:
        return (int(m.group(1)), path.name)
    return (10**12, path.name)


def load_raw_json_dir(raw_dir: Path) -> Tuple[Optional[Dict[str, Any]], List[Tuple[Path, Dict[str, Any]]]]:
    """Load `spatial_compare.json` and all `n1_scaling_*.json` from a directory."""
    if not raw_dir.is_dir():
        raise FileNotFoundError(f"JSON directory does not exist: {raw_dir}")

    spatial_path = raw_dir / "spatial_compare.json"
    spatial_envelope: Optional[Dict[str, Any]] = None
    if spatial_path.is_file():
        spatial_envelope = json.loads(spatial_path.read_text(encoding="utf-8"))

    scaling_paths = sorted(raw_dir.glob("n1_scaling_*.json"), key=_tier_sort_key)
    if not scaling_paths:
        candidates = sorted(
            (p for p in raw_dir.glob("*.json") if p.name != "spatial_compare.json"),
            key=_tier_sort_key,
        )
        scaling_paths = []
        for p in candidates:
            try:
                obj = json.loads(p.read_text(encoding="utf-8"))
            except json.JSONDecodeError:
                continue
            if isinstance(obj, dict) and isinstance(obj.get("cells"), list):
                scaling_paths.append(p)

    scaling_reports: List[Tuple[Path, Dict[str, Any]]] = []
    for p in scaling_paths:
        scaling_reports.append((p, json.loads(p.read_text(encoding="utf-8"))))

    return spatial_envelope, scaling_reports


def analyze_n1_evidence(
    spatial_envelope: Optional[Dict[str, Any]],
    scaling_reports: Sequence[Tuple[Path, Dict[str, Any]]],
    speedup_min_exclusive: float = DEFAULT_SPEEDUP_MIN_EXCLUSIVE,
    extra_errors: Sequence[str] = (),
) -> Dict[str, Any]:
    """Step C: Objective v0.4 §4.1 / §6 / §7.2 analysis of spatial & scaling evidence."""
    failure_reasons: List[str] = list(extra_errors)

    # 1. Spatial compare analysis
    spatial_results = _extract_spatial_results(spatial_envelope)
    spatial_parity_ok = len(spatial_results) > 0
    spatial_failures: List[str] = []
    if not spatial_results:
        spatial_failures.append("Missing spatial_compare.json or empty results list")
        spatial_parity_ok = False
    for entry in spatial_results:
        sc = entry.get("scenario", "?")
        ent = entry.get("entities", "?")
        flat_ok = entry.get("flat_matches_naive") is True
        hash_ok = entry.get("hash_matches_naive") is True
        if not flat_ok or not hash_ok:
            spatial_parity_ok = False
            msg = (
                f"Spatial parity mismatch at ({sc}, {ent}): "
                f"flat_matches_naive={entry.get('flat_matches_naive')!r}, "
                f"hash_matches_naive={entry.get('hash_matches_naive')!r}"
            )
            spatial_failures.append(msg)
    for msg in spatial_failures:
        if msg not in failure_reasons:
            failure_reasons.append(msg)

    # 2. Scaling cells analysis & independent digest audit
    analyzed_cells: List[Dict[str, Any]] = []
    digest_failures: List[str] = []
    host_info: Dict[str, Any] = {}
    protocol_rows: List[Dict[str, Any]] = []
    report_level_mismatches: List[Dict[str, Any]] = []

    for path, rep in scaling_reports:
        if not host_info and isinstance(rep.get("host"), dict):
            host_info = dict(rep["host"])
        cfg = rep.get("config") if isinstance(rep.get("config"), dict) else {}
        protocol_rows.append({
            "file": path.name,
            "threads": cfg.get("threads"),
            "entities": cfg.get("entities"),
            "scenarios": cfg.get("scenarios"),
            "rounds": cfg.get("rounds"),
            "warmup": cfg.get("warmup"),
            "ticks": cfg.get("ticks"),
            "seed": cfg.get("seed"),
            "overall": rep.get("overall"),
        })
        mm_list = rep.get("digest_mismatches")
        if isinstance(mm_list, list) and mm_list:
            for mm in mm_list:
                report_level_mismatches.append(mm)
                digest_failures.append(
                    f"Harness reported digest mismatch in {path.name}: "
                    f"scenario={mm.get('scenario')}, entities={mm.get('entities')}, "
                    f"threads={mm.get('threads')}, first_divergence_tick={mm.get('first_divergence_tick')}"
                )
        if rep.get("overall") == "FAIL" and not mm_list:
            digest_failures.append(f"Scaling report {path.name} has overall=FAIL")

        cells = rep.get("cells")
        if not isinstance(cells, list):
            continue
        for cell in cells:
            sc = str(cell.get("scenario", "unknown"))
            ent = int(cell.get("entities", 0))
            ticks = cell.get("ticks")
            seed = cell.get("seed")
            thread_results = cell.get("thread_results")
            if not isinstance(thread_results, dict) or not thread_results:
                digest_failures.append(f"Empty thread_results in ({sc}, {ent})")
                continue

            thread_ids = sorted(int(k) for k in thread_results.keys() if str(k).isdigit())
            if not thread_ids:
                digest_failures.append(f"No numeric thread IDs in ({sc}, {ent})")
                continue

            base_t = int(cell.get("baseline_threads", 1 if 1 in thread_ids else min(thread_ids)))
            if str(base_t) not in thread_results:
                base_t = min(thread_ids)

            base_info = thread_results[str(base_t)]
            base_stats = base_info.get("stats") or {}
            base_median = float(base_stats.get("median_ms", 0.0))
            base_digests = _normalize_digest_set(base_info.get("world_digest"))
            ref_digest = base_digests[0] if len(base_digests) == 1 else None

            cell_digest_ok = True
            if len(base_digests) != 1 or not ref_digest:
                cell_digest_ok = False
                digest_failures.append(
                    f"Baseline nondeterminism/missing digest at ({sc}, {ent}) {base_t}T: {base_digests}"
                )

            rows: List[Dict[str, Any]] = []
            for t in thread_ids:
                info = thread_results[str(t)]
                st = info.get("stats") or {}
                med_ms = float(st.get("median_ms", 0.0))
                p95_ms = float(st.get("p95_ms", med_ms))
                p99_ms = float(st.get("p99_ms", med_ms))
                max_ms = float(st.get("max_ms", med_ms))
                cv_pct = float(st.get("cv_pct", 0.0))
                obs_digests = _normalize_digest_set(info.get("world_digest"))
                flag_ok = info.get("digest_ok")
                independent_match = (
                    ref_digest is not None
                    and len(obs_digests) == 1
                    and obs_digests[0] == ref_digest
                )
                row_digest_ok = bool(independent_match and (flag_ok is not False))
                if not row_digest_ok:
                    cell_digest_ok = False
                    digest_failures.append(
                        f"Cross-thread digest mismatch at ({sc}, {ent}) {t}T vs {base_t}T: "
                        f"expected={ref_digest!r}, observed={obs_digests!r}, digest_ok={flag_ok!r}"
                    )

                speedup: Optional[float]
                if base_median > 0.0 and med_ms > 0.0:
                    speedup = base_median / med_ms
                else:
                    speedup = None

                phases = info.get("slowest_tick_phases")
                dom_phase, dom_pct = _compute_dominant_phase(phases)
                rows.append({
                    "threads": t,
                    "digest_ok": row_digest_ok,
                    "world_digest": obs_digests[0] if len(obs_digests) == 1 else obs_digests,
                    "median_ms": med_ms,
                    "p95_ms": p95_ms,
                    "p99_ms": p99_ms,
                    "max_ms": max_ms,
                    "cv_pct": cv_pct,
                    "speedup": speedup,
                    "raw_samples_ms": info.get("raw_samples_ms") or [],
                    "slowest_round": info.get("slowest_round"),
                    "slowest_tick_phases": phases if isinstance(phases, dict) else None,
                    "dominant_phase": dom_phase,
                    "dominant_phase_pct": dom_pct,
                })

            fastest_row = min(rows, key=lambda r: r["median_ms"])
            p99_opt_row = min(rows, key=lambda r: r["p99_ms"])
            mt_rows = [r for r in rows if r["threads"] > base_t and r["speedup"] is not None]
            best_mt_speedup = max((r["speedup"] for r in mt_rows), default=1.0)
            best_mt_row = max(mt_rows, key=lambda r: r["speedup"]) if mt_rows else fastest_row

            # v0.4 §4.1 L60: Flag high-thread p99 tail regression explicitly
            higher_p99_regressions: List[Dict[str, Any]] = []
            p99_opt_val = p99_opt_row["p99_ms"]
            for r in rows:
                if r["threads"] > p99_opt_row["threads"] and p99_opt_val > 0.0:
                    ratio = r["p99_ms"] / p99_opt_val
                    if ratio > P99_REGRESSION_RATIO:
                        higher_p99_regressions.append({
                            "threads": r["threads"],
                            "p99_ms": r["p99_ms"],
                            "delta_ms": r["p99_ms"] - p99_opt_val,
                            "delta_pct": (ratio - 1.0) * 100.0,
                        })

            high_p99_warning = len(higher_p99_regressions) > 0
            recommended_cap_t = p99_opt_row["threads"] if high_p99_warning else fastest_row["threads"]
            high_cv_threads = [r["threads"] for r in rows if r["cv_pct"] > 15.0]

            analyzed_cells.append({
                "source_file": path.name,
                "scenario": sc,
                "entities": ent,
                "ticks": ticks,
                "seed": seed,
                "baseline_threads": base_t,
                "baseline_median_ms": base_median,
                "baseline_p99_ms": float(base_stats.get("p99_ms", base_median)),
                "ref_digest": ref_digest,
                "digest_ok": cell_digest_ok,
                "rows": rows,
                "fastest_threads": fastest_row["threads"],
                "fastest_median_ms": fastest_row["median_ms"],
                "fastest_speedup": fastest_row["speedup"],
                "best_mt_threads": best_mt_row["threads"],
                "best_mt_speedup": best_mt_speedup,
                "p99_optimal_threads": p99_opt_row["threads"],
                "p99_optimal_ms": p99_opt_val,
                "higher_p99_regressions": higher_p99_regressions,
                "high_p99_warning": high_p99_warning,
                "recommended_thread_cap": recommended_cap_t,
                "high_cv_threads": high_cv_threads,
            })

    analyzed_cells.sort(key=lambda c: (c["entities"], c["scenario"]))
    digest_ok = len(analyzed_cells) > 0 and len(digest_failures) == 0
    if not analyzed_cells:
        failure_reasons.append("No scaling benchmark cells found in raw JSON inputs")
    for msg in digest_failures:
        if msg not in failure_reasons:
            failure_reasons.append(msg)

    # 3. v0.4 §6 N1 rule: dense_zone 20k/70k must show repeatable parallel speedup > 1.05x
    dense_cells = [c for c in analyzed_cells if c["scenario"] == "dense_zone"]
    checked_dense_cells = [c for c in dense_cells if c["entities"] in DENSE_ZONE_REQUIRED_TIERS]
    if not checked_dense_cells:
        checked_dense_cells = dense_cells

    dense_zone_checks: List[Dict[str, Any]] = []
    dense_zone_speedup_ok = len(checked_dense_cells) > 0
    if not checked_dense_cells:
        failure_reasons.append("Missing dense_zone scaling benchmark cells required by v0.4 §6 N1")
    for c in checked_dense_cells:
        best_sp = float(c["best_mt_speedup"])
        passed = best_sp > speedup_min_exclusive
        if not passed:
            dense_zone_speedup_ok = False
            failure_reasons.append(
                f"v0.4 §6 N1 FAIL: dense_zone {c['entities']} best multi-thread speedup "
                f"{best_sp:.2f}x <= {speedup_min_exclusive:.2f}x (at {c['best_mt_threads']}T)"
            )
        dense_zone_checks.append({
            "entities": c["entities"],
            "best_mt_threads": c["best_mt_threads"],
            "best_mt_speedup": best_sp,
            "threshold_exclusive": speedup_min_exclusive,
            "passed": passed,
        })

    # Global thread cap recommendation (conservative across p99-regressing cells)
    regressing_cells = [c for c in analyzed_cells if c["high_p99_warning"]]
    if regressing_cells:
        global_rec_cap = min(c["recommended_thread_cap"] for c in regressing_cells)
    elif analyzed_cells:
        global_rec_cap = max(c["fastest_threads"] for c in analyzed_cells)
    else:
        global_rec_cap = 1

    overall = (
        "PASS"
        if (
            spatial_parity_ok
            and digest_ok
            and dense_zone_speedup_ok
            and len(analyzed_cells) > 0
            and len(extra_errors) == 0
        )
        else "FAIL"
    )

    return {
        "overall": overall,
        "spatial_parity_ok": spatial_parity_ok,
        "digest_ok": digest_ok,
        "dense_zone_speedup_ok": dense_zone_speedup_ok,
        "spatial_results": spatial_results,
        "spatial_meta": {
            "seed": spatial_envelope.get("seed") if isinstance(spatial_envelope, dict) else None,
            "queries": spatial_envelope.get("queries") if isinstance(spatial_envelope, dict) else None,
            "bench_bin_sha256": spatial_envelope.get("bench_bin_sha256") if isinstance(spatial_envelope, dict) else None,
            "timestamp_utc": spatial_envelope.get("timestamp_utc") if isinstance(spatial_envelope, dict) else None,
        },
        "host": host_info,
        "protocol_rows": protocol_rows,
        "cells": analyzed_cells,
        "dense_zone_checks": dense_zone_checks,
        "regressing_cells_count": len(regressing_cells),
        "recommended_thread_cap": global_rec_cap,
        "failure_reasons": failure_reasons,
        "report_level_mismatches": report_level_mismatches,
        "speedup_min_exclusive": speedup_min_exclusive,
    }


def _render_ascii_speedup_chart(cell: Dict[str, Any], width: int = 40) -> str:
    """Pure-ASCII horizontal bar chart of parallel speedup vs baseline thread count."""
    rows = cell["rows"]
    max_sp = max((float(r["speedup"] or 0.0) for r in rows), default=1.0)
    scale_max = max(max_sp, 1.0)
    lines = [
        f"Speedup vs {cell['baseline_threads']}T (scenario={cell['scenario']}, entities={cell['entities']}, scale=0..{scale_max:.2f}x):"
    ]
    for r in rows:
        sp = float(r["speedup"] or 0.0)
        filled = int(round((sp / scale_max) * width)) if scale_max > 0 else 0
        filled = max(0, min(width, filled))
        bar = "#" * filled + "." * (width - filled)
        tag = ""
        if r["threads"] == cell["fastest_threads"]:
            tag += " [FASTEST]"
        if r["threads"] == cell["p99_optimal_threads"] and r["threads"] != cell["fastest_threads"]:
            tag += " [P99-OPT]"
        elif r["threads"] == cell["p99_optimal_threads"]:
            tag += " [P99-OPT]"
        if any(reg["threads"] == r["threads"] for reg in cell["higher_p99_regressions"]):
            tag += " [P99-UP]"
        lines.append(
            f"  {r['threads']:>2}T |{bar}| {sp:>5.2f}x  med={r['median_ms']:>7.2f}ms  p99={r['p99_ms']:>7.2f}ms{tag}"
        )
    return "\n".join(lines)


def render_n1_report(
    analysis: Dict[str, Any],
    round_num: int,
    out_dir: Path,
    scaling_files: Sequence[Path],
    report_timestamp: Optional[str] = None,
) -> str:
    """Render v0.4 §6/§7/§8 compliant `docs/N1_REPORT.md`."""
    ts = report_timestamp or datetime.now().strftime("%Y-%m-%d %H:%M")
    overall = analysis["overall"]
    verdict_cn = "通过（PASS）" if overall == "PASS" else "失败（FAIL）"

    host = analysis["host"] or {}
    os_str = host.get("os") or platform.platform()
    cpu_str = host.get("cpu_name") or "unknown"
    cores_str = host.get("logical_cores") or os.cpu_count() or "unknown"
    ram_str = host.get("ram_gb")
    ram_disp = f"{ram_str} GB" if ram_str is not None else "unknown"
    bin_sha = host.get("bench_bin_sha256") or analysis["spatial_meta"].get("bench_bin_sha256") or "unknown"

    lines: List[str] = [
        f"Round {round_num} | {ts}",
        "",
        "# OpenDST v0.4 N1 阶段验收报告（单世界并行与空间索引基准）",
        "",
        f"- **N1 引擎工程验收结论**：**{verdict_cn}**",
        "- **原版玩法与逻辑一致性结论**：**未测（NOT VERIFIED）**（N1 仅验证单世界多核确定性并行、空间索引对照与扩展性能，严禁将 N1 通过折算为原版玩法覆写完成）",
        f"- **本机环境**：`{os_str}` | CPU: `{cpu_str}` ({cores_str} 逻辑线程) | RAM: `{ram_disp}`",
        f"- **压测二进制 SHA-256**：`{bin_sha}`",
        f"- **推荐默认线程上限**：`{analysis['recommended_thread_cap']}T`"
        + (
            f"（检测到 {analysis['regressing_cells_count']} 个单元格在高线程出现 p99 尾延迟回升）"
            if analysis["regressing_cells_count"] > 0
            else "（基于当前样本最优中位/p99 配置）"
        ),
        "",
        "## 1. 门禁验收总览（v0.4 §6 / §7）",
        "",
        "| 验收项 | 状态 | 判定说明 |",
        "|---|---|---|",
        f"| 空间索引朴素对照一致性 (`FlatSpatialGrid` & `SpatialGrid2D` == Naive) | **{'PASS' if analysis['spatial_parity_ok'] else 'FAIL'}** | 共检查 {len(analysis['spatial_results'])} 组场景/规模配置 |",
        f"| 全线程权威摘要逐位一致 (`1T == all NT` `world_digest`) | **{'PASS' if analysis['digest_ok'] else 'FAIL'}** | 独立复核 {len(analysis['cells'])} 个压测单元格，失配 {len(analysis['report_level_mismatches'])} 项 |",
        f"| `dense_zone` 可复现多核加速 (`best_speedup > {analysis['speedup_min_exclusive']:.2f}x`) | **{'PASS' if analysis['dense_zone_speedup_ok'] else 'FAIL'}** | "
        + (
            "; ".join(
                f"{chk['entities']}: {chk['best_mt_speedup']:.2f}x@{chk['best_mt_threads']}T ({'PASS' if chk['passed'] else 'FAIL'})"
                for chk in analysis["dense_zone_checks"]
            )
            if analysis["dense_zone_checks"]
            else "缺少 dense_zone 数据"
        )
        + " |",
        "| 原版 DST 玩法与逻辑一致性 | **未测** | 留待后续玩法迁移与对照校验阶段 |",
        "",
    ]

    if analysis["failure_reasons"]:
        lines.extend([
            "## 2. 失败原因明细（FAIL）",
            "",
        ])
        for idx, reason in enumerate(analysis["failure_reasons"], 1):
            lines.append(f"{idx}. {reason}")
        lines.append("")

    sec_offset = 1 if analysis["failure_reasons"] else 0

    # Spatial compare section
    lines.extend([
        f"## {2 + sec_offset}. 空间索引对照基准（`--spatial-compare`）",
        "",
    ])
    if analysis["spatial_results"]:
        lines.extend([
            "| Scenario | Entities | Queries | Parity Checked | Flat==Naive | Hash==Naive | Flat Rebuild us | Flat Query us | Flat Total us | Hash Rebuild us | Hash Query us | Hash Total us | Winner | Hash/Flat |",
            "|---|---:|---:|---:|---|---|---:|---:|---:|---:|---:|---:|---|---:|",
        ])
        for entry in analysis["spatial_results"]:
            flat_tot = entry.get("flat_total_us")
            hash_tot = entry.get("hash_total_us")
            ratio_s = (
                f"{float(hash_tot) / float(flat_tot):.2f}x"
                if isinstance(flat_tot, (int, float))
                and isinstance(hash_tot, (int, float))
                and float(flat_tot) > 0
                else "n/a"
            )
            lines.append(
                f"| `{entry.get('scenario', '?')}` | {entry.get('entities', '?')} | {entry.get('queries', '?')} | "
                f"{entry.get('parity_queries_checked', '?')} | "
                f"{'OK' if entry.get('flat_matches_naive') is True else 'FAIL'} | "
                f"{'OK' if entry.get('hash_matches_naive') is True else 'FAIL'} | "
                f"{_fmt_us(entry.get('flat_rebuild_us'))} | {_fmt_us(entry.get('flat_query_us'))} | {_fmt_us(flat_tot)} | "
                f"{_fmt_us(entry.get('hash_rebuild_us'))} | {_fmt_us(entry.get('hash_query_us'))} | {_fmt_us(hash_tot)} | "
                f"`{entry.get('winner', 'n/a')}` | {ratio_s} |"
            )
    else:
        lines.append("- 未找到 `spatial_compare.json` 原始结果。")
    lines.append("")

    # Protocol & Scaling matrix summary
    lines.extend([
        f"## {3 + sec_offset}. 单世界多核扩展摘要（v0.4 §4.1 / §7.2）",
        "",
    ])
    if analysis["protocol_rows"]:
        lines.append("**压测协议**：")
        for pr in analysis["protocol_rows"]:
            lines.append(
                f"- `{pr['file']}`: entities={pr['entities']}, scenarios={pr['scenarios']}, "
                f"threads={pr['threads']}, warmup={pr['warmup']}, rounds={pr['rounds']} interleaved, "
                f"ticks={pr['ticks']}, seed={pr['seed']}, harness={pr['overall']}"
            )
        lines.append("")

    if analysis["cells"]:
        lines.extend([
            "| Entities | Scenario | Digest | 1T/Base ms | Fastest (Median) | Speedup | p99-Optimal | Recommended Cap | Tail Latency Note |",
            "|---:|---|---|---:|---|---:|---|---:|---|",
        ])
        for c in analysis["cells"]:
            if c["high_p99_warning"]:
                worst_reg = max(c["higher_p99_regressions"], key=lambda x: x["delta_pct"])
                tail_note = (
                    f"WARN: p99 rises +{worst_reg['delta_pct']:.1f}% "
                    f"({worst_reg['p99_ms']:.2f} ms) at {worst_reg['threads']}T"
                )
            else:
                tail_note = "OK (no >5% p99 regression above p99-opt)"
            if c["high_cv_threads"]:
                tail_note += f"; high CV% at {c['high_cv_threads']}"
            lines.append(
                f"| {c['entities']} | `{c['scenario']}` | {'OK' if c['digest_ok'] else 'MISMATCH'} | "
                f"{c['baseline_median_ms']:.3f} | **{c['fastest_threads']}T** ({c['fastest_median_ms']:.3f} ms) | "
                f"{_fmt_speedup(c['fastest_speedup'])} | **{c['p99_optimal_threads']}T** ({c['p99_optimal_ms']:.3f} ms) | "
                f"**{c['recommended_thread_cap']}T** | {tail_note} |"
            )
        lines.append("")

        # ASCII scaling charts
        lines.extend([
            f"## {4 + sec_offset}. 并行加速比 ASCII 柱状图",
            "",
        ])
        for c in analysis["cells"]:
            lines.extend([
                "```text",
                _render_ascii_speedup_chart(c),
                "```",
                "",
            ])

        # Detailed tables with slowest-tick 5-phase breakdown
        lines.extend([
            f"## {5 + sec_offset}. 全量线程明细与最慢 Tick 五阶段分解",
            "",
        ])
        for c in analysis["cells"]:
            lines.extend([
                f"### `{c['scenario']}` -- `{c['entities']}` entities (ticks={c['ticks']}, seed={c['seed']})",
                "",
                f"- 基准摘要 (`{c['baseline_threads']}T`): `{c['ref_digest']}`",
                f"- 最快中位: **{c['fastest_threads']}T** ({c['fastest_median_ms']:.3f} ms, {_fmt_speedup(c['fastest_speedup'])}) | "
                f"p99 最优: **{c['p99_optimal_threads']}T** ({c['p99_optimal_ms']:.3f} ms) | "
                f"建议上限: **{c['recommended_thread_cap']}T**",
                "",
                "| Threads | Digest | Median ms | p95 ms | p99 ms | Max ms | CV% | Speedup | compute_us | queue_wait_us | lock_us | barrier_us | serial_commit_us | Bottleneck |",
                "|---:|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|",
            ])
            for r in c["rows"]:
                ph = r["slowest_tick_phases"] or {}
                bneck = (
                    f"`{r['dominant_phase']}` ({r['dominant_phase_pct']:.0f}%)"
                    if r["dominant_phase"] != "n/a"
                    else "n/a"
                )
                lines.append(
                    f"| {r['threads']} | {'OK' if r['digest_ok'] else 'MISMATCH'} | "
                    f"{_fmt_ms(r['median_ms'])} | {_fmt_ms(r['p95_ms'])} | {_fmt_ms(r['p99_ms'])} | "
                    f"{_fmt_ms(r['max_ms'])} | {r['cv_pct']:.1f}% | {_fmt_speedup(r['speedup'])} | "
                    f"{_fmt_us(ph.get('compute_us'))} | {_fmt_us(ph.get('queue_wait_us'))} | "
                    f"{_fmt_us(ph.get('lock_us'))} | {_fmt_us(ph.get('barrier_us'))} | "
                    f"{_fmt_us(ph.get('serial_commit_us'))} | {bneck} |"
                )
            lines.append("")
    else:
        lines.extend(["- 未找到可用的压测单元格。", ""])

    # Evidence index & unverified items
    lines.extend([
        f"## {6 + sec_offset}. 原始证据索引（`{out_dir.as_posix()}`）",
        "",
        f"- 空间索引对照原始 JSON：`{(out_dir / 'spatial_compare.json').as_posix()}`",
    ])
    for sf in scaling_files:
        md_sib = sf.with_suffix(".md")
        lines.append(f"- 扩展压测原始数据：`{sf.as_posix()}` / `{md_sib.as_posix()}`")
    lines.extend([
        "",
        f"## {7 + sec_offset}. 已知限制与未测项",
        "",
        "- **长期持久化压测（N2）、客户端 10,000 帧 Vulkan 基准（N3）、多人并发压测（N4）、完整容量矩阵（N5）**：均未测。",
        "- **原版 DST 玩法与逻辑一致性**：未测（本报告仅覆盖 N1 原生引擎并行调度与空间索引基准）。",
        "",
    ])

    return "\n".join(lines)


def _write_mock_bench_launcher(td: Path, mock_py: Path) -> Path:
    """Create an executable shim invoking `mock_py` so `bench_harness.py` can spawn it."""
    if os.name == "nt":
        shim = td / "mock_bench.cmd"
        shim.write_text(f'@echo off\r\n"{sys.executable}" "{mock_py}" %*\r\n', encoding="utf-8")
        return shim
    shim = td / "mock_bench.sh"
    shim.write_text(f'#!/usr/bin/env sh\nexec "{sys.executable}" "{mock_py}" "$@"\n', encoding="utf-8")
    shim.chmod(shim.stat().st_mode | stat.S_IXUSR)
    return shim


def _make_sample_spatial_envelope(
    scenarios: Sequence[str] = ("sparse", "dense_zone", "cross_zone_motion"),
    entities_list: Sequence[int] = (20000, 70000),
    flat_ok: bool = True,
    hash_ok: bool = True,
    break_pair: Optional[Tuple[str, int]] = None,
) -> Dict[str, Any]:
    results: List[Dict[str, Any]] = []
    for sc in scenarios:
        for ent in entities_list:
            f_ok = flat_ok
            h_ok = hash_ok
            if break_pair == (sc, ent):
                f_ok = False
            flat_tot = 2200 if ent == 20000 else 8100
            hash_tot = 6400 if ent == 20000 else 25800
            results.append({
                "scenario": sc,
                "entities": ent,
                "queries": 2000,
                "parity_queries_checked": 256,
                "flat_matches_naive": f_ok,
                "hash_matches_naive": h_ok,
                "flat_rebuild_us": 400 if ent == 20000 else 1500,
                "flat_query_us": 1800 if ent == 20000 else 6600,
                "flat_total_us": flat_tot,
                "hash_rebuild_us": 1900 if ent == 20000 else 7200,
                "hash_query_us": 4500 if ent == 20000 else 18600,
                "hash_total_us": hash_tot,
                "winner": "flat" if flat_tot <= hash_tot else "hash",
            })
    return {
        "tool": "n1_report_gen.py",
        "kind": "spatial_compare_suite",
        "seed": 1337,
        "queries": 2000,
        "bench_bin_sha256": "0" * 64,
        "results": results,
    }


def _make_sample_scaling_report(
    entities: int,
    scenario_medians: Dict[str, Dict[int, Tuple[float, float]]],
    digest_override: Optional[Tuple[str, int, str]] = None,
    digest_ok_override: Optional[Tuple[str, int, bool]] = None,
    ticks: int = 30,
) -> Dict[str, Any]:
    """Build synthetic `bench_harness.py` JSON report.

    `scenario_medians[scenario][threads] = (median_ms, p99_ms)`
    """
    cells: List[Dict[str, Any]] = []
    threads_all = sorted({t for m in scenario_medians.values() for t in m.keys()})
    for sc, t_map in scenario_medians.items():
        base_med = t_map[1][0]
        thread_results: Dict[str, Any] = {}
        for t in sorted(t_map.keys()):
            med_ms, p99_ms = t_map[t]
            dig = "aaaa1111bbbb2222cccc3333dddd4444"
            if digest_override == (sc, t, digest_override[2] if digest_override else ""):
                dig = digest_override[2]
            d_ok = True
            if digest_ok_override and digest_ok_override[:2] == (sc, t):
                d_ok = digest_ok_override[2]
            samples = [med_ms * 0.98, med_ms, med_ms, med_ms * 1.02, p99_ms]
            thread_results[str(t)] = {
                "threads": t,
                "raw_samples_ms": samples,
                "stats": {
                    "n": len(samples),
                    "min_ms": min(samples),
                    "median_ms": med_ms,
                    "mean_ms": sum(samples) / len(samples),
                    "p95_ms": p99_ms * 0.99,
                    "p99_ms": p99_ms,
                    "max_ms": max(samples),
                    "cv_pct": 2.5,
                },
                "digest_ok": d_ok,
                "world_digest": dig,
                "slowest_round": 4,
                "slowest_tick_phases": {
                    "compute_us": int(med_ms * 25.0),
                    "queue_wait_us": 5,
                    "lock_us": 0,
                    "barrier_us": int(t * 15),
                    "serial_commit_us": int(med_ms * 4.0),
                },
                "speedup_vs_baseline": base_med / med_ms if med_ms > 0 else 1.0,
            }
        fastest_t = min(t_map.keys(), key=lambda tt: t_map[tt][0])
        cells.append({
            "scenario": sc,
            "entities": entities,
            "ticks": ticks,
            "seed": 1337,
            "baseline_threads": 1,
            "execution_order": [threads_all],
            "thread_results": thread_results,
            "fastest_config": {
                "threads": fastest_t,
                "median_ms": t_map[fastest_t][0],
                "speedup_vs_baseline": base_med / t_map[fastest_t][0],
            },
            "default_config": {
                "threads": 1,
                "median_ms": base_med,
                "speedup_vs_baseline": 1.0,
            },
        })
    return {
        "tool": "bench_harness.py",
        "overall": "PASS",
        "host": {
            "os": "Windows-10-Test",
            "machine": "AMD64",
            "cpu_name": "Mock CPU 20T",
            "logical_cores": 20,
            "ram_gb": 32.0,
            "python_version": platform.python_version(),
            "timestamp_utc": "2026-12-25T15:00:00+00:00",
            "bench_bin": "mock_bench.exe",
            "bench_bin_sha256": "1" * 64,
        },
        "config": {
            "threads": threads_all,
            "entities": [entities],
            "scenarios": list(scenario_medians.keys()),
            "rounds": 5,
            "warmup": 1,
            "ticks": ticks,
            "seed": 1337,
        },
        "digest_mismatches": [],
        "cells": cells,
    }


def run_self_test() -> int:
    print("[self-test] Running n1_report_gen.py verification suite...")
    failures: List[str] = []

    def check(name: str, ok: bool, detail: str = "") -> None:
        if ok:
            print(f"  PASS: {name}")
        else:
            msg = f"  FAIL: {name}" + (f" ({detail})" if detail else "")
            print(msg)
            failures.append(msg)

    # 1. Pure helper checks
    tmap = _parse_ticks_map("20000:40,70000:20,200000:10")
    check("ticks_map_parse", tmap == {20000: 40, 70000: 20, 200000: 10}, str(tmap))

    harness_path = Path(__file__).resolve().parent / "bench_harness.py"
    check("bench_harness_exists", harness_path.is_file(), str(harness_path))

    with tempfile.TemporaryDirectory(prefix="n1_report_gen_test_") as td_str:
        td = Path(td_str)

        # 2. Positive case (--from-json CLI): 4.2x speedup + rising p99 at 20T -> PASS + smaller cap
        pos_dir = td / "pos_json"
        pos_dir.mkdir()
        pos_md = td / "pos_N1_REPORT.md"
        (pos_dir / "spatial_compare.json").write_text(
            json.dumps(_make_sample_spatial_envelope(), indent=2), encoding="utf-8"
        )
        pos_curve_20k = {
            "dense_zone": {
                1: (100.8, 102.0),
                2: (56.0, 58.0),
                4: (33.6, 35.0),
                8: (24.0, 25.0),    # 4.20x fastest & p99-opt
                12: (24.5, 29.0),
                16: (25.0, 34.0),
                20: (26.0, 48.0),   # p99 regresses sharply
            },
            "sparse": {
                1: (40.0, 41.0),
                2: (23.0, 24.0),
                4: (14.0, 15.0),
                8: (10.5, 11.2),
                12: (10.8, 13.0),
                16: (11.2, 16.0),
                20: (12.0, 22.0),
            },
        }
        pos_curve_70k = {
            "dense_zone": {
                1: (420.0, 430.0),
                2: (230.0, 238.0),
                4: (132.0, 138.0),
                8: (100.0, 104.0),  # 4.20x fastest & p99-opt
                12: (101.0, 118.0),
                16: (104.0, 136.0),
                20: (108.0, 185.0),
            }
        }
        (pos_dir / "n1_scaling_20000.json").write_text(
            json.dumps(_make_sample_scaling_report(20000, pos_curve_20k, ticks=40), indent=2),
            encoding="utf-8",
        )
        (pos_dir / "n1_scaling_70000.json").write_text(
            json.dumps(_make_sample_scaling_report(70000, pos_curve_70k, ticks=20), indent=2),
            encoding="utf-8",
        )
        rc_pos = main([
            "--from-json", str(pos_dir),
            "--out-report", str(pos_md),
            "--round", "3",
        ])
        pos_text = pos_md.read_text(encoding="utf-8") if pos_md.is_file() else ""
        check("pos_from_json_exit_zero", rc_pos == 0, f"rc={rc_pos}")
        check("pos_report_header_round", pos_text.startswith("Round 3 | "), pos_text[:40])
        check("pos_report_pass_and_unverified", "通过（PASS）" in pos_text and "未测（NOT VERIFIED）" in pos_text)
        check("pos_report_speedup_4_20x", "4.20x" in pos_text)
        check("pos_report_p99_warning_and_cap", "20T" in pos_text and "P99-UP" in pos_text and "**8T**" in pos_text and "推荐默认线程上限**：`8T`" in pos_text)
        # Ensure fenced ASCII chart is pure ASCII
        chart_blocks = re.findall(r"```text\n(.*?)\n```", pos_text, flags=re.S)
        check("pos_ascii_chart_pure_ascii", len(chart_blocks) >= 3 and all(all(ord(ch) < 128 for ch in blk) for blk in chart_blocks))

        # 3. Negative case 1: spatial parity mismatch -> FAIL (non-zero exit)
        neg1_dir = td / "neg1_spatial"
        neg1_dir.mkdir()
        neg1_md = td / "neg1.md"
        (neg1_dir / "spatial_compare.json").write_text(
            json.dumps(_make_sample_spatial_envelope(break_pair=("dense_zone", 20000)), indent=2),
            encoding="utf-8",
        )
        (neg1_dir / "n1_scaling_20000.json").write_text(
            json.dumps(_make_sample_scaling_report(20000, pos_curve_20k), indent=2), encoding="utf-8"
        )
        (neg1_dir / "n1_scaling_70000.json").write_text(
            json.dumps(_make_sample_scaling_report(70000, pos_curve_70k), indent=2), encoding="utf-8"
        )
        rc_neg1 = main(["--from-json", str(neg1_dir), "--out-report", str(neg1_md)])
        neg1_text = neg1_md.read_text(encoding="utf-8")
        check("neg1_spatial_mismatch_fails", rc_neg1 != 0 and "失败（FAIL）" in neg1_text and "flat_matches_naive=False" in neg1_text)

        # 4. Negative case 2: cross-thread digest mismatch (even if digest_ok flag is not False!) -> FAIL
        neg2_dir = td / "neg2_digest"
        neg2_dir.mkdir()
        neg2_md = td / "neg2.md"
        (neg2_dir / "spatial_compare.json").write_text(
            json.dumps(_make_sample_spatial_envelope(), indent=2), encoding="utf-8"
        )
        (neg2_dir / "n1_scaling_20000.json").write_text(
            json.dumps(
                _make_sample_scaling_report(
                    20000, pos_curve_20k, digest_override=("dense_zone", 8, "deadbeef00000000deadbeef00000000")
                ),
                indent=2,
            ),
            encoding="utf-8",
        )
        (neg2_dir / "n1_scaling_70000.json").write_text(
            json.dumps(_make_sample_scaling_report(70000, pos_curve_70k), indent=2), encoding="utf-8"
        )
        rc_neg2 = main(["--from-json", str(neg2_dir), "--out-report", str(neg2_md)])
        neg2_text = neg2_md.read_text(encoding="utf-8")
        check("neg2_digest_mismatch_fails", rc_neg2 != 0 and "失败（FAIL）" in neg2_text and "digest mismatch" in neg2_text.lower())

        # 5. Negative case 3: zero repeatable speedup (<= 1.0x) on dense_zone -> FAIL
        neg3_dir = td / "neg3_nospeedup"
        neg3_dir.mkdir()
        neg3_md = td / "neg3.md"
        (neg3_dir / "spatial_compare.json").write_text(
            json.dumps(_make_sample_spatial_envelope(), indent=2), encoding="utf-8"
        )
        flat_curve = {
            "dense_zone": {
                1: (100.0, 102.0),
                2: (101.0, 104.0),
                4: (103.0, 108.0),
                8: (105.0, 112.0),
            }
        }
        (neg3_dir / "n1_scaling_20000.json").write_text(
            json.dumps(_make_sample_scaling_report(20000, flat_curve), indent=2), encoding="utf-8"
        )
        (neg3_dir / "n1_scaling_70000.json").write_text(
            json.dumps(_make_sample_scaling_report(70000, flat_curve), indent=2), encoding="utf-8"
        )
        rc_neg3 = main(["--from-json", str(neg3_dir), "--out-report", str(neg3_md)])
        neg3_text = neg3_md.read_text(encoding="utf-8")
        check("neg3_zero_speedup_fails", rc_neg3 != 0 and "失败（FAIL）" in neg3_text and "dense_zone" in neg3_text and "<= 1.05x" in neg3_text)

        # 6. Negative case 4: borderline 1.04x on 70k dense_zone (even though 20k passes) -> FAIL
        neg4_dir = td / "neg4_borderline"
        neg4_dir.mkdir()
        neg4_md = td / "neg4.md"
        (neg4_dir / "spatial_compare.json").write_text(
            json.dumps(_make_sample_spatial_envelope(), indent=2), encoding="utf-8"
        )
        (neg4_dir / "n1_scaling_20000.json").write_text(
            json.dumps(_make_sample_scaling_report(20000, pos_curve_20k), indent=2), encoding="utf-8"
        )
        border_curve_70k = {
            "dense_zone": {
                1: (104.0, 106.0),
                4: (100.0, 104.0),  # 1.04x <= 1.05x
                8: (102.0, 110.0),
            }
        }
        (neg4_dir / "n1_scaling_70000.json").write_text(
            json.dumps(_make_sample_scaling_report(70000, border_curve_70k), indent=2), encoding="utf-8"
        )
        rc_neg4 = main(["--from-json", str(neg4_dir), "--out-report", str(neg4_md)])
        check("neg4_borderline_1_04x_fails", rc_neg4 != 0)

        # 7. Negative case 5: missing spatial_compare.json -> FAIL
        neg5_dir = td / "neg5_missing_spatial"
        neg5_dir.mkdir()
        neg5_md = td / "neg5.md"
        (neg5_dir / "n1_scaling_20000.json").write_text(
            json.dumps(_make_sample_scaling_report(20000, pos_curve_20k), indent=2), encoding="utf-8"
        )
        rc_neg5 = main(["--from-json", str(neg5_dir), "--out-report", str(neg5_md)])
        check("neg5_missing_spatial_fails", rc_neg5 != 0)

        # 8. Mock-binary end-to-end orchestration (Step A + Step B via bench_harness.py + Step C)
        mock_script = r'''
import argparse, json, os
ap = argparse.ArgumentParser()
ap.add_argument("--spatial-compare", action="store_true")
ap.add_argument("--scenario", required=True)
ap.add_argument("--entities", type=int, required=True)
ap.add_argument("--queries", type=int, default=2000)
ap.add_argument("--threads", type=int, default=1)
ap.add_argument("--ticks", type=int, default=10)
ap.add_argument("--seed", type=int, default=1337)
ap.add_argument("--json", action="store_true")
ap.add_argument("--trace-digests", action="store_true")
args = ap.parse_args()
if args.spatial_compare:
    bad = os.environ.get("MOCK_BREAK_SPATIAL") == "1"
    out = {
        "scenario": args.scenario,
        "entities": args.entities,
        "queries": args.queries,
        "parity_queries_checked": 256,
        "flat_matches_naive": not bad,
        "hash_matches_naive": True,
        "flat_rebuild_us": 300,
        "flat_query_us": 1200,
        "flat_total_us": 1500,
        "hash_rebuild_us": 1400,
        "hash_query_us": 3600,
        "hash_total_us": 5000,
        "winner": "flat",
    }
else:
    base = 120.0 if args.entities >= 70000 else 60.0
    factor = {1: 1.0, 2: 1.8, 4: 3.1, 8: 4.2, 20: 3.8}.get(args.threads, 1.0)
    ms = base / factor
    if args.threads == 20:
        ms = base / 3.2
    out = {
        "total_ms": ms,
        "world_digest": "cafebabe111122223333444455556666",
        "active_entities": args.entities,
        "visible_entities": min(args.entities, 4000),
        "query_count": args.entities * args.ticks,
        "candidate_pairs": args.entities * args.ticks * 4,
        "event_count": 42,
        "slowest_tick_phases": {
            "compute_us": int(ms * 30.0),
            "queue_wait_us": 10,
            "lock_us": 0,
            "barrier_us": args.threads * 20,
            "serial_commit_us": int(ms * 5.0),
        },
    }
print(json.dumps(out))
'''
        mock_py = td / "mock_opendst_bench.py"
        mock_py.write_text(mock_script, encoding="utf-8")
        mock_bin = _write_mock_bench_launcher(td, mock_py)

        e2e_out = td / "e2e_out"
        e2e_md = td / "e2e_N1_REPORT.md"
        rc_e2e = main([
            "--bench-bin", str(mock_bin),
            "--spatial-scenarios", "sparse,dense_zone",
            "--spatial-entities", "20000,70000",
            "--spatial-queries", "200",
            "--threads", "1,2,4,8,20",
            "--entities", "20000,70000",
            "--scenarios", "dense_zone",
            "--rounds", "2",
            "--warmup", "0",
            "--ticks-map", "20000:12,70000:6",
            "--out-dir", str(e2e_out),
            "--out-report", str(e2e_md),
            "--round", "1",
        ])
        e2e_text = e2e_md.read_text(encoding="utf-8") if e2e_md.is_file() else ""
        check(
            "e2e_mock_pass",
            rc_e2e == 0
            and (e2e_out / "spatial_compare.json").is_file()
            and (e2e_out / "n1_scaling_20000.json").is_file()
            and (e2e_out / "n1_scaling_70000.json").is_file()
            and "通过（PASS）" in e2e_text
            and "4.20x" in e2e_text,
            f"rc={rc_e2e}",
        )
        sc_20k = json.loads((e2e_out / "n1_scaling_20000.json").read_text(encoding="utf-8"))
        sc_70k = json.loads((e2e_out / "n1_scaling_70000.json").read_text(encoding="utf-8"))
        check(
            "e2e_ticks_map_applied",
            sc_20k["config"]["ticks"] == 12 and sc_70k["config"]["ticks"] == 6,
            f"20k={sc_20k['config']['ticks']}, 70k={sc_70k['config']['ticks']}",
        )

        # 9. Mock-binary negative spatial parity via subprocess
        e2e_bad_out = td / "e2e_bad_out"
        e2e_bad_md = td / "e2e_bad.md"
        old_env = os.environ.get("MOCK_BREAK_SPATIAL")
        os.environ["MOCK_BREAK_SPATIAL"] = "1"
        try:
            rc_e2e_bad = main([
                "--bench-bin", str(mock_bin),
                "--spatial-scenarios", "dense_zone",
                "--spatial-entities", "20000",
                "--spatial-queries", "100",
                "--threads", "1,4",
                "--entities", "20000",
                "--scenarios", "dense_zone",
                "--rounds", "1",
                "--warmup", "0",
                "--ticks", "5",
                "--out-dir", str(e2e_bad_out),
                "--out-report", str(e2e_bad_md),
            ])
        finally:
            if old_env is None:
                os.environ.pop("MOCK_BREAK_SPATIAL", None)
            else:
                os.environ["MOCK_BREAK_SPATIAL"] = old_env
        e2e_bad_text = e2e_bad_md.read_text(encoding="utf-8") if e2e_bad_md.is_file() else ""
        check(
            "e2e_mock_spatial_mismatch_fails",
            rc_e2e_bad != 0
            and (e2e_bad_out / "spatial_compare.json").is_file()
            and "失败（FAIL）" in e2e_bad_text,
            f"rc={rc_e2e_bad}",
        )

    if failures:
        print(f"[self-test] FAILED ({len(failures)} failures)")
        return 1
    print("[self-test] ALL CHECKS PASSED (16/16)")
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="OpenDST v0.4 N1 benchmark orchestrator and Markdown report generator"
    )
    parser.add_argument(
        "--bench-bin",
        type=Path,
        default=Path("target/release/opendst-bench.exe"),
        help="Path to opendst-bench binary",
    )
    parser.add_argument(
        "--spatial-scenarios",
        type=str,
        default="sparse,dense_zone,cross_zone_motion",
        help="Comma-separated scenarios for --spatial-compare",
    )
    parser.add_argument(
        "--spatial-entities",
        type=str,
        default="20000,70000",
        help="Comma-separated entity counts for --spatial-compare",
    )
    parser.add_argument(
        "--spatial-queries",
        type=int,
        default=2000,
        help="Query count per --spatial-compare run",
    )
    parser.add_argument(
        "--threads",
        type=str,
        default="1,2,4,8,12,16,20",
        help="Comma-separated worker thread counts",
    )
    parser.add_argument(
        "--entities",
        type=str,
        default="20000,70000,200000",
        help="Comma-separated entity tiers for scaling suite",
    )
    parser.add_argument(
        "--scenarios",
        type=str,
        default="sparse,dense_zone,cross_zone_motion",
        help="Comma-separated scenarios for scaling suite",
    )
    parser.add_argument(
        "--rounds",
        type=int,
        default=5,
        help="Interleaved rounds per cell after warmup",
    )
    parser.add_argument(
        "--warmup",
        type=int,
        default=1,
        help="Warmup runs per config (excluded from stats)",
    )
    parser.add_argument(
        "--ticks",
        type=int,
        default=30,
        help="Default ticks per run when tier not in --ticks-map",
    )
    parser.add_argument(
        "--ticks-map",
        type=str,
        default=None,
        help="Optional per-tier tick overrides, e.g. 20000:40,70000:20,200000:10",
    )
    parser.add_argument(
        "--seed",
        type=int,
        default=1337,
        help="Fixed deterministic seed",
    )
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=Path("docs/bench/n1"),
        help="Directory for raw JSON and per-tier Markdown evidence",
    )
    parser.add_argument(
        "--out-report",
        type=Path,
        default=Path("docs/N1_REPORT.md"),
        help="Output path for generated N1 Markdown report",
    )
    parser.add_argument(
        "--round",
        type=int,
        default=1,
        help="Report round number for v0.4 §8 header",
    )
    parser.add_argument(
        "--from-json",
        type=Path,
        default=None,
        help="Regenerate N1_REPORT.md purely from existing raw JSON files in this directory",
    )
    parser.add_argument(
        "--harness-path",
        type=Path,
        default=Path(__file__).resolve().parent / "bench_harness.py",
        help="Path to tools/bench_harness.py",
    )
    parser.add_argument(
        "--speedup-threshold",
        type=float,
        default=DEFAULT_SPEEDUP_MIN_EXCLUSIVE,
        help="Exclusive minimum repeatable speedup required on dense_zone (default: 1.05)",
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Run deterministic positive, negative, and mock end-to-end self-tests",
    )
    return parser


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    extra_errors: List[str] = []
    if args.from_json is not None:
        raw_dir = args.from_json
        spatial_envelope, scaling_reports = load_raw_json_dir(raw_dir)
    else:
        bench_bin = args.bench_bin
        if not bench_bin.is_file():
            print(f"ERROR: Valid --bench-bin not found: {bench_bin}", file=sys.stderr)
            return 2
        if not args.harness_path.is_file():
            print(f"ERROR: bench_harness.py not found: {args.harness_path}", file=sys.stderr)
            return 2
        spatial_scenarios = _parse_str_list(args.spatial_scenarios)
        spatial_entities = _parse_int_list(args.spatial_entities)
        threads = _parse_int_list(args.threads)
        entities_list = _parse_int_list(args.entities)
        scenarios = _parse_str_list(args.scenarios)
        ticks_map = _parse_ticks_map(args.ticks_map)

        raw_dir = args.out_dir
        raw_dir.mkdir(parents=True, exist_ok=True)

        spatial_envelope, sp_errors = run_spatial_compare_suite(
            bench_bin=bench_bin,
            scenarios=spatial_scenarios,
            entities_list=spatial_entities,
            queries=args.spatial_queries,
            seed=args.seed,
            out_dir=raw_dir,
        )
        extra_errors.extend(sp_errors)

        scaling_reports, sc_errors = run_scaling_suite(
            bench_bin=bench_bin,
            harness_path=args.harness_path,
            threads=threads,
            entities_list=entities_list,
            scenarios=scenarios,
            rounds=args.rounds,
            warmup=args.warmup,
            default_ticks=args.ticks,
            ticks_map=ticks_map,
            seed=args.seed,
            out_dir=raw_dir,
        )
        extra_errors.extend(sc_errors)

    analysis = analyze_n1_evidence(
        spatial_envelope=spatial_envelope,
        scaling_reports=scaling_reports,
        speedup_min_exclusive=args.speedup_threshold,
        extra_errors=extra_errors,
    )
    report_md = render_n1_report(
        analysis=analysis,
        round_num=args.round,
        out_dir=raw_dir,
        scaling_files=[p for p, _ in scaling_reports],
    )
    args.out_report.parent.mkdir(parents=True, exist_ok=True)
    args.out_report.write_text(report_md, encoding="utf-8")

    print(
        f"N1 Report Generator: {analysis['overall']} "
        f"(spatial={'PASS' if analysis['spatial_parity_ok'] else 'FAIL'}, "
        f"digest={'PASS' if analysis['digest_ok'] else 'FAIL'}, "
        f"dense_zone_speedup={'PASS' if analysis['dense_zone_speedup_ok'] else 'FAIL'}, "
        f"cells={len(analysis['cells'])}, report={args.out_report})"
    )
    if analysis["failure_reasons"]:
        for reason in analysis["failure_reasons"]:
            print(f"  FAIL: {reason}", file=sys.stderr)
    return 0 if analysis["overall"] == "PASS" else 1


if __name__ == "__main__":
    raise SystemExit(main())
