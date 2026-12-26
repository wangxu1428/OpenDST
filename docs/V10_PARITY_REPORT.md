Round 2 | 2026-12-26 06:20

# OpenDST v1.0 — 15-Subsystem Honest Vanilla Parity Audit

- **Subsystems Audited**: `15/15`
- **Summary**: `verified_core=4`, `verified_subset=11`, `unverified=0`
- **Oracle Reference Scale**: tiles=`76`, tuning_static=`4120`, prefab_files=`1637`, components=`756`
- **Policy**: Honest gap accounting — no fabricated 100% parity claims.

| # | Subsystem | Status | Evidence | Remaining Unported Scope |
|---:|---|---|---|---|
| 1 | `worldgen` | `verified_subset` | opendst-world::worldgen (v07_e2e_verify + v10_e2e_verify 128x128 multi-biome continent, roads, ocean shoreline) | Ocean/sailing, lunar island, ruins layout, full vanilla setpiece library |
| 2 | `tiles_and_biomes` | `verified_core` | opendst-world::worldsim::world_tiles (76/76 official DST GROUND tile IDs) + opendst-client::minimap 76-tile palette | Water/ocean sailing tiles, lunar turf effects, decorative turf transition blends |
| 3 | `prefab_lifecycle` | `verified_subset` | opendst-sim::survival + opendst-client::catalog (117 mapped prefabs incl. 6 characters, stations, bosses, caves, Schema v8 save/load) | Remaining ~1,500+ non-core prefabs, complex cross-entity event listeners |
| 4 | `crafting_and_recipes` | `verified_subset` | opendst-sim::survival (36 recipes across Tier0/ScienceOne/ScienceTwo/MagicOne, researchlab/researchlab2/researchlab4 + +15 SANITY_MED prototype bonus) | Ancient Pseudoscience, Shadow/Lunar stations, skins & blueprints |
| 5 | `combat_and_health` | `verified_subset` | opendst-sim::combat + bosses + characters (Spear/HamBat/NightSword, Grass/Wood/FootballHat/Marble/NightArmor, Wendy 0.75x, Wolfgang 0.5-2.0x, Abigail AoE) | Planar damage/defense, shadow/lunar alignment, beefalo mount combat |
| 6 | `hunger_sanity_temperature` | `verified_subset` | opendst-sim::survival + climate + characters (91/91 Stage 6 oracle constants, 6 characters vitals/insulation/wetness/WX-78 gears & rain hurt) | Full WX-78 circuit scanner tree, Wolfgang gym rework, lunar enlightenment |
| 7 | `seasons_and_weather` | `verified_subset` | opendst-sim::climate (Autumn/Winter/Spring/Summer lengths, temperature curve, rain wetness, WinterHat/Umbrella verified in v07_e2e_verify) | Sandstorms, summer wildfires, smoldering, seasonal mini-events |
| 8 | `day_night_dusk_cycle` | `verified_core` | opendst-sim::survival::WorldClock (Day/Dusk/Night phase cycle, Campfire/Firepit/Torch/Lantern/Lighter light radius, Charlie darkness verified in v05-v10) | Deep ruins nightmare cycle phases, moon phases & full moon transformations |
| 9 | `ai_and_stategraphs` | `verified_subset` | opendst-sim::ai + bosses + caves + opendst-client::minimap::AnimFrameClock (Spider/Pigman/Hound/Deerclops/Bearger/Bat/Worm/Monkey/Abigail + BILD/ANIM clip clock) | Niche mob brains, herding ecosystems, ocean creatures |
| 10 | `inventory_and_containers` | `verified_subset` | opendst-sim::survival + climate (15-slot inventory, equip slots, Backpack, TreasureChest CAS co-op arbitration, IceBox 0.5x perish mult) | Skins, gift wrapping, bundle wraps, beefalo saddlebags |
| 11 | `farming_and_cooking` | `verified_subset` | opendst-sim::survival + climate (Crock Pot recipes, FarmPlot nutrients/moisture/growth, Wickerbottom BookHorticulture growth boost) | Full 70+ crockpot recipes, giant crop genetics, Warly seasoning |
| 12 | `bosses_and_raids` | `verified_subset` | opendst-sim::bosses (Deerclops P1/P2 + sanity aura + ice swipe + eyeball, Bearger, Hound/FireHound/IceHound waves, Ghost/Reviver/TouchStone in v08_e2e_verify) | Dragonfly, Moose/Goose, Antlion, Fuelweaver, Celestial Champion |
| 13 | `caves_and_shards` | `verified_subset` | opendst-sim::caves + opendst-server dual-shard IPC (Master <-> Caves live UDP migration, sinkhole light beam, earthquakes, Lantern/MinerHat/Lightbulb/Bat/Worm/Monkey in v09_e2e_verify) | Deep ruins reset cycle, Atrium, Ancient Guardian, cave monkey villages |
| 14 | `persistence_and_rollback` | `verified_core` | opendst-persistence (ODSV Schema v8 atomic temp+fsync+rename, backward-compat v1-v7, cold-restart bit-exact world_digest parity verified in v05-v10) | Multi-slot cluster rollback UI, cloud-save adapter |
| 15 | `multiplayer_sync` | `verified_core` | opendst-net + opendst-server (authoritative 30Hz UDP transport, AOI delta sync, co-op CAS chest arbitration, cross-shard transfer, 6-char live UDP sync in v08/v09/v10) | Dedicated lobby browser, voice/chat mods, >8-player stress tuning |

## Clean-From-Source Rebuild, Cloud A100 Linux Static ELF & Dual Blind-Review Ledger

- **Clean Rebuild (`cargo clean` + Release)**: `293/293 PASS`, `0` warnings (`tools/cargo_run.ps1 test --workspace --release`); Windows PE + Linux `x86_64-unknown-linux-musl` static ELF both `0` warnings.
- **N0 Isolation Audit**: `5/5 PASS` (`10` Cargo.toml, `301` Cargo.lock packages, `3` Win PE + `2` Linux static `musl` ELF clean, zero Lua/LuaJIT/Workshop/MIT/Klei).
- **Live v1.0 E2E (`tools/v10_e2e_verify.py --repo . --round 2`)**: `10/10` gates PASS, `10/10` milestones PASS, `91/91` Stage 6 oracle constants, `6/6` playable characters (`Wilson`, `Willow`, `Wolfgang`, `Wendy`+`Abigail`, `WX-78`, `Wickerbottom`), `researchlab2` & `researchlab4`, `100%` server-replicated `anim_clips_played = ["attack", "chop", "idle", "run", "sleep"]`, `31` audio events, `12` revealed chunks (`768` tiles), Schema v8 bit-exact cold-restart digest `d2741bc80c7cda33ac552fda5953527b`.
- **All 5 Historical Regressions**: `v09 R4` (`13/13`), `v08 R6` (`9/9`), `v07 R8` (`10/10`), `v06 R10` (`9/9`), `v05 R13` (`8/8`) ALL PASS.
- **Cloud A100 Linux Static `musl` ELF (`opendst-server-v10-r2-musl`)**: `ELF 64-bit LSB pie executable, static-pie linked`, `ldd: statically linked`, zero Lua symbols; `--check-boot` exit `0`, `--soak-ticks 300` (`miss_pct=0.0000`, `slowest=caves(0.178ms)`), `--net-verify` loopback/dedicated (`p99=14–16us`, `dup=0`, `reconnect_converged=true`).
- **Main-Agent Visual Inspection**: Direct high-resolution inspection of `docs/screenshots/opendst_v10_preview.png` (`Round 2 | 2026-12-26 06:20`, `1,701,392` B) confirmed crisp 6-frame progression (`Wilson` spawn -> `Wendy + Abigail 600HP` -> `Wickerbottom` + `Alchemy Engine` + `Tent` + `IceBox` -> `Prestihatitator` + `NightSword` + `NightArmor` -> live minimap `12` chunks + replicated anim clips -> `RECONNECTED - SCHEMA V8 DIGEST VERIFIED`).
- **Zero-Context Blind Review R1 + R2**:
  - R1 (Neon XHigh): 1 P1 (Wolfgang free heal/hunger exploit on `action=0`, synthetic probes gated into `action=3`) + 4 P2 (mid-session `SelectCharacter` flag gate, 6 misaligned recipe names unified on `CraftRecipe::canonical_name_for_code`, removed `15.0` sanity snap, deleted `set_player_anim_override` faking) all fixed with 7 regression tests.
  - R2 (Helium XHigh): **VERDICT: APPROVED (0 findings)**.
