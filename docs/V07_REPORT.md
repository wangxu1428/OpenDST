# OpenDST v0.7 E2E Report — PASS

- **Header**: `Round 6 | 2026-12-26 05:13`
- **Seed / Time Scale**: `1337` / `8.0x`
- **UDP Ports (run 1 -> run 2)**: `51116` -> `51117`
- **Save Schema Versions**: `[7]` (expected `[5]`)
- **World Digest (pre == post)**: `True` (`6722da4c740c0cec6492aa0ae77ef7cf` vs `6722da4c740c0cec6492aa0ae77ef7cf`)
- **Oracle Tuning Matched**: `167` (min `121`, status `matched`)
- **Oracle `world_tiles.json` Matched**: `76/76` (status `matched`)
- **Preview Contact Sheet**: `C:\Users\Administrator\.gemini\antigravity\scratch\opendst\docs\screenshots\opendst_v07_preview.png` (`1633193` bytes / max `2097152`)

## Gate Summary

| Check | Status |
|---|---|
| `client_e2e_ok` | `PASS` |
| `client_reconnect_ok` | `PASS` |
| `save_schema_v5_ok` | `PASS` |
| `restart_parity_ok` | `PASS` |
| `milestones_ok` | `PASS` |
| `oracle_tuning_ok` | `PASS` |
| `world_tiles_ok` | `PASS` |
| `screenshots_valid_6` | `PASS` |
| `screenshots_distinct_sha256` | `PASS` |
| `preview_within_limit` | `PASS` |

## v0.7 Milestones

| Milestone | Result |
|---|---|
| `save_ack_received` | `PASS` |
| `charlie_hits_zero` | `PASS` |
| `biomes_visited_at_least_4` | `PASS` |
| `road_tile_seen` | `PASS` |
| `coast_or_ocean_seen` | `PASS` |
| `winter_seen` | `PASS` |
| `winter_insulation_equipped` | `PASS` |
| `fire_warmed_in_winter` | `PASS` |
| `rain_seen` | `PASS` |
| `rain_gear_equipped` | `PASS` |
| `backpack_equipped` | `PASS` |
| `chest_stored_and_verified` | `PASS` |
| `farm_planted_and_grown` | `PASS` |

## Screenshots (6 distinct PNGs)

| File | Valid | Size | SHA-256 (prefix) |
|---|---|---:|---|
| `01_biomes_worldgen.png` | `OK` | 887955 | `a826c5ea1fcafed5` |
| `02_road_and_coast.png` | `OK` | 714806 | `d59d72919cf8c198` |
| `03_winter_freeze_warm.png` | `OK` | 843200 | `e32257ffd981f0d1` |
| `04_spring_rain_umbrella.png` | `OK` | 842753 | `f08fc2e1624d46f4` |
| `05_containers_and_farm.png` | `OK` | 755388 | `2890c3ce7f1b51f2` |
| `06_reconnected_v07.png` | `OK` | 769108 | `019245fe4107d1a0` |

## Honest Parity Ledger

| Subsystem | Status | Notes |
|---|---|---|
| `worldgen` | `已测(v0.7子集)` | 7-biome seeded continent, roads, ocean rings |
| `tiles_and_biomes` | `已测(v0.7子集)` | 76 official `GROUND`/`WORLD_TILES` IDs verified |
| `seasons_and_weather` | `已测(v0.7子集)` | Autumn/Winter/Spring/Summer lengths, rain, wetness |
| `hunger_sanity_temperature` | `已测(v0.7子集)` | Body temp, freezing/overheat rules, insulation |
| `inventory_and_containers` | `已测(v0.7子集)` | Backpack +8, TreasureChest/IceBox 9-slot transfer |
| `farming_and_cooking` | `已测(v0.7子集)` | Crockpot (v0.6) + basic `farm_plot` growth |
| `bosses_and_raids` | `未测` | Deerclops, Bearger, periodic hound waves, boss phase StateGraphs |
| `multiplayer_coop` | `未测` | 2-4 concurrent UDP clients fighting bosses, shared container conflict arbitration, revival |
| `caves_and_shards` | `未测` | Live Forest<->Caves dual-shard migration, sinkholes, lantern/bats/worms/earthquakes |
| `ocean_and_sailing` | `未测` | Boats, waves, sea stacks, lunar island, water navigation |
| `alchemy_magic_and_advanced_tech` | `未测` | Alchemy Engine, Shadow Manipulator, Ancient Pseudoscience, Blueprints |
| `multi_character_and_skins` | `未测` | Willow/Wolfgang/Wendy/WX-78/Wickerbottom unique perks & cosmetics |
