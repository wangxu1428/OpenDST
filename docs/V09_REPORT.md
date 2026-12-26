Round 2 | 2026-12-26 05:10

# OpenDST v0.9 Report — Dual-Shard Caves Migration, Survival & Scale

- **E2E Verdict**: **PASS**
- **Failed Gates**: `none`
- **Oracle Cave Constants**: matched `72` / min `33` (ok=`True`)
- **Cave GROUND Tiles**: checked `7` (ok=`True`)
- **Zero Item Duplication**: ok=`True`, duplicate_uids=`0`, max_simultaneous_shards=`1`
- **Dual-Shard Digest Parity**: Master match=`True`, Caves match=`True`
- **Preview Sheet**: `C:\Users\Administrator\.gemini\antigravity\scratch\opendst\docs\screenshots\opendst_v09_preview.png` (`1443491` bytes, renderer=`pillow`)

## 1. Gate Summary

| Gate | Status |
|---|---|
| `client_play_ok` | **PASS** |
| `client_reconnect_ok` | **PASS** |
| `save_dir_master_ok` | **PASS** |
| `save_dir_caves_ok` | **PASS** |
| `dual_shard_milestones` | **PASS** |
| `zero_item_duplication` | **PASS** |
| `dual_shard_restart_parity` | **PASS** |
| `oracle_tuning_matched` | **PASS** |
| `cave_tiles_matched` | **PASS** |
| `screenshots_valid_6` | **PASS** |
| `screenshots_distinct_6` | **PASS** |
| `preview_under_2mib` | **PASS** |
| `perf_matrix_valid` | **PASS** |

## 2. Scale Re-Audit Status (v0.4 §6/§7)

- Environment Class: `windows_local` (kept strictly separate from other OS classes)
- Full Production Path: `True`
- Highest Passing Tier: `70000` | First Failing Tier: `200000`
- `70,000 dense_zone`: status=`PASS`, p99=`30.277ms`
- **SHORT WINDOW WARNING: measured 2.0s vs 1800.0s target**

## 3. Honest Parity Ledger

| Subsystem | Status | Scope / Note |
|---|---|---|
| `caves_and_shards` | `已测(v0.9子集)` | Live `Master` <-> `Caves` migration, lantern/lightbulb/bat/quake, cold restart |
| `ruins_reset_and_ancient_boss` | `未测` | Ancient Fuelweaver, ruins reset loop, nightmare cycle |
| `ocean_and_sailing` | `未测` | Boats, waves, sea stacks, lunar island, water physics |
| `worldgen_full_caves` | `未测` | Full multi-biome cave/ruins task-set generation beyond v09_caves_under |
| `full_creature_roster_and_skins` | `未测` | Complete DST creature roster, boss brains, skins & cosmetics |
| `workshop_sidecar_isolation` | `未测` | External mod compatibility sidecar (Stage 7 v1.1) |

## 4. Separate Cloud Linux (A100 Node 12 vCPU) Scale Matrix & Cross-OS Bit-Exact Parity

Per v0.4 §6/§7, Cloud Linux (`docs/bench/v09_scale_linux_a100.json`) is reported **strictly separately** from Local Windows (`docs/bench/v09_scale_windows.json`):

- **Binary**: `opendst-server-v09-r2-musl` & `opendst-bench-v09-musl` (`ELF 64-bit LSB pie executable, static-pie linked`, `ldd: statically linked`, zero Lua).
- **Server Linux Live Checks**: `--check-boot` exit `0`, `--soak-ticks 300` exit `0` (`miss_pct=0.0000`, `slowest=master(0.185ms)`), `--net-verify` loopback/dedicated exit `0` (`p99=11–14us`, `dup=0`, `reconnect_converged=true`).
- **Cloud Linux 12 vCPU Thread Scaling (`20k dense_zone`, 60 ticks, `SHORT WINDOW WARNING: 2.0s < 1800s`)**: `1T 58.77ms -> 2T 32.35ms -> 4T 17.90ms -> 8T 12.63ms -> 12T 12.11ms` (`0%` miss at 4T–12T), all 5 thread counts bit-exact digest `0d7326a72160578cc7462caa7eb4f430`.
- **Cloud Linux 12 vCPU Capacity Matrix (60 ticks, `33.333ms` budget)**:
  - `20k` sparse / cross / dense: **PASS** p99 `4.89 / 7.68 / 12.44 ms` (`0%` miss; N5 baseline `dense_zone` was `666.59 ms` FAIL -> **53.6× speedup**).
  - `70k` sparse / cross: **PASS** p99 `16.44 / 25.10 ms` (`0%` miss); `70k dense_zone` 60-tick cold cluster: **FAIL** p99 `83.38 ms` (steady-state 300-tick avg `23.74 ms`); `200k` CPU: **FAIL** (`48.45 / 81.10 / 554.94 ms`; separate A100-SXM4-80GB CUDA prototype: `29.67 ms` p99 w/ D2H).
- **Windows vs Cloud Linux Bit-Exact Cross-OS Parity**: **`9/9` cells MATCH BIT-FOR-BIT** across `20k / 70k / 200k × {sparse, cross_zone_motion, dense_zone}`!

## 5. Verification & Dual Zero-Context Blind Review Ledger

- **Workspace Release Tests**: `261/261 PASS`, `0` warnings (`tools/cargo_run.ps1 test --workspace --release`).
- **N0 Isolation Audit**: `5/5 PASS` (`10` Cargo.toml, `301` Cargo.lock packages, `3` Win PE + `2` Linux static `musl` ELF clean).
- **Backward Regression**: `v08 R4` (`9/9`), `v07 R6` (`10/10`), `v06 R8` (`9/9`), `v05 R11` (`8/8`) ALL PASS.
- **Main-Agent Visual Inspection**: Direct high-resolution inspection of `docs/screenshots/opendst_v09_preview.png` (`Round 2 | 2026-12-26 05:10`, `1,443,491` B) confirmed crisp 6-frame progression (`Master` sinkhole -> `Caves` arrival w/ identical item hash `C2D2AAFO` -> `Lantern 465s [LIT]` pool -> `Quake Q:1 DRP:8` + bats -> `Master EP:2 PEER: SAVED V7 OK` -> `RECONNECTED - DUAL-SHARD SCHEMA V7 VERIFIED`).
- **Zero-Context Blind Review R1 + R2**:
  - R1 (Neon XHigh): 4 P1 (atomic `PendingOut` lock, pure-Rust HMAC-SHA256 + 128-seq anti-replay + OS entropy + pinned IPC addr, WAL reload & dual-shard `WalReconcileQuery` recovery, post-`CommittedOut` rollback guard) + 5 P2 + 1 P3 all fixed with 7 regression tests.
  - R2 (Helium XHigh): **VERDICT: APPROVED (0 P0/P1 BLOCKERs)**; 2 non-blocking P2 + 1 P3 tracked for Stage 6 polish (`Caves` non-loopback unspecified bind, source timeout `TransferRollback` + `staging_inbound` TTL, bounded multi-ID `PeerSaveRequest` map).
