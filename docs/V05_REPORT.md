# OpenDST v0.5 Day-1 Survival E2E Report

> **Round 13 | 2026-12-26 06:25** | Verdict: **PASS**

## 1. Check Matrix

| Check | Result |
|---|---|
| `playthrough_steps_ok` | PASS |
| `charlie_night_survival_ok` | PASS |
| `save_atomic_and_ack_ok` | PASS |
| `reconnect_client_ok` | PASS |
| `cold_restart_digest_and_state_parity_ok` | PASS |
| `screenshots_5_valid_distinct_ok` | PASS |
| `preview_under_2mib_ok` | PASS |
| `oracle_day1_tuning_ok` | PASS |

## 2. Live Playthrough & Cold-Restart Parity

- **Charlie hits**: `0` | **In campfire light**: `True` | **SaveAck**: `True`
- **Pre-save world digest**: `0fac61bf237324d3e4e99893c8b9bcac`
- **Post-reconnect world digest**: `0fac61bf237324d3e4e99893c8b9bcac` (`match=True`)
- **State fields match**: `True`
- **Screenshots**: `5/5` valid, `5` distinct SHA-256
- **Preview**: `C:\Users\Administrator\.gemini\antigravity\scratch\opendst\docs\screenshots\opendst_v05_preview.png` (`1518381` / `2097152` bytes, method=`pillow_grid_3x2`)

## 3. Oracle Day-1 TUNING Cross-Check

- **Status**: `matched` (oracle_present=`True`, engine_reported=`True`)

| Key | Engine | Oracle | Status |
|---|---:|---:|---|
| `AXE_USES` | `100.0` | `100.0` | PASS |
| `CALORIES_SMALL` | `12.5` | `12.5` | PASS |
| `CALORIES_TINY` | `9.375` | `9.375` | PASS |
| `CAMPFIRE_FUEL_MAX` | `270.0` | `270.0` | PASS |
| `CAMPFIRE_FUEL_START` | `135.0` | `135.0` | PASS |
| `EVERGREEN_CHOPS_NORMAL` | `10.0` | `10.0` | PASS |
| `EVERGREEN_CHOPS_SMALL` | `5.0` | `5.0` | PASS |
| `EVERGREEN_CHOPS_TALL` | `15.0` | `15.0` | PASS |
| `HEALING_TINY` | `1.0` | `1.0` | PASS |
| `LARGE_FUEL` | `180.0` | `180.0` | PASS |
| `MED_FUEL` | `45.0` | `45.0` | PASS |
| `SANITY_NIGHT_DARK` | `-0.8333333134651184` | `-0.8333333333333334` | PASS |
| `SANITY_NIGHT_MID` | `-0.0833333358168602` | `-0.08333333333333333` | PASS |
| `SEG_TIME` | `30.0` | `30.0` | PASS |
| `SMALL_FUEL` | `15.0` | `15.0` | PASS |
| `STARVE_KILL_TIME` | `120.0` | `120.0` | PASS |
| `TOTAL_DAY_TIME` | `480.0` | `480.0` | PASS |
| `WILSON_HEALTH` | `150.0` | `150.0` | PASS |
| `WILSON_HUNGER` | `150.0` | `150.0` | PASS |
| `WILSON_HUNGER_RATE` | `0.15625` | `0.15625` | PASS |
| `WILSON_RUN_SPEED` | `6.0` | `6.0` | PASS |
| `WILSON_SANITY` | `200.0` | `200.0` | PASS |

## 4. Honest Parity Ledger

| Subsystem | Scope | Status |
|---|---|---|
| `day1_survival_loop` | spawn/gather/axe/chop/campfire/night-light/Charlie-safe | 已测(Day-1子集) |
| `day1_vitals_and_tuning` | oracle-checked Day-1 scalar constants | 已测(Day-1子集) |
| `day1_save_cold_restart_parity` | RequestSave/SaveAck + atomic save + cold restart + reconnect | 已测(Day-1子集) |
| `combat_and_health` | Attack periods, weapons, armor, enemies, boss fights | 未测 |
| `farming_and_cooking` | Crockpot recipes, farm plots, moisture/nutrients | 未测 |
| `seasons_and_weather` | Autumn/Winter/Spring/Summer lengths, rain, temperature | 未测 |
| `bosses_and_raids` | Seasonal bosses, hound waves, phase attacks | 未测 |
| `caves_and_shards` | Live cave gameplay & multi-shard player migration | 未测 |
| `ai_and_stategraphs` | Mob brains, pathfinding, full creature stategraphs | 未测 |
| `worldgen_full` | Full vanilla task/room/setpiece/river/ocean worldgen | 未测 |
| `tech_trees_and_skins` | Science/Alchemy prototyping, Blueprint/skins | 未测 |
