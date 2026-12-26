# OpenDST v1.0 Specification — Multi-Character Roster, Alchemy/Magic Stations, Minimap/Anim Polish & 15-Subsystem Parity Audit

- **Baseline**: Stage 5 (`v0.9-caves-shards-scale`) + `docs/ROADMAP.md` (Stage 6 `v1.0-vanilla-parity-release`)
- **License**: `LicenseRef-Freeware-Non-Commercial` (ZERO MIT, ZERO Lua/LuaJIT, ZERO Workshop/Mod hooks, ZERO Klei assets in repo)
- **Strict Backward Compatibility**: All prior scenarios (`day1_survival`, `v06_survival`, `v07_world`, `v08_raid_coop`, `v09_shard_e2e`), their E2E verifiers, and Schema v1–v6 persistence tests MUST continue to pass without weakening any assertion.

---

## 1. Pure-Rust Data-Driven Stage 6 Registry (`crates/opendst-sim/src/data.rs`)

Expose `v10_tuning_entries() -> Vec<(&'static str, f64)>` exporting **91 official Steam DST Stage 6 constants**, every single one verified verbatim against `.cache/dst_oracle/tuning_evaluated.json` (`evaluated_values`):

> **Honest Oracle Note on `RESEARCHLAB2` / `RESEARCHLAB4` & `WX-78` Rework Entries**
> - `.cache/dst_oracle/tuning_evaluated.json` contains **zero** `RESEARCHLAB2_*` or `RESEARCHLAB4_*` numeric constants; official DST declares them as tech-tier flags (`TECH.SCIENCE_TWO`, `TECH.MAGIC_ONE`) inside `recipes.lua` and prefab factories (`scienceprototyper`, `magicprototyper`) verified via `.cache/dst_oracle/prefab_catalog.json`. The sole numeric prototyper constant in `tuning_evaluated.json` is `MAGIC_PROTOTYPER_SPAWN_RABBIT_CHANCE = 0.1` (plus `MAGIC_PROTOTYPER_MAXWELL_SPAWN_RABBIT_CHANCE = 0.25`).
> - `.cache/dst_oracle/tuning_evaluated.json` retains both WX-78's pre-rework base constants (`WX78_HEALTH=100`, `WX78_HUNGER=100`, `WX78_SANITY=100`) and live DST rework floor/cap constants (`WX78_MIN_*=150`, `WX78_MAX_*=400/200/300`). Both sets are exported verbatim and §2 specifies the canonical runtime mapping unambiguously.
> - `.cache/dst_oracle/tuning_evaluated.json` retains both Wolfgang's classic hunger-threshold constants (`WOLFGANG_START_MIGHTY_THRESH=225`, `END_MIGHTY=220`, `START_WIMPY=100`, `END_WIMPY=105`) and rework mightiness-meter constants (`MIGHTY_THRESHOLD=75`, `WIMPY_THRESHOLD=25`). §2 locks the deterministic canonical rule.

### 1.1 Playable Character Oracle Constants (67 Keys)

| Character | Constant | Official DST Value | Notes |
|---|---|---:|---|
| **Wilson** (7) | `WILSON_HEALTH` | `150.0` | Baseline max HP |
| | `WILSON_HUNGER` | `150.0` | Baseline max hunger |
| | `WILSON_SANITY` | `200.0` | Baseline max sanity |
| | `WILSON_HUNGER_RATE` | `0.15625` | `75.0 / 480.0` hunger/s |
| | `WILSON_WALK_SPEED` | `4.0` | Walk speed |
| | `WILSON_RUN_SPEED` | `6.0` | Run speed |
| | `WILSON_ATTACK_PERIOD` | `0.4` | Base swing cooldown (s) |
| **Willow** (9) | `WILLOW_HEALTH` | `150.0` | Max HP |
| | `WILLOW_HUNGER` | `150.0` | Max hunger |
| | `WILLOW_SANITY` | `120.0` | Max sanity |
| | `WILLOW_SANITY_MODIFIER` | `1.1` | Negative sanity multiplier |
| | `WILLOW_FIRE_DAMAGE` | `0.0` | Immune to fire damage |
| | `WILLOW_LIGHTFIRE_SANITY_THRESH` | `0.5` | Stress-fire threshold fraction |
| | `WILLOW_CAMPFIRE_FUEL_MULT` | `1.5` | Fire fuel efficiency bonus |
| | `LIGHTER_FUEL` | `600.0` | Signature lighter fuel (s) |
| | `LIGHTER_DAMAGE` | `17.0` | Lighter melee damage |
| **Wolfgang** (22) | `WOLFGANG_HEALTH` | `200.0` | Base/normal max HP |
| | `WOLFGANG_HEALTH_MIGHTY` | `300.0` | Mighty form max HP |
| | `WOLFGANG_HEALTH_NORMAL` | `200.0` | Normal form max HP |
| | `WOLFGANG_HEALTH_WIMPY` | `150.0` | Wimpy form max HP |
| | `WOLFGANG_HUNGER` | `200.0` | Max hunger |
| | `WOLFGANG_START_HUNGER` | `200.0` | Spawn hunger |
| | `WOLFGANG_HUNGER_RATE_MULT_MIGHTY` | `3.0` | Mighty hunger drain mult |
| | `WOLFGANG_HUNGER_RATE_MULT_NORMAL` | `1.5` | Normal hunger drain mult |
| | `WOLFGANG_HUNGER_RATE_MULT_WIMPY` | `1.0` | Wimpy hunger drain mult |
| | `WOLFGANG_SANITY` | `200.0` | Max sanity |
| | `WOLFGANG_SANITY_DRAIN` | `1.1` | Base negative sanity mult |
| | `WOLFGANG_SANITY_NIGHT_DRAIN` | `1.25` | Night/darkness drain mult |
| | `WOLFGANG_SANITY_NIGHT_DRAIN_SMALL` | `1.1` | Dusk/lighted night drain mult |
| | `WOLFGANG_ATTACKMULT_MIGHTY_MAX` | `2.0` | Peak Mighty damage mult |
| | `WOLFGANG_ATTACKMULT_MIGHTY_MIN` | `1.25` | Floor Mighty damage mult |
| | `WOLFGANG_ATTACKMULT_NORMAL` | `1.0` | Normal damage mult |
| | `WOLFGANG_ATTACKMULT_WIMPY_MAX` | `0.75` | Peak Wimpy damage mult |
| | `WOLFGANG_ATTACKMULT_WIMPY_MIN` | `0.5` | Floor Wimpy damage mult |
| | `WOLFGANG_START_MIGHTY_THRESH` | `225.0` | Classic enter-Mighty threshold |
| | `WOLFGANG_END_MIGHTY_THRESH` | `220.0` | Classic exit-Mighty threshold |
| | `WOLFGANG_START_WIMPY_THRESH` | `100.0` | Classic enter-Wimpy threshold |
| | `WOLFGANG_END_WIMPY_THRESH` | `105.0` | Classic exit-Wimpy threshold |
| **Wendy** (9) | `WENDY_HEALTH` | `150.0` | Max HP |
| | `WENDY_HUNGER` | `150.0` | Max hunger |
| | `WENDY_SANITY` | `200.0` | Max sanity |
| | `WENDY_DAMAGE_MULT` | `0.75` | Melee damage multiplier |
| | `WENDY_SANITY_MULT` | `0.75` | Dark/monster aura drain mult |
| | `ABIGAIL_HEALTH` | `600.0` | Abigail max HP (level 3 ref) |
| | `ABIGAIL_DAMAGE_PER_SECOND` | `20.0` | Abigail base DPS |
| | `ABIGAIL_DMG_PERIOD` | `1.5` | Abigail AoE pulse period (s) |
| | `ABIGAIL_SPEED` | `5.0` | Abigail follow/chase speed |
| **WX-78** (13) | `WX78_HEALTH` | `100.0` | Legacy pre-rework base HP |
| | `WX78_HUNGER` | `100.0` | Legacy pre-rework base hunger |
| | `WX78_SANITY` | `100.0` | Legacy pre-rework base sanity |
| | `WX78_MAX_HEALTH` | `400.0` | Fully upgraded HP cap |
| | `WX78_MAX_HUNGER` | `200.0` | Fully upgraded hunger cap |
| | `WX78_MAX_SANITY` | `300.0` | Fully upgraded sanity cap |
| | `WX78_MIN_HEALTH` | `150.0` | Live DST rework base/min HP |
| | `WX78_MIN_HUNGER` | `150.0` | Live DST rework base/min hunger |
| | `WX78_MIN_SANITY` | `150.0` | Live DST rework base/min sanity |
| | `WX78_RAIN_HURT_RATE` | `1.0` | Rain damage tick cadence (s) |
| | `WX78_MAX_MOISTURE_DAMAGE` | `-0.5` | Moisture dmg at low wetness |
| | `WX78_MIN_MOISTURE_DAMAGE` | `-0.6` | Moisture dmg at high wetness |
| | `REPAIR_GEARS_HEALTH` | `75.0` | Gears HP restore per eat |
| **Wickerbottom** (7) | `WICKERBOTTOM_HEALTH` | `125.0` | Max HP |
| | `WICKERBOTTOM_HUNGER` | `150.0` | Max hunger |
| | `WICKERBOTTOM_SANITY` | `250.0` | Max sanity |
| | `WICKERBOTTOM_STALE_FOOD_HEALTH` | `0.0` | Stale food HP multiplier |
| | `WICKERBOTTOM_STALE_FOOD_HUNGER` | `0.333` | Stale food hunger multiplier |
| | `WICKERBOTTOM_SPOILED_FOOD_HEALTH` | `0.0` | Spoiled food HP multiplier |
| | `WICKERBOTTOM_SPOILED_FOOD_HUNGER` | `0.167` | Spoiled food hunger multiplier |

### 1.2 Tech Prototyper & Core Station Item Constants (24 Keys; `67 + 24 = 91`)

| Constant | Official DST Value | Notes |
|---|---:|---|
| `MAGIC_PROTOTYPER_SPAWN_RABBIT_CHANCE` | `0.1` | Prestihatitator rabbit proc chance |
| `SANITY_MED` | `15.0` | First-time prototype sanity bonus |
| `SANITY_LARGE` | `33.0` | Large sanity restore reference |
| `SANITY_HUGE` | `50.0` | Huge sanity restore reference |
| `HAMBAT_DAMAGE` | `59.5` | Fresh Ham Bat damage |
| `HAMBAT_USES` | `100.0` | Nominal uses ref |
| `HAMBAT_MIN_DAMAGE_MODIFIER` | `0.5` | Spoiled damage floor (`29.75`) |
| `ARMOR_FOOTBALLHAT` | `315.0` | Football Helmet durability |
| `ARMOR_FOOTBALLHAT_ABSORPTION` | `0.8` | Football Helmet damage absorption |
| `ARMORMARBLE` | `735.0` | Marble Suit durability |
| `ARMORMARBLE_ABSORPTION` | `0.95` | Marble Suit damage absorption |
| `ARMORMARBLE_SLOW` | `0.7` | Marble Suit move speed multiplier |
| `NIGHTSWORD_DAMAGE` | `68.0` | Dark Sword damage |
| `NIGHTSWORD_USES` | `100.0` | Dark Sword uses |
| `ARMOR_SANITY` | `525.0` | Night Armor durability |
| `ARMOR_SANITY_ABSORPTION` | `0.95` | Night Armor damage absorption |
| `ARMOR_SANITY_DMG_AS_SANITY` | `0.1` | Fraction of absorbed dmg -> sanity |
| `TOPHAT_PERISHTIME` | `3840.0` | Top Hat perish duration (8 days) |
| `TENT_USES` | `15.0` | Tent sleep uses |
| `PERISH_FRIDGE_MULT` | `0.5` | Ice Box spoilage rate multiplier |
| `UMBRELLA_USES` | `20.0` | Umbrella durability uses |
| `PANFLUTE_USES` | `10.0` | Pan Flute uses |
| `PANFLUTE_SLEEPRANGE` | `15.0` | Pan Flute AoE sleep radius |
| `PANFLUTE_SLEEPTIME` | `20.0` | Pan Flute sleep duration (s) |

### 1.3 Prefab Catalog Provenance (`.cache/dst_oracle/prefab_catalog.json`)

All 6 characters and station/perk prefabs verified present in local read-only Steam DST catalog:
- Characters: `wilson` (5 tags / 2 comps), `willow` (6 tags / 2 comps), `wolfgang` (11 tags / 8 comps), `wendy` (5 tags / 4 comps), `wx78` (8 tags / 6 comps), `wickerbottom` (5 tags / 1 comp)
- Stations & Signature Prefabs: `scienceprototyper` (`researchlab2`), `magicprototyper` (`researchlab4`), `lighter`, `abigail_flower`, `bernie_inactive`, `gears`, `books`

---

## 2. Six Playable Characters & Authentic Deterministic Perk Rules

Add `CharacterId` (`u8`, persisted in Schema v7 and echoed in `PlayerHudSnapshot`):

| Code | `CharacterId` | Vitals (HP / Hunger / Sanity) | Canonical Perk Rules (Pure Rust, Deterministic Fixed `dt = 1/30`) |
|---:|---|---|---|
| `0` | `Wilson` | `150 / 150 / 200` | Baseline reference (`HUNGER_RATE=0.15625/s`, `RUN_SPEED=6.0`, `ATTACK_PERIOD=0.4s`). Beard grows across days (`Day 4 / 8 / 16`) providing passive winter insulation. |
| `1` | `Willow` | `150 / 150 / 120` | `WILLOW_FIRE_DAMAGE=0.0` (immune to campfire/firehound burn ticks); `WILLOW_CAMPFIRE_FUEL_MULT=1.5` when fueling fires; `WILLOW_SANITY_MODIFIER=1.1` on negative sanity drains; spawns with `Lighter` (`600.0s` fuel, `17.0` dmg, handheld light). Stress-fire warning hook when `sanity / max_sanity < 0.5`. |
| `2` | `Wolfgang` | `200 / 200 / 200` (`start_hunger=200`) | 3-form hysteresis state machine driven by canonical hunger meter (`max_hunger` expanded dynamically to `300.0` only for Mighty threshold band OR tracked via scaled mightiness reserve `0..=300` mapped directly to `WOLFGANG_START_MIGHTY_THRESH=225`, `END_MIGHTY=220`, `START_WIMPY=100`, `END_WIMPY=105`): **Mighty** (`300 HP`, `3.0x` hunger rate, `1.25–2.0x` attack mult), **Normal** (`200 HP`, `1.5x` hunger rate, `1.0x` attack mult), **Wimpy** (`150 HP`, `1.0x` hunger rate, `0.5–0.75x` attack mult). Negative sanity mult `1.1x`; night/dark drain `1.25x` (`1.1x` lighted night). *(Rework `MIGHTY_THRESHOLD=75`/`WIMPY_THRESHOLD=25` gym-bar variant is explicitly documented as `unverified` parity delta.)* |
| `3` | `Wendy` | `150 / 150 / 200` | `WENDY_DAMAGE_MULT=0.75` applied to Wendy's own melee swings; `WENDY_SANITY_MULT=0.75` applied to darkness & hostile sanity-aura drains. Spawns with `AbigailFlower` to summon deterministic spectral ally `Abigail` (`600 HP`, `20 DPS` / `1.5s` pulse period, `5.0` speed, follows Wendy and pulses AoE against hostiles within aggro range). |
| `4` | `Wx78` | `150 / 150 / 150` *(rework floor; legacy `100/100/100` in oracle table)* | Eating `Gears` restores `REPAIR_GEARS_HEALTH=75.0` HP and permanently upgrades max caps toward `400 HP / 200 Hunger / 300 Sanity` (deterministic cap step per gear). No stale/spoiled food penalty. Suffers periodic moisture damage in rain (`WX78_RAIN_HURT_RATE=1.0s`, `-0.5` to `-0.6` HP/tick scaled by wetness). *(Circuit-scanner/module skill tree explicitly out of v1.0 scope.)* |
| `5` | `Wickerbottom` | `125 / 150 / 250` | Built-in `TechTier::ScienceOne` permanent knowledge (crafts Tier-1 recipes anywhere without standing beside `researchlab`). Stale food yields `0.0 HP / 0.333 Hunger`; spoiled food yields `0.0 HP / 0.167 Hunger`. Cannot use `Tent` sleep. Spawns with craftable deterministic pure-Rust tome `BookHorticulture` (`BOOK_USES_SMALL=3` / `BOOK_USES_LARGE=5`, accelerates growth of up to `10` nearby crops/bushes within radius `16`). |

> **Multiplayer Character Uniqueness**: Any connected client may pass `character_id: u8` (`0..=5`) in handshake/spawn selection (backward-compatible default `0 = Wilson` when omitted). Duplicate characters are allowed in co-op.

---

## 3. Tech Tiers & Core Stations (`SCIENCE_TWO` & `MAGIC_ONE`)

Extend `TechTier` cleanly without renumbering prior variants:
- `None = 0` (hand-crafted)
- `ScienceOne = 1` (`researchlab` — Science Machine)
- `ScienceTwo = 2` (`researchlab2` — Alchemy Engine)
- `MagicOne = 3` (`researchlab4` — Prestihatitator)

Expand `prototyped_mask` from `u16` to `u64` (preserving low 16 bits for v0.6 recipes `1..=13`!). First-time crafting of any recipe while inside station aura (`4.5` units) sets its bit in `prototyped_mask` and grants **`+SANITY_MED` (`+15.0`)** sanity.

### 3.1 Station Crafting Recipes
- **`ResearchLab2` (Alchemy Engine, `TechTier::ScienceOne`)**: `4 Boards + 2 CutStone + 2 ElectricalDoodad` (unlocks `SCIENCE_TWO` aura).
- **`ResearchLab4` (Prestihatitator, `TechTier::ScienceOne`)**: `4 Rabbit + 4 Boards + 1 TopHat` (unlocks `MAGIC_ONE` aura; deterministic RNG hook rolls `MAGIC_PROTOTYPER_SPAWN_RABBIT_CHANCE=0.1` on placement/use).

### 3.2 Core `SCIENCE_TWO` & `MAGIC_ONE` Recipes
*(Reserve new `ItemKind` and `CraftRecipe` discriminants strictly after all v0.6–v0.9 assigned codes; zero renumbering of `ItemKind 0..=32` or `CraftRecipe 1..=13`.)*

| Recipe | Tech Tier | Ingredients | Key Stats / Behavior |
|---|---|---|---|
| `ElectricalDoodad` | `ScienceOne` | `2 GoldNugget + 1 CutStone` | Crafting component for `researchlab2` |
| `TopHat` | `ScienceTwo` | `6 Silk` | Headgear, `3840.0s` perish, passive dapperness |
| `FootballHat` | `ScienceTwo` | `1 PigSkin + 1 Rope` | Head armor: `315.0` dur, `80%` absorption |
| `HamBat` | `ScienceTwo` | `1 PigSkin + 2 Twigs + 2 Meat` | Melee `59.5` fresh dmg decaying to `0.5x` floor |
| `ArmorMarble` | `ScienceTwo` | `12 Marble + 4 Rope` | Body armor: `735.0` dur, `95%` abs, `0.7x` speed |
| `Icebox` | `ScienceTwo` | `2 GoldNugget + 1 Gears + 1 Boards` | 9-slot container with `PERISH_FRIDGE_MULT=0.5` |
| `Tent` | `ScienceTwo` | `6 Silk + 4 Twigs + 3 Rope` | `15` uses sleep recovery (blocked for Wickerbottom) |
| `Umbrella` | `ScienceTwo` | `6 Twigs + 1 PigSkin + 2 Silk` | `20` uses / `2880s` rain protection |
| `NightSword` | `MagicOne` | `1 LivingLog + 5 NightmareFuel` | Melee `68.0` dmg, `100` uses, minor sanity drain |
| `ArmorSanity` | `MagicOne` | `5 NightmareFuel + 3 Papyrus` | Body armor: `525.0` dur, `95%` abs, `0.1` dmg->sanity |
| `PanFlute` | `MagicOne` | `5 CutReeds + 1 Mandrake + 1 Rope` | `10` uses, AoE sleep radius `15.0`, `20.0s` duration |

---

## 4. Minimap, Full BILD/ANIM Playback & Audio Hook Polish

1. **BILD/ANIM Clip Playback (`crates/opendst-formats/src/anim.rs`, `crates/opendst-client`)**:
   - Wire `load_anim_zip`, `KleiBuild`, `KleiAnimBank`, and `evaluate_frame` (symbol override table for `swap_object`, `swap_body`, `swap_hat`) into the Vulkan entity renderer.
   - Play real clips (`idle`, `run`, `chop`, `attack`, `hit`, `death`, `cook`, `sleep`) keyed from authoritative `EntityAnimState` + facing direction (`pack_sg_facing`), using read-only runtime `opendst-vfs` asset loading (ZERO Klei assets bundled in repo).
   - Graceful fallback placeholder quad when Steam DST installation is absent (so headless CI / isolated tests never crash).
2. **Minimap Texture & Fog-of-War**:
   - Render top-right/toggleable (`M`) minimap backed by `map_grid` official tile IDs, live icons for players, `researchlab`/`researchlab2`/`researchlab4`, `cookpot`, `firepit`, `treasurechest`, `icebox`, `cave_entrance`, and revealed fog-of-war bitset (`revealed_chunks`, persisted in Schema v7).
3. **Deterministic Audio Hooks**:
   - Emit bounded `AudioEvent` ring buffer on state transitions (`Swing`, `Hit`, `Chop`, `Mine`, `Prototype`, `CookFinish`, `PhaseChange`, `Thunder`, `BossRoar`, `PerkProc`) so an optional client audio sink plays SFX without coupling simulation or headless Linux to audio hardware.

---

## 5. Persistence Schema v7 (`ODSV` v7) & Scenario `--scenario v10_parity`

- **Schema v7**: Atomic temp+fsync+rename preserving full backward compatibility with v1–v6 saves; adds:
  - Per-player `character_id: u8`, `wx78_gears_eaten: u16`, `wolfgang_form: u8`, `lighter_fuel: f32`, `abigail_hp: f32`, `abigail_active: bool`, `beard_days: u16`, `prototyped_mask: u64`, `revealed_chunks` bitset.
  - Structures `researchlab2`, `researchlab4`, `icebox` (with `PERISH_FRIDGE_MULT`), `tent` (remaining uses).
- **`--scenario v10_parity`**: Deterministic test world containing all materials needed to exercise:
  - Multi-character spawn & perk checks across all 6 characters (`wilson`, `willow`, `wolfgang`, `wendy`, `wx78`, `wickerbottom`);
  - `researchlab` -> `researchlab2` (Alchemy Engine) prototyping (`hambat`/`footballhat`/`icebox`);
  - `researchlab4` (Prestihatitator) prototyping (`nightsword`/`armorsanity`/`panflute`);
  - Minimap reveal sweep, BILD/ANIM clip transitions, and `AudioEvent` emission;
  - Full save -> server cold restart -> reconnect bit-exact `world_digest` parity check.

---

## 6. Full 15-Subsystem Honest Parity Audit (`docs/V10_PARITY_REPORT.md`)

`tools/v10_e2e_verify.py` generates `docs/V10_PARITY_REPORT.md` covering ALL 15 subsystems from `.cache/dst_oracle/vanilla_parity_checklist.json`:
1. `worldgen`
2. `tiles_and_biomes`
3. `prefab_lifecycle`
4. `crafting_and_recipes`
5. `combat_and_health`
6. `hunger_sanity_temperature`
7. `seasons_and_weather`
8. `day_night_dusk_cycle`
9. `ai_and_stategraphs`
10. `inventory_and_containers`
11. `farming_and_cooking`
12. `bosses_and_raids`
13. `caves_and_shards`
14. `persistence_and_rollback`
15. `multiplayer_sync`

**Honesty Rule**: Each subsystem MUST be classified strictly as `verified_core`, `verified_subset`, or `unverified` with exact Rust test / oracle reference / E2E evidence and an explicit **"Remaining Unported Scope"** list (e.g., ocean/sailing, lunar island, ruins reset, character skill trees, skins/cosmetics, non-core ~1,500+ prefabs, Fuelweaver/Celestial Champion). No fabricated "100% parity" claims.

---

## 7. Mandatory Exit Gates (Before Checking `[x]` Stage 6 in `docs/ROADMAP.md`)

1. `tools/n0_isolation_audit.py` **5/5 PASS** (Windows PE + static Linux `x86_64-unknown-linux-musl` ELF, zero Lua/Workshop/MIT/Klei).
2. Clean-from-source cross-platform Release rebuild (`cargo clean` + `tools/cargo_run.ps1 test --workspace --release` exit `0`, `0` warnings, 100% PASS) + static Linux `musl` headless server build exit `0`.
3. **91/91** official Steam DST Stage 6 oracle constants matched verbatim against `.cache/dst_oracle/tuning_evaluated.json` (`evaluated_values`).
4. Live UDP + Vulkan E2E PASS for `tools/v10_e2e_verify.py`: all 6 characters verified, `researchlab2` & `researchlab4` prototyped, minimap + animation clips + audio hooks observed, cold-restart `world_digest` bit-exact parity, **6 distinct valid PNGs** + `<= 2 MiB` watermarked 3x2 `docs/screenshots/opendst_v10_preview.png` visually inspected, `docs/V10_PARITY_REPORT.md` covers 15/15 subsystems honestly; plus prior regression suites (`v05`, `v06`, `v07`, `v08`, `v09`) remain green.
5. Independent zero-context `reviewer` blind audit **PASS** (0 P0/P1 BLOCKERs) -> check off Stage 6 in `docs/ROADMAP.md`, tag `v1.0-vanilla-parity-release`, push `private`, sync `00_Flash_Box/`.
