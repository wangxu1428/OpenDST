# OpenDST v0.3 — M2 Headless Dedicated Server Engineering Contract

> **Scope**: Authoritative, zero-guesswork specification for booting official unmodified Steam DST `scripts/main.lua` -> `scripts/gamelogic.lua` -> `PopulateWorld` -> 1,000 live simulation ticks -> `SaveGame` inside OpenDST v0.3's isolated per-world Lua runtime (`opendst-lua`) backed by a pure-Rust engine core (`opendst-engine`).
>
> **Verification baseline**: Audited directly against local Steam DST `scripts.zip` (`4,133` entries; `4,119` Lua files scanned in `docs/api_coverage_m1.json`) and OpenDST M1 codebase (`crates/opendst-engine`, `crates/opendst-lua`, `crates/opendst-formats`).
>
> **Policy**: Clean-room engineering contract — zero verbatim Klei source dumps, zero MIT license text.

---

## 0. Audit Snapshot (vs. `docs/api_coverage_m1.json`)

| Target | Total Unique (M1 Audit) | Implemented (M1) | Missing (M1) | Coverage (M1) | M2 Role |
| :--- | ---: | ---: | ---: | ---: | :--- |
| `WorldSim` | 56 | 56 | 0 | 100.00% | Complete (M1 worldgen only) |
| `Entity` | 42 | 42 (enum mask only) | 0 | 100.00% | **Bind real `mlua` UserData + runtime state** |
| `TheSim` | 197 (201 raw) | 18 | 179 | 9.14% | **P0 boot, persistence, prefab, tick, spatial queries** |
| `TheNet` | 179 (184 raw) | 12 | 167 | 6.70% | **P0 dedicated/server/master flags, session, RPC, pause, save hooks** |
| `TheShard` | 7 | 0 | 7 | 0.00% | **P0 shard ID & Master/Secondary role (all 7 methods)** |
| `TheSystemService` | 20 | 0 | 20 | 0.00% | **P0 `SetStalling`, `StopDedicatedServers`, `EnableStorage` stubs** |
| `TheMixer` | 11 | 0 | 11 | 0.00% | Pure-Lua class (`scripts/mixer.lua`), **no native binding required** |
| `TheInventory` | 68 (73 raw) | 4 | 64 | 5.88% | Minimal headless stubs (`CheckOwnership`, `SetGenericKVValue`) |
| `TheInputProxy` | 29 (31 raw) | 0 | 29 | 0.00% | Minimal headless stubs (0 attached devices) |
| **Total (M1)** | **609** | **132** | **477** | **21.67%** | — |

> **Important**: `Entity`'s 100% M1 score only counts `NativeComponentKind` enum coverage in `crates/opendst-engine/src/components.rs` (44 variants). It does **not** yet expose `mlua::UserData` methods or native component structs (`Transform`, `AnimState`, `Physics`, `Map`, etc.) to Lua.

---

## 1. Headless Dedicated Server Boot Sequence

### 1.1 Exact Execution Flow (`main.lua` -> `gamelogic.lua` -> Tick Loop)

```mermaid
flowchart TD
    A["Host initializes pre-boot globals + VFS package.loaders"] --> B["Execute scripts/main.lua"]
    B --> C["Load core libs (strict, mainfunctions, entityscript, netvars, update, gamemodes, saveindex, shardindex...)"]
    C --> D["main.lua:L281-L284 creates pure-Lua TheMixer"]
    D --> E["SetInstanceParameters(json_settings) populates Settings"]
    E --> F["KnownModIndex:Load -> BeginStartupSequence -> ModSafeStartup()"]
    F --> G["ModSafeStartup: LoadMods, LoadPrefabFile(prefabs/global, event_deps), load profile/registries"]
    G --> H["Create TheCamera = FollowCamera() and TheGlobalInstance = CreateEntity(...)"]
    H --> I["GlobalInit() if RUN_GLOBAL_INIT == true"]
    I --> J["Attach ShadowManager, RoadManager, EnvelopeManager, PostProcessor, FontManager, MapLayerManager"]
    J --> K["Host C++ invokes Start() in mainfunctions.lua:L1440"]
    K --> L["Start(): TheFrontEnd = FrontEnd() (UNCONDITIONAL even when IsDedicated == true)"]
    L --> M["Start(): require('gamelogic')"]
    M --> N["gamelogic.lua: SaveGameIndex -> ShardSaveGameIndex -> ShardGameIndex:Load(OnFilesLoaded)"]
    N --> O["OnFilesLoaded() -> UpdateGamePurchasedState -> DoResetAction()"]
    O --> P{"Settings.reset_action"}
    P -- "LOAD_FILE (2)" --> Q["DoLoadWorldFile(Settings.save_name)"]
    P -- "LOAD_SLOT (1)" --> R["LoadSlot() -> DoLoadWorld()"]
    Q --> S["UpgradeSaveFile -> LoadAssets('BACKEND', savedata) -> DoInitGame(savedata, Profile)"]
    R --> S
    S --> T["PopulateWorld(savedata, profile) -> TheNet:BeginSession -> Tick Loop"]
```

Key architectural findings verified directly in `scripts.zip`:

1. **`Start()` is NOT called by `main.lua`**: The host engine must call global `Start()` (`scripts/mainfunctions.lua:L1440`) after `main.lua` completes (external Lua call count = 0).
2. **`TheFrontEnd` is created unconditionally even on Dedicated Servers**: `Start()` executes `TheFrontEnd = FrontEnd()` before `require("gamelogic")`, regardless of `TheNet:IsDedicated()`. Likewise, `main.lua:L443-L480` unconditionally creates `TheCamera = FollowCamera()` and attaches `ShadowManager`, `RoadManager`, `EnvelopeManager`, `PostProcessor`, `FontManager`, and `MapLayerManager` onto `TheGlobalInstance`.
   - `main.lua:L465-L475` **does** skip shader compilation when `TheNet:IsDedicated() == true`.
   - `gamelogic.lua:L564` skips `"mist"` spawning when `TheNet:IsDedicated() == true`.
   - `gamelogic.lua:L1238` skips session cache cleanup when `TheNet:IsDedicated() == true`.
   - `WallUpdate(dt)` (`scripts/update.lua:L71-L97`) **unconditionally** calls `TheMixer:Update(dt)`, `TheCamera:Update(dt, server_paused)`, `TheInput:OnUpdate()`, and `TheFrontEnd:Update(dt)`.
   - **Design rule**: Do **not** leave `TheFrontEnd`, `TheCamera`, `TheInput`, `TheInputProxy`, or the 6 manager components on `TheGlobalInstance` as `nil`. Back the manager components with lightweight headless no-op/recording structs so official `scripts/frontend.lua` and `scripts/input.lua` initialize cleanly with zero edits to Klei Lua.
3. **`TheMixer` is pure Lua**: `main.lua:L281-L282` executes `TheMixer = require("mixer").Mixer()`, then loads `mixes.lua` and calls `TheMixer:PushMix("start")`. It only requires `TheSim` audio hooks (if any) to tolerate headless no-ops.
4. **Dedicated offline auto-start**: At `gamelogic.lua:L1313`, if `TheNet:IsDedicated() and not TheNet:GetIsServer() and TheNet:IsDedicatedOfflineCluster()`, Lua calls `StartDedicatedServer()`. When OpenDST boots as an already-started server (`IsDedicated() == true`, `GetIsServer() == true`), this branch is skipped and boot flows directly through `DoResetAction()`.
5. **`RESET_ACTION` enum** (`scripts/constants.lua:L1888-L1895`):
   - `LOAD_FRONTEND = 0`
   - `LOAD_SLOT = 1`
   - `LOAD_FILE = 2`
   - `DO_DEMO = 3`
   - `JOIN_SERVER = 4`

### 1.2 Pre-Boot Globals Required Before Executing `scripts/main.lua`

Under `require("strict")` (`main.lua:L178`), reading any undeclared nil global raises a runtime error. Every global below **must** exist before loading `scripts/main.lua`:

| Global | Type | Dedicated Server Value / Contract | Source Reference |
| :--- | :--- | :--- | :--- |
| `PLATFORM` | `string` | `"WIN32_STEAM"` (or `"LINUX_STEAM"`) | `main.lua:L10-L46, L64` |
| `BRANCH` | `string` | `"release"` (`ENCODE_SAVES = BRANCH ~= "dev"`) | `main.lua:L62, L69, L101` |
| `CONFIGURATION` | `string` | `"PRODUCTION"` (`CHEATS_ENABLED = false`) | `main.lua:L63, L69, L88` |
| `APP_REGION` | `string` | `"NONE"` | `constants.lua` / core scripts |
| `APP_VERSION` | `string` | OpenDST / DST build string (e.g. `"642758"`) | `main.lua` / `gamelogic.lua` |
| `APP_BUILD_DATE` | `string` | `"0"` | Core scripts |
| `APP_BUILD_TIME` | `string` | `"0"` | Core scripts |
| `MODS_ROOT` | `string` | `"../mods/"` | `main.lua:L136` |
| `MODS_ENABLED` | `boolean` | `false` (calls `ModSafeStartup()` synchronously at `main.lua:L526`) | `main.lua:L523-L533` |
| `RUN_GLOBAL_INIT` | `boolean` | `true` (runs `GlobalInit()` -> `TheSim:LoadPrefabs({"global", ...})`) | `main.lua:L408, L454` |
| `IS_STEAM_DECK` | `boolean` | `false` | `IsSteamDeck()` |
| `json_settings` | `string` | JSON string passed to `SetInstanceParameters(json_settings)` (`main.lua:L493`), e.g. `{"reset_action":2,"save_name":"<path>"}` or `{"reset_action":1,"save_slot":1,"shard":"Master"}` | `main.lua:L493`, `mainfunctions.lua:L984-L989` |
| `Settings` | `table` | Initialized to `{}` by `mainfunctions.lua:L983`, overwritten by `json.decode(json_settings)` | `main.lua:L495-L520` |
| `START_GAME_SETTINGS` | `table` | `{}` (optional legacy guard if referenced by host launcher) | Safe declared default |
| `FRAMES` | `number` | `1.0 / 30.0` | `tuning.lua` / `constants.lua` |
| `TheSim` | `UserData` | Per-world simulation singleton (see §4.1) | `main.lua`, `mainfunctions.lua`, `update.lua` |
| `TheNet` | `UserData` | Per-world network singleton (`IsDedicated() == true`, `GetIsServer() == true`, `GetIsClient() == false`, `GetIsMasterSimulation() == (shard == Master)`) | `main.lua`, `gamelogic.lua`, `mainfunctions.lua` |
| `TheShard` | `UserData` | Per-world shard singleton (see §4.3) | `gamelogic.lua`, `shardnetworking.lua` |
| `TheSystemService` | `UserData` | Per-world OS service stub (see §4.4) | `main.lua:L270, L560` |
| `TheInventory` | `UserData` | Minimal ownership/KV stub (`CheckOwnership -> false`, `SetGenericKVValue -> nil`) | `main.lua` / skins |
| `TheInputProxy` | `UserData` | Minimal 0-device input stub | `scripts/input.lua` |
| `TileGroupManager` | `table` | `setmetatable({}, { __index = {} })` (writable `__index` populated by `scripts/tilegroups.lua`) | `main.lua:L221` |
| `kleiloadlua` | `function` | `(filename, [manifest, orig]) -> fn \| err_str \| nil` (`nil` if missing) | `main.lua` loader |
| `kleifileexists` | `function` | `(path, [manifest, orig]) -> bool` | VFS check |
| `kleiregistermods` | `function` | `(mods_table) -> nil` (no-op in vanilla) | `mods.lua` |
| `resolvefilepath` | `function` | `(path, ...) -> string` | VFS path resolver |
| `perlin` | `function` | `(x, y, z) -> f64 in [0, 1]` | `ocean_gen.lua` / shared utils |
| `hash` | `function` | `(str) -> u32 as f64` (Klei lowercase 32-bit SDBM hash) | `net_hash`, strings |
| `getrealtime` | `function` | `() -> f64` (monotonic seconds) | `GetTimeReal()` |
| `nolineprint` | `function` | `(...) -> nil` | `debugprint.lua` |
| `Asset` | `function` | `(type, file, param) -> table` | `prefabs.lua` |
| `net_*` globals | `function` x15 | All 15 native network variable constructors (see §3) | `netvars.lua`, `entityscript.lua`, prefabs |
| `TheFrontEnd`, `TheCamera`, `TheGlobalInstance`, `TheInput`, `TheMixer` | `nil` -> Lua objects | Created inside `main.lua` / `Start()`, not required pre-populated by Rust | `main.lua:L282, L307-L327, L444-L448`, `mainfunctions.lua:L1446` |

### 1.3 Engine-to-Lua Tick & Event Entry Points

All functions below are invoked by the **Rust/C++ engine** (verified 0 external Lua callers for the tick loop hooks):

| Entry Point | File | Tick / Trigger Cadence | Exact Behavior |
| :--- | :--- | :--- | :--- |
| `Start()` | `scripts/mainfunctions.lua:L1440` | Once after `main.lua` | Creates `TheFrontEnd = FrontEnd()`, calls `ShowPendingGlobalError()`, `require("gamelogic")`, checks config dir permissions & free disk space. |
| `StaticUpdate(dt)` | `scripts/update.lua:L169` | Every static tick (`TheSim:GetStaticTick()`) | Runs `RunStaticScheduler(i)`, `TickRPCQueue()`; when `TheNet:IsServerPaused()`, updates `StaticUpdatingEnts` (`dt=0`) and `SGManager:UpdateEvents()`. |
| `Update(dt)` | `scripts/update.lua:L224` | Every sim tick (`1/30s = 0.033333s`, skipped when paused) | Asserts `not TheNet:IsServerPaused()`, checks `tick > last_tick_seen`, runs `RunScheduler(i)`, `StaticComponentUpdates`, `UpdatingEnts` (`cmp:OnUpdate(dt)`), deferred `NewUpdatingEnts`/`StopUpdatingComponents`, `SGManager:Update(i)`, `BrainManager:Update(i)`. |
| `WallUpdate(dt)` | `scripts/update.lua:L33` | Every frame / wall step | Runs `HandleRPCQueue()`, `HandleUserCmdQueue()`, `TheSim:SetActiveAreaCenterpoint(...)`, `WallUpdatingEnts`, `TheMixer:Update(dt)`, `TheCamera:Update(dt, paused)`, `TheInput:OnUpdate()`, `TheFrontEnd:Update(dt)`, `ShadeEffectUpdate(dt)` (if unpaused). |
| `PostPhysicsWallUpdate(dt)` | `scripts/update.lua:L149` | After physics step | Calls `TheWorld.components.walkableplatformmanager:PostUpdate(dt)` if present. |
| `PostUpdate(dt)` | `scripts/update.lua:L142` | End of frame | Calls `EmitterManager:PostUpdate()` and `UpdateLooper_PostUpdate()`. |
| `LongUpdate(dt, ignore_player)` | `scripts/update.lua:L301` | Fast-forward / time skip | Runs `StaticComponentLongUpdates` and `ent:LongUpdate(dt)`. |
| `OnSimPaused()` / `OnSimUnpaused()` | `scripts/mainfunctions.lua:L955, L960` | Pause state transitions | Notifies Lua pause/unpause hooks. |
| `OnServerPauseDirty(pause, autopause, gameautopause, source)` | `scripts/mainfunctions.lua:L793` | Server pause dirty sync | Synchronizes pause flags across Lua state. |
| `SpawnPrefabFromSim(name)` | `scripts/mainfunctions.lua:L373` | C++ spawn hook | Looks up `Prefabs[lower(basename)]`, runs `prefab.fn(TheSim)`, `SetPrefabName`, mod post-inits, pushes `"entity_spawned"` on `TheWorld`, returns `guid` or `-1`. |
| `PushEntityEvent(guid, event, data)` | `scripts/mainfunctions.lua:L572` | Native event dispatch (`animover`, `animqueueover`, netvar dirty events, physics events) | Looks up `Ents[guid]` and calls `inst:PushEvent(event, data)`. |
| `OnRemoveEntity(entityguid)` | `scripts/mainfunctions.lua:L527` | Entity retirement | Cleans up `Ents[guid]`, listeners, tasks, SG/Brain instances. |
| `OnEntitySleep(guid)` / `OnEntityWake(guid)` | `scripts/mainfunctions.lua:L696, L725` | Sleep-radius transitions | Dispatches entity sleep/wake lifecycle callbacks. |
| `OnPhysicsWake(guid)` / `OnPhysicsSleep(guid)` | `scripts/mainfunctions.lua:L759, L774` | Physics body wake/sleep | Dispatches physics sleep transitions. |
| `AddFollowerComponentFromSim(guid)` | `scripts/mainfunctions.lua:L840` | Replicated follower attach | Attaches Lua follower bookkeeping for `guid`. |
| `ReplicateEntity(guid)` | `scripts/mainfunctions.lua:L844` | Entity replication setup | Initializes replica/classified state on entity. |
| `DisableLoadingProtection(guid)` | `scripts/mainfunctions.lua:L860` | Post-spawn protection clear | Clears loading invulnerability on entity. |

**Recommended Headless Tick Order (`step_tick(dt)` with `dt = 1.0 / 30.0`)**:
1. Advance engine monotonic simulation clock (`tick += 1`, `static_tick += 1`, `time += dt`, `static_time += dt`).
2. Step native `Physics` integration (velocity/motor velocity -> `Transform` position) and update `FlatSpatialGrid`.
3. Step native `AnimState` clip clocks; queue `animover` / `animqueueover` events for finished clips.
4. Flush dirty `net_*` events via `PushEntityEvent(guid, dirty_event_name)` **before Lua update** (per `scripts/netvars.lua:L36`).
5. Flush queued `animover` / `animqueueover` events via `PushEntityEvent`.
6. Call `StaticUpdate(dt)`.
7. If not paused, call `Update(dt)`.
8. Call `PostPhysicsWallUpdate(dt)`.
9. Call `WallUpdate(dt)` (may throttle UI/input calls to once per tick in headless mode).
10. Call `PostUpdate(dt)`.

### 1.4 World Save Handoff (`m1_forest.lua` / `m1_cave.lua` / Steam `Cluster_7`) -> `PopulateWorld` -> `SaveGame`

OpenDST supports **two** save entry modes into official `scripts/gamelogic.lua`:

- **Mode A (`RESET_ACTION.LOAD_FILE = 2`)** — ideal for M1 generated saves (`m1_forest.lua`, `m1_cave.lua`):
  - `json_settings = {"reset_action": 2, "save_name": "<vfs_or_cluster_key>"}`
  - `gamelogic.lua:L1184-L1187` calls `DoLoadWorldFile(Settings.save_name)` -> `ShardGameIndex:GetSaveDataFile(file, onload)`.
  - `TheSim:GetPersistentString` resolves the file (which may be raw Lua `return { ... }` from M1 worldgen OR Klei-encoded `"KLEI     1D..."` base64-zlib save).
- **Mode B (`RESET_ACTION.LOAD_SLOT = 1`)** — matches official Steam `Cluster_7/Master` and `Cluster_7/Caves`:
  - `json_settings = {"reset_action": 1, "save_slot": 1}` with `TheShard:GetShardId()` returning `"1"` (Master) or `"2"` (Caves).
  - `gamelogic.lua:L1168-L1182` calls `LoadSlot()` -> `DoLoadWorld()` -> `ShardGameIndex:GetSaveData(onload)` -> `TheSim:GetPersistentStringInClusterSlot(slot, shard, session_file, onload)`.

Exact `PopulateWorld(savedata, profile)` sequence (`scripts/gamelogic.lua:L391-L773`):
1. `local world = SpawnPrefab(savedata.map.prefab)` (`"forest"` or `"cave"`). Asserts `TheWorld == world`.
2. Diffs/loads character prefabs via `TheSim:UnloadPrefabs` / `TheSim:LoadPrefabs`.
3. Sets `world.has_ocean = savedata.map.has_ocean` and configures minimap ocean tuning calls on `map`.
4. `map:SetSize(w, h)` -> pushes `"worldmapsetsize"` -> calls `TheSim:UpdateRenderExtents(max(w, h) * TILE_SCALE)`.
5. Decodes terrain: `map:SetFromString(tiles)` (or `SetFromStringLegacy` if no `tiledata`), `map:SetMapDataFromString(tiledata)`, `map:SetNodeIdTileMapFromString(nodeidtilemap)`, `map:ResetVisited()`, and if `savedata.map.nav`: `map:SetNavSize(w, h)` + `map:SetNavFromString(nav)`.
   - **M1 bridge**: `crates/opendst-formats/src/save.rs` already defines `KLEI_VRSN_HEADER` (`"VRSN\0\x01\0\0\0"`) and `encode_vrsn_tiles_bytes` so `m1_forest.lua` / `m1_cave.lua` base64 `VRSN` blobs match Steam saves byte-for-byte.
6. Attaches `world.hideminimap`, `world.topology`, `world.generated`, `world.meta` (asserts `topology.ids ~= nil`).
7. Spawns `SpawnPrefab(savedata.map.prefab .. "_network")` (`forest_network` / `cave_network`) and `SpawnPrefab("shard_network")`.
8. Calls `world.net:SetPersistData(savedata.world_network.persistdata)` and `world.shard:SetPersistData(savedata.shard_network.persistdata)` when present.
9. Iterates `savedata.entities` calling `SpawnSaveRecord(v, newents)` for every entity (spawning all 15,000+ real entities with real Lua components, stategraphs, and brains).
10. Calls `v.entity:LoadPostPass(newents, v.data)` for every entry in `newents`, then `world:LoadPostPass(newents, savedata.map.persistdata)`.
11. Calls `TheWorld.Map:RepopulateNodeIdTileMap(i, node.x, node.y, node.poly)` in `DoInitGame` (`gamelogic.lua:L939`).
12. Calls `TheNet:BeginSession(savedata.meta.session_identifier)` (`gamelogic.lua:L773`).

Exact `SaveGame(isshutdown, cb)` sequence (`scripts/mainfunctions.lua:L1098-L1294`):
1. Guards `if not TheNet:GetIsServer() then return end`.
2. Calls `TheNet:StartWorldSave()`.
3. Collects `v:GetSaveRecord()` per persisting entity into `savedata_entities[v.prefab]`.
4. Serializes `save.map` via `ground.Map:GetStringEncode()`, `GetDataStringEncode()`, `GetNavStringEncode()`, `GetNodeIdTileMapStringEncode()`, `GetSize()`, plus `topology`, `generated`, `persistdata`, `meta`, `hideminimap`, `has_ocean`.
5. Serializes `save.world_network.persistdata` (asserts `ground.net ~= nil`) and `save.shard_network.persistdata`.
6. Serializes `save.snapshot = { players = [...] }`, `save.mods`, `save.super`.
7. Writes save via `TheSim:SetPersistentString` (or cluster slot variant), then calls `TheNet:TruncateSnapshots(session_id)`, `TheNet:IncrementSnapshot()`, `TheNet:EndWorldSave()`, `ShardGameIndex:WriteTimeFile`, and `ShardGameIndex:Save`.

---

## 2. Native `Entity` & Server Component Method Contract

### 2.1 Base `Entity` UserData Methods

Every entity created via `TheSim:CreateEntity()` returns an `Entity` userdata. Required methods from `entityscript.lua` and full-zip audit:

| Group | Methods | Server Semantics |
| :--- | :--- | :--- |
| Identity & Lifecycle | `GetGUID() -> u32`, `SetPrefabName(name)`, `GetPrefabName() -> string`, `SetName(name)`, `IsValid() -> bool`, `Retire()`, `Remove()`, `GetDebugString() -> string`, `CallPrefabConstructionComplete()` | Monotonic per-world `GUID >= 1` (`EntityId`). `Retire()`/`Remove()` marks invalid and releases slot after `OnRemoveEntity`. |
| Tags | `AddTag(tag)`, `RemoveTag(tag)`, `HasTag(tag) -> bool`, `HasAllTags(tags...) -> bool` (and Lua alias `HasTags`), `HasAnyTag(tags...) -> bool` (and Lua alias `HasOneOfTags`) | Per-entity interned tag bitset/small-vec (`FxHashSet<u32>` or interned `TagId`). Note: `entityscript.lua` calls `entity:HasAllTags` / `entity:HasAnyTag` directly on userdata! |
| Hierarchy & Limbo | `SetParent(parent_ent_or_nil)`, `GetParent() -> Entity\|nil`, `SetPlatform(ent_or_nil)`, `GetPlatform() -> Entity\|nil`, `SetInLimbo(bool)`, `IsInLimbo() -> bool` | Parent-child transform hierarchy; `LocalToWorldSpace(x,y,z)`, `WorldToLocalSpace(x,y,z)`, `LocalToWorldSpaceIncParent(x,y,z)` transform coordinates relative to parent chain. |
| Sleep & Visibility | `IsAwake() -> bool`, `SetCanSleep(bool)`, `Hide()`, `Show()`, `IsVisible() -> bool`, `SetAABB(min_x, min_y, max_x, max_y)`, `SetPristine()`, `FlushLocalDirtyNetVars()` | Tracked flags in Rust; `FlushLocalDirtyNetVars()` immediately dispatches dirty netvar events for that entity. |
| Movement Prediction / Stubs | `FlattenMovementPrediction(bool)`, `SetIsPredictingMovement(bool)`, `EnableMovementPrediction(bool)`, `CanPredictMovement() -> bool`, `ClearMovementPrediction()`, `FrustumCheck() -> bool`, `FrustumCheckWithAABB(...) -> bool`, `SetSelected(bool)`, `SetClickable(bool)`, `MoveToBack()`, `MoveToFront()` | Server returns `false` for `CanPredictMovement()`, `true` for `FrustumCheck()` (or safe no-op). |
| Native Component Factories (`Add*`) | `AddTransform()`, `AddAnimState()`, `AddNetwork()`, `AddPhysics()`, `AddSoundEmitter()`, `AddMiniMapEntity()`, `AddFollower()`, `AddDynamicShadow()`, `AddLight()`, `AddLightWatcher()`, `AddGroundCreep()`, `AddGroundCreepEntity()`, `AddMap()`, `AddPathfinder()`, `AddWaveComponent()`, `AddShardNetwork()`, `AddShardClient()`, `AddServerNonSleepable()`, `AddClientSleepable()`, `AddPhysicsWaker()`, `AddMapExplorer()`, `AddMiniMap()`, `AddVFXEffect()`, `AddDebugRender()`, `AddLabel()`, `AddUITransform()`, `AddTextWidget()`, `AddTextEditWidget()`, `AddImageWidget()`, `AddImage()`, `AddShadowManager()`, `AddRoadManager()`, `AddEnvelopeManager()`, `AddPostProcessor()`, `AddFontManager()`, `AddMapLayerManager()`, `AddGraphicsOptions()` | Attaches the component flag to `NativeComponentMask`, stores component state in `opendst-engine`, and returns the typed `mlua::UserData` proxy handle (also accessible as `inst.<ComponentName>` via `EntityScript` conventions). |

### 2.2 Top Server-Side Native Components (Prioritized by Call Volume & Boot Necessity)

| Component | Total Calls (Full Zip) | Unique | P0/P1 Methods & Headless Semantics |
| :--- | ---: | ---: | :--- |
| **`Transform`** | 10,023 | 22 | `GetWorldPosition() -> (x,y,z)`, `SetPosition(x,y,z)`, `OffsetPosition(dx,dy,dz)`, `GetRotation() -> deg`, `SetRotation(deg)`, `LoadRotation()`, `GetScale() -> (sx,sy,sz)`, `SetScale(sx,sy,sz)`, `SetFourFaced`, `SetSixFaced`, `SetEightFaced`, `SetTwoFaced`, `SetNoFaced`, `SetFromProxy(guid)`, `SetIsOnPlatform(bool)`, `ClearPredictedFacingModel()`, `SetPredicted{Six,Eight,No}Faced()`, `ClearTransformationHistory()`, `SetInterpolateRotation(bool)`, `GetPredictionPosition() -> (x,y,z)`. Updates `FlatSpatialGrid` on every `SetPosition`. |
| **`AnimState`** | 28,300 | 91 | **Headless Clip Clock (REQUIRED for StateGraphs!)**: `PlayAnimation(name, loop)`, `PushAnimation(name, loop)`, `SetBank(bank)`, `SetBuild(build)`, `AnimDone() -> bool`, `IsCurrentAnimation(name) -> bool`, `GetCurrentAnimationLength() -> f32`, `GetCurrentAnimationTime() -> f32`, `GetCurrentAnimationNumFrames() -> u32`, `SetTime(t)`, `SetFrame(f)`, `SetDeltaTimeMultiplier(m)`, `Pause()`, `Resume()`. **Event rule**: When clip reaches end and `loop == false`, pop queued anim if any and emit `PushEntityEvent(guid, "animover")`; when queue empties, emit `PushEntityEvent(guid, "animqueueover")` (`animover`: 554 listeners, `animqueueover`: 49 listeners). Visual setters (`Hide`, `Show`, `OverrideSymbol`, `ClearOverrideSymbol`, `SetLayer`, `SetFinalOffset`, `SetMultColour`, `SetAddColour`, `SetLightOverride`, `SetSymbolLightOverride`, `SetSortOrder`, `SetOrientation`, `SetScale`, `AddOverrideBuild`, `SetBloomEffectHandle`, `OverrideItemSkinSymbol`, etc.) are valid no-ops/state recorders. **Clip duration lookup**: use loaded `anim.bin` metadata via `opendst-formats::anim` if present, otherwise deterministic default (`1.0s` / `30` frames). |
| **`Physics`** | 3,880 | 41 | `Stop()`, `Teleport(x,y,z)`, `SetVel(vx,vy,vz)`, `GetVelocity() -> (vx,vy,vz)`, `SetMotorVel(vx,vy,vz)`, `SetMotorVelOverride(vx,vy,vz)`, `ClearMotorVelOverride()`, `GetMotorVel() -> (vx,vy,vz)`, `GetMotorSpeed() -> f32`, `SetActive(bool)`, `IsActive() -> bool`, `SetMass(m)`, `SetFriction(f)`, `SetDamping(d)`, `SetCapsule(r,h)`, `SetSphere(r)`, `SetCylinder(r,h)`, `GetRadius() -> f32`, `SetCollisionGroup(g)`, `SetCollisionMask(m)`, `GetCollisionMask() -> u32`, `CollidesWith(g)`, `ClearCollidesWith(g)`, `SetCollides(bool)`, `SetCollisionCallback(fn)`, `SetDontRemoveOnSleep(bool)`. Integrates `vel`/`motor_vel` into `Transform` position on each tick. |
| **`Map`** | 1,196 | 140 | **World tile & topology authority**: `SetSize(w,h)`, `GetSize() -> (w,h)`, `SetTile(tx,ty,id)`, `GetTile(tx,ty) -> id`, `GetTileAtPoint(x,y,z) -> id`, `GetTileCoordsAtPoint(x,y,z) -> (tx,ty)`, `GetTileCenterPoint(tx,ty) -> (cx,0,cz)`, `IsPassableAtPoint(x,y,z)`, `IsVisualGroundAtPoint(x,y,z)`, `IsAboveGroundAtPoint(x,y,z)`, `IsOceanAtPoint(x,y,z)`, `IsOceanTileAtPoint(x,y,z)`, `IsLandTileAtPoint(x,y,z)`, `IsValidTileAtPoint(x,y,z)`, `IsPointNearHole(x,y,z)`, `GetPlatformAtPoint(x,y,z)`, `GetNearestPlatformInDirection(...)`, `CanDeployAtPoint(...)`, `CanPlacePrefabFilteredAtPoint(...)`, `CanTillSoilAtPoint(...)`, `CollapseSoilAtPoint(...)`, `IsGroundTargetBlocked(...)`, `GetRandomPointsForSite(...)`, `SetFromString(b64)`, `SetFromStringLegacy(b64)`, `SetMapDataFromString(b64)`, `SetNodeIdTileMapFromString(b64)`, `RepopulateNodeIdTileMap(i,x,y,poly)`, `SetNavSize(w,h)`, `SetNavFromString(b64)`, `ResetVisited()`, `GetStringEncode() -> b64`, `GetDataStringEncode() -> b64`, `GetNavStringEncode() -> b64`, `GetNodeIdTileMapStringEncode() -> b64`, minimap ocean shader parameter no-ops (`SetMinimapOcean*`). Backed by `VRSN` encode/decode from `opendst-formats::save`. |
| **`Pathfinder`** | 51 | 11 | `IsClear(x1,y1,z1,x2,y2,z2,data) -> bool`, `AddWall(x,y,z)`, `RemoveWall(x,y,z)`, `SubmitSearch(x1,y1,z1,x2,y2,z2,data) -> handle`, `GetSearchStatus(handle) -> status`, `GetSearchResult(handle) -> table\|nil`, `KillSearch(handle)`, `GetPathTileIndexFromPoint(x,y,z) -> u32`, `AddStaticHoppablePlatform(x,y,z,r)`, `RemoveStaticHoppablePlatform(x,y,z)`, `HasStaticHoppablePlatform(x,y,z) -> bool`. |
| **`Network`** | 103 | 14 | `SetClassifiedTarget(ent_or_nil)`, `GetNetworkID() -> str`, `GetUserID() -> str`, `GetClientName() -> str`, `GetPlayerAge() -> u32`, `SetPlayerAge(n)`, `GetPlayerColour() -> (r,g,b,a)`, `IsServerAdmin() -> bool`, `AddUserFlag(f)`, `RemoveUserFlag(f)`, `GetUserFlags() -> u32`, `SetPlayerSkin(...)`, `SetPlayerEquip(...)`, `SetPlayerSkillSelection(...)`. |
| **`Light`** | 1,565 | 13 | `Enable(bool)`, `IsEnabled() -> bool`, `SetRadius(r)`, `GetRadius() -> f32`, `GetCalculatedRadius() -> f32`, `SetIntensity(i)`, `GetIntensity() -> f32`, `SetFalloff(f)`, `GetFalloff() -> f32`, `SetColour(r,g,b)`, `GetColour() -> (r,g,b)`, `EnableClientModulation(bool)`, `GetDisableOnSceneRemoval() -> bool`. Stored in Rust so `TheSim:GetLightAtPoint(x,y,z)` computes real illumination! |
| **`LightWatcher`** | 21 | 8 | `SetLightThresh(v)`, `SetDarkThresh(v)`, `SetMinLightThresh(v)`, `GetLightValue() -> f32`, `GetLightAngle() -> f32`, `IsInLight() -> bool`, `GetTimeInLight() -> f32`, `GetTimeInDark() -> f32`. Queries aggregated `Light` + world ambient light. |
| **`Follower`** | 311 | 29 | Native: `FollowSymbol(leader_guid, symbol, x, y, z, follow_rotation)`, `StopFollowing()`, `SetOffset(x,y,z)`. (Note: remaining methods like `SetLeader`, `GetLeader`, `StartLeashing`, `GetLoyaltyPercent` live on Lua `components/follower.lua`.) |
| **`SoundEmitter`** | 8,265 | 8 | Headless no-op tracker: `PlaySound(path, name, volume, is_autopause)`, `PlaySoundWithParams(path, params)`, `KillSound(name)`, `KillAllSounds()`, `PlayingSound(name) -> bool`, `SetParameter(name, param, val)`, `SetVolume(name, vol)`, `OverrideVolumeMultiplier(m)`. |
| **`MiniMapEntity`** | 749 | 13 | Headless metadata recorder: `SetIcon`, `CopyIcon`, `SetPriority`, `SetEnabled`, `SetCanUseCache`, `SetDrawOverFogOfWar`, `SetRestriction`, `EntityHasRestriction`, `SetIsProxy`, `SetAlwaysOutsideVRS`, `GetAlwaysOutsideVRS`, `SetIsFogRevealer`, `SetRenderOnTopOfMask`. |
| **`GroundCreep`** | 11 | 6 | `OnCreep(x,y,z) -> bool`, `FastForward(dt)`, `GetAsString() -> str`, `SetFromString(str)`, `GetTriggeredCreepSpawners(x,y,z) -> table`, `AddRenderLayer(layer)`. |
| **`GroundCreepEntity`** | 10 | 1 | `SetRadius(r)`. Registers entity creep radius with world `GroundCreep`. |
| **`ServerNonSleepable`** | 0 | 0 | Marker component (`NativeComponentKind::ServerNonSleepable`) preventing sleep-radius deactivation (e.g. `pocketdimensioncontainers.lua`). |
| **`ShardNetwork`** | 0 | 0 | Marker component attached by `scripts/prefabs/shard_network.lua:L28`. |
| **`ShardClient`** | 0 | 0 | Marker component attached by `scripts/prefabs/world_network.lua:L48`. |
| **`MapLayerManager`** | 9 | 6 | Headless no-op on `TheGlobalInstance`: `CreateRenderLayer`, `SetSampleStyle`, `SetPrimaryColor`, `SetSecondaryColor`, `SetSecondaryColorDusk`, `SetMinimapColor`. |
| **`RoadManager`** | 22 | 7 | `BeginRoad`, `AddControlPoint`, `SetStripTextures`, `SetStripEffect`, `GenerateVB`, `GenerateQuadTree`, `IsOnRoad(x,y,z) -> bool`. |
| **`ShadowManager`** | 1 | 1 | Headless no-op: `SetTexture(path)`. |
| **`EnvelopeManager`** | 196 | 2 | Headless no-op: `AddColourEnvelope(name, table)`, `AddVector2Envelope(name, table)`. |
| **`PostProcessor`** | 179 | 42 | Headless no-op stub returning defaults (`IsBloomEnabled() -> false`, setters ignored). |
| **`WaveComponent`** | 14 | 5 | Attached by `scripts/prefabs/forest.lua`: `SetWaveEffect`, `SetWaveParams`, `SetWaveSize`, `SetWaveTexture`, `SetWaveMotion` (headless no-ops). |

Additional low-frequency native components needed by `TheGlobalInstance` / prefabs as headless stubs: `DynamicShadow` (`Enable`, `SetSize`), `MiniMap` (`ShowArea`, `EnableFogOfWar`, `AddAtlas`, `AddRenderLayer`, `ContinuouslyClearRevealedAreas`, `ClearRevealedAreas`, `IsVisible`, `ToggleVisibility`, `ResetOffset`, `DrawForgottenFogOfWar`, `SetEffects`), `MapExplorer` (12 methods), `PhysicsWaker` (`SetTimeBetweenWakeTests`, `StartWakeTests`, `StopWakeTests`, static `SetMaxPhysicsRadius`), `VFXEffect` (4 methods), `Label` (7 methods), `UITransform` (15 methods), `TextWidget` (18 methods), `ImageWidget` (17 methods), `GraphicsOptions` (0 methods).

---

## 3. `net_*` Network Variable Contract (15 Native + 1 Lua Wrapper = 16 Total)

Verified against `scripts/netvars.lua` and full `scripts.zip` scan.

### 3.1 Complete Type Table

| Constructor | Implementation | Range / Domain | Default | Call Sites (`scripts.zip`) |
| :--- | :--- | :--- | :--- | ---: |
| `net_bool` | Native (`mlua`) | `bool` | `false` | 339 |
| `net_tinybyte` | Native (`mlua`) | 3-bit unsigned `[0..7]` | `0` | 186 |
| `net_smallbyte` | Native (`mlua`) | 6-bit unsigned `[0..63]` | `0` | 74 |
| `net_byte` | Native (`mlua`) | 8-bit unsigned `[0..255]` | `0` | 56 |
| `net_shortint` | Native (`mlua`) | 16-bit signed `[-32767..32767]` | `0` | 8 |
| `net_ushortint` | Native (`mlua`) | 16-bit unsigned `[0..65535]` | `0` | 32 |
| `net_int` | Native (`mlua`) | 32-bit signed `[-2147483647..2147483647]` | `0` | 0 (in `netvars.lua` spec) |
| `net_uint` | Native (`mlua`) | 32-bit unsigned `[0..4294967295]` | `0` | 5 |
| `net_float` | Native (`mlua`) | `f32` | `0.0` | 94 |
| `net_hash` | Native (`mlua`) | `u32` (accepts `string` -> Klei hash OR integer) | `0` | 31 |
| `net_string` | Native (`mlua`) | UTF-8 `String` | `""` | 53 |
| `net_entity` | Native (`mlua`) | `Option<EntityId>` (accepts `EntityScript` / `Entity` / `nil`) | `nil` | 47 |
| `net_bytearray` | Native (`mlua`) | `Vec<u8>`, max length `31` | `{}` | 2 |
| `net_smallbytearray` | Native (`mlua`) | `Vec<u8>` (`0..=63` each), max length `31` | `{}` | 5 |
| `net_ushortarray` | Native (`mlua`) | `Vec<u16>`, max length `31` | `{}` | 1 |
| `net_event` | **Lua wrapper** (`scripts/netvars.lua:L85-L99`) | Wraps `net_bool(guid, event, event)` | `false` | 88 |

### 3.2 Constructors & Methods

- **Native constructors (15)**: `net_<type>(guid, unique_name, [dirty_event_name])`
  - `guid`: integer entity GUID (`inst.GUID`).
  - `unique_name`: string key scoped to `guid` (used for replication/serialization ordering).
  - `dirty_event_name`: optional string event name dispatched on `guid` when dirty.
- **`net_event` constructor (Lua)**: `net_event(guid, event)` — strictly **2** args (asserts 3rd arg is `nil` in `BRANCH == "dev"`).
- **Methods on all 15 native netvars**:
  - `netvar:value() -> T`: returns current value (`net_hash` always returns `u32` number, never the original string; arrays return a fresh 1-indexed Lua table copy; `net_entity` returns `Ents[guid]` or `nil`).
  - `netvar:set(v)`: coerces/clamps to declared domain. If `new_val != current_val` **OR** `local_dirty == true`, updates `current_val`, clears `local_dirty`, marks for network sync, and queues `dirty_event_name` for dispatch via `PushEntityEvent(guid, dirty_event_name)` **before the next Lua `Update(dt)`** (or immediately on `entity:FlushLocalDirtyNetVars()`).
  - `netvar:set_local(v)`: updates `current_val` **without** queuing a network sync or dirty event, and sets `local_dirty = true` so the **next** `set(x)` always fires dirty even if `x == current_val`.
- **Method on `net_event`**:
  - `evt:push()` (implemented in `scripts/netvars.lua:L96-L99`): executes `self._bool:set_local(true); self._bool:set(true)`, guaranteeing a dirty event fire every time.

---

## 4. Priority Singleton Method Table (M2 Boot + `PopulateWorld` + 1,000 Ticks + `SaveGame`)

### 4.1 `TheSim` (18 M1-impl -> add P0/P1 below)

| Priority | Methods | Contract |
| :--- | :--- | :--- |
| **Already M1** (18) | `FindEntities`, `GetTickTime`, `GetTick`, `GetStaticTick`*, `GetPersistentString`, `LoadPrefabs`, `UnloadPrefabs`, `AtlasContains`, `WorldPointInPoly`, `IsSteamChinaClient`, `ForceAbort`, `GetUsersName`, `GetModDirectoryNames`, `LuaPrint`, `SetMemoryTracking`, `ApplyLocalWordFilter`, `CanDownloadWorkshopMods`, `DumpMemoryStats`, `ShouldWarnModsLoaded` | Upgrade `FindEntities` to query real `FlatSpatialGrid` + tag filters; upgrade `GetTick`/`GetTickTime` to read real engine clock. |
| **P0 (Boot & Entities)** | `CreateEntity() -> Entity`, `SpawnPrefab(name) -> Entity\|nil`, `RegisterPrefab(name, assets, deps)`, `UnregisterPrefabs(names)`, `UnregisterAllPrefabs()`, `UnloadAllPrefabs()`, `GetStaticTick() -> u64`, `GetRealTime() -> f64`, `SetTimeScale(s)`, `TogglePause()`, `Quit()`, `Reset()`, `ResetError()`, `ValidateLineNumber(n)`, `ShouldInitDebugger() -> false`, `ClearFileSystemAliases()`, `OnAssetPathResolve(orig, resolved)`, `AddBatchVerifyFileExists(file)`, `VerifyFileExistsAsync(file, cb)`, `StartFileExistsAsync(file, cb)`, `GetFileModificationTime(file) -> 0`, `GetNumLaunches() -> 1`, `FeedbackEnabled() -> false`, `SendHardwareStats()`, `SetInstanceParameters(json)` | `CreateEntity()` allocates `EntityId` in `opendst-engine`. `SpawnPrefab(name)` invokes Lua `SpawnPrefabFromSim(name)` and resolves `Entity` handle. Async file checks invoke callback synchronously or next tick. |
| **P0 (Persistence)** | `SetPersistentString(name, data, encode, cb)`, `ErasePersistentString(name, cb)`, `GetPersistentStringInClusterSlot(slot, shard, name, cb)`, `SetPersistentStringInClusterSlot(slot, shard, name, data, encode, cb)`, `EnsureShardIndexPathExists(slot, shard)`, `GetSaveFiles(pattern, cb)`, `CopyLegacySessionToSlot(...)`, `GetNextCloudSaveSlot()`, `CanWriteConfigurationDirectory() -> true`, `CanReadConfigurationDirectory() -> true`, `HasValidLogFile() -> true`, `HasEnoughFreeDiskSpace() -> true` | Backed by cluster save directory (or in-memory VFS overlay for tests). Supports reading both plain Lua (`m1_forest.lua`) and Klei `"KLEI     1D..."` encoded files. |
| **P0 (Sim Queries & Tick)** | `FindEntities(x, y, z, radius, must_tags, cant_tags, must_one_of_tags) -> {EntityScript}`, `GetLightAtPoint(x, y, z) -> f32`, `SetActiveAreaCenterpoint(x, y, z)`, `UpdateRenderExtents(size)`, `ReskinEntity(...)`, `ProfilerPush(name)`, `ProfilerPop()` | `ProfilerPush`/`ProfilerPop` are zero-cost no-ops. `GetLightAtPoint` sums active `Light` sources + ambient level. |
| **P1 (Headless No-Ops)** | `SetReverbPreset`, `SetNetbookMode`, `LoadFont`, `SetupFontFallbacks`, `AdjustFontAdvance`, `UnloadFont`, `SetMemInfoTrackingInterval`, `SetRenderPassDefaultEffect`, `SetErosionTexture`, `SetHoloTexture`, `RenderOneFrame`, `SendJSMessage` | Safe no-ops returning `nil`. |

### 4.2 `TheNet` (12 M1-impl -> add P0/P1 below)

| Priority | Methods | Contract |
| :--- | :--- | :--- |
| **Already M1** (12) | `IsDedicated() -> true`, `GetServerGameMode() -> "survival"`, `GetUserID() -> ""`, `GetIsServer() -> true`, `GetIsClient() -> false`, `GetSessionIdentifier() -> str`, `GetIsMasterSimulation() -> bool`, `BeginServerModSetup`, `DownloadServerMods`, `GetServerModNames`, `ServerModCollectionSetup`, `ServerModSetup` | Ensure `GetIsMasterSimulation()` returns `true` for Master (`forest`) and `false` for Secondary (`cave`). |
| **P0 (Boot & World)** | `GetIsHosting() -> true`, `GetServerIsDedicated() -> true`, `GetServerIsClientHosted() -> false`, `IsDedicatedOfflineCluster() -> false`, `GetServerModsEnabled() -> false`, `IsServerPaused(check_sim) -> bool`, `SetServerPaused(bool)`, `SetAutopaused(bool)`, `BeginSession(session_id)`, `StartWorldSave()`, `EndWorldSave()`, `TruncateSnapshots(session_id)`, `IncrementSnapshot()`, `NotifyLoadingState(state)`, `DoneLoadingMap()`, `SetDefaultGameMode(mode)`, `SetServerPlaystyle(style)`, `SetGameData(data)`, `SetSeason(season)`, `SetQuietBackendErrorsReason(reason)`, `TryDefaultEncodeUserPath() -> true`, `GetLocalUserName() -> "Dedicated"`, `GetClientTableForUser(uid) -> nil`, `IsNetOverlayEnabled() -> false`, `GetDefaultVoteEnabled() -> false` | State stored in per-world `NetState` struct inside `opendst-engine`. `BeginSession` records active session ID. |
| **P0 (Session Paths)** | `GetWorldSessionFile(session_id)`, `GetWorldSessionFileInClusterSlot(slot, shard, session_id)`, `GetUserSessionFile(session_id, user_id)`, `GetUserSessionFileInClusterSlot(slot, shard, session_id, user_id)`, `GetLocalClientUserSessionFile()`, `GetPlayerSaveLocationInClusterSlot(slot, shard, user_id)`, `DeserializeUserSession(file, cb)`, `DeserializeUserSessionInClusterSlot(slot, shard, file, cb)`, `DeleteSession(session_id)`, `DeleteUserSession(...)`, `DeleteCluster(slot)`, `CleanupSessionCache(keep)` | Maps deterministically to `<cluster>/<Master|Caves>/save/session/<session_id>/...`. |
| **P1 (RPC & Admin)** | `SendRPCToServer`, `SendRPCToClient`, `SendRPCToShard`, `CallRPC`, `CallClientRPC`, `CallShardRPC`, `SendModRPCToServer`, `SendModRPCToClient`, `SendModRPCToShard`, `Announce(msg)`, `Disconnect(reason)`, `JoinServerResponse(...)`, `StartClient(...)`, `SendWorldRollbackRequestToServer`, `SendSpawnRequestToServer`, `SendResumeRequestToServer` | Loopback/queue hooks; `Announce` logs to server console; `SendRPCToShard` routes through `ShardManager` event queue in multi-shard runs. |

### 4.3 `TheShard` (ALL 7 Methods — 100% Coverage)

| Method | Signature | Contract |
| :--- | :--- | :--- |
| `GetShardId()` | `() -> string` | `"1"` for Master, `"2"` (or configured ID) for Secondary. |
| `IsMaster()` | `() -> bool` | `shard_kind == ShardKind::Master`. |
| `IsSecondary()` | `() -> bool` | `shard_kind != ShardKind::Master`. |
| `IsMigrating()` | `() -> bool` | `false` (until player migration phase). |
| `SetSecondaryLoading(bool)` | `(bool) -> nil` | Stores flag in `ShardNetState`. |
| `GetSecondaryShardPlayerCounts()` | `() -> table` | Returns `{}` (or `{ [shard_id] = count }`). |
| `StartMigration(player_guid, target_shard_id)` | `(u32, string) -> nil` | Enqueues `ShardTransferEvent` in `ShardManager`. |

### 4.4 `TheSystemService` (P0/P1 Stubs)

- **P0**: `SetStalling(bool)`, `StopDedicatedServers()`, `EnableStorage(bool)`, `StartDedicatedServers()`, `IsStorageAvailable() -> true`, `IsStorageEnabled() -> true`, `EnableAutosave(bool)`, `IsAutosaveEnabled() -> true`, `GetLanguage() -> "en"`.
- **P1 (no-ops)**: `ClearLastOperation`, `GetLastOperation -> 0`, `RetryOperation`, `PrepareStorage`, `OverwriteStorage`, `AdjustDisplaySafeArea`, `IsDisplaySafeAreaAdjusted -> false`, `GotoSkinDLCStorePage`, `IsBugReportRunning -> false`, `DidBugReportSucceed -> false`, `GetBugReportUserCode -> ""`.

### 4.5 `TheMixer` (Pure Lua)

Instantiated by `scripts/main.lua:L281-L282` (`require("mixer").Mixer()`). All 11 methods (`SetLevel`, `AddNewMix`, `PushMix`, `PopMix`, `GetLevel`, `SetLowPassFilter`, `ClearLowPassFilter`, `SetHighPassFilter`, `ClearHighPassFilter`, `DeleteMix`, `Update`) execute in pure Lua; no Rust binding required.

---

## 5. Wave 2 Parallel Split & Ownership Boundaries

To maximize parallelism with zero merge conflicts, Wave 2 splits cleanly into two non-overlapping crate tracks connected by explicit pure-Rust APIs.

### Track A — `crates/opendst-engine` (Pure Rust, **ZERO `mlua` dependency**)

**Exclusive ownership**: `crates/opendst-engine/src/**` (leave `worldsim.rs` and `spatial.rs` APIs backwards-compatible).

Deliverables:
1. **`entity_store.rs`** (or extending `world.rs`):
   - Per-entity native state backing: `TransformData`, `AnimStateData` (clip timer, queue, duration table hook, pending `animover`/`animqueueover` event queue), `PhysicsData` (velocity, motor velocity, override, radius, mass, damping, friction, collision group/mask, active flag), `LightData` (enabled, radius, intensity, falloff, RGB), `LightWatcherData`, `FollowerData`, `NetworkData`, `MiniMapEntityData`, `SoundEmitterData`, tag storage (`AddTag`/`RemoveTag`/`HasTag`/`HasAllTags`/`HasAnyTag`), parent/child & platform hierarchy (`LocalToWorldSpace` / `WorldToLocalSpace`), limbo/sleep/visibility flags.
   - `WorldInstance::step_native_tick(dt: f32) -> NativeTickEvents`: integrates `Physics -> Transform`, updates `FlatSpatialGrid`, advances `AnimState` clocks, returns fired `animover`/`animqueueover` events.
   - `WorldInstance::query_entities_in_radius(x, z, r, must, cant, must_one_of) -> Vec<EntityId>` backed by `FlatSpatialGrid`.
   - `WorldInstance::light_at_point(x, y, z) -> f32`.
2. **`map_grid.rs`**:
   - Pure-Rust `WorldMapGrid` supporting `SetSize`, `GetSize`, `SetTile`/`GetTile`, `GetTileAtPoint`/`Coords`/`Center`, `IsPassableAtPoint`/`IsOceanAtPoint`/`IsLandAtPoint`/`IsVisualGroundAtPoint`/`IsAboveGroundAtPoint`, `nodeidtilemap`, `nav` grid, and `VRSN` base64 encode/decode reusing `crates/opendst-formats/src/save.rs`.
   - `PathfinderState` (walls, static hoppable platforms, `IsClear`, basic grid search stub).
   - `GroundCreepState` (`OnCreep`, `SetRadius` registration, string serialize/deserialize).
3. **`netvars.rs`**:
   - Pure-Rust `NetVarKind` (all 15 native variants) & `NetVarValue` enum with range clamping/truncation rules from §3.1.
   - `NetVarStore` keyed by `(EntityId, String)` storing value, `dirty_event: Option<String>`, `local_dirty: bool`, `net_dirty: bool`.
   - `drain_dirty_events() -> Vec<(EntityId, String)>` for dispatch before Lua `Update(dt)`.
4. **`shard_state.rs`** (extending `shard.rs`):
   - Pure-Rust `ServerNetState` (dedicated/server/client/master flags, pause flags, session ID, snapshot counter, saving flag) and `ShardNetState` (shard ID, Master/Secondary, migration queue, secondary player counts).

### Track B — `crates/opendst-lua` (`mlua` Bindings & Headless Server Lifecycle)

**Exclusive ownership**: `crates/opendst-lua/src/**` (add `server_env.rs`, `entity_bindings.rs`, `netvar_bindings.rs`, and wire methods on `LuaRuntime` in `lib.rs`).

Deliverables:
1. **`entity_bindings.rs`**:
   - `mlua::UserData` wrappers for `Entity`, `Transform`, `AnimState`, `Physics`, `Network`, `Map`, `Pathfinder`, `Light`, `LightWatcher`, `Follower`, `SoundEmitter`, `MiniMapEntity`, `GroundCreep`, `GroundCreepEntity`, `MapLayerManager`, `RoadManager`, `ShadowManager`, `EnvelopeManager`, `PostProcessor`, `WaveComponent`, `DynamicShadow`, `MiniMap`, `MapExplorer`, `PhysicsWaker`, `VFXEffect`, `Label`, `UITransform`, `TextWidget`, `ImageWidget`, marker components (`ShardNetwork`, `ShardClient`, `ServerNonSleepable`, `GraphicsOptions`).
   - All methods delegate directly to Track A's `Rc<RefCell<WorldInstance>>` / `Arc<Mutex<...>>` handle (strictly per-world, zero global statics).
2. **`netvar_bindings.rs`**:
   - Installs all **15** native `net_*` global constructors (`net_bool`, `net_tinybyte`, `net_smallbyte`, `net_byte`, `net_shortint`, `net_ushortint`, `net_int`, `net_uint`, `net_float`, `net_hash`, `net_string`, `net_entity`, `net_bytearray`, `net_smallbytearray`, `net_ushortarray`) returning `NetVarHandle` UserData with `:value()`, `:set(v)`, `:set_local(v)`.
   - `net_event` continues to be supplied by official `scripts/netvars.lua`.
3. **`server_env.rs`** & `LuaRuntime` API:
   - Installs pre-boot globals (§1.2), upgraded `TheSim` (§4.1), `TheNet` (§4.2), `TheShard` (§4.3), `TheSystemService` (§4.4), minimal `TheInventory`/`TheInputProxy`, and persistent-string storage backend (filesystem cluster slot dir + in-memory test overlay supporting plain Lua and Klei encoded saves).
   - Public methods on `LuaRuntime`:
     - `pub fn boot_dedicated_server(&self, config: DedicatedServerConfig) -> Result<ServerBootReport, LuaError>`
     - `pub fn step_tick(&self, dt: f32) -> Result<TickReport, LuaError>`
     - `pub fn save_world(&self, is_shutdown: bool) -> Result<SaveReport, LuaError>`

### Integration & Verification Gates (Wave 2 Exit Criteria)

1. `cargo test -p opendst-engine` passes pure-Rust unit tests for `Transform`/spatial sync, `AnimState` clip timer -> `animover`/`animqueueover`, `Physics` velocity integration, `Map` `VRSN` round-trip, `Light` intensity query, `NetVarStore` `set`/`set_local` dirty semantics, and `ServerNetState`/`ShardNetState`.
2. `cargo test -p opendst-lua` boots unmodified Steam DST `scripts/main.lua` -> `Start()` -> `gamelogic.lua` -> `PopulateWorld` against **both** `m1_forest.lua` (or Steam `Cluster_7/Master` save) and `m1_cave.lua`, spawns real entities (`TheWorld ~= nil`, `TheWorld.net ~= nil`, `TheWorld.shard ~= nil`), executes **1,000 ticks** (`dt = 1/30`) with zero Lua errors, and executes `SaveGame(false)` producing a non-empty reloadable save containing `map`, `world_network`, `shard_network`, and `entities`.
3. Re-run `tools/audit_scripts_api.py` and confirm coverage jump across `Entity`, `TheSim`, `TheNet`, `TheShard`, and `TheSystemService`.
