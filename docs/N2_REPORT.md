Round 1 | 2026-12-25 16:43

# OpenDST v0.4 N2 Report -- Authoritative Simulation & Crash-Safe Persistence

- **N2 Engine Verdict**: **PASS**
- **Vanilla Gameplay Parity**: **未测** (NOT VERIFIED -- N2 validates engine persistence and soak stability only)
- **Host**: Windows 10 / AMD64 / 20 logical CPUs / Python 3.12.7
- **Config**: ticks=100000, split=50000, threads=4, worlds=2, seed=1337

## 1. Gate Summary

| Check | Status | Detail |
|---|---|---|
| `soak_length` | **PASS** | configured=100000, baseline_executed=100000, required>=100000 |
| `restart_digest_parity` | **PASS** | snapshot_created=True, baseline=c3e47757c6c6954c1bb47cba7b1b71a2, restart=c3e47757c6c6954c1bb47cba7b1b71a2, shards_match=True |
| `corrupt_write_recovery` | **PASS** | corrupted_rejected=True, last_good_preserved=True, pre=ccca6820b21ee3b45143cb048436749d, recovered=ccca6820b21ee3b45143cb048436749d |
| `rss_stability` | **PASS** | start=1.629MB, end=15.492MB, peak=15.492MB, slope=1.3863MB/10k (max=5.0) |
| `deadline_miss_rate` | **PASS** | miss_rate_pct=0.0 (required < 1.0%) |
| `sleep_wake_expiry` | **PASS** | expected=200, expired=200, missed=0 |
| `multi_world_contention` | **PASS** | worlds=2, slowest_world=master, slowest_timeout_ms=0.675, miss_rate_pct=0.0 |

## 2. Digest & Crash-Safe Recovery

| Run | Ticks | World Digest | Elapsed (s) |
|---|---|---|---|
| Uninterrupted Baseline | 100000 | `c3e47757c6c6954c1bb47cba7b1b71a2` | 2.883 |
| Split Part 1 + Part 2 Restart | 50000 + 50000 | `c3e47757c6c6954c1bb47cba7b1b71a2` | 1.446 + 1.425 |
| Corrupt Temp Recovery | - | `ccca6820b21ee3b45143cb048436749d` (pre: `ccca6820b21ee3b45143cb048436749d`) | 0.034 |

- `corrupted_rejected`: `True`
- `last_good_preserved`: `True`

## 3. Process RSS Memory & Contention

| Metric | Value | Threshold |
|---|---|---|
| RSS Start / Mid / End (MB) | 1.629 / 10.355 / 15.492 | finite, > 0 |
| RSS Peak (MB) | 15.492 | >= max(start, end) |
| RSS Slope (MB / 10k ticks) | 1.3863 | <= 5.0 |
| Deadline Miss Rate (%) | 0.0 | < 1.0% |
| Sleep/Wake Expiry | 200 / 200 (missed=0) | missed == 0 |
| Slowest World (multi-world=2) | `master` (0.675 ms, miss=0.0%) | miss < 1.0% |

## Evidence Index

- Raw JSON: `docs/bench/n2_soak.json`
- Report: `docs/N2_REPORT.md`
