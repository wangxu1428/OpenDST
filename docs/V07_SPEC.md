# OpenDST v0.7 Specification — Multi-Biome Worldgen, Four Seasons, Temperature/Wetness, Containers & Basic Farming

- **Baseline**: `v0.6-combat-ai-tech` (Stage 2) + `docs/ROADMAP.md` (Stage 3 `v0.7-worldgen-seasons`)
- **License**: `LicenseRef-Freeware-Non-Commercial` (ZERO MIT, ZERO Lua/LuaJIT, ZERO Workshop/Mod hooks, ZERO Klei assets in repo)
- **Strict Backward Compatibility**: All v0.5 (`--scenario day1_survival`, `v05_e2e_verify.py`) and v0.6 (`--scenario v06_survival`, `v06_e2e_verify.py`) tests, plus `ODSS` v1/v2 and `ODSV` v3/v4 persistence loaders MUST keep passing without weakening any assertion.

---

## 1. Pure-Rust Stage 3 Constant Registry (`crates/opendst-sim/src/data.rs`)

Extend `v06_tuning_entries()` with `v07_tuning_entries() -> Vec<(&'static str, f64)>` exporting **at least 121 exact official Steam DST constants** verified against `.cache/dst_oracle/tuning_evaluated.json` (`evaluated_values`):
- **All 22 v0.5 baseline keys** (unchanged): `AXE_USES`, `CALORIES_SMALL`, `CALORIES_TINY`, `CAMPFIRE_FUEL_MAX`, `CAMPFIRE_FUEL_START`, `EVERGREEN_CHOPS_NORMAL`, `EVERGREEN_CHOPS_SMALL`, `EVERGREEN_CHOPS_TALL`, `HEALING_TINY`, `LARGE_FUEL`, `MED_FUEL`, `SANITY_NIGHT_DARK`, `SANITY_NIGHT_MID`, `SEG_TIME`, `SMALL_FUEL`, `STARVE_KILL_TIME`, `TOTAL_DAY_TIME`, `WILSON_HEALTH`, `WILSON_HUNGER`, `WILSON_HUNGER_RATE`, `WILSON_RUN_SPEED`, `WILSON_SANITY`.
- **99 new Stage 3 keys** (zero overlap with v0.5 or v0.6, all 99 verified verbatim in `.cache/dst_oracle/tuning_evaluated.json`):
  - **Seasons & Day Segments (12)**:
    `AUTUMN_LENGTH=20.0`, `WINTER_LENGTH=15.0`, `SPRING_LENGTH=20.0`, `SUMMER_LENGTH=15.0`,
    `DAY_SEGS_DEFAULT=10.0`, `DUSK_SEGS_DEFAULT=4.0`, `NIGHT_SEGS_DEFAULT=2.0`,
    `SPRING_COMBAT_MOD=1.33`, `SPRING_FIRE_RANGE_MOD=0.67`, `SPRING_GROWTH_MODIFIER=0.75`,
    `SUMMER_RAIN_TEMP=-20.0`, `DAY_HEAT=8.0`.
  - **Temperature & Insulation (24)**:
    `STARTING_TEMP=35.0`, `OVERHEAT_TEMP=70.0`, `MIN_ENTITY_TEMP=-20.0`, `MAX_ENTITY_TEMP=90.0`,
    `FREEZING_KILL_TIME=120.0`, `WILLOW_FREEZING_KILL_TIME=60.0`, `WILLOW_OVERHEAT_KILL_TIME=180.0`,
    `TARGET_SLEEP_TEMP=35.0`,
    `INSULATION_TINY=30.0`, `INSULATION_SMALL=60.0`, `INSULATION_MED=120.0`, `INSULATION_MED_LARGE=180.0`, `INSULATION_LARGE=240.0`,
    `DUSK_INSULATION_BONUS=60.0`, `NIGHT_INSULATION_BONUS=120.0`, `INSULATION_PER_BEARD_BIT=15.0`,
    `WINTERHAT_PERISHTIME=4800.0`, `BEEFALOHAT_PERISHTIME=4800.0`, `EARMUFF_PERISHTIME=2400.0`, `STRAWHAT_PERISHTIME=2400.0`,
    `HOT_FOOD_BONUS_TEMP=40.0`, `COLD_FOOD_BONUS_TEMP=-40.0`,
    `HEATROCK_NUMUSES=8.0`, `HEAT_ROCK_CARRIED_BONUS_HEAT_FACTOR=2.1`.
  - **Rain, Wetness, Waterproofness & Lightning (27)**:
    `MAX_WETNESS=100.0`, `MOISTURE_WET_THRESHOLD=35.0`, `MOISTURE_DRY_THRESHOLD=15.0`,
    `MOISTURE_TEMP_PENALTY=30.0`, `MOISTURE_SANITY_PENALTY_MAX=-0.05555555555555555`,
    `WATERPROOFNESS_SMALL=0.2`, `WATERPROOFNESS_SMALLMED=0.35`, `WATERPROOFNESS_MED=0.5`,
    `WATERPROOFNESS_LARGE=0.7`, `WATERPROOFNESS_HUGE=0.9`, `WATERPROOFNESS_ABSOLUTE=1.0`,
    `WET_TIME=10.0`, `DRY_TIME=10.0`, `WET_ITEM_DAPPERNESS=-0.1`, `WET_EMPTY_SLOT_DAPPERNESS=-0.2`,
    `WET_FUEL_PENALTY=0.75`, `WET_HEAT_FACTOR_PENALTY=0.75`,
    `CAMPFIRE_RAIN_RATE=2.5`, `FIREPIT_RAIN_RATE=2.0`, `TORCH_RAIN_RATE=1.5`,
    `UMBRELLA_PERISHTIME=2880.0`, `UMBRELLA_USES=20.0`, `EYEBRELLA_PERISHTIME=4320.0`,
    `RAINCOAT_PERISHTIME=4800.0`, `RAINHAT_PERISHTIME=4800.0`,
    `LIGHTNING_DAMAGE=10.0`, `LIGHTNING_STRIKE_RADIUS=3.0`.
  - **Perishables, Containers, Farming & Regrowth (36)**:
    `PERISH_TWO_DAY=960.0`, `PERISH_FASTISH=3840.0`, `PERISH_SUPERSLOW=19200.0`,
    `PERISH_FRIDGE_MULT=0.5`, `PERISH_WINTER_MULT=0.75`, `PERISH_SUMMER_MULT=1.25`,
    `PERISH_GROUND_MULT=1.5`, `PERISH_GLOBAL_MULT=1.0`, `PERISH_WET_MULT=1.3`, `PERISH_SALTBOX_MULT=0.25`,
    `PERISH_FRESH=0.5`, `PERISH_STALE=0.2`,
    `STALE_FOOD_HUNGER=0.667`, `STALE_FOOD_HEALTH=0.333`, `SPOILED_HUNGER=-10.0`, `SPOILED_HEALTH=-1.0`,
    `STACK_SIZE_TINYITEM=60.0`,
    `CROP_RAIN_BONUS=3.0`, `CROP_DARK_WITHER_TIME=720.0`, `MIN_CROP_GROW_TEMP=5.0`, `SEEDS_GROW_TIME=1800.0`,
    `SOIL_MAX_MOISTURE_VALUE=100.0`, `SOIL_MOISTURE_UPDATE_TIME=5.0`,
    `STARTING_NUTRIENTS_MIN=20.0`, `STARTING_NUTRIENTS_MAX=40.0`,
    `POOP_SOILCYCLES=10.0`, `COMPOST_SOILCYCLES=10.0`,
    `FARM_PLANT_CONSUME_NUTRIENT_LOW=2.0`, `FARM_PLANT_CONSUME_NUTRIENT_MED=4.0`, `FARM_PLANT_CONSUME_NUTRIENT_HIGH=8.0`,
    `SOIL_MAX_DRYING_TEMP=70.0`, `SOIL_MAX_TEMP_DRY_RATE=-0.05`,
    `GRASS_REGROW_TIME=1440.0`, `SAPLING_REGROW_TIME=1920.0`, `BERRY_REGROW_TIME=1440.0`, `REEDS_REGROW_TIME=1440.0`.
- **Derived Vanilla Rule (NOT in `evaluated_values`, explicitly flagged)**:
  - `OVERHEAT_KILL_TIME = 120.0` (matches vanilla DST `tuning.lua` default equal to `FREEZING_KILL_TIME`; note `.cache/dst_oracle/tuning_evaluated.json` only emits `WILLOW_OVERHEAT_KILL_TIME=180.0`, so `OVERHEAT_KILL_TIME` is documented as derived rather than included in the strict oracle-exact matcher).
  - Recommended: `v07_tuning_entries()` retains the 46 v0.6 keys as well (total `167` matched keys, all `>= 121` required).

### Official `GROUND` Tile IDs (`.cache/dst_oracle/world_tiles.json`)
`world_tiles.json` contains **76 named entries** (**75 distinct numeric IDs**; `OCEAN_COASTAL` and `OCEAN_START` both equal `201`). `crates/opendst-world/src/worldsim.rs` (`pub mod world_tiles`) MUST expose all 76 constants matching verbatim, and export `world_tile_entries() -> [(&'static str, u16); 76]` for automated verification:

| Range / Category | Exact `NAME = ID` entries |
|---|---|
| Core Overworld Biomes | `IMPASSABLE=1`, `ROAD=2`, `ROCKY=3`, `DIRT=4`, `SAVANNA=5`, `GRASS=6`, `FOREST=7`, `MARSH=8`, `WEB=9`, `DECIDUOUS=30`, `DESERT_DIRT=31`, `PEBBLEBEACH=42`, `METEOR=43`, `SHELLBEACH=44`, `FARMING_SOIL=47` |
| Crafted Floors | `WOODFLOOR=10`, `CARPET=11`, `CHECKER=12`, `SCALE=32` |
| Cave / Ruins (IDs reserved for v0.9) | `CAVE=13`, `FUNGUS=14`, `SINKHOLE=15`, `UNDERROCK=16`, `MUD=17`, `BRICK=18`, `BRICK_GLOW=19`, `TILES=20`, `TILES_GLOW=21`, `TRIM=22`, `TRIM_GLOW=23`, `FUNGUSRED=24`, `FUNGUSGREEN=25`, `ARCHIVE=45`, `FUNGUSMOON=46` |
| Event / Noise / Wall / Fake | `LAVAARENA_FLOOR=33`, `LAVAARENA_TRIM=34`, `QUAGMIRE_PEATFOREST=35`, `QUAGMIRE_PARKFIELD=36`, `QUAGMIRE_PARKSTONE=37`, `QUAGMIRE_GATEWAY=38`, `QUAGMIRE_SOIL=39`, `QUAGMIRE_CITYSTONE=41`, `FUNGUSMOON_NOISE=120`, `METEORMINE_NOISE=121`, `METEORCOAST_NOISE=122`, `DIRT_NOISE=123`, `ABYSS_NOISE=124`, `GROUND_NOISE=125`, `CAVE_NOISE=126`, `FUNGUS_NOISE=127`, `UNDERGROUND=128`, `WALL_ROCKY=151`, `WALL_DIRT=152`, `WALL_MARSH=153`, `WALL_CAVE=154`, `WALL_FUNGUS=155`, `WALL_SINKHOLE=156`, `WALL_MUD=157`, `WALL_TOP=158`, `WALL_WOOD=159`, `WALL_HUNESTONE=160`, `WALL_HUNESTONE_GLOW=161`, `WALL_STONEEYE=162`, `WALL_STONEEYE_GLOW=163`, `FAKE_GROUND=200` |
| Ocean Rings | `OCEAN_COASTAL=201`, `OCEAN_START=201`, `OCEAN_COASTAL_SHORE=202`, `OCEAN_SWELL=203`, `OCEAN_ROUGH=204`, `OCEAN_BRINEPOOL=205`, `OCEAN_BRINEPOOL_SHORE=206`, `OCEAN_HAZARDOUS=207`, `OCEAN_WATERLOG=208`, `OCEAN_END=247` |
| Sentinel | `INVALID=65535` |

---

## 2. Deterministic Multi-Biome World Generator (`crates/opendst-world/src/worldgen.rs`)

Pure-Rust, zero Lua, zero global RNG, 100% reproducible given `(seed: u64, config: WorldGenConfig)`. Builds on `crates/opendst-world/src/worldsim.rs` (`perlin_3d`, Voronoi/graph rasterizer, `world_tiles`) and outputs `(ServerMap, WorldGenManifest, Vec<WorldSpawn>)`.

- **Default Continent Grid (`--scenario v07_world`)**:
  - `width = 128`, `height = 128`, `tile_scale = 4.0` (512 × 512 world units; configurable up to `425 × 425` vanilla standard).
  - Radial landmass mask + multi-octave `perlin_3d` coastline perturbation so the outer border is always navigable/impassable ocean rings: `OCEAN_COASTAL_SHORE (202)` → `OCEAN_COASTAL (201)` → `OCEAN_SWELL (203)` → `OCEAN_ROUGH (204)` → `OCEAN_HAZARDOUS (207)` at map edge.
- **Required Biomes (7 distinct regions assigned via deterministic seeded Voronoi centroids)**:
  1. `Forest` (`FOREST=7`): dense evergreens, twigs, spiders near outer rim.
  2. `Grasslands` (`GRASS=6`): guaranteed spawn clearing (`radius >= 6` tiles, zero hostile mobs inside `12` world units of spawn!), berry bushes, grass tufts, carrots/seeds, flint.
  3. `Savanna` (`SAVANNA=5`): high grass density, flat open sightlines.
  4. `Rocky` (`ROCKY=3`): boulders (`rock1` yielding rocks/flint/gold), low vegetation.
  5. `Marsh` (`MARSH=8`): reeds, sparse turf, distinct teal/mud palette.
  6. `Deciduous` (`DECIDUOUS=30`): birchnut/mixed canopy tint, rich autumn palette.
  7. `Mosaic` (blended `GRASS=6`, `FOREST=7`, `ROCKY=3`, `DIRT=4` patches): transitional mineral/flora band.
- **Road Topology**:
  - Deterministic minimum-spanning-tree + 1 loop edge connecting spawn (`Grasslands`) to at least 3 biome centroids, rasterized as `ROAD=2` (`1–2` tiles wide). Standing on `ROAD=2` grants the vanilla speed bonus (`1.3×` walk/run speed).
- **Tile Walkability & Serialization**:
  - Land tiles (`ROAD`, `ROCKY`, `DIRT`, `SAVANNA`, `GRASS`, `FOREST`, `MARSH`, `WEB`, `DECIDUOUS`, `WOODFLOOR`, `CARPET`, `CHECKER`, `FARMING_SOIL`, etc.) are walkable; `IMPASSABLE=1`, `INVALID=65535`, and `OCEAN_* (201..=247)` block player movement in authoritative physics.
  - `WorldGenManifest` records `seed`, `width`, `height`, `tile_scale`, `biome_tile_counts: BTreeMap<u16, u32>`, `road_tiles: u32`, `ocean_tiles: u32`, `spawn_tile: (u32, u32)`, `map_sha256_prefix: u64`.
- **Vulkan Client Rendering (`opendst-client`)**:
  - Replace single-tone Day-1 ground with biome-keyed procedural pure-Rust tile textures/colors (`FOREST`, `GRASS`, `SAVANNA`, `ROCKY`, `MARSH`, `DECIDUOUS`, `DIRT`, `ROAD`, `FARMING_SOIL`, `OCEAN_*`) — **zero Klei `.tex` assets**.
  - Render a corner **minimap chunk widget** (`64×64` or `128×128` downsampled biome texture) updating fog-of-war/visited chunks as the player traverses biomes.

---

## 3. Four-Season Calendar, Day Segments, Temperature & Wetness

### 3.1 Seasons & Day/Dusk/Night Segment Table
Total day = `TOTAL_DAY_TIME = 480.0s` = `16 × SEG_TIME (30.0s)`. Cycle order: `Autumn (0)` → `Winter (1)` → `Spring (2)` → `Summer (3)` (default lengths: `20 / 15 / 20 / 15` = 70-day year; `--scenario v07_world` starts Day 1 Autumn and supports deterministic admin/test clock advance `SetSeasonDay` gated to server/E2E scenario driver).

| Season | Length (days) | Day / Dusk / Night segs | Ambient Base Temp Curve (°C) | Weather / Gameplay Mods |
|---|---:|---|---|---|
| `Autumn` | `20` | `10 / 4 / 2` | `15°C`..`25°C` (mild, ramps down in last 3 days) | Low rain chance, `PERISH_GLOBAL_MULT=1.0` |
| `Winter` | `15` | `6 / 4 / 6` (min day `5` at solstice) | `-15°C`..`5°C` (sub-zero nights) | Snow/no rain, `PERISH_WINTER_MULT=0.75`, crops pause if `< MIN_CROP_GROW_TEMP (5°C)` |
| `Spring` | `20` | `10 / 4 / 2` | `8°C`..`20°C` | Frequent rain, `SPRING_GROWTH_MODIFIER=0.75` (25% faster regrowth), `SPRING_FIRE_RANGE_MOD=0.67`, `SPRING_COMBAT_MOD=1.33` |
| `Summer` | `15` | `12 / 2 / 2` | `35°C`..`78°C` (peaks afternoon) | High heat + occasional rain (`SUMMER_RAIN_TEMP=-20°C`), `PERISH_SUMMER_MULT=1.25` |

### 3.2 Temperature Model (`crates/opendst-sim/src/climate.rs`)
- Player `temperature_c: f32` initialized to `STARTING_TEMP = 35.0°C`, clamped to `[MIN_ENTITY_TEMP (-20.0), MAX_ENTITY_TEMP (90.0)]`.
- Deterministic target temperature per tick:
  - `ambient = seasonal_ambient(season, season_day, time_of_day) + rain_cooling (SUMMER_RAIN_TEMP when summer rain) + wetness_penalty (-MOISTURE_TEMP_PENALTY * (wetness / MAX_WETNESS))`.
  - Nearby heat sources add radial warmth scaled by `(1.0 - dist / radius)` (lit `campfire`, `firepit`, carried `torch`, held/ground `heatrock` using `HEAT_ROCK_CARRIED_BONUS_HEAT_FACTOR=2.1`).
  - Approach rate toward `ambient` is slowed by equipped insulation: `total_insulation = head_insulation + body_insulation` (plus `DUSK_INSULATION_BONUS=60` / `NIGHT_INSULATION_BONUS=120` when facing cold dusk/night deltas).
  - Freezing damage: when `temperature_c <= 0.0`, apply `-(WILSON_HEALTH / FREEZING_KILL_TIME) * dt` = `-1.25 HP/s` (`FREEZING_KILL_TIME=120.0`).
  - Overheat damage: when `temperature_c >= OVERHEAT_TEMP (70.0)`, apply `-(WILSON_HEALTH / OVERHEAT_KILL_TIME) * dt` = `-1.25 HP/s` (derived `120.0s`).
  - Hot/cold foods apply `HOT_FOOD_BONUS_TEMP (+40.0)` / `COLD_FOOD_BONUS_TEMP (-40.0)` as transient thermal delta buffer (clamped).
- **New Thermal Gear `ItemKind` Codes** (preserving v0.5 `0..=7` and v0.6 `8..=32`):
  - `WinterHat=33` (`INSULATION_MED=120.0`, `WINTERHAT_PERISHTIME=4800.0`, head slot)
  - `BeefaloHat=34` (`INSULATION_LARGE=240.0`, `BEEFALOHAT_PERISHTIME=4800.0`, head slot)
  - `EarmuffsHat=35` (`INSULATION_SMALL=60.0`, `EARMUFF_PERISHTIME=2400.0`, head slot)
  - `StrawHat=36` (`INSULATION_SMALL=60.0` summer heat, `WATERPROOFNESS_SMALL=0.2`, `STRAWHAT_PERISHTIME=2400.0`, head slot)
  - `Umbrella=37` (`WATERPROOFNESS_HUGE=0.9`, `UMBRELLA_USES=20.0` / `UMBRELLA_PERISHTIME=2880.0`, hands slot)
  - `RainHat=38` (`WATERPROOFNESS_LARGE=0.7`, `RAINHAT_PERISHTIME=4800.0`, head slot)
  - `RainCoat=39` (`WATERPROOFNESS_ABSOLUTE=1.0`, `RAINCOAT_PERISHTIME=4800.0`, body slot)
  - `HeatRock=40` (`HEATROCK_NUMUSES=8.0`, carries temperature toward/from fire & player)

### 3.3 Rain, Wetness & Lightning
- `wetness: f32` in `[0.0, MAX_WETNESS (100.0)]`; player counts as **wet** when `wetness >= MOISTURE_WET_THRESHOLD (35.0)` and dries clear below `MOISTURE_DRY_THRESHOLD (15.0)`.
- While raining (`rain_rate: f32` in `[0.0, 1.0]`):
  - Player gains moisture scaled by `1.0 - max(head_waterproof, body_waterproof, hands_waterproof)` (capped at `WATERPROOFNESS_ABSOLUTE=1.0`).
  - Wetness drains sanity up to `MOISTURE_SANITY_PENALTY_MAX` per second (scaled by wet ratio), lowers target temperature by up to `MOISTURE_TEMP_PENALTY (30.0) * (wetness / 100.0)`, and multiplies perishable decay by `PERISH_WET_MULT (1.3)`.
  - Lit fires burn faster under rain: `CAMPFIRE_RAIN_RATE=2.5`, `FIREPIT_RAIN_RATE=2.0`, `TORCH_RAIN_RATE=1.5`.
- When rain stops (or player stands near a lit fire / full waterproof): dryness recovers monotonically toward `0.0`.
- Lightning scheduler during Spring/rain storms: deterministic tick cooldown, telegraphs flash + optional strike within `LIGHTNING_STRIKE_RADIUS=3.0` dealing `LIGHTNING_DAMAGE=10.0` (avoided if near lightning rod or indoors/test safe radius).

---

## 4. Containers (`backpack`, `treasurechest`, `icebox`) & Basic Farming (`farm_plot`)

- **New `ItemKind` Codes**:
  - `Backpack=41` (body slot, adds **+8 overflow inventory slots** -> 23 total accessible slots; cannot be placed inside itself).
  - `Seeds=42` (`STACK_SIZE_SMALLITEM=40.0`, plantable into `farm_plot`).
  - `Poop=43` (fertilizer: restores `POOP_SOILCYCLES=10` soil nutrient cycles).
  - `Carrot=44`, `CarrotCooked=45` (harvestable basic crop outputs; perishable).
- **New Structures (`StructureKind`)**:
  - `TreasureChest=14` (**9 storage slots**, recipe: `3 Boards`, Tier 1 `ScienceOne`).
  - `IceBox=15` (**9 storage slots**, recipe: `2 GoldNugget + 1 Gears + 1 Boards` — for v0.7 standalone testing, pre-stocked `gears` spawn or `2 GoldNugget + 2 CutStone + 1 Boards` option; stored perishables decay at `PERISH_FRIDGE_MULT=0.5`).
  - `FarmPlot=16` (`FARMING_SOIL=47` tile visual, tracks `soil_moisture: f32` in `[0, SOIL_MAX_MOISTURE_VALUE (100.0)]`, `nutrients: f32` starting in `[STARTING_NUTRIENTS_MIN (20.0), STARTING_NUTRIENTS_MAX (40.0)]`, `crop_kind: u8`, `growth_pct: f32` in `[0.0, 1.0]`, `stage: u8` (`0=empty, 1=seeded, 2=sprout, 3=grown, 4=withered`)).
- **Recipe & Container Rules**:
  - `Backpack` recipe: `4 CutGrass + 4 Twigs` (Tier 1 `ScienceOne`).
  - `WinterHat`: `4 BeefaloWool/Silk + 4 Silk` (uses `4 Silk + 4 CutGrass` fallback? Keep explicit: v0.7 scenario spawns wool/silk; prefer `4 Silk + 4 Twigs` or `BeefaloWool=46` item code in `v07_world` so official materials work cleanly!).
  - `Umbrella`: `6 Twigs + 1 PigSkin + 2 Silk` (`PigSkin=47` dropped/spawned in `v07_world`).
  - **Container Interaction Commands (`NetCommandKind`)**:
    - `ContainerTransfer { container_id: u32, slot: u8, to_container: bool }` (tag `10`): atomic authoritative transfer with bounds & capacity check (zero item duplication/loss!).
    - `FarmInteract { plot_id: u32, action: u8, item_slot: u8 }` (tag `11`): `0=plant_seeds`, `1=water`, `2=fertilize(poop)`, `3=harvest`.
  - **Perish Multiplier Stacking** (applied per tick to perishable inventory & container slots):
    - `mult = PERISH_GLOBAL_MULT (1.0)`
    - `× PERISH_WINTER_MULT (0.75)` in Winter OR `× PERISH_SUMMER_MULT (1.25)` in Summer
    - `× PERISH_FRIDGE_MULT (0.5)` inside `IceBox`
    - `× PERISH_WET_MULT (1.3)` when player/container is wet (`>= MOISTURE_WET_THRESHOLD`)
    - `× PERISH_GROUND_MULT (1.5)` for dropped ground items
  - **Crop Growth Rule**:
    - When `stage` is `1` or `2` and `ambient_temp >= MIN_CROP_GROW_TEMP (5.0)`:
      - Rain adds `CROP_RAIN_BONUS (3.0)` moisture/tick; dry hot weather drains moisture toward `SOIL_MAX_DRYING_TEMP (70.0)`.
      - Progress advances inversely with `SEEDS_GROW_TIME=1800.0` (accelerated by `1.0 / SPRING_GROWTH_MODIFIER` in Spring and wet/fertilized soil bonus; `--time-scale` scales cleanly so E2E verifies full sprout → harvest cycle).
      - Harvesting `stage == 3` yields `1 Carrot + 1 Seeds` deterministically and resets plot to `stage == 0`.

---

## 5. Persistence Schema v5 (`ODSV` version `5`)

- Bump `SURVIVAL_PERSISTENCE_SCHEMA_VERSION` from `4` → `5` (`ODSV` header stays `40` bytes: magic + schema + tick + digest + payload_len + CRC32).
- Strictly backward compatible: loader MUST still read `ODSS` v1/v2 and `ODSV` v3/v4 saves.
- Schema v5 payload persists ALL v0.6 state PLUS:
  - `worldgen_seed: u64`, `world_width: u32`, `world_height: u32`, `world_tiles: Vec<u16>` (or compact RLE of `ServerMap` + manifest digest so cold restart restores exact multi-biome map & road tiles!).
  - `season: u8`, `season_day: u16`, `rain_rate: f32`, `next_lightning_tick: u64`.
  - Per-player `temperature_c: f32`, `wetness: f32`, `head_item: u8`, `head_uses: u16`, `backpack_slots: Vec<InvSlot>`, `biomes_visited_mask: u16`.
  - All `containers: Vec<ContainerState>` (`TreasureChest`/`IceBox` ID, kind, pos, 9 slots with `freshness_permille`).
  - All `farm_plots: Vec<FarmPlotState>` (ID, pos, moisture, nutrients, crop_kind, growth_pct, stage).
- `world_digest` includes season, rain_rate quantized, tile map checksum, player temp/wetness/head/backpack, containers, and farm plots so any silent drift across cold restart fails bit-exact parity immediately!

---

## 6. Networking, `--scenario v07_world` & 6 Vulkan E2E Screenshots

- **Protocol Extension (`PlayerHudSnapshot`, PacketKind `13`, `PacketKind::3` still rejected)**:
  - Add: `season: u8`, `season_day: u16`, `ambient_temp_c_x10: i16`, `player_temp_c_x10: i16`, `wetness_u8: u8`, `rain_rate_u8: u8`, `current_tile_id: u16`, `head_item: u8`, `head_uses: u16`, `backpack_item_count: u8`, `chest_item_count: u8`, `farm_stage: u8`, `farm_growth_u8: u8`, `biomes_visited_mask: u16`.
- **`--scenario v07_world`** in `opendst-server`:
  - Uses `worldgen::generate_world(seed, default_v07_config())` (128×128 continent with all 7 biomes, ocean rings, and road network).
  - Pre-spawns safe Grasslands clearing containing starter `researchlab` (or materials), `firepit` materials, `seeds`, `poop`, `winterhat`/`umbrella` or crafting materials, plus reachable road leading across >= 4 biomes to the ocean shoreline.
- **Vulkan Client (`opendst-client`)**:
  - Multi-biome procedural tile rendering + corner minimap chunk view + HUD showing `OPENDST V0.7 ENGINE`, Season/Day/Phase, Ambient/Body Temp (`°C`), Wetness (`%` + Rain badge), Head/Hands/Body gear, Backpack/Chest slots count, Farm plot status, Current Tile Name (`GRASS`, `FOREST`, `ROAD`, etc.).
  - Real-UDP E2E drivers:
    - `--play-v07-e2e --connect 127.0.0.1:<port> --screenshots-dir <dir> --json`
    - `--play-v07-reconnect-check --connect 127.0.0.1:<port2> --screenshots-dir <dir> --json`
  - **6 Required Distinct Vulkan Screenshots** (`docs/screenshots/v07/`):
    1. `01_biomes_worldgen.png` — Spawn clearing + multi-biome horizon + minimap widget visible.
    2. `02_road_and_coast.png` — Player standing on `ROAD` / coastline looking across `OCEAN_COASTAL` after visiting `>= 4` biomes.
    3. `03_winter_freeze_warm.png` — Winter season active (`< 0°C` ambient), `winterhat`/`beefalohat` equipped, warming beside lit `firepit`.
    4. `04_spring_rain_umbrella.png` — Spring rain active (`rain_rate > 0`), `umbrella`/`rainhat` equipped keeping wetness under control.
    5. `05_containers_and_farm.png` — `backpack` equipped, `treasurechest` / `icebox` populated with stored items, `farm_plot` showing planted/grown crop.
    6. `06_reconnected_v07.png` — Post cold-restart reconnect HUD showing `RECONNECTED`, exact preserved season/temp/wetness/backpack/chest/farm & `world_digest`.
  - **Contact Sheet**: `docs/screenshots/opendst_v07_preview.png`, 3×2 grid, `<= 2 MiB`, top banner `OpenDST v0.7 E2E  |  Round N | YYYY-MM-DD HH:MM`.

---

## 7. Mandatory 5-Gate Exit Criteria (Before Checking `[x]` in `docs/ROADMAP.md`)

1. **Isolation Gate**: `tools/n0_isolation_audit.py` **5/5 PASS** (Windows PE + Linux `x86_64-unknown-linux-musl` static ELF; zero Lua/Workshop/MIT/Klei assets).
2. **Build & Test Gate**: `tools/cargo_run.ps1 test --workspace --release` **exit 0, 0 warnings, 100% PASS** (including deterministic worldgen seed-parity tests, v1/v2/v3/v4 backward-compat save tests, and Schema v5 roundtrip tests) + Linux `musl` build **exit 0**.
3. **Oracle Parity Gate**: `tools/v07_e2e_verify.py` matches **`>= 121`** official Steam DST constants (all 22 v0.5 baseline + all 99 Stage 3 keys, 0 mismatch, 0 missing) AND **`76/76`** official `world_tiles.json` tile IDs.
4. **Live E2E & Visual Gate**: Real-UDP + real-Vulkan PASS for `tools/v07_e2e_verify.py` (6 distinct valid PNGs + `<= 2 MiB` watermarked `docs/screenshots/opendst_v07_preview.png` inspected visually) AND regression PASS for `tools/v05_e2e_verify.py` and `tools/v06_e2e_verify.py`.
5. **Blind Audit Gate**: Independent zero-context `reviewer` blind audit **PASS** (0 P0/P1 BLOCKERs) → update `docs/ROADMAP.md` parity rows (`worldgen`, `tiles_and_biomes`, `seasons_and_weather`, `hunger_sanity_temperature`, `inventory_and_containers`, `farming_and_cooking`), tag `v0.7-worldgen-seasons`, push `private`, sync `00_Flash_Box/`.
