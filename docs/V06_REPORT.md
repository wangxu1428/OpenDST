# OpenDST v0.6 Combat, AI, Tech & Cooking E2E Report

> **Round 2 | 2026-12-25 21:46** | Verdict: **PASS**

## 1. Check Matrix

| Check | Result |
|---|---|
| `playthrough_steps_ok` | PASS |
| `v06_milestones_ok` | PASS |
| `charlie_zero_hits_ok` | PASS |
| `save_atomic_and_ack_ok` | PASS |
| `reconnect_client_ok` | PASS |
| `cold_restart_digest_and_state_parity_ok` | PASS |
| `screenshots_6_valid_distinct_ok` | PASS |
| `preview_under_2mib_ok` | PASS |
| `oracle_68_tuning_ok` | PASS |

## 2. v0.6 Gameplay Milestones

| Milestone | Result |
|---|---|
| `mined_rock` | PASS |
| `built_researchlab` | PASS |
| `crafted_and_equipped_spear` | PASS |
| `crafted_and_equipped_armorwood` | PASS |
| `armor_absorbed_hit` | PASS |
| `fought_and_killed_spider` | PASS |
| `built_cookpot` | PASS |
| `cooked_and_ate_meatballs` | PASS |

## 3. Live Playthrough & Cold-Restart Parity

- **Charlie hits**: `0` | **SaveAck**: `True`
- **Pre-save world digest**: `a2be03bcceb7e9ae5cc4855f477f0b88`
- **Post-reconnect world digest**: `a2be03bcceb7e9ae5cc4855f477f0b88` (`match=True`)
- **State fields match**: `True`
- **Screenshots**: `6/6` valid, `6` distinct SHA-256
- **Preview**: `C:\Users\Administrator\.gemini\antigravity\scratch\opendst\docs\screenshots\opendst_v06_preview.png` (`1833258` / `2097152` bytes, method=`pillow_grid_3x2`)

## 4. Oracle 68-Key TUNING Cross-Check

- **Status**: `matched` (matched=`68` / min=`68`, oracle_present=`True`, engine_reported=`True`)

| Key | Engine | Oracle | Status |
|---|---:|---:|---|
| `ARMORGRASS` | `157.5` | `157.5` | PASS |
| `ARMORGRASS_ABSORPTION` | `0.6000000238418579` | `0.6` | PASS |
| `ARMORWOOD` | `315.0` | `315.0` | PASS |
| `ARMORWOOD_ABSORPTION` | `0.800000011920929` | `0.8` | PASS |
| `AXE_DAMAGE` | `27.200000762939453` | `27.200000000000003` | PASS |
| `AXE_USES` | `100.0` | `100.0` | PASS |
| `BASE_COOK_TIME` | `19.99799919128418` | `19.997999999999998` | PASS |
| `CALORIES_MED` | `25.0` | `25.0` | PASS |
| `CALORIES_SMALL` | `12.5` | `12.5` | PASS |
| `CALORIES_TINY` | `9.375` | `9.375` | PASS |
| `CAMPFIRE_FUEL_MAX` | `270.0` | `270.0` | PASS |
| `CAMPFIRE_FUEL_START` | `135.0` | `135.0` | PASS |
| `EVERGREEN_CHOPS_NORMAL` | `10.0` | `10.0` | PASS |
| `EVERGREEN_CHOPS_SMALL` | `5.0` | `5.0` | PASS |
| `EVERGREEN_CHOPS_TALL` | `15.0` | `15.0` | PASS |
| `FIREPIT_FUEL_MAX` | `360.0` | `360.0` | PASS |
| `FIREPIT_FUEL_START` | `180.0` | `180.0` | PASS |
| `HEALING_MED` | `20.0` | `20.0` | PASS |
| `HEALING_SMALL` | `3.0` | `3.0` | PASS |
| `HEALING_TINY` | `1.0` | `1.0` | PASS |
| `HOUND_ATTACK_PERIOD` | `2.0` | `2.0` | PASS |
| `HOUND_DAMAGE` | `20.0` | `20.0` | PASS |
| `HOUND_HEALTH` | `150.0` | `150.0` | PASS |
| `HOUND_SPEED` | `10.0` | `10.0` | PASS |
| `HOUND_TARGET_DIST` | `20.0` | `20.0` | PASS |
| `LARGE_FUEL` | `180.0` | `180.0` | PASS |
| `MED_FUEL` | `45.0` | `45.0` | PASS |
| `PERISH_FAST` | `2880.0` | `2880.0` | PASS |
| `PERISH_MED` | `4800.0` | `4800.0` | PASS |
| `PERISH_ONE_DAY` | `480.0` | `480.0` | PASS |
| `PERISH_SLOW` | `7200.0` | `7200.0` | PASS |
| `PICKAXE_USES` | `33.0` | `33.0` | PASS |
| `PIG_ATTACK_PERIOD` | `3.0` | `3.0` | PASS |
| `PIG_DAMAGE` | `33.0` | `33.0` | PASS |
| `PIG_HEALTH` | `250.0` | `250.0` | PASS |
| `PIG_RUN_SPEED` | `5.0` | `5.0` | PASS |
| `PIG_TARGET_DIST` | `16.0` | `16.0` | PASS |
| `PIG_WALK_SPEED` | `3.0` | `3.0` | PASS |
| `ROCKS_MINE` | `6.0` | `6.0` | PASS |
| `ROCKS_MINE_LOW` | `2.0` | `2.0` | PASS |
| `ROCKS_MINE_MED` | `4.0` | `4.0` | PASS |
| `SANITY_MED` | `15.0` | `15.0` | PASS |
| `SANITY_NIGHT_DARK` | `-0.8333333134651184` | `-0.8333333333333334` | PASS |
| `SANITY_NIGHT_MID` | `-0.0833333358168602` | `-0.08333333333333333` | PASS |
| `SEG_TIME` | `30.0` | `30.0` | PASS |
| `SMALL_FUEL` | `15.0` | `15.0` | PASS |
| `SPEAR_DAMAGE` | `34.0` | `34.0` | PASS |
| `SPEAR_USES` | `150.0` | `150.0` | PASS |
| `SPIDERDEN_REGEN_TIME` | `90.0` | `90.0` | PASS |
| `SPIDERDEN_RELEASE_TIME` | `5.0` | `5.0` | PASS |
| `SPIDER_ATTACK_PERIOD` | `3.0` | `3.0` | PASS |
| `SPIDER_DAMAGE` | `20.0` | `20.0` | PASS |
| `SPIDER_HEALTH` | `100.0` | `100.0` | PASS |
| `SPIDER_INVESTIGATETARGET_DIST` | `6.0` | `6.0` | PASS |
| `SPIDER_RUN_SPEED` | `5.0` | `5.0` | PASS |
| `SPIDER_TARGET_DIST` | `4.0` | `4.0` | PASS |
| `SPIDER_WALK_SPEED` | `3.0` | `3.0` | PASS |
| `STARVE_KILL_TIME` | `120.0` | `120.0` | PASS |
| `TORCH_DAMAGE` | `17.0` | `17.0` | PASS |
| `TORCH_FUEL` | `75.0` | `75.0` | PASS |
| `TOTAL_DAY_TIME` | `480.0` | `480.0` | PASS |
| `UNARMED_DAMAGE` | `10.0` | `10.0` | PASS |
| `WILSON_ATTACK_PERIOD` | `0.4000000059604645` | `0.4` | PASS |
| `WILSON_HEALTH` | `150.0` | `150.0` | PASS |
| `WILSON_HUNGER` | `150.0` | `150.0` | PASS |
| `WILSON_HUNGER_RATE` | `0.15625` | `0.15625` | PASS |
| `WILSON_RUN_SPEED` | `6.0` | `6.0` | PASS |
| `WILSON_SANITY` | `200.0` | `200.0` | PASS |

## 5. Honest Parity Ledger

| Subsystem | Scope | Status |
|---|---|---|
| `day1_survival_loop` | spawn/gather/axe/chop/campfire/firepit/night-light/Charlie-safe | 已测(v0.6子集) |
| `data_driven_tuning_registry` | 68 official Steam DST oracle-checked constants | 已测(v0.6子集) |
| `mining_and_tech_station` | rock mining, Science Machine (researchlab) Tier-1 prototyping | 已测(v0.6子集) |
| `combat_armor_and_mob_ai` | Spear/ArmorWood durability & 80% absorption, deterministic Spider/Pigman/Hound StateGraph | 已测(v0.6子集) |
| `crockpot_cooking_and_roasting` | Cookpot 4-slot recipe engine (Meatballs) & campfire roasting | 已测(v0.6子集) |
| `save_v4_cold_restart_parity` | RequestSave/SaveAck + Schema v4 atomic save + cold restart + reconnect | 已测(v0.6子集) |
| `seasons_and_weather` | Autumn/Winter/Spring/Summer lengths, rain, temperature, freezing/overheating | 未测 |
| `bosses_and_raids` | Seasonal bosses, hound wave schedules, phase attacks | 未测 |
| `farming_and_ranching` | Farm plots, moisture/nutrients, crops, beefalo domestication | 未测 |
| `caves_and_shards` | Live cave gameplay, multi-shard player migration, ruins reset | 未测 |
| `ocean_and_sailing` | Boats, waves, sea stacks, lunar island, water physics | 未测 |
| `worldgen_full` | Full vanilla task/room/setpiece/river/ocean worldgen | 未测 |
| `alchemy_magic_and_advanced_tech` | Alchemy Engine, Shadow Manipulator, Ancient Pseudoscience, Blueprints | 未测 |
| `full_creature_roster_and_skins` | Complete DST creature roster, boss brains, skins & cosmetics | 未测 |

## 6. Cross-OS Linux Static ELF & Dual Blind-Review Ledger

- **Workspace Release Tests**: `149/149 PASS`, `0` warnings (`tools/cargo_run.ps1 test --workspace --release`).
- **N0 Isolation Audit**: `5/5 PASS` (`10` Cargo.toml, `301` Cargo.lock packages, `3` Win PE + `2` Linux static `musl` ELF clean, zero Lua/LuaJIT/Workshop/MIT/Klei).
- **v0.5 Regression**: `tools/v05_e2e_verify.py --round 5` — `8/8 PASS`.
- **Cloud Linux Static `musl` ELF Verification (A100-SXM4-80GB / 12 vCPU Linux 6.6)**:
  - Binary: `opendst-server` (`ELF 64-bit LSB pie executable, static-pie linked`, `ldd: statically linked`, zero Lua symbols).
  - `--check-boot --ticks 30`: exit `0`, digest `afff81fd56c7365483e0c09e376ad23b`.
  - `--soak-ticks 300 --worlds 2 --seed 1337`: exit `0`, `miss_pct=0.0000`, `slowest=master(0.234ms)`, digest `3330b27a07b173ac741e47fe98f9110c`.
  - `--net-verify --mode host_play_loopback`: exit `0`, `p99=23.0us`, `dup=0`, `reconnect_converged=true`, digest `7d0248357840bc05e8ffd3ee4de6d2a4`.
  - `--net-verify --mode dedicated_server`: exit `0`, `p99=18.0us`, `dup=0`, `reconnect_converged=true`, digest `7d0248357840bc05e8ffd3ee4de6d2a4`.
- **Main-Agent Visual Inspection**: Direct high-resolution inspection of `docs/screenshots/opendst_v06_preview.png` (`1,833,258` bytes) confirmed crisp 6-frame Vulkan progression (`01_spawn_clearing` -> `02_mine_and_science` -> `03_armed_combat` -> `04_spider_slain_loot` -> `05_cookpot_meatballs` -> `06_reconnected_v06`), accurate HUD state (`TECH:SCI-1`/`TECH:NONE`, `ARMOR: WOOD 80% (299)`, `KILLS:1`, `COOKPOT READY: MTB`), zero visual corruption.
- **Zero-Context Blind Review R1 (Dual Neon XHigh + Helium XHigh)**: Identified 7 P1 + 5 P2/P3 defects; all 12 fixed with regression unit tests.
- **Zero-Context Blind Review R2 (Neon XHigh)**: **VERDICT: APPROVED (0 P0/P1 BLOCKERs)**. Tracked P2 carry-over for Stage 3 cleanup: `Pigman` `brain.aggro` isolation when switching from a killed hostile mob back to an unprovoked player (`crates/opendst-sim/src/survival.rs:L1340-L1346`).
