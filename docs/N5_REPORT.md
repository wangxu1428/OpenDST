Round 1 | 2026-12-25 17:16

# OpenDST v0.4 N5 Report -- Capacity Matrix, Clean Rebuild & Handover

- **N5 Engine Verdict**: **PASS**
- **Highest Passing Tier (local Windows)**: `20000`
- **First Failing Tier (local Windows)**: `70000`
- **Full Matrix Passed**: `False`
- **Sustain Window Note**: SHORT WINDOW WARNING: measured 10.0s vs 30-min (1800.0s) reference target -- NOT a full 30-min soak.
- **Vanilla Gameplay Parity**: **未测** (NOT VERIFIED -- N5 closes engineering verification only)

## 1. Local Windows Capacity Matrix (i7-12700KF / RTX 4060 -- Separate Section)

- Host: `{"os": "Windows 10", "machine": "AMD64", "cpu": "Intel Core i7-12700KF (20 logical threads)", "gpu": "NVIDIA GeForce RTX 4060 8GB (Vulkan)", "cpu_count": 20}`

| Entities | Scenario | Status | Deadline Miss (%) | Tick p99 (ms) | Notes |
|---|---|---|---|---|---|
| 20000 | `sparse` | **PASS** | 0.0 | 3.045 | - |
| 20000 | `dense_zone` | **PASS** | 0.3333 | 29.176 | - |
| 20000 | `cross_zone_motion` | **PASS** | 0.0 | 3.843 | - |
| 70000 | `sparse` | **PASS** | 0.0 | 8.819 | - |
| 70000 | `dense_zone` | **FAIL** | 24.3333 | 321.079 | deadline_miss_rate_pct=24.3333 (req < 1.0) |
| 70000 | `cross_zone_motion` | **PASS** | 0.0 | 19.417 | - |
| 200000 | `sparse` | **PASS** | 0.0 | 25.221 | - |
| 200000 | `dense_zone` | **FAIL** | 61.0 | 2506.944 | deadline_miss_rate_pct=61.0 (req < 1.0) |
| 200000 | `cross_zone_motion` | **FAIL** | 80.3333 | 108.261 | deadline_miss_rate_pct=80.3333 (req < 1.0) |

## 2. Headless Zero-GPU Linux Cloud Verification (Strictly Separate -- Do Not Mix)

- Host: `{"os": "Linux 6.6.159+", "machine": "x86_64", "cpu": "Intel(R) Xeon(R) CPU @ 2.20GHz", "cpu_count": 2, "gpu": "none", "display_env": null, "has_nvidia_smi": false}`
- Static ELF Verified: `True`
- Digest Parity Match: `True`
- Cell `20000/sparse`: **PASS** (miss=0.0%, p99=7.409ms)
- Cell `20000/cross_zone_motion`: **FAIL** (miss=1.6667%, p99=31.974ms)
- Cell `20000/dense_zone`: **FAIL** (miss=100.0%, p99=666.588ms)

## 3. Clean Rebuild, Isolation Audit & Schema Migration

| Gate | Status | Detail |
|---|---|---|
| `env_separation` | **PASS** | windows_local and linux_headless_cloud strictly separated |
| `capacity_matrix` | **PASS** | highest_passing=20000, first_failing=70000, sustain_secs=10.0 vs ref=1800.0 |
| `clean_rebuild_and_isolation` | **PASS** | clean_build=True, isolation=5/5 (PASS), tests=111 passed/0 failed, warnings=0 |
| `schema_migration_rollback` | **PASS** | v1->v2, migration_ok=True, rollback_ok=True, digest_match=True |

- Clean rebuild command/ref: `cargo build --workspace --release`
- Schema migration: `v1` -> `v2` (rollback digest `2ec68beef6eb5feca34137e3193c183e`)

## Evidence Index

- Raw JSON: `docs/bench/n5_matrix.json`
- Report: `docs/N5_REPORT.md`
- Handover Index: `docs/Full_Handover.md`
