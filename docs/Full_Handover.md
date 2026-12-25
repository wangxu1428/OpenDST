Round 1 | 2026-12-25 17:16

# OpenDST v0.4 Full Handover Index

- **Overall N5 Verdict**: **PASS**
- **Highest Passing Tier**: `20000` | **First Failing Tier**: `70000`
- **Vanilla Gameplay Parity**: **未测**
- **License**: `LicenseRef-Freeware-Non-Commercial`

## Stage Reports & Raw Evidence

| Stage | Report | Raw JSON | Recorded Status |
|---|---|---|---|
| N0 (Zero-Lua Isolation) | `docs/N0_REPORT.md` | `docs/verify_report_n0.json` | PASS |
| N1 (Single-World Parallel) | `docs/N1_REPORT.md` | `docs/bench/n1/` | PASS |
| N2 (Soak & Persistence) | `docs/N2_REPORT.md` | `docs/bench/n2_soak.json` | PASS |
| N3 (Vulkan Presentation) | `docs/N3_REPORT.md` | `docs/bench/n3_vulkan.json` | PASS |
| N4 (Native Multiplayer) | `docs/N4_REPORT.md` | `docs/bench/n4_net.json` | PASS |
| N5 (Matrix & Handover) | `docs/N5_REPORT.md` | `docs/bench/n5_matrix.json` | PASS |

## Key Artifacts

- Visual Preview: `docs/screenshots/opendst_N3_preview.png` (<= 2 MiB)
- Dependency Graph: `docs/N0_DEPENDENCY_GRAPH.md`
- Migration Record: `docs/N0_MIGRATION_RECORD.md`
- Linux Headless Proof (separate cloud env): `docs/n0_linux_headless_proof.json`

## Known Limits & Unverified Scope

- Vanilla DST gameplay parity: **未测** (engine milestones do NOT imply vanilla rule completion).
- Sustain window comparison: `10.0s` measured vs `1800.0s` (30-min reference).
- First failing capacity tier: `70000` (never omitted from summary).

## Additional Verified Evidence & Engineering Root-Cause Fixes

- **Genuine Clean-from-Source Rebuild**: `docs/bench/build_audit.json` (`clean_requested=true`, `cargo clean` + `111/111` release tests + `0` warnings + Windows & `x86_64-unknown-linux-musl` static ELFs + `5/5` zero-Lua isolation audit).
- **Cloud Headless Zero-GPU Linux Full Suite**: `docs/bench/n5_cloud_linux.json` (`Linux 6.6.159+ x86_64`, Xeon 2.20GHz, 2 vCPU, `gpu=none`, `DISPLAY=null`, `has_nvidia_smi=false`, `ldd: statically linked`, cross-OS bit-exact parity on boot, 20k soak+restart, 5/5 dedicated UDP net-verify, and 10-tick 20k sparse/dense/cross_zone digests; runtime immediately deleted -> `0` active runtimes).
- **Offline Vanilla Oracle Extractor (Dev-Time Only)**: `tools/offline_dst_extractor.py` (gitignored `.cache/dst_oracle/`, zero Steam/Klei assets in repo; 15/15 vanilla gameplay subsystems explicitly marked `unverified`).
- **Root-Cause Fixes Caught During Real N2-N5 Verification**:
  1. `crates/opendst-server/src/main.rs`: Replaced copied client digest & hardcoded `duplicate_commits=0` with independent client-side AOI replica reconstruction from transport-decoded `AoiDeltaFrame` packets + measured `duplicate_commits` + eliminated `burst==1` double-enqueue.
  2. `crates/opendst-sim/src/sim.rs`: Bounded per-tick repulsion impulse (`MAX_STEER_IMPULSE=2.0`) and physical speed (`MAX_SIM_SPEED=120.0`) with regression test `dense_zone_velocity_stays_bounded_without_corner_singularity` eliminating boundary-clamp corner singularity.
  3. `crates/opendst-world/src/spatial.rs` & `crates/opendst-sim/src/sim.rs`: Added zero-allocation `FlatSpatialGrid::visit_radius_counted`, distance-first short-circuit checks, and `PERCEPTION_CHUNK_SIZE=128` load balancing (bit-exact parity preserved with cloud Linux digests, reducing 20k `dense_zone` p99 from `49.84 ms` to `29.18 ms`, `0.33%` miss -> `PASS`).
