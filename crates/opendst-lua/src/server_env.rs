//! Headless dedicated server environment, singletons, and `Map`/`Pathfinder`
//! `mlua::UserData` bindings for OpenDST M2 (`docs/M2_SERVER_CONTRACT.md`).
//!
//! Strictly per-world isolated (zero process-global statics).

use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use mlua::{Function, Lua, MultiValue, Table, UserData, UserDataMethods, Value};
use opendst_world::map_grid::{PathFlags, PathHandle, PathStatus, Pathfinder, ServerMap};
use opendst_world::world::ShardKind;
use opendst_world::worldsim::{is_land_tile, is_ocean_tile, world_tiles};
use opendst_formats::save::{decode_vrsn_tiles, encode_vrsn_tiles};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::netvar_bindings::install_netvar_constructors;
use crate::save_loader::PersistentStore;
use opendst_world::netvars::NetVarStore;

/// Per-world configuration for booting a headless DST dedicated server shard.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DedicatedServerConfig {
    pub shard_kind: ShardKind,
    pub shard_id: String,
    pub session_id: String,
    pub world_save_lua: String,
    pub world_name: String,
    pub seed: u32,
}

impl DedicatedServerConfig {
    /// Returns `true` when this shard runs the Master simulation (`forest`).
    pub fn is_master(&self) -> bool {
        self.shard_kind == ShardKind::Master
    }

    /// Standard DST shard directory name (`"Master"` or `"Caves"`).
    pub fn shard_dir_name(&self) -> &'static str {
        match self.shard_kind {
            ShardKind::Master => "Master",
            ShardKind::Caves => "Caves",
        }
    }
}

/// Mutable per-world runtime state backing `TheSim`, `TheNet`, `TheShard`, and `TheSystemService`.
#[derive(Debug, Clone)]
pub struct ServerRuntimeState {
    pub shard_kind: ShardKind,
    pub shard_id: String,
    pub session_id: String,
    pub world_name: String,
    pub tick: u64,
    pub static_tick: u64,
    pub time_sec: f64,
    pub time_scale: f32,
    pub paused: bool,
    pub autopaused: bool,
    pub saving: bool,
    pub snapshot: u32,
    pub secondary_loading: bool,
    pub stalling: bool,
    pub storage_enabled: bool,
    pub autosave_enabled: bool,
    pub game_mode: String,
    pub playstyle: String,
    pub season: String,
    pub game_data: String,
    pub active_area_center: [f32; 3],
    pub registered_prefabs: Vec<String>,
    pub loaded_prefabs: Vec<String>,
    pub announcements: Vec<String>,
    pub pending_migrations: Vec<(u32, String)>,
}

impl ServerRuntimeState {
    pub fn from_config(config: &DedicatedServerConfig) -> Self {
        Self {
            shard_kind: config.shard_kind,
            shard_id: config.shard_id.clone(),
            session_id: config.session_id.clone(),
            world_name: config.world_name.clone(),
            tick: 0,
            static_tick: 0,
            time_sec: 0.0,
            time_scale: 1.0,
            paused: false,
            autopaused: false,
            saving: false,
            snapshot: 1,
            secondary_loading: false,
            stalling: false,
            storage_enabled: true,
            autosave_enabled: true,
            game_mode: "survival".to_string(),
            playstyle: "survival".to_string(),
            season: "autumn".to_string(),
            game_data: String::new(),
            active_area_center: [0.0, 0.0, 0.0],
            registered_prefabs: Vec::new(),
            loaded_prefabs: Vec::new(),
            announcements: Vec::new(),
            pending_migrations: Vec::new(),
        }
    }

    pub fn is_master(&self) -> bool {
        self.shard_kind == ShardKind::Master
    }

    pub fn shard_dir_name(&self) -> &'static str {
        match self.shard_kind {
            ShardKind::Master => "Master",
            ShardKind::Caves => "Caves",
        }
    }
}

/// `mlua::UserData` wrapper over pure-Rust [`ServerMap`].
#[derive(Clone)]
pub struct MapHandle {
    map: Arc<Mutex<ServerMap>>,
}

impl MapHandle {
    pub fn new(map: Arc<Mutex<ServerMap>>) -> Self {
        Self { map }
    }

    pub fn inner(&self) -> Arc<Mutex<ServerMap>> {
        Arc::clone(&self.map)
    }

    fn lock(&self) -> mlua::Result<std::sync::MutexGuard<'_, ServerMap>> {
        self.map
            .lock()
            .map_err(|_| mlua::Error::RuntimeError("ServerMap mutex poisoned".to_string()))
    }
}

/// Maximum single dimension allowed by `MapHandle:SetSize`.
const MAX_MAP_DIM: u32 = 4096;
/// Maximum total tile count allowed by `MapHandle:SetSize`.
const MAX_MAP_TILES: usize = (MAX_MAP_DIM as usize) * (MAX_MAP_DIM as usize);
/// Maximum Lua sequence length accepted by `TheSim:LoadPrefabs`.
const MAX_LUA_SEQ_LEN: usize = 1_000_000;

fn lock_state(
    state: &Arc<Mutex<ServerRuntimeState>>,
) -> mlua::Result<std::sync::MutexGuard<'_, ServerRuntimeState>> {
    state
        .lock()
        .map_err(|_| mlua::Error::RuntimeError("server state lock poisoned".to_string()))
}

impl UserData for MapHandle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("GetSize", |_, this, ()| {
            let g = this.lock()?;
            let (w, h) = g.get_size();
            Ok((w as i64, h as i64))
        });

        methods.add_method("SetSize", |_, this, (w, h): (u32, u32)| {
            if w > MAX_MAP_DIM || h > MAX_MAP_DIM {
                return Err(mlua::Error::RuntimeError(format!(
                    "MapHandle:SetSize({w}, {h}) exceeds max dimension {MAX_MAP_DIM}"
                )));
            }
            let len = (w as usize)
                .checked_mul(h as usize)
                .filter(|&n| n <= MAX_MAP_TILES)
                .ok_or_else(|| {
                    mlua::Error::RuntimeError(format!(
                        "MapHandle:SetSize({w}, {h}) overflows or exceeds max tiles {MAX_MAP_TILES}"
                    ))
                })?;
            let mut g = this.lock()?;
            let scale = g.tile_scale();
            *g = ServerMap::from_raw(w, h, vec![world_tiles::INVALID; len]).with_tile_scale(scale);
            Ok(())
        });

        methods.add_method("GetTile", |_, this, (tx, ty): (i32, i32)| {
            Ok(this.lock()?.get_tile(tx, ty) as i64)
        });

        methods.add_method("SetTile", |_, this, (tx, ty, id): (i32, i32, u16)| {
            this.lock()?.set_tile(tx, ty, id);
            Ok(())
        });

        methods.add_method(
            "GetTileAtPoint",
            |_, this, (x, y, z): (f32, f32, f32)| {
                Ok(this.lock()?.get_tile_at_point(x, y, z) as i64)
            },
        );

        methods.add_method(
            "GetTileCoordsAtPoint",
            |_, this, (x, _y, z): (f32, f32, f32)| {
                let g = this.lock()?;
                match g.world_to_tile(x, z) {
                    Some((tx, ty)) => Ok((tx as i64, ty as i64)),
                    None => Ok((-1i64, -1i64)),
                }
            },
        );

        methods.add_method("GetTileCenterPoint", |_, this, (tx, ty): (u32, u32)| {
            let (cx, cz) = this.lock()?.tile_to_world_center(tx, ty);
            Ok((cx as f64, 0.0f64, cz as f64))
        });

        methods.add_method(
            "IsPassableAtPoint",
            |_, this, (x, y, z, allow_water, exclude_boats): (f32, f32, f32, Option<bool>, Option<bool>)| {
                Ok(this.lock()?.is_passable_at_point(
                    x,
                    y,
                    z,
                    allow_water.unwrap_or(false),
                    exclude_boats.unwrap_or(false),
                ))
            },
        );

        methods.add_method(
            "IsAboveGroundAtPoint",
            |_, this, (x, y, z, allow_water): (f32, f32, f32, Option<bool>)| {
                Ok(this
                    .lock()?
                    .is_above_ground_at_point(x, y, z, allow_water.unwrap_or(false)))
            },
        );

        methods.add_method(
            "IsVisualGroundAtPoint",
            |_, this, (x, y, z): (f32, f32, f32)| {
                Ok(this.lock()?.is_visual_ground_at_point(x, y, z))
            },
        );

        methods.add_method(
            "IsOceanAtPoint",
            |_, this, (x, y, z, allow_boats): (f32, f32, f32, Option<bool>)| {
                Ok(this
                    .lock()?
                    .is_ocean_at_point(x, y, z, allow_boats.unwrap_or(false)))
            },
        );

        methods.add_method(
            "IsOceanTileAtPoint",
            |_, this, (x, y, z): (f32, f32, f32)| {
                Ok(this.lock()?.is_ocean_tile_at_point(x, y, z))
            },
        );

        methods.add_method(
            "IsLandTileAtPoint",
            |_, this, (x, y, z): (f32, f32, f32)| {
                let tile = this.lock()?.get_tile_at_point(x, y, z);
                Ok(is_land_tile(tile))
            },
        );

        methods.add_method(
            "IsValidTileAtPoint",
            |_, this, (x, y, z): (f32, f32, f32)| {
                let tile = this.lock()?.get_tile_at_point(x, y, z);
                Ok(tile != world_tiles::INVALID)
            },
        );

        methods.add_method(
            "IsPointNearHole",
            |_, this, (x, y, z, radius): (f32, f32, f32, Option<f32>)| {
                let g = this.lock()?;
                let r = radius.unwrap_or(0.5);
                for (dx, dz) in [(0.0, 0.0), (r, 0.0), (-r, 0.0), (0.0, r), (0.0, -r)] {
                    let t = g.get_tile_at_point(x + dx, y, z + dz);
                    if t == world_tiles::INVALID || is_ocean_tile(t) {
                        return Ok(true);
                    }
                }
                Ok(false)
            },
        );

        methods.add_method("GetPlatformAtPoint", |_, _this, _args: MultiValue| {
            Ok(Value::Nil)
        });

        methods.add_method(
            "CanDeployAtPoint",
            |_, this, (x, _y, z, _recipe, _rot, _spacing): (f32, f32, f32, Option<Value>, Option<f32>, Option<f32>)| {
                Ok(this.lock()?.can_deploy_at_point(x, z, _spacing.unwrap_or(0.0)))
            },
        );

        methods.add_method(
            "GetNodeIdAtPoint",
            |_, this, (x, y, z): (f32, f32, f32)| {
                Ok(this.lock()?.get_node_id_at_point(x, y, z) as i64)
            },
        );

        methods.add_method(
            "GetNavAtPoint",
            |_, this, (x, y, z): (f32, f32, f32)| {
                Ok(this.lock()?.get_nav_at_point(x, y, z) as i64)
            },
        );

        methods.add_method("SetFromString", |_, this, encoded: String| {
            let mut g = this.lock()?;
            let (w, h) = g.get_size();
            if w == 0 || h == 0 {
                return Ok(false);
            }
            if let Ok(tiles) = decode_vrsn_tiles(&encoded, w, h) {
                let scale = g.tile_scale();
                *g = ServerMap::from_raw(w, h, tiles).with_tile_scale(scale);
                return Ok(true);
            }
            Ok(false)
        });

        methods.add_method("SetFromStringLegacy", |_, _this, _encoded: String| Ok(true));
        methods.add_method("SetMapDataFromString", |_, _this, _encoded: String| Ok(true));

        methods.add_method("SetNodeIdTileMapFromString", |_, this, encoded: String| {
            let mut g = this.lock()?;
            let (w, h) = g.get_size();
            if let Ok(ids) = decode_vrsn_tiles(&encoded, w, h) {
                g.set_node_id_map(ids);
                return Ok(true);
            }
            Ok(false)
        });

        methods.add_method("RepopulateNodeIdTileMap", |_, _this, _args: MultiValue| Ok(()));
        methods.add_method("SetNavSize", |_, _this, (_w, _h): (u32, u32)| Ok(()));

        methods.add_method("SetNavFromString", |_, this, encoded: String| {
            let mut g = this.lock()?;
            let (w, h) = g.get_size();
            if let Ok(nav) = decode_vrsn_tiles(&encoded, w, h) {
                g.set_nav_map(nav);
                return Ok(true);
            }
            Ok(false)
        });

        methods.add_method("ResetVisited", |_, _this, ()| Ok(()));

        methods.add_method("GetStringEncode", |_, this, ()| {
            let g = this.lock()?;
            let (w, h) = g.get_size();
            if w == 0 || h == 0 {
                return Ok(String::new());
            }
            encode_vrsn_tiles(w, h, g.tiles())
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))
        });

        methods.add_method("GetDataStringEncode", |_, _this, ()| Ok(String::new()));
        methods.add_method("GetNavStringEncode", |_, _this, ()| Ok(String::new()));
        methods.add_method("GetNodeIdTileMapStringEncode", |_, _this, ()| {
            Ok(String::new())
        });

        // Headless ocean minimap shader parameter no-ops used during PopulateWorld.
        for name in [
            "SetMinimapOceanEdgeColor0",
            "SetMinimapOceanEdgeParams0",
            "SetMinimapOceanEdgeColor1",
            "SetMinimapOceanEdgeParams1",
            "SetMinimapOceanEdgeShadowColor",
            "SetMinimapOceanEdgeShadowParams",
            "SetMinimapOceanEdgeFadeParams",
            "SetMinimapOceanEdgeNoiseParams",
            "SetMinimapOceanTextureBlurParameters",
            "SetMinimapOceanMaskBlurParameters",
        ] {
            methods.add_method(name, |_, _this, _args: MultiValue| Ok(()));
        }
    }
}

/// `mlua::UserData` wrapper over pure-Rust [`Pathfinder`].
#[derive(Clone)]
pub struct PathfinderHandle {
    pathfinder: Arc<Mutex<Pathfinder>>,
    map: Arc<Mutex<ServerMap>>,
}

impl PathfinderHandle {
    pub fn new(pathfinder: Arc<Mutex<Pathfinder>>, map: Arc<Mutex<ServerMap>>) -> Self {
        Self { pathfinder, map }
    }
}

impl UserData for PathfinderHandle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method(
            "IsClear",
            |_, this, (x1, _y1, z1, x2, _y2, z2): (f32, f32, f32, f32, f32, f32)| {
                let map = this
                    .map
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("ServerMap mutex poisoned".into()))?;
                let mut pf = this
                    .pathfinder
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("Pathfinder mutex poisoned".into()))?;
                let handle = pf.submit_search(&map, (x1, z1), (x2, z2), PathFlags::default());
                let clear = pf.get_search_status(handle) == Some(PathStatus::Found);
                pf.kill_search(handle);
                Ok(clear)
            },
        );

        methods.add_method("AddWall", |_, this, (x, _y, z): (f32, f32, f32)| {
            let map = this
                .map
                .lock()
                .map_err(|_| mlua::Error::RuntimeError("ServerMap mutex poisoned".into()))?;
            let mut pf = this
                .pathfinder
                .lock()
                .map_err(|_| mlua::Error::RuntimeError("Pathfinder mutex poisoned".into()))?;
            pf.add_wall_at_point(&map, x, z);
            Ok(())
        });

        methods.add_method("RemoveWall", |_, this, (x, _y, z): (f32, f32, f32)| {
            let map = this
                .map
                .lock()
                .map_err(|_| mlua::Error::RuntimeError("ServerMap mutex poisoned".into()))?;
            let mut pf = this
                .pathfinder
                .lock()
                .map_err(|_| mlua::Error::RuntimeError("Pathfinder mutex poisoned".into()))?;
            pf.remove_wall_at_point(&map, x, z);
            Ok(())
        });

        methods.add_method(
            "SubmitSearch",
            |_, this, (x1, _y1, z1, x2, _y2, z2, _data): (f32, f32, f32, f32, f32, f32, Option<Value>)| {
                let map = this
                    .map
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("ServerMap mutex poisoned".into()))?;
                let mut pf = this
                    .pathfinder
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("Pathfinder mutex poisoned".into()))?;
                let handle = pf.submit_search(&map, (x1, z1), (x2, z2), PathFlags::default());
                Ok(handle.0 as i64)
            },
        );

        methods.add_method("GetSearchStatus", |_, this, handle_id: u32| {
            let pf = this
                .pathfinder
                .lock()
                .map_err(|_| mlua::Error::RuntimeError("Pathfinder mutex poisoned".into()))?;
            let code = match pf.get_search_status(PathHandle(handle_id)) {
                Some(PathStatus::Pending) => 0i64,
                Some(PathStatus::Found) => 1i64,
                Some(PathStatus::Failed) | None => 2i64,
            };
            Ok(code)
        });

        methods.add_method("GetSearchResult", |lua, this, handle_id: u32| {
            let pf = this
                .pathfinder
                .lock()
                .map_err(|_| mlua::Error::RuntimeError("Pathfinder mutex poisoned".into()))?;
            let Some(pts) = pf.get_search_result(PathHandle(handle_id)) else {
                return Ok(Value::Nil);
            };
            let tbl = lua.create_table()?;
            let steps = lua.create_table_with_capacity(pts.len(), 0)?;
            for (i, &(x, z)) in pts.iter().enumerate() {
                let step = lua.create_table()?;
                step.raw_set("x", x as f64)?;
                step.raw_set("y", 0.0f64)?;
                step.raw_set("z", z as f64)?;
                steps.raw_set((i + 1) as i64, step)?;
            }
            tbl.raw_set("steps", steps)?;
            Ok(Value::Table(tbl))
        });

        methods.add_method("KillSearch", |_, this, handle_id: u32| {
            let mut pf = this
                .pathfinder
                .lock()
                .map_err(|_| mlua::Error::RuntimeError("Pathfinder mutex poisoned".into()))?;
            pf.kill_search(PathHandle(handle_id));
            Ok(())
        });

        methods.add_method(
            "GetPathTileIndexFromPoint",
            |_, this, (x, _y, z): (f32, f32, f32)| {
                let map = this
                    .map
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("ServerMap mutex poisoned".into()))?;
                let (w, _) = map.get_size();
                match map.world_to_tile(x, z) {
                    Some((tx, ty)) => Ok((ty * w + tx) as i64),
                    None => Ok(-1i64),
                }
            },
        );

        methods.add_method(
            "AddStaticHoppablePlatform",
            |_, _this, _args: MultiValue| Ok(()),
        );
        methods.add_method(
            "RemoveStaticHoppablePlatform",
            |_, _this, _args: MultiValue| Ok(()),
        );
        methods.add_method(
            "HasStaticHoppablePlatform",
            |_, _this, _args: MultiValue| Ok(false),
        );
    }
}

/// Install the complete M2 headless dedicated server pre-boot environment into `lua`.
///
/// Covers `docs/M2_SERVER_CONTRACT.md` §1.2, §3, and §4 (zero process-global statics).
#[allow(clippy::too_many_arguments)]
pub fn install_server_env(
    lua: &Lua,
    config: &DedicatedServerConfig,
    persistent_store: PersistentStore,
    state: Arc<Mutex<ServerRuntimeState>>,
    netvars: Arc<Mutex<NetVarStore>>,
    map: Arc<Mutex<ServerMap>>,
    pathfinder: Arc<Mutex<Pathfinder>>,
) -> mlua::Result<()> {
    let globals = lua.globals();

    // §1.2 Pre-boot globals required under `strict.lua`.
    globals.set("PLATFORM", "WIN32_STEAM")?;
    globals.set("BRANCH", "release")?;
    globals.set("CONFIGURATION", "PRODUCTION")?;
    globals.set("APP_REGION", "NONE")?;
    globals.set("APP_VERSION", "642758")?;
    globals.set("APP_BUILD_DATE", "0")?;
    globals.set("APP_BUILD_TIME", "0")?;
    globals.set("MODS_ROOT", "../mods/")?;
    globals.set("MODS_ENABLED", false)?;
    globals.set("RUN_GLOBAL_INIT", true)?;
    globals.set("IS_STEAM_DECK", false)?;
    globals.set("FRAMES", 1.0_f64 / 30.0_f64)?;
    globals.set("START_GAME_SETTINGS", lua.create_table()?)?;

    let json_settings = json!({
        "reset_action": 2,
        "save_name": config.world_save_lua,
    })
    .to_string();
    globals.set("json_settings", json_settings)?;

    // Writable metatable `__index` populated by `scripts/tilegroups.lua`.
    let tgm = lua.create_table()?;
    let tgm_mt = lua.create_table()?;
    tgm_mt.set("__index", lua.create_table()?)?;
    tgm.set_metatable(Some(tgm_mt));
    globals.set("TileGroupManager", tgm)?;

    // Install all 15 native net_* global constructors.
    install_netvar_constructors(lua, netvars)?;

    // Expose typed Map / Pathfinder helpers for runtime inspection or Track B Part 2 wiring.
    globals.set("OPENDST_MAP", MapHandle::new(Arc::clone(&map)))?;
    globals.set(
        "OPENDST_PATHFINDER",
        PathfinderHandle::new(Arc::clone(&pathfinder), Arc::clone(&map)),
    )?;

    install_the_sim(lua, persistent_store, Arc::clone(&state))?;
    install_the_net(lua, Arc::clone(&state))?;
    install_the_shard(lua, Arc::clone(&state))?;
    install_the_system_service(lua, Arc::clone(&state))?;
    install_the_inventory(lua)?;
    install_the_input_proxy(lua)?;

    Ok(())
}

fn now_realtime_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn install_the_sim(
    lua: &Lua,
    store: PersistentStore,
    state: Arc<Mutex<ServerRuntimeState>>,
) -> mlua::Result<()> {
    let the_sim = lua.create_table()?;

    // Tick & clock queries.
    {
        let st = Arc::clone(&state);
        the_sim.set(
            "GetTick",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.tick as i64))?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_sim.set(
            "GetStaticTick",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.static_tick as i64))?,
        )?;
    }
    the_sim.set(
        "GetTickTime",
        lua.create_function(|_, _self: Value| Ok(1.0_f64 / 30.0_f64))?,
    )?;
    {
        let st = Arc::clone(&state);
        the_sim.set(
            "GetTime",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.time_sec))?,
        )?;
    }
    the_sim.set(
        "GetRealTime",
        lua.create_function(|_, _self: Value| Ok(now_realtime_secs()))?,
    )?;
    {
        let st = Arc::clone(&state);
        the_sim.set(
            "SetTimeScale",
            lua.create_function(move |_, (_self, scale): (Value, f32)| {
                lock_state(&st)?.time_scale = scale;
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_sim.set(
            "TogglePause",
            lua.create_function(move |_, _self: Value| {
                let mut g = lock_state(&st)?;
                g.paused = !g.paused;
                Ok(())
            })?,
        )?;
    }

    // Persistence (strictly in-memory PersistentStore).
    {
        let ps = store.clone();
        the_sim.set(
            "GetPersistentString",
            lua.create_function(move |_, (_self, name, cb): (Value, String, Option<Function>)| {
                let found = ps.get(&name);
                if let Some(callback) = cb {
                    match found {
                        Some(data) => callback.call::<()>((true, data))?,
                        None => callback.call::<()>((false, Value::Nil))?,
                    }
                }
                Ok(())
            })?,
        )?;
    }
    {
        let ps = store.clone();
        the_sim.set(
            "SetPersistentString",
            lua.create_function(
                move |_, (_self, name, data, encode, cb): (Value, String, String, Option<bool>, Option<Function>)| {
                    ps.set(&name, data, encode.unwrap_or(false));
                    if let Some(callback) = cb {
                        callback.call::<()>(())?;
                    }
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let ps = store.clone();
        the_sim.set(
            "CheckPersistentStringExists",
            lua.create_function(move |_, (_self, name, cb): (Value, String, Option<Function>)| {
                let exists = ps.exists(&name);
                if let Some(callback) = cb {
                    callback.call::<()>(exists)?;
                }
                Ok(exists)
            })?,
        )?;
    }
    {
        let ps = store.clone();
        the_sim.set(
            "ErasePersistentString",
            lua.create_function(move |_, (_self, name, cb): (Value, String, Option<Function>)| {
                ps.erase(&name);
                if let Some(callback) = cb {
                    callback.call::<()>(())?;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let ps = store.clone();
        the_sim.set(
            "GetPersistentStringInClusterSlot",
            lua.create_function(
                move |_, (_self, slot, shard, name, cb): (Value, i64, String, String, Option<Function>)| {
                    let found = ps.get_in_cluster_slot(slot, &shard, &name);
                    if let Some(callback) = cb {
                        match found {
                            Some(data) => callback.call::<()>((true, data))?,
                            None => callback.call::<()>((false, Value::Nil))?,
                        }
                    }
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let ps = store.clone();
        the_sim.set(
            "SetPersistentStringInClusterSlot",
            lua.create_function(
                move |_, (_self, slot, shard, name, data, encode, cb): (Value, i64, String, String, String, Option<bool>, Option<Function>)| {
                    ps.set_in_cluster_slot(slot, &shard, &name, data, encode.unwrap_or(false));
                    if let Some(callback) = cb {
                        callback.call::<()>(())?;
                    }
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let ps = store.clone();
        the_sim.set(
            "GetSaveFiles",
            lua.create_function(
                move |lua, (_self, pattern, cb): (Value, Option<String>, Option<Function>)| {
                    let files = ps.list_files(pattern.as_deref());
                    let tbl = lua.create_table_with_capacity(files.len(), 0)?;
                    for (i, f) in files.iter().enumerate() {
                        tbl.raw_set((i + 1) as i64, f.as_str())?;
                    }
                    if let Some(callback) = cb {
                        callback.call::<()>(tbl.clone())?;
                    }
                    Ok(tbl)
                },
            )?,
        )?;
    }
    the_sim.set(
        "EnsureShardIndexPathExists",
        lua.create_function(|_, _args: MultiValue| Ok(true))?,
    )?;
    the_sim.set(
        "CopyLegacySessionToSlot",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;
    the_sim.set(
        "GetNextCloudSaveSlot",
        lua.create_function(|_, _args: MultiValue| Ok(1i64))?,
    )?;

    // Prefabs & boot checks.
    {
        let st = Arc::clone(&state);
        the_sim.set(
            "RegisterPrefab",
            lua.create_function(move |_, (_self, name, _assets, _deps): (Value, String, Option<Value>, Option<Value>)| {
                lock_state(&st)?.registered_prefabs.push(name);
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_sim.set(
            "LoadPrefabs",
            lua.create_function(move |_, (_self, list): (Value, Option<Table>)| {
                if let Some(tbl) = list {
                    let len = tbl.raw_len();
                    if len > MAX_LUA_SEQ_LEN {
                        return Err(mlua::Error::RuntimeError(format!(
                            "TheSim:LoadPrefabs sequence length {len} exceeds cap {MAX_LUA_SEQ_LEN}"
                        )));
                    }
                    let mut prefabs = Vec::with_capacity(len.min(4096));
                    for i in 1..=len {
                        let item: Value = tbl.raw_get(i as i64)?;
                        match item {
                            Value::Nil => break,
                            Value::String(s) => prefabs.push(s.to_str()?.to_string()),
                            _ => {}
                        }
                    }
                    lock_state(&st)?.loaded_prefabs.extend(prefabs);
                }
                Ok(())
            })?,
        )?;
    }
    the_sim.set(
        "UnloadPrefabs",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;
    the_sim.set(
        "UnregisterPrefabs",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;
    the_sim.set(
        "UnregisterAllPrefabs",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;
    the_sim.set(
        "UnloadAllPrefabs",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;

    // World/entity queries (upgraded to EntityStore in Track B Part 2).
    the_sim.set(
        "FindEntities",
        lua.create_function(|lua, _args: MultiValue| lua.create_table())?,
    )?;
    the_sim.set(
        "GetLightAtPoint",
        lua.create_function(|_, _args: MultiValue| Ok(1.0_f64))?,
    )?;
    {
        let st = Arc::clone(&state);
        the_sim.set(
            "SetActiveAreaCenterpoint",
            lua.create_function(move |_, (_self, x, y, z): (Value, Option<f32>, Option<f32>, Option<f32>)| {
                lock_state(&st)?.active_area_center =
                    [x.unwrap_or(0.0), y.unwrap_or(0.0), z.unwrap_or(0.0)];
                Ok(())
            })?,
        )?;
    }

    // Filesystem / OS checks.
    for true_fn in [
        "CanWriteConfigurationDirectory",
        "CanReadConfigurationDirectory",
        "HasValidLogFile",
        "HasEnoughFreeDiskSpace",
        "CanDownloadWorkshopMods",
    ] {
        the_sim.set(true_fn, lua.create_function(|_, _args: MultiValue| Ok(true))?)?;
    }
    for false_fn in [
        "ShouldInitDebugger",
        "FeedbackEnabled",
        "IsSteamChinaClient",
        "ShouldWarnModsLoaded",
        "AtlasContains",
        "WorldPointInPoly",
    ] {
        the_sim.set(
            false_fn,
            lua.create_function(|_, _args: MultiValue| Ok(false))?,
        )?;
    }
    the_sim.set(
        "GetNumLaunches",
        lua.create_function(|_, _args: MultiValue| Ok(1i64))?,
    )?;
    the_sim.set(
        "GetFileModificationTime",
        lua.create_function(|_, _args: MultiValue| Ok(0i64))?,
    )?;
    the_sim.set(
        "GetUsersName",
        lua.create_function(|_, _args: MultiValue| Ok("Dedicated"))?,
    )?;
    the_sim.set(
        "GetModDirectoryNames",
        lua.create_function(|lua, _args: MultiValue| lua.create_table())?,
    )?;
    the_sim.set(
        "ApplyLocalWordFilter",
        lua.create_function(|_, (_self, s): (Value, String)| Ok(s))?,
    )?;
    the_sim.set(
        "VerifyFileExistsAsync",
        lua.create_function(|_, (_self, _file, cb): (Value, String, Option<Function>)| {
            if let Some(callback) = cb {
                callback.call::<()>(false)?;
            }
            Ok(())
        })?,
    )?;
    the_sim.set(
        "StartFileExistsAsync",
        lua.create_function(|_, (_self, _file, cb): (Value, String, Option<Function>)| {
            if let Some(callback) = cb {
                callback.call::<()>(false)?;
            }
            Ok(())
        })?,
    )?;

    // Zero-cost headless no-ops.
    for noop in [
        "ProfilerPush",
        "ProfilerPop",
        "ClearFileSystemAliases",
        "OnAssetPathResolve",
        "AddBatchVerifyFileExists",
        "UpdateRenderExtents",
        "ReskinEntity",
        "ValidateLineNumber",
        "SendHardwareStats",
        "SetInstanceParameters",
        "Reset",
        "ResetError",
        "Quit",
        "LuaPrint",
        "SetMemoryTracking",
        "DumpMemoryStats",
        "SetReverbPreset",
        "SetNetbookMode",
        "LoadFont",
        "SetupFontFallbacks",
        "AdjustFontAdvance",
        "UnloadFont",
        "SetMemInfoTrackingInterval",
        "SetRenderPassDefaultEffect",
        "SetErosionTexture",
        "SetHoloTexture",
        "RenderOneFrame",
        "SendJSMessage",
    ] {
        the_sim.set(noop, lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    }

    the_sim.set(
        "ForceAbort",
        lua.create_function(|_, _self: Value| -> mlua::Result<()> {
            Err(mlua::Error::RuntimeError(
                "TheSim:ForceAbort called".to_string(),
            ))
        })?,
    )?;

    lua.globals().set("TheSim", the_sim)?;
    Ok(())
}

fn install_the_net(lua: &Lua, state: Arc<Mutex<ServerRuntimeState>>) -> mlua::Result<()> {
    let the_net = lua.create_table()?;

    for true_fn in ["IsDedicated", "GetIsServer", "GetIsHosting", "GetServerIsDedicated", "TryDefaultEncodeUserPath"] {
        the_net.set(true_fn, lua.create_function(|_, _args: MultiValue| Ok(true))?)?;
    }
    for false_fn in [
        "GetIsClient",
        "GetServerIsClientHosted",
        "IsDedicatedOfflineCluster",
        "GetServerModsEnabled",
        "IsNetOverlayEnabled",
        "GetDefaultVoteEnabled",
    ] {
        the_net.set(
            false_fn,
            lua.create_function(|_, _args: MultiValue| Ok(false))?,
        )?;
    }

    {
        let st = Arc::clone(&state);
        the_net.set(
            "GetIsMasterSimulation",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.is_master()))?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "GetServerGameMode",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.game_mode.clone()))?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "SetDefaultGameMode",
            lua.create_function(move |_, (_self, mode): (Value, String)| {
                lock_state(&st)?.game_mode = mode;
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "SetServerPlaystyle",
            lua.create_function(move |_, (_self, style): (Value, String)| {
                lock_state(&st)?.playstyle = style;
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "SetSeason",
            lua.create_function(move |_, (_self, season): (Value, String)| {
                lock_state(&st)?.season = season;
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "SetGameData",
            lua.create_function(move |_, (_self, data): (Value, String)| {
                lock_state(&st)?.game_data = data;
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "GetSessionIdentifier",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.session_id.clone()))?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "BeginSession",
            lua.create_function(move |_, (_self, sid): (Value, String)| {
                lock_state(&st)?.session_id = sid;
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "IsServerPaused",
            lua.create_function(move |_, (_self, check_sim): (Value, Option<bool>)| {
                let g = lock_state(&st)?;
                Ok(if check_sim.unwrap_or(false) {
                    g.paused
                } else {
                    g.paused || g.autopaused
                })
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "SetServerPaused",
            lua.create_function(move |_, (_self, p): (Value, bool)| {
                lock_state(&st)?.paused = p;
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "SetAutopaused",
            lua.create_function(move |_, (_self, p): (Value, bool)| {
                lock_state(&st)?.autopaused = p;
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "StartWorldSave",
            lua.create_function(move |_, _self: Value| {
                lock_state(&st)?.saving = true;
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "EndWorldSave",
            lua.create_function(move |_, _self: Value| {
                lock_state(&st)?.saving = false;
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "IncrementSnapshot",
            lua.create_function(move |_, _self: Value| {
                let mut g = lock_state(&st)?;
                g.snapshot = g.snapshot.saturating_add(1);
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "Announce",
            lua.create_function(move |_, (_self, msg): (Value, String)| {
                lock_state(&st)?.announcements.push(msg);
                Ok(())
            })?,
        )?;
    }

    // Session file path helpers.
    {
        let st = Arc::clone(&state);
        the_net.set(
            "GetWorldSessionFile",
            lua.create_function(move |_, (_self, sid): (Value, Option<String>)| {
                let g = lock_state(&st)?;
                let id = sid.unwrap_or_else(|| g.session_id.clone());
                Ok(format!("session/{id}/{:010}", g.snapshot))
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "GetWorldSessionFileInClusterSlot",
            lua.create_function(move |_, (_self, slot, shard, sid): (Value, i64, String, Option<String>)| {
                let g = lock_state(&st)?;
                let id = sid.unwrap_or_else(|| g.session_id.clone());
                Ok(format!("cluster_{slot}/{shard}/session/{id}/{:010}", g.snapshot))
            })?,
        )?;
    }
    the_net.set(
        "GetUserSessionFile",
        lua.create_function(|_, (_self, sid, uid): (Value, String, String)| {
            Ok(format!("session/{sid}/{uid}"))
        })?,
    )?;
    the_net.set(
        "GetUserSessionFileInClusterSlot",
        lua.create_function(|_, (_self, slot, shard, sid, uid): (Value, i64, String, String, String)| {
            Ok(format!("cluster_{slot}/{shard}/session/{sid}/{uid}"))
        })?,
    )?;
    the_net.set(
        "GetPlayerSaveLocationInClusterSlot",
        lua.create_function(|_, (_self, slot, shard, uid): (Value, i64, String, String)| {
            Ok(format!("cluster_{slot}/{shard}/players/{uid}"))
        })?,
    )?;
    the_net.set(
        "GetLocalClientUserSessionFile",
        lua.create_function(|_, _args: MultiValue| Ok(""))?,
    )?;
    the_net.set(
        "GetUserID",
        lua.create_function(|_, _args: MultiValue| Ok(""))?,
    )?;
    the_net.set(
        "GetLocalUserName",
        lua.create_function(|_, _args: MultiValue| Ok("Dedicated"))?,
    )?;
    the_net.set(
        "GetClientTableForUser",
        lua.create_function(|_, _args: MultiValue| Ok(Value::Nil))?,
    )?;
    the_net.set(
        "GetServerModNames",
        lua.create_function(|lua, _args: MultiValue| lua.create_table())?,
    )?;

    for noop in [
        "BeginServerModSetup",
        "DownloadServerMods",
        "ServerModSetup",
        "ServerModCollectionSetup",
        "TruncateSnapshots",
        "NotifyLoadingState",
        "DoneLoadingMap",
        "SetQuietBackendErrorsReason",
        "DeserializeUserSession",
        "DeserializeUserSessionInClusterSlot",
        "DeleteSession",
        "DeleteUserSession",
        "DeleteCluster",
        "CleanupSessionCache",
        "SendRPCToServer",
        "SendRPCToClient",
        "SendRPCToShard",
        "CallRPC",
        "CallClientRPC",
        "CallShardRPC",
        "SendModRPCToServer",
        "SendModRPCToClient",
        "SendModRPCToShard",
        "Disconnect",
        "JoinServerResponse",
        "StartClient",
        "SendWorldRollbackRequestToServer",
        "SendSpawnRequestToServer",
        "SendResumeRequestToServer",
    ] {
        the_net.set(noop, lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    }

    lua.globals().set("TheNet", the_net)?;
    Ok(())
}

/// Install all 7 `TheShard` methods (`docs/M2_SERVER_CONTRACT.md` §4.3).
fn install_the_shard(lua: &Lua, state: Arc<Mutex<ServerRuntimeState>>) -> mlua::Result<()> {
    let the_shard = lua.create_table()?;
    {
        let st = Arc::clone(&state);
        the_shard.set(
            "GetShardId",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.shard_id.clone()))?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_shard.set(
            "IsMaster",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.is_master()))?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_shard.set(
            "IsSecondary",
            lua.create_function(move |_, _self: Value| Ok(!lock_state(&st)?.is_master()))?,
        )?;
    }
    the_shard.set(
        "IsMigrating",
        lua.create_function(|_, _self: Value| Ok(false))?,
    )?;
    {
        let st = Arc::clone(&state);
        the_shard.set(
            "SetSecondaryLoading",
            lua.create_function(move |_, (_self, loading): (Value, bool)| {
                lock_state(&st)?.secondary_loading = loading;
                Ok(())
            })?,
        )?;
    }
    the_shard.set(
        "GetSecondaryShardPlayerCounts",
        lua.create_function(|lua, _self: Value| lua.create_table())?,
    )?;
    {
        let st = Arc::clone(&state);
        the_shard.set(
            "StartMigration",
            lua.create_function(move |_, (_self, guid, target_id): (Value, u32, String)| {
                lock_state(&st)?.pending_migrations.push((guid, target_id));
                Ok(())
            })?,
        )?;
    }
    lua.globals().set("TheShard", the_shard)?;
    Ok(())
}

/// Install all 20 `TheSystemService` methods (`docs/M2_SERVER_CONTRACT.md` §4.4).
fn install_the_system_service(
    lua: &Lua,
    state: Arc<Mutex<ServerRuntimeState>>,
) -> mlua::Result<()> {
    let svc = lua.create_table()?;
    {
        let st = Arc::clone(&state);
        svc.set(
            "SetStalling",
            lua.create_function(move |_, (_self, s): (Value, bool)| {
                lock_state(&st)?.stalling = s;
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        svc.set(
            "EnableStorage",
            lua.create_function(move |_, (_self, e): (Value, bool)| {
                lock_state(&st)?.storage_enabled = e;
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        svc.set(
            "IsStorageEnabled",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.storage_enabled))?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        svc.set(
            "EnableAutosave",
            lua.create_function(move |_, (_self, e): (Value, bool)| {
                lock_state(&st)?.autosave_enabled = e;
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        svc.set(
            "IsAutosaveEnabled",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.autosave_enabled))?,
        )?;
    }
    svc.set(
        "IsStorageAvailable",
        lua.create_function(|_, _self: Value| Ok(true))?,
    )?;
    svc.set(
        "GetLanguage",
        lua.create_function(|_, _self: Value| Ok("en"))?,
    )?;
    svc.set(
        "GetLastOperation",
        lua.create_function(|_, _self: Value| Ok(0i64))?,
    )?;
    for false_fn in [
        "IsDisplaySafeAreaAdjusted",
        "IsBugReportRunning",
        "DidBugReportSucceed",
    ] {
        svc.set(
            false_fn,
            lua.create_function(|_, _args: MultiValue| Ok(false))?,
        )?;
    }
    svc.set(
        "GetBugReportUserCode",
        lua.create_function(|_, _self: Value| Ok(""))?,
    )?;
    for noop in [
        "StopDedicatedServers",
        "StartDedicatedServers",
        "ClearLastOperation",
        "RetryOperation",
        "PrepareStorage",
        "OverwriteStorage",
        "AdjustDisplaySafeArea",
        "GotoSkinDLCStorePage",
    ] {
        svc.set(noop, lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    }
    lua.globals().set("TheSystemService", svc)?;
    Ok(())
}

fn install_the_inventory(lua: &Lua) -> mlua::Result<()> {
    let inv = lua.create_table()?;
    for false_fn in [
        "CheckOwnership",
        "CheckClientOwnership",
        "HasSupportForOfflineSkins",
    ] {
        inv.set(
            false_fn,
            lua.create_function(|_, _args: MultiValue| Ok(false))?,
        )?;
    }
    inv.set(
        "CheckOwnershipGetLatest",
        lua.create_function(|_, _args: MultiValue| Ok((false, 0i64)))?,
    )?;
    inv.set(
        "SetGenericKVValue",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;
    lua.globals().set("TheInventory", inv)?;
    Ok(())
}

fn install_the_input_proxy(lua: &Lua) -> mlua::Result<()> {
    let ip = lua.create_table()?;
    ip.set(
        "GetInputDeviceCount",
        lua.create_function(|_, _self: Value| Ok(0i64))?,
    )?;
    for false_fn in [
        "IsInputDeviceEnabled",
        "IsInputDeviceConnected",
        "IsAnyControllerConnected",
        "HasChanged",
    ] {
        ip.set(
            false_fn,
            lua.create_function(|_, _args: MultiValue| Ok(false))?,
        )?;
    }
    for noop in ["EnableInputDevice", "SaveControls", "LoadControls"] {
        ip.set(noop, lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    }
    lua.globals().set("TheInputProxy", ip)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config(shard_kind: ShardKind) -> DedicatedServerConfig {
        DedicatedServerConfig {
            shard_kind,
            shard_id: if shard_kind == ShardKind::Master {
                "1".into()
            } else {
                "2".into()
            },
            session_id: "TEST_SESSION".into(),
            world_save_lua: "m1_forest.lua".into(),
            world_name: "forest".into(),
            seed: 42,
        }
    }

    #[test]
    fn server_env_singletons_and_shard_roles() {
        let lua = Lua::new();
        let cfg = test_config(ShardKind::Caves);
        let store = PersistentStore::new();
        store.stage_world_lua_string("m1_forest.lua", "TEST_SESSION", "Caves", "return {}");
        let st = Arc::new(Mutex::new(ServerRuntimeState::from_config(&cfg)));
        let nv = Arc::new(Mutex::new(NetVarStore::new()));
        let map = Arc::new(Mutex::new(ServerMap::from_raw(
            4,
            4,
            vec![world_tiles::DIRT; 16],
        )));
        let pf = Arc::new(Mutex::new(Pathfinder::new()));

        install_server_env(&lua, &cfg, store, st, nv, map, pf).unwrap();

        lua.load(
            r#"
            assert(TheNet:IsDedicated() == true)
            assert(TheNet:GetIsServer() == true)
            assert(TheNet:GetIsClient() == false)
            assert(TheNet:GetIsMasterSimulation() == false)
            assert(TheShard:GetShardId() == "2")
            assert(TheShard:IsMaster() == false)
            assert(TheShard:IsSecondary() == true)
            assert(TheShard:IsMigrating() == false)
            TheShard:SetSecondaryLoading(true)
            TheShard:StartMigration(101, "1")
            TheSystemService:SetStalling(true)
            TheSystemService:SetStalling(false)
            assert(TheSystemService:IsStorageAvailable() == true)
            assert(TheInventory:CheckOwnership("any") == false)
            assert(TheInputProxy:GetInputDeviceCount() == 0)

            local got = nil
            TheSim:GetPersistentString("m1_forest.lua", function(ok, data)
                assert(ok == true)
                got = data
            end)
            assert(got == "return {}")

            local w, h = OPENDST_MAP:GetSize()
            assert(w == 4 and h == 4)
            assert(OPENDST_MAP:IsPassableAtPoint(0, 0, 0, false, false) == true)
            assert(OPENDST_PATHFINDER:IsClear(-2, 0, -2, 2, 0, 2) == true)
            local enc = OPENDST_MAP:GetStringEncode()
            assert(#enc > 0)
        "#,
        )
        .exec()
        .unwrap();
    }

    #[test]
    fn map_set_size_bounds_and_force_abort_and_poisoned_lock_errors() {
        let lua = Lua::new();
        let cfg = test_config(ShardKind::Caves);
        let store = PersistentStore::new();
        let st = Arc::new(Mutex::new(ServerRuntimeState::from_config(&cfg)));
        let nv = Arc::new(Mutex::new(NetVarStore::new()));
        let map = Arc::new(Mutex::new(ServerMap::from_raw(
            4,
            4,
            vec![world_tiles::DIRT; 16],
        )));
        let pf = Arc::new(Mutex::new(Pathfinder::new()));

        install_server_env(&lua, &cfg, store, Arc::clone(&st), nv, map, pf).unwrap();

        lua.load(
            r#"
            local ok1 = pcall(function() OPENDST_MAP:SetSize(4294967295, 1) end)
            assert(not ok1, "SetSize(u32::MAX, 1) must fail")
            local ok2 = pcall(function() OPENDST_MAP:SetSize(10000, 10000) end)
            assert(not ok2, "SetSize(10000, 10000) must fail")
            OPENDST_MAP:SetSize(16, 16)
            local w, h = OPENDST_MAP:GetSize()
            assert(w == 16 and h == 16)

            local ok3, err3 = pcall(function() TheSim:ForceAbort() end)
            assert(not ok3 and tostring(err3):find("ForceAbort", 1), "ForceAbort must error")
        "#,
        )
        .exec()
        .unwrap();

        let st_poison = Arc::clone(&st);
        let _ = std::thread::spawn(move || {
            let _guard = st_poison.lock().unwrap();
            panic!("intentional poison for test");
        })
        .join();

        let err = lua
            .load("return TheShard:IsMaster()")
            .eval::<bool>()
            .unwrap_err();
        assert!(
            err.to_string().contains("poisoned"),
            "expected poisoned lock error, got: {err}"
        );
        let err2 = lua
            .load("return TheNet:GetIsMasterSimulation()")
            .eval::<bool>()
            .unwrap_err();
        assert!(err2.to_string().contains("poisoned"));
    }
}
