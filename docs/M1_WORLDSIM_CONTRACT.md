# OpenDST v0.3 — M1 `WorldSim` & `worldgen_main.lua` Engineering Contract

> **Scope**: Authoritative zero-guesswork specification for executing official unmodified Steam DST `scripts/worldgen_main.lua` (both **Forest** `"forest"` and **Caves** `"cave"` worlds) inside OpenDST v0.3's per-world isolated Lua runtime (`opendst-lua`) backed by a pure-Rust engine core (`opendst-engine`).
>
> **Verification baseline**: Audited directly against local Steam DST `scripts.zip` (`scripts/worldgen_main.lua`, `scripts/map/*`, `scripts/dumper.lua`, `scripts/tilegroups.lua`, `scripts/constants.lua`, `scripts/mods.lua`, `scripts/modindex.lua`, `scripts/gamelogic.lua`) and verified byte-for-byte against live Steam DST Master (`forest`) and Caves (`cave`) session saves.
>
> **Total `WorldSim` Surface**: **56 unique methods** — all **48** direct `WorldSim:*` methods reported by `tools/audit_scripts_api.py --target WorldSim` **plus 8 aliased methods** invoked through local references (`sim` in `scripts/dumper.lua`, `world` in `scripts/map/ocean_gen.lua` and `scripts/map/object_layout.lua`, `WORLDSIM` in `scripts/map/monkeyisland_worldgen.lua`).

---

## 1. `worldgen_main.lua` Boot Entry, Globals & Output Contract

### 1.1 Execution Model & Strict Global Discipline

`scripts/worldgen_main.lua` is a self-contained script executed top-to-bottom in a **fresh, isolated `mlua::Lua` VM** (separate from gameplay `main.lua`, zero process-global statics).

Key lifecycle phases executed by `scripts/worldgen_main.lua`:
1. Overrides `package.path = "scripts\\?.lua;scriptlibs\\?.lua"`, resets `package.assetpath = { { path = "" } }`, seeds `SEED = SetWorldGenSeed(SEED)` (via `math.randomseed(seed); math.random()`), and sets `WORLDGEN_MAIN = 1`, `POT_GENERATION = false`.
2. Inserts a custom `package.loaders[2]` loader (`loadfn`) that parses `MODS_ROOT` and calls `kleiloadlua(filename, manifest, original_filename)`.
3. If `TheSim` is truthy, overrides global `loadfile(filename)` to call `kleiloadlua(filename)`.
4. Defines platform predicates (`IsConsole`, `IsNotConsole`, `IsPS4`, `IsPS5`, `IsXB1`, `IsSteam`, `IsLinux`, `IsRail`, `IsSteamDeck`) and `ValidateLineNumber`.
5. Requires core libraries (`stacktrace`, `simutil`, **`strict`**, `debugprint`) and registers `AddPrintLogger(function(...) WorldSim:LuaPrint(...) end)`.
6. Requires `debugtools`, `json`, `vector3`, `class`, `util`, `datagrid`, `ocean_util`, **`dlcsupport_worldgen`** (which **immediately** calls `json.decode(GEN_PARAMETERS or {})` and `SetDLCEnabled(parameters.DLCEnabled)`!), `constants`, `tuning`, `strings`, `dlcsupport_strings`, `prefabs`, `tiledefs`, **`tilegroups`**, `profiler`, **`dumper`**, `savefileupgrades`, `mods`, `modindex`, `map/tasks`, `map/levels`, `map/rooms`, `map/tasksets`, `map/forest_map`, `map/startlocations`, `prefabswaps`.
7. Decodes `GEN_MODDATA` via `json.decode(GEN_MODDATA)`; if non-nil, calls `KnownModIndex:RestoreCachedSaveData(moddata.index)` and `ModManager:LoadMods(true)` (which invokes `kleiregistermods(self.mods)`).
8. Calls `SetWorldGenSeed(SEED)` a second time after module loading so generation RNG starts deterministically from `SEED`.
9. Ends with `return LoadParametersAndGenerate(false)`, which decodes `GEN_PARAMETERS`, calls `SetDLCEnabled(world_gen_data.DLCEnabled)`, runs `GenerateNew(false, world_gen_data)` (retrying up to `maxtries = 5` with `collectgarbage("collect"); WorldSim:ResetAll()` on any `nil` return from `forest_map.Generate`), injects pocket-dimension world entities (`require("worldentities").AddWorldEntities(savedata)`), serializes each top-level section via `DataDumper(...)`, and **returns the serialized Lua table `data` directly as the chunk return value**.

> **CRITICAL `strict.lua` Trap**: Once `require("strict")` runs (mid-way through `worldgen_main.lua`), reading or writing any undeclared nil global inside a function throws `variable '<name>' is not declared`. Every global listed in §1.2 **must** be initialized in `_G` before executing `scripts/worldgen_main.lua`.

---

### 1.2 Pre-Boot Global Environment Contract (Must Exist Before Loading `worldgen_main.lua`)

| Global Name | Required Type | Default / Expected Value | Notes & Pitfalls |
| :--- | :--- | :--- | :--- |
| `GEN_PARAMETERS` | `string` (JSON) | Valid JSON string (see §1.3) | Decoded **twice**: first inside `dlcsupport_worldgen.lua` at require-time, then in `LoadParametersAndGenerate`. Must be non-nil, non-empty JSON object. |
| `GEN_MODDATA` | `string` (JSON) | `"{}"` (vanilla / no mods) | Decoded via `json.decode(GEN_MODDATA)`. Using `"{}"` yields `moddata.index == nil`, preserving `KnownModIndex`'s default `savedata`/`modsettings` and cleanly running `ModManager:LoadMods(true)` (`ModManager.worldgen = true`). Do **not** pass `{"index":{}}` without `savedata` & `modsettings` subtables. |
| `SEED` | `number` or `nil` | `u32` / `f64` seed (e.g. `123456`) | Passed into `SetWorldGenSeed(SEED)` twice (`math.randomseed`). Provide an explicit integer for reproducible generation. |
| `PLATFORM` | `string` | `"WIN32_STEAM"` (or `"LINUX_STEAM"`, `"OSX_STEAM"`) | Controls `world_size` table in `forest_map.lua` (`"PS4"` uses smaller sizes) and platform predicates. |
| `BRANCH` | `string` | `"release"` (or `"dev"`) | Controls `PRETTY_PRINT = (BRANCH == "dev")`. When `"release"`, `DataDumper` runs in `fastmode = true` and uses `WorldSim`'s SaveBuffer methods (`InitSaveString`/`AppendSaveString`/`RemoveLastCommaSaveString`/`GetSaveString`). |
| `CONFIGURATION` | `string` | `"PRODUCTION"` | Standard DST build configuration constant. |
| `APP_REGION` | `string` | `"NONE"` | Read by core scripts (`constants.lua` / `util.lua`). |
| `APP_VERSION` | `string` | `"0"` (or OpenDST build tag) | Read inside `GenerateNew()` under `strict.lua` -> must be non-nil! |
| `APP_BUILD_DATE` | `string` | `"0"` | Read inside `GenerateNew()` under `strict.lua` -> must be non-nil! |
| `APP_BUILD_TIME` | `string` | `"0"` | Read inside `GenerateNew()` under `strict.lua` -> must be non-nil! |
| `MODS_ROOT` | `string` | `"../mods/"` | Concatenated directly inside `worldgen_main.lua`'s custom `package.loaders[2]` (`loadfn`) and `mods.lua`. **Crash if nil.** |
| `IS_STEAM_DECK` | `boolean` | `false` | Read by `IsSteamDeck()` under `strict.lua`. |
| `MODS_ENABLED` | `boolean` | `false` | Standard flag checked by core utilities. |
| `CHEATS_ENABLED` | `boolean` | `false` | Standard flag checked by core utilities. |
| `DEBUG_MODE` | `boolean` | `false` | Standard flag checked by core utilities. |
| `RUN_GLOBAL_INIT` | `boolean` | `false` | Checked by some shared scripts; keep declared as `false` in worldgen. |
| `FRAMES` | `number` | `1.0 / 30.0` | Referenced by `tuning.lua` / shared utility modules. |
| `WorldSim` | `UserData` (or table) | Isolated per-world `WorldSim` instance | Implements all **56** methods in §2. |
| `TileGroupManager` | `table` with writable metatable `__index` | `setmetatable({}, { __index = {} })` | **CRITICAL**: `scripts/tilegroups.lua` executes `local mt = getmetatable(TileGroupManager).__index` and defines all 7 tile predicates (`IsLandTile`, `IsOceanTile`, `IsImpassableTile`, `IsInvalidTile`, `IsNoiseTile`, `IsTemporaryTile`, `IsShallowOceanTile`) onto that table, then immediately returns because `WORLDGEN_MAIN ~= nil`. Must have a writable Lua table `__index`. |
| `TheSim` | `table` / `UserData` | Minimal stub (see §3.2) | Checked by `worldgen_main.lua`, `dumper.lua`, `util.lua`, `simutil.lua`, `mods.lua`, `modindex.lua`. |
| `TheNet` | `table` / `UserData` | Minimal stub (see §3.3) | Checked by `mods.lua`, `modindex.lua`, `savefileupgrades.lua`. |
| `TheInventory` | `table` / `UserData` | Minimal stub (`CheckOwnership -> false`) | Checked by `util.lua` / shared scripts. |
| `kleiloadlua` | `function` | `(filename, [manifest, orig]) -> fn \| err_str \| nil` | **CRITICAL FIX REQUIRED in `opendst-lua`**: Must accept 1..3 args and return **`nil` on file-not-found**, `function` on compile success, and `string` **only** on Lua syntax/compile error! Returning a string on missing file breaks `worldgen_main.lua`'s `package.loaders[2]` (`if result then return result end`) and `mods.lua`. |
| `kleifileexists` | `function` | `(path, [manifest, orig]) -> bool` | Checks VFS existence. |
| `kleiregistermods` | `function` | `(mods_table) -> nil` | **Required**: Unconditionally called by `ModManager:LoadMods(true)` even when `mods_table` is empty `{}`. Safe no-op in vanilla worldgen. |
| `resolvefilepath` | `function` | `(path, ...) -> string` | Resolves VFS path (`util.lua` also defines `softresolvefilepath` on top of `kleifileexists` and `package.assetpath`). |
| `perlin` | `function` | `(x, y, z) -> f64 in [0.0, 1.0]` | **Required for Forest ocean gen**: Called by `scripts/map/ocean_gen.lua` (`simplexnoise2d` -> `perlin(freq*x, freq*y, 0)`). Must return deterministic 3D Perlin noise mapped to `[0.0, 1.0]`. |
| `hash` | `function` | `(str) -> u32 as f64` | Klei lowercase 32-bit SDBM hash (already implemented in `opendst-lua`). |
| `getrealtime` | `function` | `() -> f64` | Wall-clock seconds monotonic/epoch float (called by `GetTimeReal()`). |
| `nolineprint` | `function` | `(...) -> nil` | Low-level print sink (also reassigned by `debugprint.lua`). |
| `Asset` | `function` | `(type, file, param) -> table` | Descriptor table `{ type = ..., file = ..., param = ... }` used by `prefabs.lua` / `tiledefs.lua`. |
| `package.loaders` | `table` | `[1] = vfs_loader` | `worldgen_main.lua` inserts its `loadfn` at index 2; `vfs_loader` handles all `scripts/...` modules deterministically without host filesystem leakage. |

---

### 1.3 Exact `GEN_PARAMETERS` JSON Contract (Forest & Caves)

In official DST (`scripts/screens/worldgenscreen.lua` + `scripts/map/levels.lua` + `scripts/map/locations.lua`), `GEN_PARAMETERS` is produced by merging `locations[level.location]` with the chosen level preset (`SURVIVAL_TOGETHER` for Forest, `DST_CAVE` for Caves) via `MergeMapsDeep`, attaching `level_type`, `profile_data`, and `DLCEnabled`, and JSON-encoding the object.

> **Mandatory fields enforced by assertions in `worldgen_main.lua` & `map/level.lua`:**
> - `level_type`: `"SURVIVAL"` (from `LEVELTYPE.SURVIVAL`)
> - `level_data`: non-nil object containing:
>   - `id`: non-nil preset ID string (`"SURVIVAL_TOGETHER"` or `"DST_CAVE"`)
>   - `location`: non-nil location string (`"forest"` or `"cave"`)
>   - `overrides`: non-nil object; **`overrides.task_set` is asserted non-nil** (`"default"` for Forest, `"cave_default"` for Caves)!
> - `DLCEnabled`: object/table mapping DLC numeric IDs (note: Lua `json.decode` decodes JSON objects with string keys unless encoded as a JSON array; in `dlcsupport_worldgen.lua`, `REIGN_OF_GIANTS = 1`, so JSON array `[true]` sets `DLCEnabled[1] = true`, matching `worldgenscreen.lua` where `DLC_LIST = {1}` produces an array `{ [1] = true }`!).

#### 1.3.1 Default **Forest (`"forest"`)** `GEN_PARAMETERS` JSON

```json
{
  "level_type": "SURVIVAL",
  "DLCEnabled": [true],
  "profile_data": {},
  "level_data": {
    "id": "SURVIVAL_TOGETHER",
    "name": "Standard Forest",
    "desc": "The standard Don't Starve experience.",
    "location": "forest",
    "version": 4,
    "overrides": {
      "task_set": "default",
      "start_location": "default",
      "season_start": "default",
      "world_size": "default",
      "layout_mode": "LinkNodesByKeys",
      "wormhole_prefab": "wormhole",
      "roads": "default",
      "keep_disconnected_tiles": true,
      "no_wormholes_to_disconnected_tiles": true,
      "no_joining_islands": true,
      "has_ocean": true
    },
    "required_prefabs": ["multiplayer_portal"],
    "required_setpieces": ["Sculptures_1", "Maxwell5"],
    "numrandom_set_pieces": 4,
    "random_set_pieces": [
      "Sculptures_2", "Sculptures_3", "Sculptures_4", "Sculptures_5",
      "Chessy_1", "Chessy_2", "Chessy_3", "Chessy_4", "Chessy_5", "Chessy_6",
      "Maxwell1", "Maxwell2", "Maxwell3", "Maxwell4", "Maxwell6", "Maxwell7",
      "Warzone_1", "Warzone_2", "Warzone_3"
    ]
  }
}
```

#### 1.3.2 Default **Caves (`"cave"`)** `GEN_PARAMETERS` JSON

```json
{
  "level_type": "SURVIVAL",
  "DLCEnabled": [true],
  "profile_data": {},
  "level_data": {
    "id": "DST_CAVE",
    "name": "The Caves",
    "desc": "Delve into the caves... together!",
    "location": "cave",
    "version": 4,
    "background_node_range": [0, 1],
    "overrides": {
      "task_set": "cave_default",
      "start_location": "caves",
      "season_start": "default",
      "world_size": "default",
      "layout_mode": "RestrictNodesByKey",
      "wormhole_prefab": "tentacle_pillar",
      "roads": "never"
    },
    "required_prefabs": ["multiplayer_portal"]
  }
}
```

#### 1.3.3 `world_size` Override Mapping (`scripts/map/forest_map.lua`)

On non-PS4 platforms (`PLATFORM ~= "PS4"`):
| `overrides.world_size` | `min_size` (tiles) | Grid Dimensions |
| :--- | ---: | :--- |
| `"tiny"` | `1` | `1 × 1` (minimum clamped by sites) |
| `"small"` | `50` | `50 × 50` |
| `"medium"` | `400` | `400 × 400` |
| `"default"` / `"large"` | `425` | `425 × 425` |
| `"huge"` | `450` | `450 × 450` |
| *(omitted / `nil`)* | `350` | `350 × 350` |

---

### 1.4 Exact Return Value & `savedata` Output Contract

Executing `scripts/worldgen_main.lua` returns **either `nil`** (if all 5 retry attempts failed) **or a Lua table `data`** whose fields are serialized Lua chunks (`"return { ... }"`) created by `DataDumper`:

```text
data = {
  map           : string,   -- DataDumper(savedata.map)
  meta          : string,   -- DataDumper(savedata.meta)
  mods          : string,   -- DataDumper(savedata.mods)
  world_network : string,   -- DataDumper(savedata.world_network)
  ents          : {         -- Per-prefab serialized arrays!
    [prefab_name: string] = string  -- DataDumper(savedata.ents[prefab_name])
  }
}
```

Evaluating the serialized chunks (or assembling `return { map = ..., meta = ..., mods = ..., world_network = ..., ents = { ... } }` as Klei's C++ `GenerateNewWorld` harness does before invoking `onComplete(savedata_str)`) yields the exact DST `savedata` schema validated by `CheckMapSaveData(savedata)` and `gamelogic.lua`:

1. **`savedata.map`**:
   - `prefab: string` — `"forest"` or `"cave"`
   - `name: string` — `level.name` (e.g. `"Standard Forest"`)
   - `width: i32`, `height: i32` — tile dimensions (e.g. `425`, `425`)
   - `has_ocean: bool | nil` — `true` for Forest, `nil` for Caves
   - `hideminimap: bool` — `false`
   - `override_level_string: bool` — `false`
   - `tiles: string` — Base64 VRSN v256 `u16_le` tile ID grid (see §1.5)
   - `tiledata: string` — Base64 VRSN v256 2-byte-per-tile variation grid (see §1.5)
   - `nav: string` — Base64 VRSN v256 `u16_le` navigability grid (see §1.5)
   - `adj: string` — legacy island adjacency string (`""`, stripped on save by `gamelogic.lua`)
   - `nodeidtilemap: string` — Base64 VRSN v256 `u16_le` 1-based topology node ID grid (see §1.5)
   - `world_tile_map: table<string, u16>` — output of `GetWorldTileMap()` (e.g. `{ GRASS = 6, IMPASSABLE = 1, ... }`)
   - `roads: table<1..R, { weight: i32, {x1, z1}, {x2, z2}, ... }>` — world-space road polylines (empty `{}` in Caves)
   - `generated: { densities: table }`
   - `topology: table`:
     - `ids: table<1..N, string>` — 1-based list of site IDs (`"Task:idx:RoomName"`)
     - `nodes: table<1..N, { x, y, cent = {cx, cy}, poly = {{px, py}, ...}, type, c = {r,g,b,a}, area, tags }>` — all positions in **world coordinates** (`(tile - dim/2.0) * TILE_SCALE`)
     - `edges: table<1..E, { n1: i32, n2: i32, c = {r,g,b,a} }>` — 1-based indices into `ids`/`nodes`
     - `story_depths: table<1..N, i32>`
     - `colours: table`
     - `level_type: string` (`"SURVIVAL"`)
     - `overrides: table` (deep copy of `current_gen_params`)
     - `override_triggers: table | nil`
2. **`savedata.ents`**:
   - `table<prefab: string, table<1..K, { x: f64, z: f64, y?: f64, data?: table, scenario?: string, id?: i32 }>>`
   - World coordinates use `TILE_SCALE = 4`:
     - `world_x = (tile_x - map_width / 2.0) * 4.0`
     - `world_z = (tile_y - map_height / 2.0) * 4.0`
   - Note: `worldentities.lua` automatically injects pocket dimension containers (e.g. `shadow_container`, `magician_chest`, etc.) at `{ x = 0, z = 0 }`.
   - Required start entity check (`forest_map.lua`): at least one of `spawnpoint_multiplayer`, `multiplayer_portal`, `quagmire_portal`, or `lavaarena_portal` must be present (otherwise generation retries).
3. **`savedata.meta`**:
   - `{ build_version, build_date, build_time, seed, level_id, session_identifier, generated_on_saveversion, saveversion }`
4. **`savedata.world_network`**:
   - `{ persistdata = { ... } }` (season initialization state from `SEASONS[start_season]`)
5. **`savedata.mods`**:
   - Mod records array (`{}` when no mods loaded).

---

### 1.5 Exact Binary Format of `GetEncodedMap` Streams (VRSN v256)

Verified byte-for-byte against live Steam DST Master (`425×425`) and Caves (`425×425`) saves, and 100% compatible with `crates/opendst-formats/src/save.rs`:

Every one of the four binary grid strings (`tiles`, `tiledata`, `nav`, `nodeidtilemap`) is **Standard Base64** (RFC 4648, `base64::engine::general_purpose::STANDARD`) encoding:

```text
Offset  Size           Field / Encoding
------  -------------  --------------------------------------------------------
0..4    4 bytes        ASCII magic: b"VRSN" (0x56 0x52 0x53 0x4E)
4..8    4 bytes        u32 little-endian version = 256 (0x00 0x01 0x00 0x00)
8..9    1 byte         u8 padding/flags = 0 (0x00)
9..end  2 * W * H B    Row-major payload: index = y * width + x (0 <= x < W, 0 <= y < H)
```

Total raw byte length = `9 + 2 * width * height` (for `425×425`: `361,259` raw bytes -> `481,680` Base64 chars).

Per-stream 2-byte cell semantics:

| Stream | Cell Layout (2 bytes / tile) | Exact Semantics Observed in Official DST Saves |
| :--- | :--- | :--- |
| `tiles` | `u16_le` | `WORLD_TILES.*` numeric ID (`1` = `IMPASSABLE`, `2..127` / `256..8448` = land, `201..247` / `10497..14593` = ocean). |
| `tiledata` | `[u8; 2]` (`byte0, byte1`) | `byte0 = 0xFF` (sentinel/no-undertile overlay); `byte1 = 0x80 \| (variation & 0x0F)` (`128..143` deterministic visual variation nibble per tile). |
| `nav` | `u16_le` | `0x7FFF` (`32767`) for impassable / invalid tiles (`IsImpassableTile` or `INVALID`); `0xFFFF` (`65535`) for passable land and ocean tiles. |
| `adj` | `string` (plain / empty) | Return `""` (legacy adjacency field; stripped by `gamelogic.lua` and unused by `Map`). |
| `nodeidtilemap` | `u16_le` | `0` = unassigned / ocean / void; `1..=N` = **1-based** index into `savedata.map.topology.ids` (`ids[node_id]`). |

---

## 2. Complete `WorldSim` API Contract (All 56 Methods)

### 2.1 Coordinate & Constant Conventions

- **Tile grid coordinates**: **0-based** `(x, y)` where `0 <= x < width`, `0 <= y < height`. Floating-point tile coordinates passed to `GetTile` / `SetTile` / `ReserveTile` / `IsTileReserved` / `MakeSafeFromDisconnect` / `SetTileNodeId` are floored (`x.floor() as i32`, `y.floor() as i32`).
- **World-space conversion** (`TILE_SCALE = 4.0`):
  - `world_x = (tile_x - width / 2.0) * 4.0`
  - `world_z = (tile_y - height / 2.0) * 4.0`
  - Inverse (`forest_map.lua:903-904`): `tile_x = world_x / 4.0 + width / 2.0`, `tile_y = world_z / 4.0 + height / 2.0`.
- **Lua array indexing**: **1-based** for every returned table **EXCEPT `GenerateBlendedMap`**, whose returned flat table **MUST be 0-based** (`tbl[y * width + x]` for `x in 0..width-1`, `y in 0..height-1` — see `scripts/map/ocean_gen.lua:299-301`)!
- **Key `WORLD_TILES` constants (`scripts/constants.lua`)**:
  - `INVALID = 65535`, `IMPASSABLE = 1`, `ROAD = 2`, `ROCKY = 3`, `DIRT = 4`, `BRICK = 18`, `FAKE_GROUND = 200`
  - Land ranges: `2..=127` (legacy, of which `110..=127` are noise tiles) and `256..=10496` (of which `8449..=10496` are noise tiles)
  - Ocean ranges: `201..=247` (legacy: `OCEAN_COASTAL=201`, `OCEAN_COASTAL_SHORE=202`, `OCEAN_SWELL=203`, `OCEAN_ROUGH=204`, `OCEAN_BRINEPOOL=205`, `OCEAN_BRINEPOOL_SHORE=206`, `OCEAN_HAZARDOUS=207`, `OCEAN_WATERLOG=208`) and `10497..=14593`
  - Impassable ranges: `1`, `128..=200`, `14594..=18690`
- **Key Graph & Placement Enums (`scripts/constants.lua`)**:
  - `NODE_TYPE`: `Default=0`, `Blank=1`, `Background=2`, `Random=3`, `Blocker=4`, `Room=5`, `BackgroundRoom=6`, `SeparatedRoom=7`
  - `NODE_INTERNAL_CONNECTION_TYPE`: `EdgeCentroid=0`, `EdgeSite=1`, `EdgeEdgeDirect=2`, `EdgeEdgeLeft=3`, `EdgeEdgeRight=4`, `EdgeData=5`
  - `CA_SEED_MODE`: `SEED_RANDOM=0`, `SEED_CENTROID=1`, `SEED_SITE=2`, `SEED_WALLS=3`
  - `MAZE_TYPE`: `MAZE_DFS_4WAY_META=0`, `MAZE_DFS_4WAY=1`, `MAZE_DFS_8WAY=2`, `MAZE_GROWINGTREE_4WAY=3`, `MAZE_GROWINGTREE_8WAY=4`, `MAZE_GROWINGTREE_4WAY_INV=5`
  - `LAYOUT_POSITION`: `RANDOM=0`, `CENTER=1`
  - `PLACE_MASK` (bitflags): `NORMAL=0`, `IGNORE_IMPASSABLE=1`, `IGNORE_BARREN=2`, `IGNORE_RESERVED=4` (combinations `3, 5, 6, 7`)
  - `SetSiteFlags` bitflags (`scripts/map/network.lua:1036-1043`): `0x000002` = `ForceConnected`, `0x000004` = `RoadPoison`
  - `MAZE_CELL_EXITS` bitmask: `NORTH=1`, `EAST=2`, `SOUTH=4`, `WEST=8` (signed in `GetPointsForMetaMaze`: negative = boss room)

---

### 2.2 Alphabetical Master Table — All 56 `WorldSim` Methods

> *(A)* marks the **8 aliased methods** not detected by naive `WorldSim:*` regex scans.

| # | Method | Exact Lua Parameters | Exact Return Tuple | Behavioral Contract |
| :-: | :--- | :--- | :--- | :--- |
| 1 | `AddChild` | `(parent_id: string, child_id: string, ground_tile: u16, r: f64, g: f64, b: f64, a: f64, node_type?: i32 \| string, internal_type?: i32)` | `nil` | Registers/upserts site `child_id` under parent `parent_id` (`"root"` or task ID). Must accept 7, 8, or 9 args; `node_type` may be integer `0..7` (`network.lua`) **or** string `"blank"` (`storygen.lua:771,775,1158` -> `NODE_TYPE.Blank = 1`). Duplicate `(parent_id, child_id)` calls (e.g. `storygen.lua:771,775`) must be idempotent without duplicating the child entry in `GetChildrenForSite`. |
| 2 | `AddExternalLink` | `(node1_id: string, node2_id: string)` | `nil` | Records an inter-task exit edge between `node1_id` and `node2_id` (used for layout springs, connectivity bridging, and `GetWormholes`). |
| 3 | `AddLink` | `(node1_id: string, node2_id: string)` | `nil` | Records an intra-task undirected graph edge between `node1_id` and `node2_id` (used for layout springs, road graph, and connectivity). |
| 4 | `AppendSaveString` *(A)* | `(chunk: string)` | `nil` | Appends raw string bytes `chunk` to the internal SaveBuffer (`scripts/dumper.lua`, 12 call sites via `sim`). |
| 5 | `ClearNodeLinks` | `(node_id: string)` | `nil` | Removes all internal & external graph links incident to `node_id` (called for `"ForceDisconnected"` tagged nodes such as Atrium and region-link blanks). |
| 6 | `ClearSafeFromDisconnect` | `()` | `nil` | Clears all per-tile `safe_from_disconnect` flags after `DetectDisconnect()` completes. |
| 7 | `ConvertToTileMap` | `(min_size: i32)` | `nil` | Rasterizes the committed Voronoi layout onto a `width × height` (`>= min_size`) tile grid. For each site: `Blank` nodes emit `IMPASSABLE`; `Room` / `SeparatedRoom` carve impassable perimeter margins; noise tiles invoke the `SetResolveNoiseFunction(tile, noise_0_1)` Lua callback; land tiles pass through `SetValidateGroundTileFunction(tile)`. Populates per-site tile ownership, centroids, areas, and polygons. |
| 8 | `CreateNodeIdTileMap` | `(ids: table<1..N, string>)` | `nil` | Allocates/fills the `width × height` `u16` `node_id_tile_map`: for each tile owned by site `s`, writes the 1-based index `i` where `ids[i] == s`, else `0`. |
| 9 | `DetectDisconnect` | `()` | `replace_count: i32` | Runs 4-neighbor connected components across all walkable land tiles (treating `FAKE_GROUND` as temporarily traversable during flood fill). Keeps the largest landmass plus any component containing a `safe_from_disconnect` tile; converts all remaining disconnected land tiles **and** all `FAKE_GROUND` tiles to `IMPASSABLE`; returns count of replaced land tiles (`forest_map.lua` aborts if `> floor(w * h * 0.05)`). |
| 10 | `DrawCellLine` | `(node1_id: string, node2_id: string, conn_type: i32, ground_tile: u16, width?: f64 \| nil, safe?: bool)` | `nil` | Draws a 4-connected land corridor (thickness ~2–3 tiles) of `ground_tile` between `node1_id` and `node2_id` (using site/centroid positions per `conn_type`, typically `EdgeSite = 1`). Must accept 4 or 6 args (`arg5` may be `nil`, `arg6` bool: when `true`, marks painted tiles `safe_from_disconnect`). Used for Labyrinth/Maze/Atrium bridges (`BRICK`, `FAKE_GROUND`). |
| 11 | `DrawGroundLine` | `(x1: f64, y1: f64, x2: f64, y2: f64, ground_tile: u16, overwrite?: bool, mark_safe?: bool)` | `nil` | Rasterizes a 4-connected corridor (thickness ~2 tiles) of `ground_tile` from tile `(x1, y1)` to `(x2, y2)`. Used for Caves Archive entrance bridge (`DIRT`, `true`, `true`). |
| 12 | `DrawRoads` | `(join_islands: bool, road_tile: u16)` | `nil` | Computes road paths along graph edges avoiding `RoadPoison` (`0x000004`) sites using `SetRoadParameters`. Stores polylines (index `0` = main cobblestone road with `weight = 3`, indices `1..` = dirt trails with `weight = 1..2`) for `GetRoad`, paints `WORLD_TILES.ROAD` (main) / `road_tile` (trails) onto land tiles, and treats `barren_or_reserved_tile` tiles as barren for `GetPointsForSite`. |
| 13 | `ForceConnectivity` | `(join_islands: bool, is_cave: bool, bridge_tile: u16)` | `nil` | Guarantees every linked pair of non-blank, non-`ForceDisconnected` sites (and all `ForceConnected` `0x000002` sites, plus all separate non-disconnected islands when `join_islands == true`) are connected via 4-connected walkable land bridges painted with validated `bridge_tile` (`WORLD_TILES.ROCKY`). |
| 14 | `GenerateBlendedMap` *(A)* | `(kernel_size: i32, sigma: f64, levels: table<1..K, {u16, f64}>, default_val: f64)` | `(grid: table<0..(W*H-1), f64>, width: i32, height: i32)` | Maps each tile `(x, y)` to `level` matching `levels[k][1] == tile`, else `default_val`, applies a 2D separable Gaussian blur (`kernel_size`, `sigma`, clamped border), and returns **`(grid, width, height)`** where **`grid` is 0-indexed**: `grid[y * width + x]` (`ocean_gen.lua:299-301`). |
| 15 | `GenerateSessionIdentifier` | `()` | `session_id: string` | Returns a 16-char uppercase hex string (e.g. `"4DA468FEFE554319"`) identifying the generated session. |
| 16 | `GetChildrenForSite` | `(site_id: string)` | `children: table<1..K, string>` | Returns a 1-indexed array of direct child site IDs added under `site_id` (empty `{}` if none). |
| 17 | `GetEncodedMap` | `(join_islands: bool)` | `(tiles: string, tiledata: string, nav: string, adj: string, nodeidtilemap: string)` | Encodes the 4 VRSN v256 Base64 map grids + `adj` (`""`) per §1.5. |
| 18 | `GetPointsForMetaMaze` | `(maze_tile_size: i32, node_ids: table<1..K, string>)` | `(xs: table<1..M, i32>, ys: table<1..M, i32>, types: table<1..M, i32>)` | Builds a macro-grid spanning-tree maze snapped to `maze_tile_size` (default `8`) over the union of tiles in `node_ids`. Returns 3 parallel 1-indexed arrays: `(xs[i], ys[i])` bottom-left tile coords and `types[i]` signed bitmask `±(N=1\|E=2\|S=4\|W=8)`. **Guarantee**: at least 3 cells and at least 2 dead-ends (`abs(type) in {1,2,4,8}`), with 1 boss room (`type < 0`) so Caves Ruins & Archive placement (`forest_map.lua:724-758`) never fails on empty `ends`! |
| 19 | `GetPointsForSite` | `(site_id: string)` | `(xs: table<1..M, i32>, ys: table<1..M, i32>, types: table<1..M, u16>)` | Returns 3 parallel 1-indexed arrays of **unreserved**, non-`barren_or_reserved_tile` tiles belonging to `site_id` (shuffled deterministically). `types[i]` is the tile's `WORLD_TILES.*` ID — **except** immediately after `RunCA(site_id, ...)`, when `types[i]` returns the CA layer value (`2..=#translate+1`, matching `room_functions.lua:16-17` indexing `data.translate[type - 1]`). Returns `({}, {}, {})` if empty (never `nil`, or callers checking `#points_x` fail). |
| 20 | `GetRoad` | `(road_idx: i32, join_islands: bool)` | `(num_roads: i32, weight: i32, xs: table<1..P, f64>, ys: table<1..P, f64>)` | **0-based** `road_idx`. Returns total road count, weight (`3` for main road, `1..2` for trails), and parallel 1-indexed tile-coord polyline arrays. If `num_roads == 0` or `road_idx >= num_roads`, returns `(num_roads, 0, {}, {})` (never `nil` tables!). |
| 21 | `GetSaveString` *(A)* | `()` | `serialized: string` | Consumes and returns the accumulated SaveBuffer string (emptying the buffer). |
| 22 | `GetSite` | `(site_id: string)` | `(x: f64, y: f64)` | Returns the site's 2D Voronoi generator position `(x, y)` in layout/tile coordinates. Called **both before** `ConvertToTileMap` (`storygen.lua:684` in `AddRegionsToMainland`) **and after** (`graphnode.lua:144`, `forest_map.lua:762`). |
| 23 | `GetSiteArea` | `(site_id: string)` | `area: i32` | Returns integer tile count owned by `site_id`. **Invariant**: `forest_map.lua:608-612` fails & retries if any non-`LOOP_BLANK_SUB` site has `area < 8`! |
| 24 | `GetSiteCentroid` | `(site_id: string)` | `(cx: f64, cy: f64)` | Returns arithmetic mean `(cx, cy)` of `site_id`'s rasterized tiles in tile coordinates (falls back to site position if empty). |
| 25 | `GetSitePolygon` | `(site_id: string)` | `(poly_x: table<1..V, f64>, poly_y: table<1..V, f64>)` | Returns **two parallel 1-indexed arrays** `(poly_x, poly_y)` of the site's convex Voronoi cell polygon vertices in tile coordinates (at least 3 vertices for non-empty sites). |
| 26 | `GetTile` | `(x: f64, y: f64)` | `tile_id: u16` | Returns `WORLD_TILES.*` at `(floor(x), floor(y))`. Out-of-bounds returns `WORLD_TILES.IMPASSABLE` (`1`), which satisfies both `TileGroupManager:IsImpassableTile` and `TileGroupManager:IsInvalidTile`. |
| 27 | `GetVisualTileAtPosition` | `(x: f64, y: f64)` | `tile_id: u16` | Takes **tile-space floats** `(x, y)` (`world / TILE_SCALE + dim / 2.0`) and returns the visual tile at `(x, y)` (checking `(floor(x), floor(y))` and, if impassable, checking the 2×2 corner neighborhood for a non-impassable tile so boundary entities are not falsely stripped at `forest_map.lua:906-910`). |
| 28 | `GetWorldSize` | `()` | `(width: i32, height: i32)` | Returns current tile grid dimensions `(width, height)`. |
| 29 | `GetWormholes` | `(node1_id: string, node2_id: string)` | `(x1: f64?, y1: f64?, x2: f64?, y2: f64?)` | Picks & reserves an unreserved land tile in `node1_id` and `node2_id`, returning `(x1, y1, x2, y2)` in tile coords (or `nil`s if unavailable). |
| 30 | `GetWormholesExtra` | `()` | `(wx1: table, wy1: table, wx2: table, wy2: table)` | Returns 4 parallel 1-indexed arrays of extra wormhole endpoint tile coordinates (empty `{}` tables if none). |
| 31 | `InitSaveString` *(A)* | `()` | `nil` | Resets/clears the internal SaveBuffer before `DataDumper` fast-mode serialization (`dumper.lua:259`). |
| 32 | `IsTileReserved` *(A)* | `(x: f64, y: f64)` | `reserved: bool` | Returns `true` if `(floor(x), floor(y))` is out-of-bounds or reserved via `ReserveTile`, `ReserveSpace`, or `SetTile(..., 1)` (`ocean_gen.lua:428`). |
| 33 | `LuaPrint` | `(...)` | `nil` | Varargs print sink wired by `worldgen_main.lua:112`; formats all args with `tostring` semantics and logs cleanly. |
| 34 | `MakeSafeFromDisconnect` | `(x: f64, y: f64)` | `nil` | Sets the `safe_from_disconnect` bit for tile `(floor(x), floor(y))` so `DetectDisconnect` preserves its connected component. |
| 35 | `PointInSite` | `(site_id: string, x: f64, y: f64)` | `inside: bool` | Returns `true` if point `(x, y)` lies inside `site_id`'s Voronoi polygon / tile footprint. |
| 36 | `RemoveLastCommaSaveString` *(A)* | `()` | `nil` | If the SaveBuffer currently ends with `','` (`0x2C`), removes that final byte; otherwise no-op (`dumper.lua:190`). |
| 37 | `ReplaceSingleNonLandTiles` | `()` | `nil` | Scans interior `(1..W-2, 1..H-2)`: replaces any single non-land (`IMPASSABLE`) tile whose 4 orthogonal neighbors are all land tiles with a neighbor's land tile. |
| 38 | `ReserveSpace` *(A)* | `(node_id: string, size: f64, start_mask: i32, fill_mask: i32, layout_position: i32, tiles?: table<1..K, u16>)` | `(rcx: i32?, rcy: i32?)` | Finds & reserves a `grid_size × grid_size` (`grid_size = ceil(size * 2)`) square inside `node_id` (see §2.3 for exact mask & `tiles` column-major painting rules). Returns bottom-left `(rcx, rcy)` or `(nil, nil)`. |
| 39 | `ReserveTile` | `(x: f64, y: f64)` | `nil` | Marks `(floor(x), floor(y))` as reserved (in-bounds no-op if OOB). |
| 40 | `ResetAll` | `()` | `nil` | Wipes all sites, links, Voronoi geometry, tile grid, tiledata, node_id_tile_map, reserved/safe bitsets, roads, mazes, callbacks, and SaveBuffer for clean retry. |
| 41 | `RunCA` | `(site_id: string, iterations: i32, seed_mode: i32, num_random_points: i32)` | `nil` | Runs `iterations` cellular-automata growth passes within `site_id`'s tiles seeded per `CA_SEED_MODE` (`0=RANDOM`, `1=CENTROID`, `2=SITE`, `3=WALLS`) with `num_random_points` seeds, recording integer layer ages (`2..=iterations+1`) for `GetPointsForSite(site_id)` (`room_functions.lua:5-26`). |
| 42 | `RunMaze` | `(maze_type: i32, num_loops: i32, wall_tile: u16, floor_tile: u16, node_ids: table<1..K, string>)` | `(xs: table<1..M, i32>, ys: table<1..M, i32>, types: table<1..M, i32>)` | Carves a tile-level growing-tree/DFS maze inside the union of `node_ids` tiles with `wall_tile` (`IMPASSABLE`) and `floor_tile` (`BRICK`). Returns 3 parallel 1-indexed arrays of POI coordinates where `types[i] == 0` identifies dead-end chest locations (`forest_map.lua:662-680`). |
| 43 | `SeparateIslands` | `()` | `nil` | Enforces an impassable water/void margin (>= 3–4 tiles) between distinct island/region components (such as Lunar Island, Monkey Island, or Caves Atrium) and mainland so islands remain cleanly separated after rasterization. |
| 44 | `SetPointsBarrenOrReservedTile` | `(tile_id: u16)` | `nil` | Sets the barren/reserved tile ID (`WORLD_TILES.ROAD = 2`) excluded from `GetPointsForSite` and tested by `PLACE_MASK.IGNORE_BARREN`. |
| 45 | `SetResolveNoiseFunction` | `(fn: LuaFunction)` | `nil` | Stores Lua callback `fn(noise_tile_id: u16, noise_0_1: f64) -> u16` (`GetTileForNoiseTile`), invoked per tile during `ConvertToTileMap` for noise tiles. |
| 46 | `SetRoadParameters` | `(subdivs: i32, min_w: f64, max_w: f64, min_edge_w: f64, max_edge_w: f64, jitter_scale: f64)` | `nil` | Stores road spline subdivision & width parameters (`50, 2, 3, 0.5, 1, 1`) used by `DrawRoads`. |
| 47 | `SetSiteFlags` | `(site_id: string, flags: u32)` | `nil` | Stores site bitflags: `0x000002` = `ForceConnected`, `0x000004` = `RoadPoison`. |
| 48 | `SetTile` | `(x: f64, y: f64, tile_id: u16, reserve?: i32 \| bool)` | `nil` | Sets tile `(floor(x), floor(y))` to `tile_id` if in bounds. When optional 4th arg is truthy / non-zero (`object_layout.lua:392` passes `1`), also reserves the tile. |
| 49 | `SetTileNodeId` *(A)* | `(x: f64, y: f64, node_index: u16)` | `nil` | Writes `node_id_tile_map[y * width + x] = node_index` (1-based index into `topology.ids`, called by `ocean_gen.lua:611` when placing ocean setpieces). |
| 50 | `SetValidateGroundTileFunction` | `(fn: LuaFunction)` | `nil` | Stores Lua callback `fn(tile_id: u16) -> u16` (`ValidateGroundTile`), invoked to sanitize land/bridge tiles. |
| 51 | `SetWorldSize` | `(width: i32, height: i32)` | `nil` | Sets target map dimensions `(width, height)` in tiles (and initializes internal grid dimensions). |
| 52 | `ShowDebugItems` | `(items: table)` | `nil` | Debug overlay hook (`worldgen_main.lua:247`, skipped during normal generation). Safe no-op. |
| 53 | `WorldGen_AddNewPositions` | `()` | `nil` | Assigns initial 2D positions to any sites added *after* `WorldGen_InitializeNodePoints` (e.g., island regions added via `storygen:AddRegionsToMainland` such as Lunar Island) near their linked region-link anchor outside the existing mainland footprint. |
| 54 | `WorldGen_Commit` | `()` | `ok: bool` | Finalizes Voronoi site coordinates (scaling/centering into map bounds with ocean/void padding), clips Voronoi cells to the map domain, verifies no non-blank site collapsed below minimum area, and returns `true` (`false` triggers retry). |
| 55 | `WorldGen_InitializeNodePoints` | `()` | `nil` | Places initial 2D coordinates for the full hierarchy of sites added by `BuildStory` (placing root/start task near center and expanding child rooms & linked tasks via BFS/force-seeded radial layout). |
| 56 | `WorldGen_VoronoiPass` | `(iterations: i32)` | `nil` | Runs `iterations` steps of graph-spring attraction (along `AddLink` / `AddExternalLink` / parent-child edges) + pairwise repulsion + bounded Lloyd relaxation (`100` for mainland, `50` per added island region). |

---

### 2.3 Critical Behavioral & Algorithmic Details

1. **Hierarchical Site Model (`root` -> Tasks -> Room Nodes)**:
   - `Story:GenerateNodesFromTasks` adds **task containers** via `AddChild("root", task_id, room_bg, r, g, b, a)` and then adds **room leaf nodes** via `AddChild(task_id, room_id, tile, r, g, b, a, node_type, internal_type)` (where `room_id` is `"TaskName:idx:RoomName"`).
   - **Important**: Task nodes (`parent == "root"`) are hierarchical groups whose children are room nodes (`GetChildrenForSite(task_id)` returns those room IDs). Only **leaf room nodes** (plus standalone nodes with no children) own Voronoi cells and tiles during rasterization! `storygen.lua:684` calls `GetSite(n_id)` on leaf room nodes.
   - `storygen.lua:771,775` adds `"REGION_LINK_*"` tasks (`node_type = "blank"`) with `"REGION_LINK_SUB_*"` children tagged `{"RoadPoison", "ForceDisconnected"}` to push island regions (like Lunar Island) away from mainland during `WorldGen_AddNewPositions()` + `WorldGen_VoronoiPass(50)`.
2. **Minimum Site Area & Ocean Margin Budget**:
   - `forest_map.lua:606-615` rejects the entire map if **any** non-`LOOP_BLANK_SUB` topology node has `GetSiteArea(id) < 8`.
   - For Forest (`has_ocean = true`, default `425×425`), the landmass must occupy roughly the interior ~`55%–68%` of the `425×425` grid leaving a generous ocean border (`>= 40–60` tiles around edges) so `Ocean_PlaceSetPieces` (Hermitcrab Island, Monkey Island, OceanWhirlBigPortal, `min_dist_from_land = 5`) and `Ocean_ConvertImpassibleToWater` have ample water area!
   - For Caves (`425×425`, no ocean), the Voronoi footprint can occupy ~`75%–85%` of the grid with void margin (`>= 20` tiles), and rooms tagged `Maze` (Archive / Ruins / Atrium) must have enough bounding-box area (`>= 24×24` tiles) so `GetPointsForMetaMaze(8, nodes)` produces `>= 3` macro rooms with `>= 2` dead-ends!
3. **`ReserveSpace` Exact Tile Layout & Mask Semantics (`scripts/map/object_layout.lua:350-448`)**:
   - `size` is passed as **half-side** (`size = #layout.ground / 2.0`), so footprint side is `grid_size = (size * 2.0).ceil() as i32` (at least `1`).
   - `tiles` (when non-nil) is a **1-indexed flat array of length `grid_size * grid_size` in column-major order**:
     - Lua packs it as `for col = 1, grid_size do for row = 1, grid_size do table.insert(tiles, tile_or_0) end end`.
     - Element `tiles[(col - 1) * grid_size + row]` corresponds to `(rcx + col - 1, rcy + row - 1)`!
     - `0` means "do not overwrite ground tile at this cell" (still reserves space if footprint checks pass).
     - Non-zero means "write `SetTile(rcx + col - 1, rcy + row - 1, tile_id)` and mark reserved".
   - Mask validation for a tile `t` at `(tx, ty)` against `mask`:
     - Out-of-bounds: always invalid.
     - Impassable (`IsImpassableTile(t)`): rejected unless `(mask & 1) != 0` (`IGNORE_IMPASSABLE`).
     - Barren (`t == barren_or_reserved_tile`): rejected unless `(mask & 2) != 0` (`IGNORE_BARREN`).
     - Reserved (`IsTileReserved(tx, ty)`): rejected unless `(mask & 4) != 0` (`IGNORE_RESERVED`).
   - `start_mask` is checked on the candidate center/anchor tile `(rcx + size, rcy + size)` (which must belong to `node_id` unless `node_id` has no tiles), and `fill_mask` is checked across every cell in `[rcx .. rcx + grid_size) × [rcy .. rcy + grid_size)`.
   - `layout_position == 1` (`CENTER`): scan candidate origins in increasing Euclidean distance from `GetSiteCentroid(node_id)`. `layout_position == 0` (`RANDOM`): scan shuffled candidate origins within `node_id`.
   - Note: `object_layout.lua:447` computes entity center `rcx + size - 0.5` when `ReserveSpace` succeeded — confirming `ReserveSpace` paints `[rcx, rcx + grid_size - 1]` inclusive!
4. **Lua Callbacks Inside `ConvertToTileMap`**:
   - Because `SetResolveNoiseFunction(fn)` and `SetValidateGroundTileFunction(fn)` register Lua functions, **`opendst-engine::worldsim::WorldSimCore` stays 100% `mlua`-free** by accepting Rust closures `FnMut(u16, f64) -> u16` and `FnMut(u16) -> u16` on `convert_to_tile_map(...)` and `force_connectivity(...)`, which `opendst-lua` bridges to the stored `mlua::RegistryKey` Lua functions!
5. **`GenerateBlendedMap` Performance**:
   - Called 3 times per Forest generation with `kernel_size = 15` on `425×425 = 180,625` tiles. Implementing separable 1D horizontal + 1D vertical Gaussian blur in Rust takes `< 4 ms` per call (vs `~60 ms` naive 2D), and pre-allocating the Lua table with `lua.create_table_with_capacity(w * h, 1)` (setting keys `0..w*h-1`, **including key `0`!**) keeps allocation instant.

---

## 3. Non-`WorldSim` Engine Globals Called During `worldgen_main.lua`

### 3.1 Global Functions & Objects (Required for Both Forest & Caves)

| Symbol | Signature / Shape | Used By | Required Behavior |
| :--- | :--- | :--- | :--- |
| `TileGroupManager` | `setmetatable({}, { __index = {} })` | `tilegroups.lua`, `forest_map.lua`, `ocean_gen.lua`, `ocean_util.lua`, `graphnode.lua`, `object_layout.lua`, `bunch_spawner.lua`, `waterlog_worldgen.lua` | Must be a table with a writable `__index` table on its metatable. `tilegroups.lua` populates all 7 predicates (`IsLandTile`, `IsOceanTile`, `IsImpassableTile`, `IsInvalidTile`, `IsNoiseTile`, `IsTemporaryTile`, `IsShallowOceanTile`) and returns early because `WORLDGEN_MAIN == 1`. |
| `perlin(x, y, z)` | `(f64, f64, f64) -> f64` | `scripts/map/ocean_gen.lua:178` (`simplexnoise2d`) | Classic 3D Ken Perlin improved gradient noise remapped to **`[0.0, 1.0]`** (`(raw_perlin_3d(x, y, z) * 0.5 + 0.5).clamp(0.0, 1.0)`). Deterministic permutation table (fixed classic Perlin 256-entry table). |
| `kleiloadlua(path, manifest?, orig?)` | `(string, Value?, Value?) -> Function \| string \| nil` | `worldgen_main.lua`, `mods.lua`, `modindex.lua` | Looks up `path` (or `orig` fallback) in `ScriptProvider`. Returns **`nil`** if missing, compiled Lua `Function` on success, or error `String` **only** on Lua syntax/compile error. |
| `kleifileexists(path, manifest?, orig?)` | `(string, Value?, Value?) -> bool` | `util.lua`, `modindex.lua` | Returns `true` iff file exists in `ScriptProvider` / VFS. |
| `kleiregistermods(mods)` | `(Table) -> nil` | `scripts/mods.lua:524` | Safe no-op in vanilla worldgen (must exist or `ModManager:LoadMods(true)` throws!). |
| `resolvefilepath(path, ...)` | `(string, ...) -> string` | `util.lua`, `tiledefs.lua`, `prefabs.lua` | Normalizes slashes and resolves via `ScriptProvider`. (`softresolvefilepath` is pure Lua in `util.lua`, reading `package.assetpath`.) |
| `hash(str)` | `(string) -> f64` | `constants.lua`, `util.lua`, `savefileupgrades.lua` | Klei lowercase 32-bit SDBM hash (already in `opendst-lua`). |
| `getrealtime()` | `() -> f64` | `worldgen_main.lua:185` (`GetTimeReal`) | Monotonic / wall seconds as `f64`. |
| `nolineprint(...)` | `(MultiValue) -> nil` | `debugprint.lua` | Quiet/stdout print sink. |
| `Asset(type, file, param)` | `(Value, Value, Value) -> Table` | `prefabs.lua`, `tiledefs.lua` | Returns `{ type = ..., file = ..., param = ... }`. |
| `global(...)` | `(string...) -> nil` | Pre-strict / overridden by `strict.lua` | Before `strict.lua` loads, safe no-op; `strict.lua` replaces it with its own `mt.__declared` registrar. |

> **Pure Lua modules provided inside `scripts.zip` (no Rust binding needed)**:
> `json` (`scripts/json.lua`), `DataDumper` (`scripts/dumper.lua`), `Class` (`scripts/class.lua`), `Vector3` (`scripts/vector3.lua`), `TileManager` (`scripts/tilemanager.lua`), `DataGrid` (`scripts/datagrid.lua`), `NoiseTileFunctions` (`scripts/noisetilefunctions.lua`), `PrefabSwaps` (`scripts/prefabswaps.lua`).
> Standard Lua 5.1/LuaJIT libraries used: `math.randomseed`, `math.random`, `os.time`, `string.*`, `table.*`, `debug.getinfo`, `debug.getupvalue`, `collectgarbage`, `pcall`, `xpcall`, `loadstring`.

### 3.2 `TheSim` Methods Referenced in Worldgen Closure

Already mostly present in `crates/opendst-lua/src/lib.rs`; add the remaining safe stubs so no mod/util/debug code path can error:

| Method | Signature | Stub / Worldgen Behavior |
| :--- | :--- | :--- |
| `IsSteamChinaClient()` | `-> bool` | `false` *(already in `opendst-lua`)* |
| `FileExists(path)` | `-> bool` | Delegates to `ScriptProvider::file_exists` *(already in `opendst-lua`)* |
| `LoadPrefabs(list)` / `UnloadPrefabs(list)` | `-> nil` | No-op *(add `UnloadPrefabs`)* |
| `SetMemoryTracking(b)` / `DumpMemoryStats()` | `-> nil` | No-op *(already in `opendst-lua`)* |
| `ApplyLocalWordFilter(text, ...)` | `-> text` | Pass-through *(already in `opendst-lua`)* |
| `FindEntities(...)` | `-> {}` | Empty table *(already in `opendst-lua`)* |
| `GetTick()` / `GetTickTime()` / `GetTime()` | `-> 0 / 1/30 / 0.0` | *(already in `opendst-lua`)* |
| `GetModDirectoryNames()` | `-> {}` | Empty table (needed if `modindex.lua` inspects local mods) |
| `GetUsersName()` | `-> ""` | Empty string (`debugtools.lua`) |
| `LuaPrint(...)` | `-> nil` | Route to logger (`debugtools.lua`) |
| `GetPersistentString(file, cb)` | `-> nil` | Calls `cb(false, "")` if `cb` is a function |
| `CanDownloadWorkshopMods()` | `-> false` | Returns `false` |
| `ShouldWarnModsLoaded()` | `-> false` | Returns `false` |
| `AtlasContains(atlas, img)` | `-> false` | Returns `false` (`simutil.lua`) |
| `WorldPointInPoly(x, z, poly)` | `-> bool` | Standard 2D ray-casting point-in-polygon (`ocean_util.lua:136`) |
| `ForceAbort()` | `-> err` | Returns Lua error `"TheSim:ForceAbort called"` |

### 3.3 `TheNet` & `TheSystemService` Methods Referenced in Worldgen Closure

| Object & Method | Signature | Required Behavior |
| :--- | :--- | :--- |
| `TheNet:GetIsServer()` | `-> bool` | `true` *(already in `opendst-lua`)* |
| `TheNet:GetIsMasterSimulation()` | `-> bool` | `true` *(already in `opendst-lua`)* |
| `TheNet:GetIsClient()` | `-> bool` | `false` *(already in `opendst-lua`)* |
| `TheNet:IsDedicated()` | `-> bool` | `true` *(already in `opendst-lua`)* |
| `TheNet:GetServerGameMode()` | `-> string` | `"survival"` *(already in `opendst-lua`)* |
| `TheNet:GetUserID()` | `-> string` | `""` *(already in `opendst-lua`)* |
| `TheNet:GetSessionIdentifier()` | `-> string` | Session ID string *(already in `opendst-lua`)* |
| `TheNet:GetServerModNames()` | `-> {}` | Empty table *(add for `mods.lua:222`)* |
| `TheNet:BeginServerModSetup()` / `DownloadServerMods()` / `ServerModSetup(id)` / `ServerModCollectionSetup(id)` | `-> nil` | No-op stubs *(add for `mods.lua`)* |
| `TheSystemService` | *(not called in `worldgen_main.lua`)* | No binding needed for M1 worldgen (only UI/storage flows invoke it). |

---

## 4. Recommended Rust Module Split for Wave 2 Parallel Implementation

To strictly preserve `docs/SPEC_CONTRACT.md` crate boundaries (`opendst-engine` = zero `mlua`/GPU/Win32 deps; `opendst-lua` = per-world isolated Lua VM with zero process-global statics; `opendst-formats` = pure Rust codecs), split Wave 2 across **3 independent parallel tracks**:

### Track A — Pure Rust Engine Core: `crates/opendst-engine/src/worldsim/` (or `worldsim.rs`)

Zero `mlua` dependency; pure deterministic Rust (`Send + Sync`, seeded PRNG e.g. SplitMix64/Xoshiro256** derived from worldgen seed, zero global statics). Add `base64` (already in workspace via `opendst-formats`, or expose a tiny VRSN encoder helper in `opendst-formats::save::encode_vrsn_u16` — even cleaner, zero duplicate deps!).

Recommended internal structure inside `crates/opendst-engine/src/worldsim.rs` (or module directory `worldsim/{mod,graph,voronoi,tilemap,roads,maze,ca,ocean,vrsn}.rs`):

```rust
pub struct WorldSimCore {
    // 1. Dimensions & seed
    width: u32,
    height: u32,
    rng_state: u64,
    barren_or_reserved_tile: u16, // default WORLD_TILES::ROAD (2)

    // 2. Site graph (from AddChild / AddLink / AddExternalLink / ClearNodeLinks / SetSiteFlags)
    sites: Vec<SiteNode>,
    site_index: FxHashMap<String, usize>,
    links: Vec<(usize, usize, bool)>, // (u, v, is_external)

    // 3. Voronoi layout & polygons (WorldGen_InitializeNodePoints / VoronoiPass / AddNewPositions / Commit)
    committed: bool,

    // 4. Discrete tile grids (row-major y * width + x)
    tiles: Vec<u16>,             // WORLD_TILES IDs
    tiledata: Vec<[u8; 2]>,      // [0xFF, 0x80 | var_nibble]
    node_id_tile_map: Vec<u16>,  // 0 or 1..=N index into topology.ids
    site_owner: Vec<i32>,        // -1 or index into `sites`
    reserved: Vec<bool>,
    safe_from_disconnect: Vec<bool>,

    // 5. CA & Road & Wormhole state
    ca_layers: FxHashMap<usize, Vec<(i32, i32, u16)>>,
    road_params: RoadParams,
    roads: Vec<GeneratedRoad>,
    extra_wormholes: Vec<(f64, f64, f64, f64)>,

    // 6. SaveBuffer (for scripts/dumper.lua)
    save_buffer: String,
}
```

Clean pure-Rust helper functions exported from `opendst-engine::worldsim`:
- **3D Perlin noise**: `pub fn perlin_3d_unit(x: f64, y: f64, z: f64) -> f64` (returns `[0.0, 1.0]` using classic Ken Perlin gradient table — used by BOTH `ConvertToTileMap` noise tile resolution AND the global Lua `perlin(x, y, z)` binding!).
- **2D Geometry**: `point_in_polygon(x, y, poly)`, bounded half-plane clipping for Voronoi cells (Sutherland-Hodgman polygon clipping per site against bisecting half-planes — exact convex polygons for `GetSitePolygon` in `< 10 ms` for ~300 sites!).
- **Graph & Voronoi Pipeline**: `add_child`, `add_link`, `add_external_link`, `clear_node_links`, `set_site_flags`, `initialize_node_points`, `voronoi_pass`, `add_new_positions`, `commit`.
- **Rasterization & Connectivity**: `convert_to_tile_map(min_size, resolve_noise_cb, validate_ground_cb)`, `separate_islands`, `force_connectivity(join_islands, is_cave, bridge_tile, validate_ground_cb)`, `replace_single_non_land_tiles`, `detect_disconnect`, `make_safe_from_disconnect`, `clear_safe_from_disconnect`.
- **Site & Tile Operations**: `get_tile`, `set_tile`, `get_visual_tile_at_position`, `reserve_tile`, `is_tile_reserved`, `reserve_space`, `get_points_for_site`, `get_site`, `get_site_centroid`, `get_site_area`, `get_site_polygon`, `get_children_for_site`, `point_in_site`, `create_node_id_tile_map`, `set_tile_node_id`.
- **Feature Generators**: `set_road_parameters`, `draw_roads`, `get_road`, `draw_cell_line`, `draw_ground_line`, `run_ca`, `run_maze`, `get_points_for_meta_maze`, `get_wormholes`, `get_wormholes_extra`, `generate_blended_map`.
- **Encoding & Buffers**: `encode_vrsn_u16_bytes` / `get_encoded_map`, `generate_session_identifier`, `init_save_string`, `append_save_string`, `remove_last_comma_save_string`, `get_save_string`, `reset_all`.

### Track B — Lua UserData Binding & `worldgen_main.lua` Runner: `crates/opendst-lua/src/worldsim.rs`

Depends on `opendst-engine` (add `opendst-engine = { path = "../opendst-engine" }` to `crates/opendst-lua/Cargo.toml` — allowed per `SPEC_CONTRACT.md` since `opendst-engine` has zero Lua/GPU/Win32 deps and `opendst-server` already links both).

Responsibilities:
1. **`WorldSimHandle(Arc<Mutex<WorldSimCore>>)` + callback keys** (`mlua::UserData` implementing all **56** methods via `UserDataMethods::add_method` / `add_method_mut`):
   - Stores `resolve_noise_fn: Option<mlua::RegistryKey>` and `validate_ground_fn: Option<mlua::RegistryKey>` alongside the handle so `ConvertToTileMap` and `ForceConnectivity` invoke the Lua callbacks safely via `lua.registry_value::<Function>(&key)?.call(...)`.
   - Enforces exact Lua type conversions:
     - `AddChild`: accepts `node_type` as either `Value::Integer`/`Number` or `Value::String` (`"blank"` -> `1`).
     - `GenerateBlendedMap`: builds 0-indexed table (`tbl.raw_set(idx as i64, val)` for `idx in 0..(w*h)`).
     - `GetEncodedMap`: returns 5-tuple `(String, String, String, String, String)`.
     - `GetRoad`: returns 4-tuple `(i32, i32, Table, Table)` with 0-based `road_idx` input.
     - `GetPointsForSite` / `GetPointsForMetaMaze` / `RunMaze`: returns 3-tuple `(Table, Table, Table)`.
     - `GetSitePolygon` / `GetSite` / `GetSiteCentroid` / `GetWorldSize` / `ReserveSpace`: returns 2-tuple.
     - `GetWormholes` / `GetWormholesExtra`: returns 4-tuple.
2. **Global environment fixes in `crates/opendst-lua/src/lib.rs`**:
   - Fix `kleiloadlua` to accept up to 3 args and return **`Value::Nil`** on missing file (and `Value::String` only on Lua compile error).
   - Install `TileGroupManager = setmetatable({}, { __index = {} })`.
   - Install `perlin` (forwarding to `opendst_engine::worldsim::perlin_3d_unit`), `kleiregistermods` (no-op), `getrealtime`, `MODS_ROOT = "../mods/"`, `IS_STEAM_DECK = false`, `RUN_GLOBAL_INIT = false`, and the missing `TheSim` / `TheNet` stubs listed in §3.2–§3.3.
3. **High-level Runner API in `crates/opendst-lua/src/worldsim.rs`**:
   ```rust
   pub struct WorldGenRequest {
       pub seed: u32,
       pub gen_parameters_json: String, // Forest or Caves JSON (§1.3)
       pub gen_moddata_json: String,    // default "{}"
       pub branch: String,              // default "release"
   }

   pub struct WorldGenOutput {
       pub seed: u32,
       pub prefab: String,              // "forest" | "cave"
       pub width: u32,
       pub height: u32,
       pub session_identifier: String,
       pub map_lua: String,             // data.map
       pub meta_lua: String,            // data.meta
       pub mods_lua: String,            // data.mods
       pub world_network_lua: String,   // data.world_network
       pub ents_lua: BTreeMap<String, String>, // data.ents[prefab]
       pub raw_savedata_lua: String,    // Combined "return { map=..., ents=..., ... }" compatible with opendst-formats::save::parse_dst_save_bytes!
   }

   impl LuaRuntime {
       pub fn run_worldgen(&self, req: &WorldGenRequest) -> Result<WorldGenOutput, LuaError>;
   }
   ```
   Also provide preset constructors `WorldGenRequest::default_forest(seed)` and `WorldGenRequest::default_caves(seed)` emitting the exact §1.3 JSON contracts.

### Track C — CLI, Integration & Parity Verification (`opendst-server` + `tools/`)

1. Wire `--generate-world forest|cave --seed <u32> [--out <path>]` into `opendst-server` (zero GPU/Win32 deps).
2. Add end-to-end tests proving:
   - Official unmodified Steam `scripts/worldgen_main.lua` runs to completion with **0 errors** for **both** Forest (`"forest"`, `425×425`) and Caves (`"cave"`, `425×425`).
   - Output `raw_savedata_lua` parses cleanly via `opendst_formats::save::parse_dst_save_bytes(...)` with valid `425×425` VRSN v256 `tiles`, non-empty `entities` containing `multiplayer_portal`, valid ocean biomes (Forest) and ruins/archive mazes (Caves), and deterministic reproducibility for the same `seed`.
   - `tools/audit_scripts_api.py --target WorldSim` reports **48/48 (100%)** direct methods + **8/8 (100%)** aliased methods (**56/56 total**).
   - Dual-VM parity: LuaJIT 2.1 (`luajit`) and Lua 5.1 (`lua51`) both complete Forest & Caves generation cleanly.
