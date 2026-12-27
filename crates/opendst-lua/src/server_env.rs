//! Headless dedicated server environment, singletons, and `Map`/`Pathfinder`
//! `mlua::UserData` bindings for OpenDST M2 / M4.1 (`docs/M2_SERVER_CONTRACT.md`).
//!
//! Strictly per-world isolated (zero process-global statics).
//! License: LicenseRef-Freeware-Non-Commercial

use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use mlua::{Function, Lua, MultiValue, Table, UserData, UserDataMethods, Value};
use opendst_formats::save::{
    decode_klei_zip_string, decode_vrsn_tiles, encode_klei_zip_string, encode_vrsn_tiles,
};
use opendst_world::map_grid::{PathFlags, PathHandle, PathStatus, Pathfinder, ServerMap};
use opendst_world::netvars::NetVarStore;
use opendst_world::world::ShardKind;
use opendst_world::worldsim::{is_land_tile, is_ocean_tile, world_tiles};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::entity_store::{lock_entities, make_component_instance, EntityStore, SimWorldBridge};
use crate::netvar_bindings::install_netvar_constructors;
use crate::save_loader::PersistentStore;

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

/// Connected player record exposed by `TheNet:GetClientTable()` and `GetClientTableForUser()`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectedClient {
    pub userid: String,
    pub name: String,
    pub prefab: String,
    pub admin: bool,
    pub performance: u32,
    pub colour: [f32; 4],
}

/// Per-VM handle exposing native [`ServerRuntimeState`] for host-side rollback journals.
#[derive(Clone)]
pub(crate) struct NativeSimStateHandle(pub(crate) Arc<Mutex<ServerRuntimeState>>);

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
    pub debug_paused: bool,
    pub autopaused: bool,
    pub saving: bool,
    pub world_resetting: bool,
    pub match_starting: bool,
    pub client_in_world: bool,
    pub allow_new_players: bool,
    pub pvp_enabled: bool,
    pub max_players: u32,
    pub snapshot: u32,
    pub secondary_loading: bool,
    pub stalling: bool,
    pub storage_enabled: bool,
    pub autosave_enabled: bool,
    pub game_mode: String,
    pub playstyle: String,
    pub season: String,
    pub game_data: String,
    pub server_tags: String,
    pub server_description: String,
    pub active_area_center: [f32; 3],
    pub registered_prefabs: Vec<String>,
    pub loaded_prefabs: Vec<String>,
    pub announcements: Vec<String>,
    pub pending_migrations: Vec<(u32, String)>,
    pub connected_clients: Vec<ConnectedClient>,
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
            debug_paused: false,
            autopaused: false,
            saving: false,
            world_resetting: false,
            match_starting: false,
            client_in_world: false,
            allow_new_players: true,
            pvp_enabled: false,
            max_players: 6,
            snapshot: 1,
            secondary_loading: false,
            stalling: false,
            storage_enabled: true,
            autosave_enabled: true,
            game_mode: "survival".to_string(),
            playstyle: "survival".to_string(),
            season: "autumn".to_string(),
            game_data: String::new(),
            server_tags: String::new(),
            server_description: String::new(),
            active_area_center: [0.0, 0.0, 0.0],
            registered_prefabs: Vec::new(),
            loaded_prefabs: Vec::new(),
            announcements: Vec::new(),
            pending_migrations: Vec::new(),
            connected_clients: Vec::new(),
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
/// Maximum Lua sequence length accepted by `TheSim:LoadPrefabs`, tag queries, and `WorldPointInPoly`.
const MAX_LUA_SEQ_LEN: usize = 1_000_000;
/// Maximum inclusive tile range span allowed by `TileGroupManager:SetValidTileRange`.
const MAX_TILE_RANGE_SPAN: i64 = 65_536;
/// Maximum byte capacity allowed in `TheSim`'s `DataDumper` save buffer.
const MAX_SAVE_BUFFER_BYTES: usize = 128 * 1024 * 1024;

fn append_save_chunk(buf: &mut String, chunk: &str, max_bytes: usize) -> mlua::Result<()> {
    let fits = buf
        .len()
        .checked_add(chunk.len())
        .is_some_and(|n| n <= max_bytes);
    if !fits {
        return Err(mlua::Error::RuntimeError(format!(
            "TheSim:AppendSaveString exceeds max buffer size {max_bytes} bytes"
        )));
    }
    buf.push_str(chunk);
    Ok(())
}

fn lock_state(
    state: &Arc<Mutex<ServerRuntimeState>>,
) -> mlua::Result<std::sync::MutexGuard<'_, ServerRuntimeState>> {
    state
        .lock()
        .map_err(|_| mlua::Error::RuntimeError("server state lock poisoned".to_string()))
}

fn parse_tag_list(val: &Value) -> mlua::Result<Vec<String>> {
    match val {
        Value::Nil => Ok(Vec::new()),
        Value::String(s) => Ok(vec![s.to_str()?.to_string()]),
        Value::Table(tbl) => {
            let len = tbl.raw_len();
            if len > MAX_LUA_SEQ_LEN {
                return Err(mlua::Error::RuntimeError(format!(
                    "tag list sequence length {len} exceeds cap {MAX_LUA_SEQ_LEN}"
                )));
            }
            let mut tags = Vec::with_capacity(len.min(64));
            for i in 1..=len {
                let item: Value = tbl.raw_get(i as i64)?;
                match item {
                    Value::Nil => break,
                    Value::String(s) => tags.push(s.to_str()?.to_string()),
                    _ => {}
                }
            }
            Ok(tags)
        }
        _ => Ok(Vec::new()),
    }
}

fn guids_to_ents_table(lua: &Lua, guids: &[u32]) -> mlua::Result<Table> {
    let out = lua.create_table_with_capacity(guids.len(), 0)?;
    let ents_opt = match lua.globals().get::<Value>("Ents")? {
        Value::Table(t) => Some(t),
        _ => None,
    };
    let Some(ents) = ents_opt else {
        return Ok(out);
    };
    let mut idx = 1i64;
    for &guid in guids {
        let inst: Value = ents.raw_get(guid as i64)?;
        if !matches!(inst, Value::Nil) {
            out.raw_set(idx, inst)?;
            idx += 1;
        }
    }
    Ok(out)
}

fn parse_poly_points(tbl: &Table) -> mlua::Result<Vec<(f64, f64)>> {
    let len = tbl.raw_len();
    if len > MAX_LUA_SEQ_LEN {
        return Err(mlua::Error::RuntimeError(format!(
            "TheSim:WorldPointInPoly vertex count {len} exceeds cap {MAX_LUA_SEQ_LEN}"
        )));
    }
    let mut pts = Vec::with_capacity(len.min(256));
    for i in 1..=len {
        let entry: Value = tbl.raw_get(i as i64)?;
        let Value::Table(pt) = entry else {
            if matches!(entry, Value::Nil) {
                break;
            }
            continue;
        };
        let xy = match (pt.raw_get::<Option<f64>>(1)?, pt.raw_get::<Option<f64>>(2)?) {
            (Some(x), Some(y)) => Some((x, y)),
            _ => {
                let x = pt.get::<Option<f64>>("x")?;
                let y = pt.get::<Option<f64>>("y")?.or(pt.get::<Option<f64>>("z")?);
                x.zip(y)
            }
        };
        if let Some((x, y)) = xy {
            if x.is_finite() && y.is_finite() {
                pts.push((x, y));
            }
        }
    }
    Ok(pts)
}

fn point_in_poly_2d(px: f64, pz: f64, poly: &[(f64, f64)]) -> bool {
    if poly.len() < 3 || !px.is_finite() || !pz.is_finite() {
        return false;
    }
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        let intersects = ((yi > pz) != (yj > pz))
            && (px < (xj - xi) * (pz - yi) / (yj - yi) + xi);
        if intersects {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn client_to_lua_table(lua: &Lua, c: &ConnectedClient) -> mlua::Result<Table> {
    let tbl = lua.create_table_with_capacity(0, 12)?;
    tbl.set("userid", c.userid.as_str())?;
    tbl.set("netid", c.userid.as_str())?;
    tbl.set("name", c.name.as_str())?;
    tbl.set("prefab", c.prefab.as_str())?;
    tbl.set("admin", c.admin)?;
    tbl.set("performance", c.performance as i64)?;
    let colour = lua.create_table_with_capacity(4, 0)?;
    colour.raw_set(1i64, c.colour[0] as f64)?;
    colour.raw_set(2i64, c.colour[1] as f64)?;
    colour.raw_set(3i64, c.colour[2] as f64)?;
    colour.raw_set(4i64, c.colour[3] as f64)?;
    tbl.set("colour", colour)?;
    tbl.set("equip", lua.create_table()?)?;
    tbl.set("vanity", lua.create_table()?)?;
    tbl.set("skillselection", lua.create_table()?)?;
    tbl.set("eventlevel", 0i64)?;
    tbl.set("userflags", 0i64)?;
    tbl.set("playerage", 1i64)?;
    tbl.set("muted", false)?;
    tbl.set("friend", false)?;
    Ok(tbl)
}

fn value_to_setting_string(val: Value) -> mlua::Result<Option<String>> {
    match val {
        Value::Nil => Ok(None),
        Value::String(s) => Ok(Some(s.to_str()?.to_string())),
        Value::Integer(n) => Ok(Some(n.to_string())),
        Value::Number(n) => Ok(Some(n.to_string())),
        Value::Boolean(b) => Ok(Some(if b { "true" } else { "false" }.to_string())),
        other => Ok(Some(format!("{other:?}"))),
    }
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
            "SetTileNodeId",
            |_, this, (tx, ty, node_id): (f64, f64, f64)| {
                if !tx.is_finite()
                    || !ty.is_finite()
                    || !node_id.is_finite()
                    || tx < 0.0
                    || ty < 0.0
                    || tx > (i32::MAX as f64)
                    || ty > (i32::MAX as f64)
                    || node_id < 0.0
                    || node_id > (u16::MAX as f64)
                {
                    return Ok(());
                }
                let mut g = this.lock()?;
                let (w, h) = g.get_size();
                let (ux, uy) = (tx.floor() as u32, ty.floor() as u32);
                if ux < w && uy < h {
                    g.set_node_id(ux as i32, uy as i32, node_id.floor() as u16);
                }
                Ok(())
            },
        );

        methods.add_method("GetTileNodeId", |_, this, (tx, ty): (f64, f64)| {
            if !tx.is_finite()
                || !ty.is_finite()
                || tx < 0.0
                || ty < 0.0
                || tx > (u32::MAX as f64)
                || ty > (u32::MAX as f64)
            {
                return Ok(0_i64);
            }
            let g = this.lock()?;
            let (w, h) = g.get_size();
            let (ux, uy) = (tx.floor() as u32, ty.floor() as u32);
            if ux >= w || uy >= h {
                return Ok(0_i64);
            }
            let (cx, cz) = g.tile_to_world_center(ux, uy);
            Ok(g.get_node_id_at_point(cx, 0.0, cz) as i64)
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

/// Backward-compatible M2 entrypoint: creates a fresh [`EntityStore`] and [`SimWorldBridge`]
/// and delegates to [`install_server_env_with_bridge`].
#[allow(clippy::too_many_arguments)]
/// Switches an initialized `Lua` state into client-capable frontend mode (`is_dedicated = false`)
/// or dedicated mode (`is_dedicated = true`), wiring `TheSim:GetEntitiesAtScreenPoint(x, y)` to the
/// live `UiWidgetGraph` hit-tester so unmodified official `scripts/input.lua` processes pointer
/// and HUD entity events identically to a real DST client.
pub fn set_client_frontend_mode(lua: &Lua, is_dedicated: bool) -> mlua::Result<()> {
    let globals = lua.globals();
    if let Ok(the_net) = globals.get::<Table>("TheNet") {
        let dedicated = is_dedicated;
        let client = !is_dedicated;
        the_net.set(
            "IsDedicated",
            lua.create_function(move |_, _args: MultiValue| Ok(dedicated))?,
        )?;
        the_net.set(
            "GetServerIsDedicated",
            lua.create_function(move |_, _args: MultiValue| Ok(dedicated))?,
        )?;
        the_net.set(
            "GetIsClient",
            lua.create_function(move |_, _args: MultiValue| Ok(client))?,
        )?;
    }
    if let Ok(the_sim) = globals.get::<Table>("TheSim") {
        if let Some(handles) = crate::ui_widgets::get_ui_bridge_handles(lua) {
            let g = Arc::clone(&handles.graph);
            the_sim.set(
                "GetEntitiesAtScreenPoint",
                lua.create_function(move |lua, (_self, x, y): (Value, f64, f64)| {
                    let tbl = lua.create_table()?;
                    if !(x.is_finite() && y.is_finite()) {
                        return Ok(tbl);
                    }
                    let (hit, world_hit) = {
                        let graph = g.lock().map_err(|_| {
                            mlua::Error::RuntimeError("UiWidgetGraph mutex poisoned".to_string())
                        })?;
                        let [vp_w, vp_h] = graph.viewport;
                        // DST screen points are bottom-origin Y; UiWidgetGraph hit-test is top-origin Y.
                        let hit = graph.hit_test(vp_w, vp_h, x as f32, vp_h - y as f32);
                        (hit, graph.world_hover_guid)
                    };
                    if let Some(guid) = hit.or(world_hit) {
                        if let Ok(ents) = lua.globals().get::<Table>("Ents") {
                            if let Ok(inst) = ents.get::<Value>(guid as i64) {
                                if !matches!(inst, Value::Nil) {
                                    tbl.raw_set(1, inst)?;
                                }
                            }
                        }
                    }
                    Ok(tbl)
                })?,
            )?;
            let g_proj = Arc::clone(&handles.graph);
            the_sim.set(
                "ProjectScreenPos",
                lua.create_function(move |_, (_self, _x, _y, height): (Value, Option<f64>, Option<f64>, Option<f64>)| {
                    let pos = g_proj
                        .lock()
                        .map_err(|_| {
                            mlua::Error::RuntimeError("UiWidgetGraph mutex poisoned".to_string())
                        })?
                        .world_mouse_pos;
                    let y_out = height.unwrap_or(pos[1] as f64);
                    Ok((pos[0] as f64, y_out, pos[2] as f64))
                })?,
            )?;
            let g_dc = Arc::clone(&handles.graph);
            the_sim.set(
                "GetDigitalControl",
                lua.create_function(move |_, (_self, ctrl): (Value, i32)| {
                    let graph = g_dc.lock().map_err(|_| {
                        mlua::Error::RuntimeError("UiWidgetGraph mutex poisoned".to_string())
                    })?;
                    Ok(graph.controls_down.get(&ctrl).copied().unwrap_or(0.0) > 0.5)
                })?,
            )?;
            let g_ac = Arc::clone(&handles.graph);
            the_sim.set(
                "GetAnalogControl",
                lua.create_function(move |_, (_self, ctrl): (Value, i32)| {
                    let graph = g_ac.lock().map_err(|_| {
                        mlua::Error::RuntimeError("UiWidgetGraph mutex poisoned".to_string())
                    })?;
                    Ok(graph.controls_down.get(&ctrl).copied().unwrap_or(0.0) as f64)
                })?,
            )?;
            let g_kd = Arc::clone(&handles.graph);
            the_sim.set(
                "IsKeyDown",
                lua.create_function(move |_, (_self, key): (Value, i32)| {
                    let graph = g_kd.lock().map_err(|_| {
                        mlua::Error::RuntimeError("UiWidgetGraph mutex poisoned".to_string())
                    })?;
                    Ok(graph.keys_down.contains(&key))
                })?,
            )?;
            let g_mb = Arc::clone(&handles.graph);
            the_sim.set(
                "GetMouseButtonState",
                lua.create_function(move |_, (_self, btn): (Value, i32)| {
                    let graph = g_mb.lock().map_err(|_| {
                        mlua::Error::RuntimeError("UiWidgetGraph mutex poisoned".to_string())
                    })?;
                    Ok(graph.mouse_buttons_down.contains(&btn))
                })?,
            )?;
            let g_sz = Arc::clone(&handles.graph);
            the_sim.set(
                "GetScreenSize",
                lua.create_function(move |_, _self: Value| {
                    let [vw, vh] = g_sz
                        .lock()
                        .map_err(|_| {
                            mlua::Error::RuntimeError("UiWidgetGraph mutex poisoned".to_string())
                        })?
                        .viewport;
                    Ok((vw as f64, vh as f64))
                })?,
            )?;
            let g_pos = Arc::clone(&handles.graph);
            the_sim.set(
                "GetPosition",
                lua.create_function(move |_, _self: Value| {
                    let graph = g_pos.lock().map_err(|_| {
                        mlua::Error::RuntimeError("UiWidgetGraph mutex poisoned".to_string())
                    })?;
                    let [mx, my] = graph.mouse_pos;
                    let [_vw, vh] = graph.viewport;
                    // DST screen coordinates use bottom-left origin (matching GetEntitiesAtScreenPoint).
                    Ok((mx as f64, (vh - my) as f64))
                })?,
            )?;
            if let Ok(the_input) = globals.get::<Table>("TheInput") {
                the_input.set("mouse_enabled", !is_dedicated)?;
                let g_ip = Arc::clone(&handles.graph);
                the_input.set(
                    "GetScreenPosition",
                    lua.create_function(move |lua, _self: Value| {
                        let (mx, dst_y) = {
                            let graph = g_ip.lock().map_err(|_| {
                                mlua::Error::RuntimeError("UiWidgetGraph mutex poisoned".to_string())
                            })?;
                            let [mx, my] = graph.mouse_pos;
                            let [_vw, vh] = graph.viewport;
                            (mx as f64, (vh - my) as f64)
                        };
                        match lua.globals().get::<Value>("Vector3") {
                            Ok(Value::Function(vec3)) => {
                                return vec3.call::<Value>((mx, dst_y, 0.0_f64));
                            }
                            Ok(Value::Table(vec3_cls)) => {
                                // DST's Vector3 is a Class table with a __call metamethod.
                                return mlua::ObjectLike::call::<Value>(&vec3_cls, (mx, dst_y, 0.0_f64));
                            }
                            _ => {}
                        }
                        let t = lua.create_table()?;
                        t.set("x", mx)?;
                        t.set("y", dst_y)?;
                        t.set("z", 0.0_f64)?;
                        Ok(Value::Table(t))
                    })?,
                )?;
            }
        }
    }
    Ok(())
}

pub fn install_server_env(
    lua: &Lua,
    config: &DedicatedServerConfig,
    persistent_store: PersistentStore,
    state: Arc<Mutex<ServerRuntimeState>>,
    netvars: Arc<Mutex<NetVarStore>>,
    map: Arc<Mutex<ServerMap>>,
    pathfinder: Arc<Mutex<Pathfinder>>,
) -> mlua::Result<()> {
    let entities = Arc::new(Mutex::new(EntityStore::new()));
    let bridge = SimWorldBridge::new(entities, map, pathfinder, netvars, state, persistent_store);
    install_server_env_with_bridge(lua, config, &bridge)
}

/// Install the complete M4.1 headless dedicated server environment and all global
/// singletons backed by the shared per-world [`SimWorldBridge`].
pub fn install_server_env_with_bridge(
    lua: &Lua,
    config: &DedicatedServerConfig,
    bridge: &SimWorldBridge,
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
    globals.set("APP_ARCHITECTURE", "x64")?;
    globals.set("APP_OS_ARCHITECTURE", "x64")?;
    globals.set("PRINT_TEXTURE_INFO", false)?;
    globals.set("IS_DEV_BUILD", false)?;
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

    // Writable metatable `__index` populated by `scripts/tilegroups.lua`,
    // backed by per-world Rust tile-group state.
    install_full_tile_group_manager(lua)?;

    // Install all 15 native net_* global constructors.
    install_netvar_constructors(lua, Arc::clone(&bridge.netvars))?;

    // Expose typed Map / Pathfinder helpers for runtime inspection or native wiring.
    globals.set("OPENDST_MAP", MapHandle::new(Arc::clone(&bridge.map)))?;
    globals.set(
        "OPENDST_PATHFINDER",
        PathfinderHandle::new(Arc::clone(&bridge.pathfinder), Arc::clone(&bridge.map)),
    )?;

    lua.set_app_data(NativeSimStateHandle(Arc::clone(&bridge.state)));
    install_the_sim(
        lua,
        bridge.persistent_store.clone(),
        Arc::clone(&bridge.state),
        Arc::clone(&bridge.entities),
    )?;
    install_the_net(
        lua,
        Arc::clone(&bridge.state),
        bridge.persistent_store.clone(),
        config.world_save_lua.clone(),
    )?;
    install_the_shard(lua, Arc::clone(&bridge.state))?;
    install_the_system_service(lua, Arc::clone(&bridge.state))?;
    install_the_inventory(lua)?;
    install_the_items(lua)?;
    install_the_input_proxy(lua)?;

    let the_game_service = lua.create_table()?;
    let gs_noop = lua.create_function(|_, _args: MultiValue| Ok(()))?;
    the_game_service.set("RegisterAchievement", gs_noop.clone())?;
    the_game_service.set("AwardAchievement", gs_noop.clone())?;
    the_game_service.set("NotifyPresence", gs_noop.clone())?;
    the_game_service.set("NotifyProgress", gs_noop.clone())?;
    globals.set("TheGameService", the_game_service)?;

    let the_haptics = lua.create_table()?;
    the_haptics.set("EnableVibration", gs_noop.clone())?;
    the_haptics.set("PauseEffects", gs_noop.clone())?;
    the_haptics.set("RegisterEffect", gs_noop.clone())?;
    the_haptics.set("UpdateDevice", gs_noop)?;
    globals.set("TheHaptics", the_haptics)?;

    // Safe headless configuration and debug imgui globals.
    let the_config = lua.create_table()?;
    the_config.set("IsEnabled", lua.create_function(|_, _args: MultiValue| Ok(false))?)?;
    the_config.set("GetValue", lua.create_function(|_, _args: MultiValue| Ok(Value::Nil))?)?;
    globals.set("TheConfig", the_config)?;

    let raw_imgui = lua.create_table()?;
    let raw_imgui_mt = lua.create_table()?;
    let imgui_noop = lua.create_function(|_, _args: MultiValue| Ok(Value::Nil))?;
    raw_imgui_mt.set(
        "__index",
        lua.create_function(move |_, _args: MultiValue| Ok(imgui_noop.clone()))?,
    )?;
    raw_imgui.set_metatable(Some(raw_imgui_mt));
    globals.set("TheRawImgui", raw_imgui)?;

    Ok(())
}

fn install_full_tile_group_manager(lua: &Lua) -> mlua::Result<()> {
    use std::collections::{HashMap, HashSet};

    #[derive(Default)]
    struct TileGroupRegistry {
        next_id: i64,
        groups: HashMap<i64, HashSet<i64>>,
        land_group: Option<i64>,
        ocean_group: Option<i64>,
        transparent_ocean_group: Option<i64>,
        impassable_group: Option<i64>,
        invalid_group: Option<i64>,
        noise_group: Option<i64>,
        invalid_tile: Option<i64>,
        default_impassable_tile: Option<i64>,
        fake_ground_tile: Option<i64>,
        invisible_tile: Option<i64>,
    }

    let reg = Arc::new(Mutex::new(TileGroupRegistry {
        next_id: 1,
        ..TileGroupRegistry::default()
    }));
    let globals = lua.globals();
    let tgm = lua.create_table()?;
    let mt = lua.create_table()?;
    let idx = lua.create_table()?;

    {
        let r = Arc::clone(&reg);
        idx.set(
            "AddTileGroup",
            lua.create_function(move |_, (_self, parent): (Value, Option<i64>)| {
                let mut g = r
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("TileGroupRegistry poisoned".into()))?;
                let id = g.next_id;
                g.next_id += 1;
                let base = parent
                    .and_then(|pid| g.groups.get(&pid).cloned())
                    .unwrap_or_default();
                g.groups.insert(id, base);
                Ok(id)
            })?,
        )?;
    }
    {
        let r = Arc::clone(&reg);
        idx.set(
            "SetValidTileRange",
            lua.create_function(move |_, (_self, gid, lo, hi): (Value, i64, i64, i64)| {
                let span = hi.checked_sub(lo).ok_or_else(|| {
                    mlua::Error::RuntimeError(format!(
                        "TileGroupManager:SetValidTileRange({gid}, {lo}, {hi}) overflows i64"
                    ))
                })?;
                if span < 0 {
                    return Err(mlua::Error::RuntimeError(format!(
                        "TileGroupManager:SetValidTileRange({gid}, {lo}, {hi}) requires hi >= lo"
                    )));
                }
                if span >= MAX_TILE_RANGE_SPAN {
                    return Err(mlua::Error::RuntimeError(format!(
                        "TileGroupManager:SetValidTileRange({gid}, {lo}, {hi}) span exceeds cap {MAX_TILE_RANGE_SPAN}"
                    )));
                }
                let mut g = r
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("TileGroupRegistry poisoned".into()))?;
                let set = g.groups.entry(gid).or_default();
                for tile in lo..=hi {
                    set.insert(tile);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let r = Arc::clone(&reg);
        idx.set(
            "AddValidTile",
            lua.create_function(move |_, (_self, gid, tile): (Value, i64, i64)| {
                let mut g = r
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("TileGroupRegistry poisoned".into()))?;
                g.groups.entry(gid).or_default().insert(tile);
                Ok(())
            })?,
        )?;
    }
    {
        let r = Arc::clone(&reg);
        idx.set(
            "AddInvalidTile",
            lua.create_function(move |_, (_self, gid, tile): (Value, i64, i64)| {
                let mut g = r
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("TileGroupRegistry poisoned".into()))?;
                if let Some(set) = g.groups.get_mut(&gid) {
                    set.remove(&tile);
                }
                Ok(())
            })?,
        )?;
    }
    macro_rules! set_group_slot {
        ($name:literal, $field:ident) => {{
            let r = Arc::clone(&reg);
            idx.set(
                $name,
                lua.create_function(move |_, (_self, gid): (Value, i64)| {
                    let mut g = r.lock().map_err(|_| {
                        mlua::Error::RuntimeError("TileGroupRegistry poisoned".into())
                    })?;
                    g.$field = Some(gid);
                    Ok(())
                })?,
            )?;
        }};
    }
    set_group_slot!("SetIsLandTileGroup", land_group);
    set_group_slot!("SetIsOceanTileGroup", ocean_group);
    set_group_slot!("SetIsTransparentOceanTileGroup", transparent_ocean_group);
    set_group_slot!("SetIsImpassableTileGroup", impassable_group);
    set_group_slot!("SetIsInvalidTileGroup", invalid_group);
    set_group_slot!("SetIsNoiseTileGroup", noise_group);
    set_group_slot!("SetInvalidTile", invalid_tile);
    set_group_slot!("SetDefaultImpassableTile", default_impassable_tile);
    set_group_slot!("SetFakeGroundTile", fake_ground_tile);
    set_group_slot!("SetInvisibleTile", invisible_tile);
    idx.set(
        "SetNoGroundOverlays",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;
    // Preserve writable `TileGroupManager__index` semantics so `scripts/tilegroups.lua`
    // can define/override `IsLandTile`, `IsOceanTile`, etc. directly on `mt.__index`.
    macro_rules! is_in_group {
        ($name:literal, $field:ident) => {{
            let r = Arc::clone(&reg);
            idx.set(
                $name,
                lua.create_function(move |_, (_self, tile): (Value, i64)| {
                    let g = r.lock().map_err(|_| {
                        mlua::Error::RuntimeError("TileGroupRegistry poisoned".into())
                    })?;
                    Ok(g.$field
                        .and_then(|gid| g.groups.get(&gid))
                        .is_some_and(|s| s.contains(&tile)))
                })?,
            )?;
        }};
    }
    is_in_group!("IsLandTile", land_group);
    is_in_group!("IsOceanTile", ocean_group);
    is_in_group!("IsImpassableTile", impassable_group);
    is_in_group!("IsInvalidTile", invalid_group);
    is_in_group!("IsNoiseTile", noise_group);
    idx.set(
        "IsTemporaryTile",
        lua.create_function(|_, _args: MultiValue| Ok(false))?,
    )?;
    idx.set(
        "IsShallowOceanTile",
        lua.create_function(|_, _args: MultiValue| Ok(false))?,
    )?;

    mt.set("__index", idx)?;
    tgm.set_metatable(Some(mt));
    globals.set("TileGroupManager", tgm)?;
    if let Ok(Value::Table(package)) = globals.get::<Value>("package") {
        if let Ok(Value::Table(loaded)) = package.get::<Value>("loaded") {
            let _ = loaded.set("tilegroups", Value::Nil);
        }
    }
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
    entities: Arc<Mutex<EntityStore>>,
) -> mlua::Result<()> {
    let the_sim = lua.create_table()?;
    let noop = lua.create_function(|_, _args: MultiValue| Ok(()))?;
    let ret_true = lua.create_function(|_, _args: MultiValue| Ok(true))?;
    let ret_false = lua.create_function(|_, _args: MultiValue| Ok(false))?;
    let ret_zero = lua.create_function(|_, _args: MultiValue| Ok(0i64))?;
    let ret_zero_f = lua.create_function(|_, _args: MultiValue| Ok(0.0_f64))?;
    let ret_empty_str = lua.create_function(|_, _args: MultiValue| Ok(""))?;
    let ret_empty_tbl = lua.create_function(|lua, _args: MultiValue| lua.create_table())?;
    let ret_nil = lua.create_function(|_, _args: MultiValue| Ok(Value::Nil))?;
    let passthrough_str = lua.create_function(|_, (_self, s): (Value, Option<mlua::String>)| Ok(s))?;
    let screen_size = lua.create_function(|_, _self: Value| Ok((1280i64, 720i64)))?;

    // Tick, clock & debug pause controls.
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
            "GetStep",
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
            "GetTimeScale",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.time_scale as f64))?,
        )?;
    }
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
    {
        let st = Arc::clone(&state);
        the_sim.set(
            "IsDebugPaused",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.debug_paused))?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_sim.set(
            "ToggleDebugPause",
            lua.create_function(move |_, _self: Value| {
                let mut g = lock_state(&st)?;
                g.debug_paused = !g.debug_paused;
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_sim.set(
            "Step",
            lua.create_function(move |_, _self: Value| {
                let mut g = lock_state(&st)?;
                g.tick = g.tick.saturating_add(1);
                g.time_sec += 1.0_f64 / 30.0_f64;
                Ok(())
            })?,
        )?;
    }

    // Entity creation, prefab spawning, spatial hash queries & lighting.
    {
        let ent = Arc::clone(&entities);
        the_sim.set(
            "CreateEntity",
            lua.create_function(move |lua, _self: Value| {
                let guid = lock_entities(&ent)?
                    .create_entity()
                    .map_err(mlua::Error::RuntimeError)?;
                make_component_instance(lua, "Entity", guid)
            })?,
        )?;
    }
    the_sim.set(
        "SpawnPrefab",
        lua.create_function(
            |lua,
             (_self, name, _skin, _skin_id, _creator, _skin_custom): (
                Value,
                String,
                Option<Value>,
                Option<Value>,
                Option<Value>,
                Option<Value>,
            )| {
                let Value::Function(spawn_fn) =
                    lua.globals().raw_get::<Value>("SpawnPrefabFromSim")?
                else {
                    return Ok(-1i64);
                };
                match spawn_fn.call::<Value>(name)? {
                    Value::Integer(g) => Ok(g),
                    Value::Number(n) if n.is_finite() => Ok(n as i64),
                    _ => Ok(-1i64),
                }
            },
        )?,
    )?;
    {
        let ent = Arc::clone(&entities);
        the_sim.set(
            "FindEntities",
            lua.create_function(
                move |lua,
                      (_self, x, y, z, radius, must_v, cant_v, oneof_v): (
                    Value,
                    Option<f32>,
                    Option<f32>,
                    Option<f32>,
                    Option<f32>,
                    Value,
                    Value,
                    Value,
                )| {
                    let must = parse_tag_list(&must_v)?;
                    let cant = parse_tag_list(&cant_v)?;
                    let oneof = parse_tag_list(&oneof_v)?;
                    let guids = lock_entities(&ent)?.find_entities_3d(
                        x.unwrap_or(0.0),
                        y.unwrap_or(0.0),
                        z.unwrap_or(0.0),
                        radius.unwrap_or(0.0),
                        &must,
                        &cant,
                        &oneof,
                    );
                    guids_to_ents_table(lua, &guids)
                },
            )?,
        )?;
    }
    {
        let ent = Arc::clone(&entities);
        the_sim.set(
            "CountEntities",
            lua.create_function(
                move |_,
                      (_self, x, y, z, radius, must_v, cant_v, oneof_v): (
                    Value,
                    Option<f32>,
                    Option<f32>,
                    Option<f32>,
                    Option<f32>,
                    Value,
                    Value,
                    Value,
                )| {
                    let must = parse_tag_list(&must_v)?;
                    let cant = parse_tag_list(&cant_v)?;
                    let oneof = parse_tag_list(&oneof_v)?;
                    let guids = lock_entities(&ent)?.find_entities_3d(
                        x.unwrap_or(0.0),
                        y.unwrap_or(0.0),
                        z.unwrap_or(0.0),
                        radius.unwrap_or(0.0),
                        &must,
                        &cant,
                        &oneof,
                    );
                    Ok(guids.len() as i64)
                },
            )?,
        )?;
    }
    {
        let ent = Arc::clone(&entities);
        the_sim.set(
            "RegisterFindTags",
            lua.create_function(
                move |_, (_self, must_v, cant_v, oneof_v): (Value, Value, Value, Value)| {
                    let must = parse_tag_list(&must_v)?;
                    let cant = parse_tag_list(&cant_v)?;
                    let oneof = parse_tag_list(&oneof_v)?;
                    let id = lock_entities(&ent)?.register_find_tags(must, cant, oneof);
                    Ok(id as i64)
                },
            )?,
        )?;
    }
    {
        let ent = Arc::clone(&entities);
        the_sim.set(
            "FindEntities_Registered",
            lua.create_function(
                move |lua,
                      (_self, x, y, z, radius, reg_id): (
                    Value,
                    Option<f32>,
                    Option<f32>,
                    Option<f32>,
                    Option<f32>,
                    Option<usize>,
                )| {
                    let Some(id) = reg_id else {
                        return lua.create_table();
                    };
                    let guids = {
                        let mut g = lock_entities(&ent)?;
                        let Some(tags) = g.get_registered_tags(id).cloned() else {
                            return lua.create_table();
                        };
                        g.find_entities_3d(
                            x.unwrap_or(0.0),
                            y.unwrap_or(0.0),
                            z.unwrap_or(0.0),
                            radius.unwrap_or(0.0),
                            &tags.must_tags,
                            &tags.cant_tags,
                            &tags.one_of_tags,
                        )
                    };
                    guids_to_ents_table(lua, &guids)
                },
            )?,
        )?;
    }
    {
        let ent = Arc::clone(&entities);
        the_sim.set(
            "FindFirstEntityWithTag",
            lua.create_function(move |lua, (_self, tag): (Value, String)| {
                let guid = lock_entities(&ent)?.find_first_entity_with_tag(&tag);
                let Some(guid) = guid else {
                    return Ok(Value::Nil);
                };
                match lua.globals().get::<Value>("Ents")? {
                    Value::Table(ents) => ents.raw_get::<Value>(guid as i64),
                    _ => Ok(Value::Nil),
                }
            })?,
        )?;
    }
    {
        let ent = Arc::clone(&entities);
        the_sim.set(
            "GetNumberOfEntities",
            lua.create_function(move |_, _self: Value| Ok(lock_entities(&ent)?.live_count() as i64))?,
        )?;
    }
    {
        let ent = Arc::clone(&entities);
        the_sim.set(
            "GetLightAtPoint",
            lua.create_function(
                move |_, (_self, x, _y, z): (Value, Option<f32>, Option<f32>, Option<f32>)| {
                    let light = lock_entities(&ent)?
                        .get_light_at_point(x.unwrap_or(0.0), z.unwrap_or(0.0));
                    Ok(light as f64)
                },
            )?,
        )?;
    }
    {
        let ent = Arc::clone(&entities);
        the_sim.set(
            "SetAmbientColour",
            lua.create_function(
                move |_, (_self, r, g, b): (Value, Option<f32>, Option<f32>, Option<f32>)| {
                    let (rv, gv, bv) = (r.unwrap_or(1.0), g.unwrap_or(1.0), b.unwrap_or(1.0));
                    if !rv.is_finite() || !gv.is_finite() || !bv.is_finite() {
                        return Err(mlua::Error::RuntimeError(format!(
                            "TheSim:SetAmbientColour({rv}, {gv}, {bv}) requires finite RGB values"
                        )));
                    }
                    lock_entities(&ent)?.ambient_light = [rv, gv, bv];
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let ent = Arc::clone(&entities);
        the_sim.set(
            "SetVisualAmbientColour",
            lua.create_function(
                move |_, (_self, r, g, b): (Value, Option<f32>, Option<f32>, Option<f32>)| {
                    let (rv, gv, bv) = (r.unwrap_or(1.0), g.unwrap_or(1.0), b.unwrap_or(1.0));
                    if !rv.is_finite() || !gv.is_finite() || !bv.is_finite() {
                        return Err(mlua::Error::RuntimeError(format!(
                            "TheSim:SetVisualAmbientColour({rv}, {gv}, {bv}) requires finite RGB values"
                        )));
                    }
                    lock_entities(&ent)?.ambient_light = [rv, gv, bv];
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let ent = Arc::clone(&entities);
        the_sim.set(
            "GetAmbientColour",
            lua.create_function(move |_, _self: Value| {
                let c = lock_entities(&ent)?.ambient_light;
                Ok((c[0] as f64, c[1] as f64, c[2] as f64))
            })?,
        )?;
    }
    the_sim.set(
        "WorldPointInPoly",
        lua.create_function(|_, (_self, x, z, poly_v): (Value, f64, f64, Option<Table>)| {
            let Some(poly_tbl) = poly_v else {
                return Ok(false);
            };
            let pts = parse_poly_points(&poly_tbl)?;
            Ok(point_in_poly_2d(x, z, &pts))
        })?,
    )?;
    {
        let st = Arc::clone(&state);
        the_sim.set(
            "SetActiveAreaCenterpoint",
            lua.create_function(
                move |_, (_self, x, y, z): (Value, Option<f32>, Option<f32>, Option<f32>)| {
                    lock_state(&st)?.active_area_center =
                        [x.unwrap_or(0.0), y.unwrap_or(0.0), z.unwrap_or(0.0)];
                    Ok(())
                },
            )?,
        )?;
    }

    // Settings backed by per-world EntityStore::settings.
    {
        let ent = Arc::clone(&entities);
        the_sim.set(
            "GetSetting",
            lua.create_function(move |_, (_self, section, key): (Value, String, String)| {
                Ok(lock_entities(&ent)?.settings.get(&(section, key)).cloned())
            })?,
        )?;
    }
    {
        let ent = Arc::clone(&entities);
        the_sim.set(
            "GetLocalSetting",
            lua.create_function(move |_, (_self, section, key): (Value, String, String)| {
                Ok(lock_entities(&ent)?.settings.get(&(section, key)).cloned())
            })?,
        )?;
    }
    {
        let ent = Arc::clone(&entities);
        the_sim.set(
            "SetSetting",
            lua.create_function(
                move |_, (_self, section, key, val): (Value, String, String, Value)| {
                    let mut g = lock_entities(&ent)?;
                    match value_to_setting_string(val)? {
                        Some(s) => {
                            g.settings.insert((section, key), s);
                        }
                        None => {
                            g.settings.remove(&(section, key));
                        }
                    }
                    Ok(())
                },
            )?,
        )?;
    }

    // Screen / viewport headless geometry.
    the_sim.set("GetScreenSize", screen_size.clone())?;
    the_sim.set("GetWindowSize", screen_size.clone())?;
    the_sim.set("GetViewportSize", screen_size)?;
    the_sim.set(
        "GetScreenPos",
        lua.create_function(|_, _args: MultiValue| Ok((640.0_f64, 360.0_f64, 0.0_f64)))?,
    )?;
    the_sim.set(
        "ProjectScreenPos",
        lua.create_function(|_, _args: MultiValue| Ok((0.0_f64, 0.0_f64, 0.0_f64)))?,
    )?;
    the_sim.set(
        "GetPosition",
        lua.create_function(|_, _args: MultiValue| Ok((640.0_f64, 360.0_f64)))?,
    )?;
    the_sim.set("GetEntitiesAtScreenPoint", ret_empty_tbl.clone())?;

    // Klei DST compressed string encoding / decoding (Base64 + 16B LE header + zlib).
    the_sim.set(
        "DecodeAndUnzipString",
        lua.create_function(|_, (_self, s): (Value, Option<String>)| match s {
            Some(raw) => Ok(decode_klei_zip_string(&raw).unwrap_or(raw)),
            None => Ok(String::new()),
        })?,
    )?;
    the_sim.set(
        "ZipAndEncodeString",
        lua.create_function(|_, (_self, s): (Value, Option<String>)| {
            let raw = s.unwrap_or_default();
            Ok(encode_klei_zip_string(&raw).unwrap_or(raw))
        })?,
    )?;
    the_sim.set("DecodeKleiData", passthrough_str)?;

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
                        None => callback.call::<()>((false, ""))?,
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
                            None => callback.call::<()>((false, ""))?,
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
    the_sim.set("EnsureShardIndexPathExists", ret_true.clone())?;
    the_sim.set("CopyLegacySessionToSlot", noop.clone())?;

    // Per-world `DataDumper` fast-mode save buffer (`scripts/dumper.lua:259-269`).
    let save_buf = Arc::new(Mutex::new(String::new()));
    {
        let b = Arc::clone(&save_buf);
        the_sim.set(
            "InitSaveString",
            lua.create_function(move |_, _self: Value| {
                let mut s = b
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("save buffer poisoned".into()))?;
                s.clear();
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&save_buf);
        the_sim.set(
            "AppendSaveString",
            lua.create_function(move |_, (_self, chunk): (Value, String)| {
                let mut s = b
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("save buffer poisoned".into()))?;
                append_save_chunk(&mut s, &chunk, MAX_SAVE_BUFFER_BYTES)
            })?,
        )?;
    }
    {
        let b = Arc::clone(&save_buf);
        the_sim.set(
            "RemoveLastCommaSaveString",
            lua.create_function(move |_, _self: Value| {
                let mut s = b
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("save buffer poisoned".into()))?;
                if s.ends_with(',') {
                    s.pop();
                }
                Ok(())
            })?,
        )?;
    }
    {
        let b = Arc::clone(&save_buf);
        the_sim.set(
            "GetSaveString",
            lua.create_function(move |_, _self: Value| {
                let mut s = b
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("save buffer poisoned".into()))?;
                Ok(std::mem::take(&mut *s))
            })?,
        )?;
    }
    the_sim.set(
        "GetNextCloudSaveSlot",
        lua.create_function(|_, _args: MultiValue| Ok(1i64))?,
    )?;

    // Prefabs & boot checks.
    {
        let st = Arc::clone(&state);
        the_sim.set(
            "RegisterPrefab",
            lua.create_function(
                move |_, (_self, name, _assets, _deps): (Value, String, Option<Value>, Option<Value>)| {
                    lock_state(&st)?.registered_prefabs.push(name);
                    Ok(())
                },
            )?,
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
    the_sim.set("UnloadPrefabs", noop.clone())?;
    the_sim.set("UnregisterPrefabs", noop.clone())?;
    the_sim.set("UnregisterAllPrefabs", noop.clone())?;
    the_sim.set("UnloadAllPrefabs", noop.clone())?;

    // Filesystem / OS / platform queries.
    the_sim.set("CanWriteConfigurationDirectory", ret_true.clone())?;
    the_sim.set("CanReadConfigurationDirectory", ret_true.clone())?;
    the_sim.set("HasValidLogFile", ret_true.clone())?;
    the_sim.set("HasEnoughFreeDiskSpace", ret_true.clone())?;
    the_sim.set("CanDownloadWorkshopMods", ret_true.clone())?;
    the_sim.set("HasPlayerSkeletons", ret_true.clone())?;
    the_sim.set("GetUserHasLicenseForApp", ret_true.clone())?;
    the_sim.set("IsAppDataWritable", ret_true.clone())?;
    the_sim.set("IsDocumentsWritable", ret_true.clone())?;
    the_sim.set("TryLockModDir", ret_true.clone())?;
    the_sim.set("VerifyModVersions", ret_true)?;

    the_sim.set("ShouldInitDebugger", ret_false.clone())?;
    the_sim.set("FeedbackEnabled", ret_false.clone())?;
    the_sim.set("IsSteamChinaClient", ret_false.clone())?;
    the_sim.set("ShouldWarnModsLoaded", ret_false.clone())?;
    {
        let atlas_elem_cache: Arc<
            Mutex<std::collections::HashMap<String, Option<std::collections::HashSet<String>>>>,
        > = Arc::new(Mutex::new(std::collections::HashMap::new()));
        the_sim.set(
            "AtlasContains",
            lua.create_function(move |lua, (_self, atlas, tex): (Value, String, String)| {
                let norm_atlas = atlas.trim().replace('\\', "/").to_ascii_lowercase();
                let norm_tex = tex.trim().replace('\\', "/").to_ascii_lowercase();
                if norm_atlas.is_empty() || norm_tex.is_empty() {
                    return Ok(false);
                }
                let cached = {
                    let guard = atlas_elem_cache.lock().map_err(|_| {
                        mlua::Error::RuntimeError("atlas_elem_cache poisoned".to_string())
                    })?;
                    guard.get(&norm_atlas).cloned()
                };
                let elems_opt = if let Some(hit) = cached {
                    hit
                } else {
                    let parsed = lua
                        .app_data_ref::<crate::ScriptProviderHandle>()
                        .and_then(|h| {
                            let bytes = h.0.read_asset_bytes(&norm_atlas).ok()?;
                            let xml = std::str::from_utf8(&bytes).ok()?;
                            let mut set = std::collections::HashSet::new();
                            let mut rest = xml;
                            while let Some(pos) = rest.find("<Element ") {
                                rest = &rest[pos + 9..];
                                let end = rest.find("/>").or_else(|| rest.find('>'))?;
                                let tag = &rest[..end];
                                if let Some(n_pos) = tag.find("name=\"") {
                                    let vs = &tag[n_pos + 6..];
                                    if let Some(ve) = vs.find('"') {
                                        let name = vs[..ve].replace('\\', "/").to_ascii_lowercase();
                                        if let Some(base) = name.rsplit('/').next() {
                                            set.insert(base.to_string());
                                        }
                                        set.insert(name);
                                    }
                                }
                                rest = &rest[end..];
                            }
                            Some(set)
                        });
                    if let Ok(mut guard) = atlas_elem_cache.lock() {
                        guard.insert(norm_atlas.clone(), parsed.clone());
                    }
                    parsed
                };
                let base_tex = norm_tex.rsplit('/').next().unwrap_or(&norm_tex);
                Ok(elems_opt
                    .as_ref()
                    .is_some_and(|s| s.contains(&norm_tex) || s.contains(base_tex)))
            })?,
        )?;
    }
    the_sim.set("IsLoggedOn", ret_false.clone())?;
    the_sim.set("IsNetbookMode", ret_false.clone())?;
    the_sim.set("GetDigitalControl", ret_false.clone())?;
    the_sim.set("GetIsSplitScreen", ret_false.clone())?;
    the_sim.set("IsBorrowed", ret_false.clone())?;
    the_sim.set("GetCrashReportsEnabled", ret_false.clone())?;
    the_sim.set("GetDebugPhysicsRenderEnabled", ret_false.clone())?;
    the_sim.set("GetDebugRenderEnabled", ret_false.clone())?;
    the_sim.set("GetMouseButtonState", ret_false.clone())?;
    the_sim.set("IsDemoExpired", ret_false.clone())?;
    the_sim.set("ShouldPlayIntroMovie", ret_false.clone())?;
    the_sim.set("HasMOTDImage", ret_false.clone())?;
    the_sim.set("IsDLCEnabled", ret_false.clone())?;
    the_sim.set("IsDLCInstalled", ret_false.clone())?;
    the_sim.set("IsKeyDown", ret_false)?;

    the_sim.set(
        "GetNumLaunches",
        lua.create_function(|_, _args: MultiValue| Ok(1i64))?,
    )?;
    the_sim.set("GetFileModificationTime", ret_zero.clone())?;
    the_sim.set("GetDataCollectionSetting", ret_zero.clone())?;
    the_sim.set("ConvertSlotToCloudOrLocal", ret_zero.clone())?;
    the_sim.set("DuplicateSlot", ret_zero)?;
    the_sim.set("GetAnalogControl", ret_zero_f)?;
    the_sim.set(
        "GetSoundVolume",
        lua.create_function(|_, _args: MultiValue| Ok(1.0_f64))?,
    )?;
    the_sim.set(
        "GetUsersName",
        lua.create_function(|_, _args: MultiValue| Ok("Dedicated"))?,
    )?;
    the_sim.set(
        "GetBuildDate",
        lua.create_function(|_, _args: MultiValue| Ok("0"))?,
    )?;
    the_sim.set(
        "GetWorkshopVersion",
        lua.create_function(|_, _args: MultiValue| Ok("0"))?,
    )?;
    the_sim.set(
        "GetSteamIDNumber",
        lua.create_function(|_, _args: MultiValue| Ok("0"))?,
    )?;
    the_sim.set("GetClipboardData", ret_empty_str.clone())?;
    the_sim.set("GetFolderForCloudSaveSlot", ret_empty_str.clone())?;
    the_sim.set("GetMOTDQueryURL", ret_empty_str.clone())?;
    the_sim.set("GetSteamBetaBranchName", ret_empty_str.clone())?;
    the_sim.set("QueryWorkshopModName", ret_empty_str)?;
    the_sim.set("GetMOTDImage", ret_nil.clone())?;
    the_sim.set("GetStashedPlayInstance", ret_nil)?;
    the_sim.set("GetModDirectoryNames", ret_empty_tbl.clone())?;
    the_sim.set("GetClientModsDownloading", ret_empty_tbl.clone())?;
    the_sim.set("GetServerModsDownloading", ret_empty_tbl.clone())?;
    the_sim.set("GetUserPresetFiles", ret_empty_tbl.clone())?;
    the_sim.set("QueryTopMods", ret_empty_tbl)?;
    the_sim.set(
        "ApplyLocalWordFilter",
        lua.create_function(|_, (_self, s): (Value, String)| Ok(s))?,
    )?;
    the_sim.set(
        "ApplyWordFilter",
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

    // Remaining headless TheSim no-ops (explicit literals for coverage tracking).
    the_sim.set("ProfilerPush", noop.clone())?;
    the_sim.set("ProfilerPop", noop.clone())?;
    the_sim.set("ClearFileSystemAliases", noop.clone())?;
    the_sim.set("OnAssetPathResolve", noop.clone())?;
    the_sim.set("AddBatchVerifyFileExists", noop.clone())?;
    the_sim.set("UpdateRenderExtents", noop.clone())?;
    the_sim.set("ReskinEntity", noop.clone())?;
    the_sim.set("ValidateLineNumber", noop.clone())?;
    the_sim.set("SendHardwareStats", noop.clone())?;
    the_sim.set("SetInstanceParameters", noop.clone())?;
    the_sim.set("Reset", noop.clone())?;
    the_sim.set("ResetError", noop.clone())?;
    the_sim.set("Quit", noop.clone())?;
    the_sim.set("LuaPrint", noop.clone())?;
    the_sim.set("SetMemoryTracking", noop.clone())?;
    the_sim.set("DumpMemoryStats", noop.clone())?;
    the_sim.set("SetReverbPreset", noop.clone())?;
    the_sim.set("SetNetbookMode", noop.clone())?;
    the_sim.set("LoadFont", noop.clone())?;
    the_sim.set("SetupFontFallbacks", noop.clone())?;
    the_sim.set("AdjustFontAdvance", noop.clone())?;
    the_sim.set("UnloadFont", noop.clone())?;
    the_sim.set("SetMemInfoTrackingInterval", noop.clone())?;
    the_sim.set("SetRenderPassDefaultEffect", noop.clone())?;
    the_sim.set("SetErosionTexture", noop.clone())?;
    the_sim.set("SetHoloTexture", noop.clone())?;
    the_sim.set("RenderOneFrame", noop.clone())?;
    the_sim.set("SendJSMessage", noop.clone())?;
    the_sim.set("AddTextureToStreamingGroup", noop.clone())?;
    the_sim.set("UpdateWorkshopMod", noop.clone())?;
    the_sim.set("QueryServer", noop.clone())?;
    the_sim.set("SendProfileStats", noop.clone())?;
    the_sim.set("UnlockModDir", noop.clone())?;
    the_sim.set("SetDebugRenderEnabled", noop.clone())?;
    the_sim.set("StartWorkshopQuery", noop.clone())?;
    the_sim.set("CleanAllMods", noop.clone())?;
    the_sim.set("PauseFileExistsAsync", noop.clone())?;
    the_sim.set("SetHighPassFilter", noop.clone())?;
    the_sim.set("SetLowPassFilter", noop.clone())?;
    the_sim.set("SetSoundVolume", noop.clone())?;
    the_sim.set("SetUIRoot", noop.clone())?;
    the_sim.set("ClearDSP", noop.clone())?;
    the_sim.set("GenerateNewWorld", noop.clone())?;
    the_sim.set("QueryStats", noop.clone())?;
    the_sim.set("RemapSoundEvent", noop.clone())?;
    the_sim.set("SetDLCEnabled", noop.clone())?;
    the_sim.set("SetDebugPhysicsRenderEnabled", noop.clone())?;
    the_sim.set("SubscribeToMod", noop.clone())?;
    the_sim.set("ToggleDebugCamera", noop.clone())?;
    the_sim.set("UpdateDebugTexture", noop.clone())?;
    the_sim.set("CancelFeedback", noop.clone())?;
    the_sim.set("CreateFeedback", noop.clone())?;
    the_sim.set("DownloadMOTDImage", noop.clone())?;
    the_sim.set("FileBugReport", noop.clone())?;
    the_sim.set("HandleAllSnowSymbols", noop.clone())?;
    the_sim.set("LoadKlumpFile", noop.clone())?;
    the_sim.set("LoadKlumpString", noop.clone())?;
    the_sim.set("LoadMOTDImage", noop.clone())?;
    the_sim.set("LogBulkMetric", noop.clone())?;
    the_sim.set("OpenDocumentsFolder", noop.clone())?;
    the_sim.set("OpenSaveFolder", noop.clone())?;
    the_sim.set("PreloadFile", noop.clone())?;
    the_sim.set("PrintTextureInfo", noop.clone())?;
    the_sim.set("Profile", noop.clone())?;
    the_sim.set("PurgeLuaFileCache", noop.clone())?;
    the_sim.set("QueueDownloadTempMod", noop.clone())?;
    the_sim.set("RAILGetModDetailPage", noop.clone())?;
    the_sim.set("Reload", noop.clone())?;
    the_sim.set("ReportAction", noop.clone())?;
    the_sim.set("RequestScreenshot", noop.clone())?;
    the_sim.set("SendCommandToInstance", noop.clone())?;
    the_sim.set("SendUITrigger", noop.clone())?;
    the_sim.set("SetCameraDir", noop.clone())?;
    the_sim.set("SetCameraFOV", noop.clone())?;
    the_sim.set("SetCameraPos", noop.clone())?;
    the_sim.set("SetCameraUp", noop.clone())?;
    the_sim.set("SetCrashReportsEnabled", noop.clone())?;
    the_sim.set("SetDataCollectionSetting", noop.clone())?;
    the_sim.set("SetDebugCameraRotation", noop.clone())?;
    the_sim.set("SetDebugCameraTarget", noop.clone())?;
    the_sim.set("SetListener", noop.clone())?;
    the_sim.set("StartDownloadTempMods", noop.clone())?;
    the_sim.set("StashPlayInstance", noop.clone())?;
    the_sim.set("ToggleDebugTexture", noop.clone())?;
    the_sim.set("ToggleFrameProfiler", noop.clone())?;
    the_sim.set("TogglePerfGraph", noop.clone())?;
    the_sim.set("SendGameStat", noop.clone())?;
    the_sim.set("UpdateDeviceCaps", noop)?;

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

fn install_the_net(
    lua: &Lua,
    state: Arc<Mutex<ServerRuntimeState>>,
    store: PersistentStore,
    world_save_key: String,
) -> mlua::Result<()> {
    let the_net = lua.create_table()?;
    let noop = lua.create_function(|_, _args: MultiValue| Ok(()))?;
    let ret_true = lua.create_function(|_, _args: MultiValue| Ok(true))?;
    let ret_false = lua.create_function(|_, _args: MultiValue| Ok(false))?;
    let ret_zero = lua.create_function(|_, _args: MultiValue| Ok(0i64))?;
    let ret_empty_str = lua.create_function(|_, _args: MultiValue| Ok(""))?;
    let ret_empty_tbl = lua.create_function(|lua, _args: MultiValue| lua.create_table())?;
    let ret_nil = lua.create_function(|_, _args: MultiValue| Ok(Value::Nil))?;

    // Explicit boolean role & capability flags.
    the_net.set("IsDedicated", ret_true.clone())?;
    the_net.set("GetIsServer", ret_true.clone())?;
    the_net.set("GetIsHosting", ret_true.clone())?;
    the_net.set("GetServerIsDedicated", ret_true.clone())?;
    the_net.set("TryDefaultEncodeUserPath", ret_true.clone())?;
    the_net.set("GetDefaultEncodeUserPath", ret_true.clone())?;
    the_net.set("GetIsServerAdmin", ret_true.clone())?;
    the_net.set("GetIsServerOwner", ret_true.clone())?;
    the_net.set("GetServerHasPresentAdmin", ret_true.clone())?;
    the_net.set("StartServer", ret_true.clone())?;
    {
        let ps = store.clone();
        let save_key = world_save_key;
        the_net.set(
            "SerializeWorldSession",
            lua.create_function(
                move |_,
                      (_self, data, session_id, encode, cb, _metadata): (
                    Value,
                    Table,
                    Option<String>,
                    Option<bool>,
                    Option<Function>,
                    Option<String>,
                )| {
                    let mut out = String::from("local _s = {}\n");
                    for pair in data.pairs::<Value, Value>() {
                        let (k, v) = pair?;
                        let Some(key_str) = k.as_string().and_then(|s| s.to_str().ok().map(|x| x.to_string())) else {
                            continue;
                        };
                        let key_lit = format!("{key_str:?}");
                        match v {
                            Value::String(chunk) => {
                                let s = chunk.to_str()?;
                                out.push_str(&format!("_s[{key_lit}] = (function()\n{s}\nend)()\n"));
                            }
                            Value::Table(sub) if key_str == "ents" => {
                                out.push_str("_s[\"ents\"] = {}\n");
                                for epair in sub.pairs::<Value, Value>() {
                                    let (ek, ev) = epair?;
                                    let Some(prefab) = ek.as_string().and_then(|s| s.to_str().ok().map(|x| x.to_string())) else {
                                        continue;
                                    };
                                    if let Value::String(echunk) = ev {
                                        let es = echunk.to_str()?;
                                        let pf_lit = format!("{prefab:?}");
                                        out.push_str(&format!(
                                            "_s[\"ents\"][{pf_lit}] = (function()\n{es}\nend)()\n"
                                        ));
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    out.push_str("return _s\n");
                    let do_encode = encode.unwrap_or(false);
                    ps.set(&save_key, out.clone(), do_encode);
                    if let Some(sess) = session_id {
                        if !sess.is_empty() {
                            ps.set(&format!("session/{sess}/save"), out, do_encode);
                        }
                    }
                    if let Some(callback) = cb {
                        callback.call::<()>(())?;
                    }
                    Ok(true)
                },
            )?,
        )?;
    }
    the_net.set("SerializeUserSession", ret_true.clone())?;
    the_net.set("DeserializeAllLocalUserSessions", ret_true)?;

    the_net.set("GetIsClient", ret_false.clone())?;
    the_net.set("GetServerIsClientHosted", ret_false.clone())?;
    the_net.set("IsDedicatedOfflineCluster", ret_false.clone())?;
    the_net.set("GetServerModsEnabled", ret_false.clone())?;
    the_net.set("IsNetOverlayEnabled", ret_false.clone())?;
    the_net.set("GetDefaultVoteEnabled", ret_false.clone())?;
    the_net.set("IsOnlineMode", ret_false.clone())?;
    the_net.set("GetDefaultPvpSetting", ret_false.clone())?;
    the_net.set("IsNetIDPlatformValid", ret_false.clone())?;
    the_net.set("IsClanIDValid", ret_false.clone())?;
    the_net.set("IsSearchingServers", ret_false.clone())?;
    the_net.set("IsVoiceActive", ret_false.clone())?;
    the_net.set("CanSendInvitation", ret_false.clone())?;
    the_net.set("GetChildProcessError", ret_false.clone())?;
    the_net.set("GetDefaultClanOnly", ret_false.clone())?;
    the_net.set("GetDefaultClanAdmins", ret_false.clone())?;
    the_net.set("GetDefaultFriendsOnlyServer", ret_false.clone())?;
    the_net.set("GetDefaultLANOnlyServer", ret_false.clone())?;
    the_net.set("GetServerFriendsOnly", ret_false.clone())?;
    the_net.set("GetServerLANOnly", ret_false.clone())?;
    the_net.set("GetServerClanAdmins", ret_false.clone())?;
    the_net.set("GetServerEvent", ret_empty_str.clone())?;
    the_net.set("GetServerIntention", lua.create_function(|_, _args: MultiValue| Ok("cooperative"))?)?;
    the_net.set("ViewNetFriends", noop.clone())?;
    the_net.set("GetServerClanOnly", ret_false.clone())?;
    the_net.set("GetServerHasPassword", ret_false.clone())?;
    the_net.set("HasPendingConnection", ret_false.clone())?;
    the_net.set("GetServerListingReadDirty", ret_false.clone())?;
    the_net.set("GetDeferredServerShutdownRequested", ret_false.clone())?;
    the_net.set("IsConsecutiveMatchForPlayer", ret_false)?;

    // Stateful shard/server metadata.
    // Every authoritative dedicated shard (both Master Forest and Secondary Caves)
    // runs the master simulation (`TheWorld.ismastersim == true`); only
    // `TheShard:IsMaster()` distinguishes Master vs Secondary shards.
    {
        let st = Arc::clone(&state);
        the_net.set(
            "GetIsMasterSimulation",
            lua.create_function(move |_, _self: Value| {
                drop(lock_state(&st)?);
                Ok(true)
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "GetPVPEnabled",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.pvp_enabled))?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "GetServerPVP",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.pvp_enabled))?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "GetServerMaxPlayers",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.max_players as i64))?,
        )?;
    }
    the_net.set(
        "GetDefaultMaxPlayers",
        lua.create_function(|_, _args: MultiValue| Ok(6i64))?,
    )?;
    {
        let st = Arc::clone(&state);
        the_net.set(
            "GetServerName",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.world_name.clone()))?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "GetDefaultServerName",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.world_name.clone()))?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "GetServerDescription",
            lua.create_function(move |_, _self: Value| {
                Ok(lock_state(&st)?.server_description.clone())
            })?,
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
            "GetDefaultGameMode",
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
            "GetServerPlaystyle",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.playstyle.clone()))?,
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
            "SetServerTags",
            lua.create_function(move |_, (_self, tags): (Value, Option<String>)| {
                lock_state(&st)?.server_tags = tags.unwrap_or_default();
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
            "GetAutosaverEnabled",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.autosave_enabled))?,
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
            "SetIsWorldSaving",
            lua.create_function(move |_, (_self, saving): (Value, bool)| {
                lock_state(&st)?.saving = saving;
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "SetIsWorldResetting",
            lua.create_function(move |_, (_self, resetting): (Value, bool)| {
                lock_state(&st)?.world_resetting = resetting;
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "SetIsMatchStarting",
            lua.create_function(move |_, (_self, starting): (Value, bool)| {
                lock_state(&st)?.match_starting = starting;
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "SetIsClientInWorld",
            lua.create_function(move |_, (_self, in_world): (Value, bool)| {
                lock_state(&st)?.client_in_world = in_world;
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "SetAllowNewPlayersToConnect",
            lua.create_function(move |_, (_self, allow): (Value, bool)| {
                lock_state(&st)?.allow_new_players = allow;
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "GetCurrentSnapshot",
            lua.create_function(move |_, _self: Value| Ok(lock_state(&st)?.snapshot as i64))?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "SetCurrentSnapshot",
            lua.create_function(move |_, (_self, snap): (Value, u32)| {
                lock_state(&st)?.snapshot = snap;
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

    // Announcements & chat messages recorded on ServerRuntimeState::announcements.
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
    {
        let st = Arc::clone(&state);
        the_net.set(
            "Say",
            lua.create_function(move |_, (_self, msg): (Value, String)| {
                lock_state(&st)?.announcements.push(format!("[Say] {msg}"));
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "AnnounceDeath",
            lua.create_function(move |_, (_self, msg): (Value, String)| {
                lock_state(&st)?.announcements.push(format!("[Death] {msg}"));
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "AnnounceResurrect",
            lua.create_function(move |_, (_self, msg): (Value, String)| {
                lock_state(&st)?.announcements.push(format!("[Resurrect] {msg}"));
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "AnnounceVoteResult",
            lua.create_function(move |_, (_self, cmd, result): (Value, Value, Value)| {
                lock_state(&st)?
                    .announcements
                    .push(format!("[Vote] {cmd:?}: {result:?}"));
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "SystemMessage",
            lua.create_function(move |_, (_self, msg): (Value, String)| {
                lock_state(&st)?.announcements.push(format!("[System] {msg}"));
                Ok(())
            })?,
        )?;
    }

    // Connected client table queries.
    {
        let st = Arc::clone(&state);
        the_net.set(
            "GetClientTable",
            lua.create_function(move |lua, _self: Value| {
                let clients = lock_state(&st)?.connected_clients.clone();
                let out = lua.create_table_with_capacity(clients.len(), 0)?;
                for (i, c) in clients.iter().enumerate() {
                    out.raw_set((i + 1) as i64, client_to_lua_table(lua, c)?)?;
                }
                Ok(out)
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        the_net.set(
            "GetClientTableForUser",
            lua.create_function(move |lua, (_self, uid): (Value, String)| {
                let found = lock_state(&st)?
                    .connected_clients
                    .iter()
                    .find(|c| c.userid == uid)
                    .cloned();
                match found {
                    Some(c) => Ok(Value::Table(client_to_lua_table(lua, &c)?)),
                    None => Ok(Value::Nil),
                }
            })?,
        )?;
    }
    the_net.set(
        "GetNetIdForUser",
        lua.create_function(|_, (_self, uid): (Value, Option<String>)| Ok(uid.unwrap_or_default()))?,
    )?;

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
            lua.create_function(
                move |_, (_self, slot, shard, sid): (Value, i64, String, Option<String>)| {
                    let g = lock_state(&st)?;
                    let id = sid.unwrap_or_else(|| g.session_id.clone());
                    Ok(format!("cluster_{slot}/{shard}/session/{id}/{:010}", g.snapshot))
                },
            )?,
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
        lua.create_function(
            |_, (_self, slot, shard, sid, uid): (Value, i64, String, String, String)| {
                Ok(format!("cluster_{slot}/{shard}/session/{sid}/{uid}"))
            },
        )?,
    )?;
    the_net.set(
        "GetPlayerSaveLocationInClusterSlot",
        lua.create_function(|_, (_self, slot, shard, uid): (Value, i64, String, String)| {
            Ok(format!("cluster_{slot}/{shard}/players/{uid}"))
        })?,
    )?;

    // Misc scalar/table queries.
    the_net.set("GetLocalClientUserSessionFile", ret_empty_str.clone())?;
    the_net.set("GetUserID", ret_empty_str.clone())?;
    the_net.set(
        "GetLocalUserName",
        lua.create_function(|_, _args: MultiValue| Ok("Dedicated"))?,
    )?;
    the_net.set("GetServerClanID", ret_empty_str.clone())?;
    the_net.set("GetDefaultClanID", ret_empty_str.clone())?;
    the_net.set("GetDefaultServerDescription", ret_empty_str.clone())?;
    the_net.set("GetDefaultServerPassword", ret_empty_str.clone())?;
    the_net.set("GetServerModsDescription", ret_empty_str.clone())?;
    the_net.set("GetItemsBranch", ret_empty_str)?;
    the_net.set(
        "GetCountryCode",
        lua.create_function(|_, _args: MultiValue| Ok("US"))?,
    )?;
    the_net.set(
        "GetLanguageCode",
        lua.create_function(|_, _args: MultiValue| Ok("en"))?,
    )?;
    the_net.set("GetDefaultServerLanguage", ret_zero.clone())?;
    the_net.set("GetChildProcessStatus", ret_zero.clone())?;
    the_net.set("GetCloudServerRequestState", ret_zero.clone())?;
    the_net.set("GetAveragePing", ret_zero)?;
    the_net.set(
        "DiceRoll",
        lua.create_function(|_, _args: MultiValue| Ok(1i64))?,
    )?;
    the_net.set("GetServerModNames", ret_empty_tbl.clone())?;
    the_net.set("GetPartyTable", ret_empty_tbl.clone())?;
    the_net.set("GetBlacklist", ret_empty_tbl.clone())?;
    the_net.set("GetFriendsList", ret_empty_tbl.clone())?;
    the_net.set("GetServerListings", ret_empty_tbl.clone())?;
    the_net.set("GetNetUpdates", ret_empty_tbl.clone())?;
    the_net.set("GetNetworkStatistics", ret_empty_tbl.clone())?;
    the_net.set("GetPartyChatHistory", ret_empty_tbl.clone())?;
    the_net.set("ListSnapshots", ret_empty_tbl.clone())?;
    the_net.set("ListSnapshotsInClusterSlot", ret_empty_tbl)?;
    the_net.set("GetServerListingFromActualIndex", ret_nil.clone())?;
    the_net.set("GetClientMetricsForUser", ret_nil)?;

    // Remaining explicit TheNet no-ops.
    the_net.set("BeginServerModSetup", noop.clone())?;
    the_net.set("DownloadServerMods", noop.clone())?;
    the_net.set("ServerModSetup", noop.clone())?;
    the_net.set("ServerModCollectionSetup", noop.clone())?;
    the_net.set("ServerModsDownloadCompleted", noop.clone())?;
    the_net.set("TruncateSnapshots", noop.clone())?;
    the_net.set("TruncateSnapshotsInClusterSlot", noop.clone())?;
    the_net.set("NotifyLoadingState", noop.clone())?;
    the_net.set("DoneLoadingMap", noop.clone())?;
    the_net.set("SetQuietBackendErrorsReason", noop.clone())?;
    the_net.set("DeserializeUserSession", noop.clone())?;
    the_net.set("DeserializeUserSessionInClusterSlot", noop.clone())?;
    the_net.set("DeleteSession", noop.clone())?;
    the_net.set("DeleteUserSession", noop.clone())?;
    the_net.set("DeleteCluster", noop.clone())?;
    the_net.set("CleanupSessionCache", noop.clone())?;
    the_net.set("SendRPCToServer", noop.clone())?;
    the_net.set("SendRPCToClient", noop.clone())?;
    the_net.set("SendRPCToShard", noop.clone())?;
    the_net.set("CallRPC", noop.clone())?;
    the_net.set("CallClientRPC", noop.clone())?;
    the_net.set("CallShardRPC", noop.clone())?;
    the_net.set("SendModRPCToServer", noop.clone())?;
    the_net.set("SendModRPCToClient", noop.clone())?;
    the_net.set("SendModRPCToShard", noop.clone())?;
    the_net.set("Disconnect", noop.clone())?;
    the_net.set("JoinServerResponse", noop.clone())?;
    the_net.set("StartClient", noop.clone())?;
    the_net.set("SendWorldRollbackRequestToServer", noop.clone())?;
    the_net.set("SendWorldResetRequestToServer", noop.clone())?;
    the_net.set("SendWorldSaveRequestToMaster", noop.clone())?;
    the_net.set("SendLobbyCharacterRequestToServer", noop.clone())?;
    the_net.set("SendSpawnRequestToServer", noop.clone())?;
    the_net.set("SendResumeRequestToServer", noop.clone())?;
    the_net.set("SendRemoteExecute", noop.clone())?;
    the_net.set("SendSlashCmdToServer", noop.clone())?;
    the_net.set("ViewNetProfile", noop.clone())?;
    the_net.set("NotifyAuthenticationFailure", noop.clone())?;
    the_net.set("StopSearchingServers", noop.clone())?;
    the_net.set("SearchServers", noop.clone())?;
    the_net.set("SearchLANServers", noop.clone())?;
    the_net.set("SetCheckVersionOnQuery", noop.clone())?;
    the_net.set("ReportListing", noop.clone())?;
    the_net.set("SetBlacklist", noop.clone())?;
    the_net.set("SetPlayerMuted", noop.clone())?;
    the_net.set("DownloadServerDetails", noop.clone())?;
    the_net.set("LoadPermissionLists", noop.clone())?;
    the_net.set("StartVote", noop.clone())?;
    the_net.set("StopVote", noop.clone())?;
    the_net.set("Vote", noop.clone())?;
    the_net.set("UpdatePlayingWithFriends", noop.clone())?;
    the_net.set("Kick", noop.clone())?;
    the_net.set("Ban", noop.clone())?;
    the_net.set("BanForTime", noop.clone())?;
    the_net.set("CancelCloudServerRequest", noop.clone())?;
    the_net.set("StartCloudServerRequestProcess", noop.clone())?;
    the_net.set("InviteToParty", noop.clone())?;
    the_net.set("JoinParty", noop.clone())?;
    the_net.set("LeaveParty", noop.clone())?;
    the_net.set("PartyChat", noop.clone())?;
    the_net.set("SendInvitation", noop.clone())?;
    the_net.set("StartInvite", noop.clone())?;
    the_net.set("SetClientCacheSessionIdentifier", noop.clone())?;
    the_net.set("SetLobbyCharacter", noop.clone())?;
    the_net.set("SetWorldGenData", noop.clone())?;
    the_net.set("SpawnSeamlessPlayerReplacement", noop.clone())?;
    the_net.set("Talker", noop)?;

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
        lua.create_function(|_, _args: MultiValue| Ok((0i64, 0i64)))?,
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
    let noop = lua.create_function(|_, _args: MultiValue| Ok(()))?;
    let ret_false = lua.create_function(|_, _args: MultiValue| Ok(false))?;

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
    svc.set("IsDisplaySafeAreaAdjusted", ret_false.clone())?;
    svc.set("IsBugReportRunning", ret_false.clone())?;
    svc.set("DidBugReportSucceed", ret_false)?;
    svc.set(
        "GetBugReportUserCode",
        lua.create_function(|_, _self: Value| Ok(""))?,
    )?;
    svc.set("StopDedicatedServers", noop.clone())?;
    svc.set("StartDedicatedServers", noop.clone())?;
    svc.set("ClearLastOperation", noop.clone())?;
    svc.set("RetryOperation", noop.clone())?;
    svc.set("PrepareStorage", noop.clone())?;
    svc.set("OverwriteStorage", noop.clone())?;
    svc.set("AdjustDisplaySafeArea", noop.clone())?;
    svc.set("GotoSkinDLCStorePage", noop)?;
    lua.globals().set("TheSystemService", svc)?;
    Ok(())
}

/// Install all 68 `TheInventory` methods as safe read-only offline stubs.
fn install_the_inventory(lua: &Lua) -> mlua::Result<()> {
    let inv = lua.create_table()?;
    let noop = lua.create_function(|_, _args: MultiValue| Ok(()))?;
    let ret_false = lua.create_function(|_, _args: MultiValue| Ok(false))?;
    let ret_zero = lua.create_function(|_, _args: MultiValue| Ok(0i64))?;
    let ret_empty_str = lua.create_function(|_, _args: MultiValue| Ok(""))?;
    let ret_empty_tbl = lua.create_function(|lua, _args: MultiValue| lua.create_table())?;
    let ret_nil = lua.create_function(|_, _args: MultiValue| Ok(Value::Nil))?;

    inv.set("CheckOwnership", ret_false.clone())?;
    inv.set("CheckClientOwnership", ret_false.clone())?;
    inv.set("HasSupportForOfflineSkins", ret_false.clone())?;
    inv.set("HasDownloadedInventory", ret_false.clone())?;
    inv.set("IsDownloadingInventory", ret_false.clone())?;
    inv.set("IsAchievementUnlocked", ret_false.clone())?;
    inv.set("ValidateWithSignature", ret_false)?;
    inv.set(
        "CheckOwnershipGetLatest",
        lua.create_function(|_, _args: MultiValue| Ok((false, 0i64)))?,
    )?;

    inv.set("GetFullInventory", ret_empty_tbl.clone())?;
    inv.set("GetUnlockableItems", ret_empty_tbl.clone())?;
    inv.set("GetUnopenedEntitlementItems", ret_empty_tbl.clone())?;
    inv.set("GetUnopenedItems", ret_empty_tbl.clone())?;
    inv.set("GetAllUnlockedAchievements", ret_empty_tbl.clone())?;
    inv.set("GetClientUnlockableItems", ret_empty_tbl.clone())?;
    inv.set("GetLocalCookBook", ret_empty_tbl.clone())?;
    inv.set("GetLocalGenericKV", ret_empty_tbl.clone())?;
    inv.set("GetLocalPlantRegistry", ret_empty_tbl.clone())?;
    inv.set("GetLocalSkillTree", ret_empty_tbl)?;

    inv.set("GetCurrencyAmount", ret_zero.clone())?;
    inv.set("GetVirtualIAPCurrencyAmount", ret_zero.clone())?;
    inv.set("GetOwnedItemCountForCommerce", ret_zero.clone())?;
    inv.set("GetWXPLevel", ret_zero.clone())?;
    inv.set("GetWXP", ret_zero.clone())?;
    inv.set("GetKleiPointsAmount", ret_zero.clone())?;
    inv.set("GetClientGiftCount", ret_zero)?;

    inv.set("LookupSkinname", ret_empty_str)?;
    inv.set("GetAutoBoxItem", ret_nil)?;

    inv.set("AddRestrictedBuildFromLua", noop.clone())?;
    inv.set("AddSkinLinkInput", noop.clone())?;
    inv.set("AddSkinSetInput", noop.clone())?;
    inv.set("AddScrapbook0Key", noop.clone())?;
    inv.set("AddScrapbook1Key", noop.clone())?;
    inv.set("AddScrapbook2Key", noop.clone())?;
    inv.set("AddScrapbook3Key", noop.clone())?;
    inv.set("AddScrapbook4Key", noop.clone())?;
    inv.set("AddScrapbook5Key", noop.clone())?;
    inv.set("AddScrapbook6Key", noop.clone())?;
    inv.set("AddScrapbook7Key", noop.clone())?;
    inv.set("AddScrapbook8Key", noop.clone())?;
    inv.set("AddScrapbook9Key", noop.clone())?;
    inv.set("AddScrapbook10Key", noop.clone())?;
    inv.set("AddScrapbook11Key", noop.clone())?;
    inv.set("AddScrapbook12Key", noop.clone())?;
    inv.set("AddScrapbook13Key", noop.clone())?;
    inv.set("AddScrapbook14Key", noop.clone())?;
    inv.set("AddScrapbook15Key", noop.clone())?;
    inv.set("AddCookBookKey", noop.clone())?;
    inv.set("AddFreeItemForEveryone", noop.clone())?;
    inv.set("AddSkinDLCInput", noop.clone())?;
    inv.set("AddPlantRegistryKey", noop.clone())?;
    inv.set("AddEmoji", noop.clone())?;
    inv.set("AddSkillTreeKey", noop.clone())?;
    inv.set("AddGenericKVKey", noop.clone())?;
    inv.set("ForceLoadOfflineCache", noop.clone())?;
    inv.set("SetItemOpened", noop.clone())?;
    inv.set("SetPlantRegistryValue", noop.clone())?;
    inv.set("CancelGetAllItems", noop.clone())?;
    inv.set("SetCookBookValue", noop.clone())?;
    inv.set("ClearSkinsDataset", noop.clone())?;
    inv.set("Debug_ForceHeartbeatGift", noop.clone())?;
    inv.set("Debug_LocalGift", noop.clone())?;
    inv.set("RefreshDLCSkinOwnership", noop.clone())?;
    inv.set("SetAchievementTempUnlocked", noop.clone())?;
    inv.set("SetLocalVanityItems", noop.clone())?;
    inv.set("SetSkillTreeValue", noop.clone())?;
    inv.set("SetStorageValueMulti", noop.clone())?;
    inv.set("SetGenericKVValue", noop.clone())?;
    inv.set("StartGetAllItems", noop)?;

    lua.globals().set("TheInventory", inv)?;
    Ok(())
}

/// Install all 23 `TheItems` methods as safe read-only stubs.
fn install_the_items(lua: &Lua) -> mlua::Result<()> {
    let items = lua.create_table()?;
    let noop = lua.create_function(|_, _args: MultiValue| Ok(()))?;
    let ret_false = lua.create_function(|_, _args: MultiValue| Ok(false))?;
    let ret_zero = lua.create_function(|_, _args: MultiValue| Ok(0i64))?;
    let ret_empty_tbl = lua.create_function(|lua, _args: MultiValue| lua.create_table())?;

    items.set("GetIAPDefs", ret_empty_tbl.clone())?;
    items.set("GetOwnedEntitlements", ret_empty_tbl)?;
    items.set("GetBarterBuyPrice", ret_zero.clone())?;
    items.set("GetBarterSellPrice", ret_zero.clone())?;
    items.set("GetWXPForLevel", ret_zero.clone())?;
    items.set("GetLevelForWXP", ret_zero.clone())?;
    items.set("GetEventStatus", ret_zero)?;
    items.set("IsBarterQueueEnabled", ret_false)?;

    items.set("ReportEventProgress", noop.clone())?;
    items.set("OpenBox", noop.clone())?;
    items.set("BarterGainItem", noop.clone())?;
    items.set("BarterLoseAllDuplicateItems", noop.clone())?;
    items.set("BarterLoseDuplicateItems", noop.clone())?;
    items.set("BarterLoseItem", noop.clone())?;
    items.set("CancelBarterLoseAllDuplicateItems", noop.clone())?;
    items.set("RedeemCode", noop.clone())?;
    items.set("ReportCrowGame", noop.clone())?;
    items.set("ReportCrowKidGame", noop.clone())?;
    items.set("ReportRedbirdGame", noop.clone())?;
    items.set("ReportSnowbirdGame", noop.clone())?;
    items.set("SetupBarterLoseAllDuplicateItems", noop.clone())?;
    items.set("StartPurchase", noop.clone())?;
    items.set("SwapItems", noop)?;

    lua.globals().set("TheItems", items)?;
    Ok(())
}

/// Install all 29 `TheInputProxy` methods as headless stubs.
fn install_the_input_proxy(lua: &Lua) -> mlua::Result<()> {
    let ip = lua.create_table()?;
    let noop = lua.create_function(|_, _args: MultiValue| Ok(()))?;
    let ret_false = lua.create_function(|_, _args: MultiValue| Ok(false))?;
    let ret_zero = lua.create_function(|_, _args: MultiValue| Ok(0i64))?;
    let ret_no_control = lua.create_function(|_, _args: MultiValue| Ok((0i64, 0i64)))?;

    ip.set("GetInputDeviceCount", ret_zero.clone())?;
    ip.set("GetInputDeviceType", ret_zero.clone())?;
    ip.set("GetLastActiveControllerIndex", ret_zero)?;
    ip.set("GetLocalizedControl", ret_no_control)?;

    ip.set("IsInputDeviceEnabled", ret_false.clone())?;
    ip.set("IsInputDeviceConnected", ret_false.clone())?;
    ip.set("IsAnyControllerConnected", ret_false.clone())?;
    ip.set("IsAnyControllerActive", ret_false.clone())?;
    ip.set("IsControllerLoggedIn", ret_false.clone())?;
    ip.set("IsMainUserChanged", ret_false.clone())?;
    ip.set("HasMappingChanged", ret_false.clone())?;
    ip.set("HasChanged", ret_false)?;

    ip.set("SetCursorVisible", noop.clone())?;
    ip.set("EnableInputDevice", noop.clone())?;
    ip.set("EnableVibration", noop.clone())?;
    ip.set("FlushInput", noop.clone())?;
    ip.set("UnMapControl", noop.clone())?;
    ip.set("CopyControlMapping", noop.clone())?;
    ip.set("SaveControls", noop.clone())?;
    ip.set("ApplyControlMapping", noop.clone())?;
    ip.set("LoadCurrentControlMapping", noop.clone())?;
    ip.set("LoadDefaultControlMapping", noop.clone())?;
    ip.set("MapControl", noop.clone())?;
    ip.set("StartMappingControls", noop.clone())?;
    ip.set("StopMappingControls", noop.clone())?;
    ip.set("CloseVirtualKeyboard", noop.clone())?;
    ip.set("LoadControls", noop.clone())?;
    ip.set("LogSecondaryUserAsync", noop.clone())?;
    ip.set("LogUserAsync", noop.clone())?;
    ip.set("OpenVirtualKeyboard", noop)?;

    lua.globals().set("TheInputProxy", ip)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity_store::LightData;
    use opendst_world::components::NativeComponentKind;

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
            assert(TheNet:GetIsMasterSimulation() == true)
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

    #[test]
    fn the_sim_spatial_queries_lighting_poly_and_singletons() {
        let lua = Lua::new();
        let cfg = test_config(ShardKind::Master);
        let entities = Arc::new(Mutex::new(EntityStore::new()));
        let map = Arc::new(Mutex::new(ServerMap::from_raw(
            8,
            8,
            vec![world_tiles::GRASS; 64],
        )));
        let pf = Arc::new(Mutex::new(Pathfinder::new()));
        let nv = Arc::new(Mutex::new(NetVarStore::new()));
        let mut runtime_state = ServerRuntimeState::from_config(&cfg);
        runtime_state.connected_clients.push(ConnectedClient {
            userid: "KU_TEST1".into(),
            name: "Wilson".into(),
            prefab: "wilson".into(),
            admin: true,
            performance: 1,
            colour: [1.0, 0.5, 0.25, 1.0],
        });
        let st = Arc::new(Mutex::new(runtime_state));
        let bridge = SimWorldBridge::new(
            Arc::clone(&entities),
            map,
            pf,
            nv,
            Arc::clone(&st),
            PersistentStore::new(),
        );

        install_server_env_with_bridge(&lua, &cfg, &bridge).unwrap();

        let (g_near, g_far, g_burnt, g_light) = {
            let mut es = entities.lock().unwrap();
            es.ambient_light = [0.1, 0.1, 0.1];
            let a = es.create_entity().unwrap();
            let b = es.create_entity().unwrap();
            let c = es.create_entity().unwrap();
            let torch = es.create_entity().unwrap();
            for (g, x, z) in [(a, 1.0, 0.0), (b, 20.0, 0.0), (c, 2.0, 0.0), (torch, 0.0, 0.0)] {
                es.mark_component(g, NativeComponentKind::Transform);
                es.set_position(g, x, 0.0, z);
            }
            es.add_tag(a, "tree");
            es.add_tag(a, "choppable");
            es.add_tag(b, "tree");
            es.add_tag(c, "tree");
            es.add_tag(c, "burnt");
            let mut light = LightData::default();
            light.enabled = true;
            light.radius = 6.0;
            light.intensity = 0.8;
            light.falloff = 0.5;
            es.get_mut(torch).unwrap().light = Some(light);
            es.set_light_active(torch, true);
            (a, b, c, torch)
        };

        lua.globals()
            .set(
                "Ents",
                lua.load(&format!(
                    "return {{ [{g_near}] = {{ GUID = {g_near}, name = 'near' }}, [{g_far}] = {{ GUID = {g_far}, name = 'far' }}, [{g_burnt}] = {{ GUID = {g_burnt}, name = 'burnt' }}, [{g_light}] = {{ GUID = {g_light}, name = 'torch' }} }}"
                ))
                .eval::<Table>()
                .unwrap(),
            )
            .unwrap();

        lua.load(&format!(
            r#"
            -- FindEntities & CountEntities backed by FlatSpatialGrid
            local hits = TheSim:FindEntities(0, 0, 0, 5, {{ "tree" }}, {{ "burnt" }}, {{ "choppable" }})
            assert(#hits == 1 and hits[1].GUID == {g_near}, "expected only near tree")
            assert(TheSim:CountEntities(0, 0, 0, 5, {{ "tree" }}, {{ "burnt" }}) == 1)
            assert(TheSim:CountEntities(0, 0, 0, 30, {{ "tree" }}) == 3)

            -- RegisterFindTags + FindEntities_Registered
            local reg = TheSim:RegisterFindTags({{ "tree" }}, {{ "burnt" }}, nil)
            assert(reg >= 1)
            local reg_hits = TheSim:FindEntities_Registered(0, 0, 0, 30, reg)
            assert(#reg_hits == 2 and reg_hits[1].GUID == {g_near} and reg_hits[2].GUID == {g_far})
            assert(#TheSim:FindEntities_Registered(0, 0, 0, 30, 999) == 0)

            -- FindFirstEntityWithTag & GetNumberOfEntities
            assert(TheSim:FindFirstEntityWithTag("burnt").GUID == {g_burnt})
            assert(TheSim:FindFirstEntityWithTag("missing") == nil)
            assert(TheSim:GetNumberOfEntities() == 4)

            -- CreateEntity & SpawnPrefab
            local created = TheSim:CreateEntity()
            assert(type(created._guid) == "number" and created._guid > 0)
            assert(TheSim:GetNumberOfEntities() == 5)
            assert(TheSim:SpawnPrefab("log") == -1)
            function SpawnPrefabFromSim(name)
                if name == "log" then return 77 end
                return nil
            end
            assert(TheSim:SpawnPrefab("log") == 77)
            assert(TheSim:SpawnPrefab("nope") == -1)

            -- Lighting & ambient sync
            local near_l = TheSim:GetLightAtPoint(0, 0, 0)
            local far_l = TheSim:GetLightAtPoint(25, 0, 25)
            assert(near_l > 0.8 and far_l < 0.2, "unexpected light values: " .. near_l .. ", " .. far_l)
            TheSim:SetAmbientColour(0.25, 0.5, 0.75)
            local ar, ag, ab = TheSim:GetAmbientColour()
            assert(math.abs(ar - 0.25) < 1e-4 and math.abs(ag - 0.5) < 1e-4 and math.abs(ab - 0.75) < 1e-4)
            TheSim:SetVisualAmbientColour(0.4, 0.4, 0.4)
            local vr = TheSim:GetAmbientColour()
            assert(math.abs(vr - 0.4) < 1e-4)

            -- Real 2D ray-casting WorldPointInPoly (array pairs and x/y tables)
            local sq_arr = {{ {{0, 0}}, {{10, 0}}, {{10, 10}}, {{0, 10}} }}
            assert(TheSim:WorldPointInPoly(5, 5, sq_arr) == true)
            assert(TheSim:WorldPointInPoly(15, 5, sq_arr) == false)
            local sq_xy = {{ {{x=0, y=0}}, {{x=10, y=0}}, {{x=10, y=10}}, {{x=0, y=10}} }}
            assert(TheSim:WorldPointInPoly(2, 8, sq_xy) == true)
            assert(TheSim:WorldPointInPoly(-1, 2, sq_xy) == false)

            -- Settings, screen geometry, pause/step, passthrough codecs
            TheSim:SetSetting("misc", "bloom", true)
            assert(TheSim:GetSetting("misc", "bloom") == "true")
            assert(TheSim:GetLocalSetting("misc", "bloom") == "true")
            TheSim:SetSetting("misc", "bloom", nil)
            assert(TheSim:GetSetting("misc", "bloom") == nil)
            local sw, sh = TheSim:GetScreenSize()
            assert(sw == 1280 and sh == 720)
            local sx, sy, sz = TheSim:GetScreenPos(0, 0, 0)
            assert(sx == 640 and sy == 360 and sz == 0)
            assert(TheSim:IsDebugPaused() == false)
            TheSim:ToggleDebugPause()
            assert(TheSim:IsDebugPaused() == true)
            TheSim:Step()
            assert(TheSim:GetStep() == 1)
            assert(TheSim:DecodeAndUnzipString("abc") == "abc")
            local encoded = TheSim:ZipAndEncodeString("return {{underneath_tiles={{[1]=201,[2]=30}}}}")
            assert(encoded ~= "return {{underneath_tiles={{[1]=201,[2]=30}}}}")
            assert(TheSim:DecodeAndUnzipString(encoded) == "return {{underneath_tiles={{[1]=201,[2]=30}}}}")
            assert(TheSim:DecodeKleiData("raw") == "raw")

            -- TheNet client table, flags & announcements
            local clients = TheNet:GetClientTable()
            assert(#clients == 1 and clients[1].userid == "KU_TEST1" and clients[1].name == "Wilson" and clients[1].admin == true)
            local one = TheNet:GetClientTableForUser("KU_TEST1")
            assert(one ~= nil and one.prefab == "wilson")
            assert(TheNet:GetClientTableForUser("KU_NONE") == nil)
            assert(TheNet:GetServerMaxPlayers() == 6 and TheNet:GetDefaultMaxPlayers() == 6)
            assert(TheNet:GetServerName() == "forest")
            TheNet:SetCurrentSnapshot(9)
            assert(TheNet:GetCurrentSnapshot() == 9)
            TheNet:Say("hi")
            TheNet:AnnounceDeath("RIP")
            TheNet:AnnounceResurrect("Back")
            TheNet:AnnounceVoteResult("kick", 1)
            TheNet:SystemMessage("sys")

            -- TheInventory, TheItems, TheInputProxy, TheConfig, TheRawImgui
            TheInventory:AddRestrictedBuildFromLua("test_build")
            TheInventory:AddSkinLinkInput("a", "b")
            assert(TheInventory:HasDownloadedInventory() == false)
            assert(type(TheInventory:GetFullInventory()) == "table")
            assert(type(TheItems:GetIAPDefs()) == "table")
            assert(TheItems:GetBarterBuyPrice("x") == 0)
            assert(TheItems:IsBarterQueueEnabled() == false)
            assert(TheInputProxy:HasMappingChanged() == false)
            assert(TheConfig:IsEnabled("foo") == false)
            assert(TheConfig:GetValue("foo") == nil)
            assert(TheRawImgui:Text("ok") == nil)
        "#
        ))
        .exec()
        .unwrap();

        let state = st.lock().unwrap();
        assert_eq!(state.announcements.len(), 5);
        assert_eq!(state.snapshot, 9);
    }

    #[test]
    fn tile_range_save_buffer_ambient_and_spawn_prefab_guards() {
        let lua = Lua::new();
        let cfg = test_config(ShardKind::Master);
        let entities = Arc::new(Mutex::new(EntityStore::new()));
        let map = Arc::new(Mutex::new(ServerMap::from_raw(
            4,
            4,
            vec![world_tiles::GRASS; 16],
        )));
        let pf = Arc::new(Mutex::new(Pathfinder::new()));
        let nv = Arc::new(Mutex::new(NetVarStore::new()));
        let st = Arc::new(Mutex::new(ServerRuntimeState::from_config(&cfg)));
        let bridge = SimWorldBridge::new(
            Arc::clone(&entities),
            map,
            pf,
            nv,
            st,
            PersistentStore::new(),
        );

        install_server_env_with_bridge(&lua, &cfg, &bridge).unwrap();

        lua.load(
            r#"
            -- 1. TileGroupManager:SetValidTileRange validates order, overflow, and span cap.
            local gid = TileGroupManager:AddTileGroup()
            TileGroupManager:SetIsLandTileGroup(gid)
            TileGroupManager:SetValidTileRange(gid, 10, 12)
            assert(TileGroupManager:IsLandTile(10) == true and TileGroupManager:IsLandTile(13) == false)
            local ok_rev = pcall(function() TileGroupManager:SetValidTileRange(gid, 20, 10) end)
            assert(not ok_rev, "reversed range must error")
            local ok_big = pcall(function() TileGroupManager:SetValidTileRange(gid, 0, 65536) end)
            assert(not ok_big, "span exceeding 65536 tiles must error")
            local ok_ovf = pcall(function() TileGroupManager:SetValidTileRange(gid, -9223372036854775808, 1) end)
            assert(not ok_ovf, "i64 subtraction overflow must error")
            -- Boundary span of exactly 65536 tiles (0..=65535) succeeds.
            TileGroupManager:SetValidTileRange(gid, 0, 65535)
            assert(TileGroupManager:IsLandTile(65535) == true and TileGroupManager:IsLandTile(65536) == false)

            -- 2. Save buffer normal round-trip + max byte cap enforcement.
            TheSim:InitSaveString()
            TheSim:AppendSaveString("a,b,")
            TheSim:RemoveLastCommaSaveString()
            assert(TheSim:GetSaveString() == "a,b")
            TheSim:InitSaveString()
            local chunk = string.rep("x", 65 * 1024 * 1024)
            TheSim:AppendSaveString(chunk)
            local ok_cap, err_cap = pcall(function() TheSim:AppendSaveString(chunk) end)
            assert(not ok_cap and tostring(err_cap):find("max buffer size", 1), "must enforce save buffer cap")
            TheSim:InitSaveString()

            -- 3. SetAmbientColour / SetVisualAmbientColour reject NaN/Inf without mutating state.
            TheSim:SetAmbientColour(0.2, 0.3, 0.4)
            local nan = 0 / 0
            local inf = 1 / 0
            assert(not pcall(function() TheSim:SetAmbientColour(nan, 0.5, 0.5) end))
            assert(not pcall(function() TheSim:SetAmbientColour(0.5, inf, 0.5) end))
            assert(not pcall(function() TheSim:SetVisualAmbientColour(0.5, 0.5, -inf) end))
            local ar, ag, ab = TheSim:GetAmbientColour()
            assert(math.abs(ar - 0.2) < 1e-4 and math.abs(ag - 0.3) < 1e-4 and math.abs(ab - 0.4) < 1e-4)

            -- 4. SpawnPrefab uses raw_get: unset global returns -1 even under strict __index,
            --    while runtime errors inside SpawnPrefabFromSim still propagate.
            setmetatable(_G, {
                __index = function(_, k)
                    error("strict undeclared global: " .. tostring(k))
                end
            })
            assert(TheSim:SpawnPrefab("twigs") == -1)
            rawset(_G, "SpawnPrefabFromSim", function(name)
                if name == "boom" then error("spawn boom") end
                return 42
            end)
            assert(TheSim:SpawnPrefab("twigs") == 42)
            local ok_boom, err_boom = pcall(function() TheSim:SpawnPrefab("boom") end)
            assert(not ok_boom and tostring(err_boom):find("spawn boom", 1), "SpawnPrefab must propagate Lua errors")
            setmetatable(_G, nil)
        "#,
        )
        .exec()
        .unwrap();

        // Unit check on helper with small cap (no large allocation).
        let mut small = String::new();
        append_save_chunk(&mut small, "abcd", 5).unwrap();
        let err = append_save_chunk(&mut small, "ef", 5).unwrap_err();
        assert!(err.to_string().contains("max buffer size"));
        assert_eq!(small, "abcd");
    }
}
