//! `mlua::UserData` binding for all 56 `WorldSim` methods (48 direct + 8 aliased)
//! delegating to pure-Rust [`opendst_world::worldsim::WorldSimState`].
//!
//! Strictly per-world isolated (zero process-global statics) and follows
//! `docs/M1_WORLDSIM_CONTRACT.md` §2 exactly.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use mlua::{Function, Lua, MultiValue, RegistryKey, Table, UserData, UserDataMethods, Value};
use opendst_world::worldsim::{parse_node_type_str, world_tiles, WorldSimState};

use crate::{worldgen_env, LuaError, WorldGenConfig, WorldGenOutput};

/// Per-world Lua `UserData` handle wrapping [`WorldSimState`] and its optional
/// Lua callbacks (`SetResolveNoiseFunction`, `SetValidateGroundTileFunction`).
pub struct WorldSimHandle {
    state: Arc<Mutex<WorldSimState>>,
    state_gen: Arc<AtomicU64>,
    resolve_noise_fn: Option<RegistryKey>,
    validate_ground_fn: Option<RegistryKey>,
    /// Optional quiet/capture flag for `WorldSim:LuaPrint(...)`.
    log_lines: Arc<Mutex<Vec<String>>>,
    echo_lua_print: bool,
}

impl WorldSimHandle {
    /// Creates a fresh isolated `WorldSim` handle seeded with `seed`.
    pub fn new(seed: u64) -> Self {
        Self {
            state: Arc::new(Mutex::new(WorldSimState::new(seed))),
            state_gen: Arc::new(AtomicU64::new(0)),
            resolve_noise_fn: None,
            validate_ground_fn: None,
            log_lines: Arc::new(Mutex::new(Vec::new())),
            echo_lua_print: false,
        }
    }

    /// Creates a handle that also forwards `WorldSim:LuaPrint(...)` to stderr.
    pub fn with_echo(mut self, echo: bool) -> Self {
        self.echo_lua_print = echo;
        self
    }

    /// Shared handle to the underlying pure-Rust [`WorldSimState`].
    pub fn state(&self) -> Arc<Mutex<WorldSimState>> {
        Arc::clone(&self.state)
    }

    /// Shared mutation generation counter bumped on every mutating `WorldSim` call.
    pub fn state_generation(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.state_gen)
    }

    /// Shared buffer capturing lines sent through `WorldSim:LuaPrint(...)`.
    pub fn log_lines(&self) -> Arc<Mutex<Vec<String>>> {
        Arc::clone(&self.log_lines)
    }

    fn lock_state(&self) -> mlua::Result<std::sync::MutexGuard<'_, WorldSimState>> {
        self.state
            .lock()
            .map_err(|_| mlua::Error::RuntimeError("WorldSim state mutex poisoned".to_string()))
    }

    fn lock_state_mut(&self) -> mlua::Result<std::sync::MutexGuard<'_, WorldSimState>> {
        let guard = self.lock_state()?;
        self.state_gen.fetch_add(1, Ordering::SeqCst);
        Ok(guard)
    }
}

fn value_to_f64(v: &Value, default: f64) -> f64 {
    match v {
        Value::Integer(i) => *i as f64,
        Value::Number(n) if n.is_finite() => *n,
        _ => default,
    }
}

fn value_to_i32(v: &Value, default: i32) -> i32 {
    match v {
        Value::Integer(i) => (*i).clamp(i32::MIN as i64, i32::MAX as i64) as i32,
        Value::Number(n) if n.is_finite() => n.round().clamp(i32::MIN as f64, i32::MAX as f64) as i32,
        _ => default,
    }
}

fn value_to_u16(v: &Value, default: u16) -> u16 {
    match v {
        Value::Integer(i) => (*i).clamp(0, u16::MAX as i64) as u16,
        Value::Number(n) if n.is_finite() => n.round().clamp(0.0, u16::MAX as f64) as u16,
        _ => default,
    }
}

fn value_to_u32(v: &Value, default: u32) -> u32 {
    match v {
        Value::Integer(i) => (*i).clamp(0, u32::MAX as i64) as u32,
        Value::Number(n) if n.is_finite() => n.round().clamp(0.0, u32::MAX as f64) as u32,
        _ => default,
    }
}

fn value_to_bool(v: &Value, default: bool) -> bool {
    match v {
        Value::Boolean(b) => *b,
        Value::Integer(i) => *i != 0,
        Value::Number(n) => *n != 0.0,
        Value::Nil => default,
        _ => true,
    }
}

fn value_to_string_lossy(v: &Value) -> String {
    match v {
        Value::String(s) => s.to_str().map(|sv| sv.to_string()).unwrap_or_default(),
        Value::Integer(i) => i.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Boolean(b) => b.to_string(),
        Value::Nil => "nil".to_string(),
        other => other.type_name().to_string(),
    }
}

const MAX_LUA_SEQ_LEN: usize = 1_000_000;
const INITIAL_SEQ_CAP: usize = 4096;

fn checked_seq_len(tbl: &Table, label: &str) -> mlua::Result<usize> {
    let len = tbl.raw_len();
    if len > MAX_LUA_SEQ_LEN {
        return Err(mlua::Error::RuntimeError(format!(
            "{label} sequence length {len} exceeds cap {MAX_LUA_SEQ_LEN}"
        )));
    }
    Ok(len)
}

fn read_string_vec(v: &Value) -> mlua::Result<Vec<String>> {
    let Value::Table(tbl) = v else {
        return Ok(Vec::new());
    };
    let len = checked_seq_len(tbl, "read_string_vec")?;
    let mut out = Vec::with_capacity(len.min(INITIAL_SEQ_CAP));
    for i in 1..=len {
        let item: Value = tbl.raw_get(i as i64)?;
        match item {
            Value::Nil => break,
            Value::String(s) => out.push(s.to_str()?.to_string()),
            _ => {}
        }
    }
    Ok(out)
}

fn read_opt_u16_vec(v: &Value) -> mlua::Result<Option<Vec<u16>>> {
    let Value::Table(tbl) = v else {
        return Ok(None);
    };
    let len = checked_seq_len(tbl, "read_opt_u16_vec")?;
    let mut out = Vec::with_capacity(len.min(INITIAL_SEQ_CAP));
    for i in 1..=len {
        let item: Value = tbl.raw_get(i as i64)?;
        if matches!(item, Value::Nil) {
            break;
        }
        out.push(value_to_u16(&item, 0));
    }
    Ok(Some(out))
}

fn read_levels_vec(v: &Value) -> mlua::Result<Vec<(u16, f64)>> {
    let Value::Table(tbl) = v else {
        return Ok(Vec::new());
    };
    let len = checked_seq_len(tbl, "read_levels_vec")?;
    let mut out = Vec::with_capacity(len.min(INITIAL_SEQ_CAP));
    for i in 1..=len {
        let entry: Value = tbl.raw_get(i as i64)?;
        match entry {
            Value::Nil => break,
            Value::Table(pair) => {
                let tile_v: Value = pair.raw_get(1)?;
                let level_v: Value = pair.raw_get(2)?;
                out.push((value_to_u16(&tile_v, 0), value_to_f64(&level_v, 0.0)));
            }
            _ => {}
        }
    }
    Ok(out)
}

fn vec_i32_to_lua_table(lua: &Lua, items: &[i32]) -> mlua::Result<Table> {
    let tbl = lua.create_table_with_capacity(items.len(), 0)?;
    for (i, &val) in items.iter().enumerate() {
        tbl.raw_set((i + 1) as i64, val)?;
    }
    Ok(tbl)
}

fn vec_u16_to_lua_table(lua: &Lua, items: &[u16]) -> mlua::Result<Table> {
    let tbl = lua.create_table_with_capacity(items.len(), 0)?;
    for (i, &val) in items.iter().enumerate() {
        tbl.raw_set((i + 1) as i64, val as i32)?;
    }
    Ok(tbl)
}

fn vec_f64_to_lua_table(lua: &Lua, items: &[f64]) -> mlua::Result<Table> {
    let tbl = lua.create_table_with_capacity(items.len(), 0)?;
    for (i, &val) in items.iter().enumerate() {
        tbl.raw_set((i + 1) as i64, val)?;
    }
    Ok(tbl)
}

fn vec_string_to_lua_table(lua: &Lua, items: &[String]) -> mlua::Result<Table> {
    let tbl = lua.create_table_with_capacity(items.len(), 0)?;
    for (i, val) in items.iter().enumerate() {
        tbl.raw_set((i + 1) as i64, val.as_str())?;
    }
    Ok(tbl)
}

fn format_lua_args(args: &MultiValue) -> String {
    let mut parts = Vec::with_capacity(args.len());
    for v in args.iter() {
        parts.push(value_to_string_lossy(v));
    }
    parts.join("\t")
}

impl UserData for WorldSimHandle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // 1. AddChild(parent_id, child_id, ground_tile, r, g, b, a, [node_type], [internal_type])
        methods.add_method_mut("AddChild", |_, this, args: MultiValue| {
            let parent_id = args
                .get(0)
                .map(value_to_string_lossy)
                .unwrap_or_else(|| "root".to_string());
            let child_id = args.get(1).map(value_to_string_lossy).unwrap_or_default();
            let ground_tile = args
                .get(2)
                .map(|v| value_to_u16(v, world_tiles::IMPASSABLE))
                .unwrap_or(world_tiles::IMPASSABLE);
            let r = args.get(3).map(|v| value_to_f64(v, 0.0)).unwrap_or(0.0);
            let g = args.get(4).map(|v| value_to_f64(v, 0.0)).unwrap_or(0.0);
            let b = args.get(5).map(|v| value_to_f64(v, 0.0)).unwrap_or(0.0);
            let a = args.get(6).map(|v| value_to_f64(v, 1.0)).unwrap_or(1.0);
            let node_type = match args.get(7) {
                Some(Value::String(s)) => parse_node_type_str(&s.to_str()?),
                Some(Value::Integer(_)) | Some(Value::Number(_)) => {
                    value_to_i32(args.get(7).unwrap(), 0)
                }
                _ => 0,
            };
            let internal_type = args.get(8).map(|v| value_to_i32(v, 1)).unwrap_or(1);

            this.lock_state_mut()?.add_child(
                &parent_id,
                &child_id,
                ground_tile,
                r,
                g,
                b,
                a,
                node_type,
                internal_type,
            );
            Ok(())
        });

        // 2. AddExternalLink(node1_id, node2_id)
        methods.add_method_mut("AddExternalLink", |_, this, (n1, n2): (String, String)| {
            this.lock_state_mut()?.add_external_link(&n1, &n2);
            Ok(())
        });

        // 3. AddLink(node1_id, node2_id)
        methods.add_method_mut("AddLink", |_, this, (n1, n2): (String, String)| {
            this.lock_state_mut()?.add_link(&n1, &n2);
            Ok(())
        });

        // 4. AppendSaveString(chunk) [aliased via sim in dumper.lua]
        methods.add_method_mut("AppendSaveString", |_, this, chunk: Value| {
            let s = value_to_string_lossy(&chunk);
            this.lock_state_mut()?.append_save_string(&s);
            Ok(())
        });

        // 5. ClearNodeLinks(node_id)
        methods.add_method_mut("ClearNodeLinks", |_, this, node_id: String| {
            this.lock_state_mut()?.clear_node_links(&node_id);
            Ok(())
        });

        // 6. ClearSafeFromDisconnect()
        methods.add_method_mut("ClearSafeFromDisconnect", |_, this, ()| {
            this.lock_state_mut()?.clear_safe_from_disconnect();
            Ok(())
        });

        // 7. ConvertToTileMap(min_size)
        methods.add_method_mut("ConvertToTileMap", |lua, this, min_size: f64| {
            let resolve_fn = match &this.resolve_noise_fn {
                Some(key) => Some(lua.registry_value::<Function>(key)?),
                None => None,
            };
            let validate_fn = match &this.validate_ground_fn {
                Some(key) => Some(lua.registry_value::<Function>(key)?),
                None => None,
            };

            let (mut state, gen_before) = {
                let guard = this.lock_state()?;
                (guard.clone(), this.state_gen.load(Ordering::SeqCst))
            };
            let callback_err: std::cell::RefCell<Option<mlua::Error>> =
                std::cell::RefCell::new(None);
            {
                let mut rn = |tile: u16, noise: f64| -> u16 {
                    if callback_err.borrow().is_some() {
                        return world_tiles::DIRT;
                    }
                    if let Some(ref f) = resolve_fn {
                        match f.call::<u16>((tile, noise)) {
                            Ok(resolved) => resolved,
                            Err(err) => {
                                *callback_err.borrow_mut() = Some(err);
                                world_tiles::DIRT
                            }
                        }
                    } else {
                        world_tiles::DIRT
                    }
                };
                let mut vg = |tile: u16| -> u16 {
                    if callback_err.borrow().is_some() {
                        return tile;
                    }
                    if let Some(ref f) = validate_fn {
                        match f.call::<u16>(tile) {
                            Ok(validated) => validated,
                            Err(err) => {
                                *callback_err.borrow_mut() = Some(err);
                                tile
                            }
                        }
                    } else {
                        tile
                    }
                };
                state.convert_to_tile_map(min_size.round() as i32, &mut rn, &mut vg);
            }
            if let Some(err) = callback_err.into_inner() {
                return Err(err);
            }
            let mut guard = this.lock_state()?;
            if this.state_gen.load(Ordering::SeqCst) != gen_before {
                return Err(mlua::Error::RuntimeError(
                    "WorldSim state was re-entrantly mutated during ConvertToTileMap callback"
                        .to_string(),
                ));
            }
            *guard = state;
            this.state_gen.fetch_add(1, Ordering::SeqCst);
            Ok(())
        });

        // 8. CreateNodeIdTileMap(ids)
        methods.add_method_mut("CreateNodeIdTileMap", |_, this, ids_val: Value| {
            let ids = read_string_vec(&ids_val)?;
            this.lock_state_mut()?.create_node_id_tile_map(&ids);
            Ok(())
        });

        // 9. DetectDisconnect() -> replace_count
        methods.add_method_mut("DetectDisconnect", |_, this, ()| {
            let count = this.lock_state_mut()?.detect_disconnect();
            Ok(count)
        });

        // 10. DrawCellLine(node1_id, node2_id, conn_type, ground_tile, [width], [safe])
        methods.add_method_mut("DrawCellLine", |_, this, args: MultiValue| {
            let n1 = args.get(0).map(value_to_string_lossy).unwrap_or_default();
            let n2 = args.get(1).map(value_to_string_lossy).unwrap_or_default();
            let conn_type = args.get(2).map(|v| value_to_i32(v, 1)).unwrap_or(1);
            let ground_tile = args
                .get(3)
                .map(|v| value_to_u16(v, world_tiles::BRICK))
                .unwrap_or(world_tiles::BRICK);
            let width = match args.get(4) {
                Some(Value::Integer(i)) => Some(*i as f64),
                Some(Value::Number(n)) if n.is_finite() => Some(*n),
                _ => None,
            };
            let safe = args.get(5).map(|v| value_to_bool(v, false)).unwrap_or(false);
            this.lock_state_mut()?
                .draw_cell_line(&n1, &n2, conn_type, ground_tile, width, safe);
            Ok(())
        });

        // 11. DrawGroundLine(x1, y1, x2, y2, ground_tile, [overwrite], [mark_safe])
        methods.add_method_mut("DrawGroundLine", |_, this, args: MultiValue| {
            let x1 = args.get(0).map(|v| value_to_f64(v, 0.0)).unwrap_or(0.0);
            let y1 = args.get(1).map(|v| value_to_f64(v, 0.0)).unwrap_or(0.0);
            let x2 = args.get(2).map(|v| value_to_f64(v, 0.0)).unwrap_or(0.0);
            let y2 = args.get(3).map(|v| value_to_f64(v, 0.0)).unwrap_or(0.0);
            let ground_tile = args
                .get(4)
                .map(|v| value_to_u16(v, world_tiles::DIRT))
                .unwrap_or(world_tiles::DIRT);
            let overwrite = args.get(5).map(|v| value_to_bool(v, true)).unwrap_or(true);
            let mark_safe = args.get(6).map(|v| value_to_bool(v, false)).unwrap_or(false);
            this.lock_state_mut()?
                .draw_ground_line(x1, y1, x2, y2, ground_tile, overwrite, mark_safe);
            Ok(())
        });

        // 12. DrawRoads(join_islands, road_tile)
        methods.add_method_mut(
            "DrawRoads",
            |_, this, (join_islands, road_tile): (Value, Value)| {
                let join = value_to_bool(&join_islands, false);
                let tile = value_to_u16(&road_tile, world_tiles::DIRT);
                this.lock_state_mut()?.draw_roads(join, tile);
                Ok(())
            },
        );

        // 13. ForceConnectivity(join_islands, is_cave, bridge_tile)
        methods.add_method_mut(
            "ForceConnectivity",
            |lua, this, (join_islands, is_cave, bridge_tile): (Value, Value, Value)| {
                let join = value_to_bool(&join_islands, false);
                let cave = value_to_bool(&is_cave, false);
                let tile = value_to_u16(&bridge_tile, world_tiles::ROCKY);

                let validate_fn = match &this.validate_ground_fn {
                    Some(key) => Some(lua.registry_value::<Function>(key)?),
                    None => None,
                };
                let (mut state, gen_before) = {
                    let guard = this.lock_state()?;
                    (guard.clone(), this.state_gen.load(Ordering::SeqCst))
                };
                let mut callback_err: Option<mlua::Error> = None;
                {
                    let mut vg = |t: u16| -> u16 {
                        if callback_err.is_some() {
                            return t;
                        }
                        if let Some(ref f) = validate_fn {
                            match f.call::<u16>(t) {
                                Ok(validated) => validated,
                                Err(err) => {
                                    callback_err = Some(err);
                                    t
                                }
                            }
                        } else {
                            t
                        }
                    };
                    state.force_connectivity(join, cave, tile, &mut vg);
                }
                if let Some(err) = callback_err {
                    return Err(err);
                }
                let mut guard = this.lock_state()?;
                if this.state_gen.load(Ordering::SeqCst) != gen_before {
                    return Err(mlua::Error::RuntimeError(
                        "WorldSim state was re-entrantly mutated during ForceConnectivity callback"
                            .to_string(),
                    ));
                }
                *guard = state;
                this.state_gen.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        );

        // 14. GenerateBlendedMap(kernel_size, sigma, levels, default_val)
        //     -> (grid_0_indexed, width, height) [aliased via world in ocean_gen.lua]
        methods.add_method(
            "GenerateBlendedMap",
            |lua, this, (kernel_size, sigma, levels_val, default_val): (Value, Value, Value, Value)| {
                let k = value_to_i32(&kernel_size, 15);
                let s = value_to_f64(&sigma, 2.0);
                let levels = read_levels_vec(&levels_val)?;
                let def = value_to_f64(&default_val, 0.0);

                let (grid, w, h) = this
                    .lock_state()?
                    .generate_blended_map(k, s, &levels, def);

                // Contract (`scripts/map/ocean_gen.lua:299-301`): MUST be 0-indexed!
                let tbl = lua.create_table_with_capacity(grid.len(), 1)?;
                for (idx, &val) in grid.iter().enumerate() {
                    tbl.raw_set(idx as i64, val)?;
                }
                Ok((tbl, w as i32, h as i32))
            },
        );

        // 15. GenerateSessionIdentifier() -> 16-char uppercase hex string
        methods.add_method_mut("GenerateSessionIdentifier", |_, this, ()| {
            let sid = this.lock_state_mut()?.generate_session_identifier();
            Ok(sid)
        });

        // 16. GetChildrenForSite(site_id) -> 1-indexed array of child site IDs
        methods.add_method("GetChildrenForSite", |lua, this, site_id: String| {
            let children = this.lock_state()?.get_children_for_site(&site_id);
            vec_string_to_lua_table(lua, &children)
        });

        // 17. GetEncodedMap(join_islands) -> (tiles, tiledata, nav, adj, nodeidtilemap)
        methods.add_method("GetEncodedMap", |_, this, join_islands: Value| {
            let join = value_to_bool(&join_islands, false);
            let encoded = this.lock_state()?.get_encoded_map(join);
            Ok((
                encoded.tiles,
                encoded.tiledata,
                encoded.nav,
                encoded.adj,
                encoded.nodeidtilemap,
            ))
        });

        // 18. GetPointsForMetaMaze(maze_tile_size, node_ids) -> (xs, ys, types)
        methods.add_method_mut(
            "GetPointsForMetaMaze",
            |lua, this, (maze_tile_size, node_ids_val): (Value, Value)| {
                let tile_sz = value_to_i32(&maze_tile_size, 8);
                let node_ids = read_string_vec(&node_ids_val)?;
                let pts = this
                    .lock_state_mut()?
                    .get_points_for_meta_maze(tile_sz, &node_ids);
                Ok((
                    vec_i32_to_lua_table(lua, &pts.xs)?,
                    vec_i32_to_lua_table(lua, &pts.ys)?,
                    vec_i32_to_lua_table(lua, &pts.types)?,
                ))
            },
        );

        // 19. GetPointsForSite(site_id) -> (xs, ys, types)
        methods.add_method_mut("GetPointsForSite", |lua, this, site_id: String| {
            let pts = this.lock_state_mut()?.get_points_for_site(&site_id);
            Ok((
                vec_i32_to_lua_table(lua, &pts.xs)?,
                vec_i32_to_lua_table(lua, &pts.ys)?,
                vec_u16_to_lua_table(lua, &pts.types)?,
            ))
        });

        // 20. GetRoad(road_idx, join_islands) -> (num_roads, weight, xs, ys)
        methods.add_method(
            "GetRoad",
            |lua, this, (road_idx, join_islands): (Value, Value)| {
                let idx = value_to_i32(&road_idx, 0);
                let join = value_to_bool(&join_islands, false);
                let res = this.lock_state()?.get_road(idx, join);
                Ok((
                    res.num_roads,
                    res.weight,
                    vec_f64_to_lua_table(lua, &res.xs)?,
                    vec_f64_to_lua_table(lua, &res.ys)?,
                ))
            },
        );

        // 21. GetSaveString() -> string [aliased via sim in dumper.lua]
        methods.add_method_mut("GetSaveString", |_, this, ()| {
            Ok(this.lock_state_mut()?.get_save_string())
        });

        // 22. GetSite(site_id) -> (x, y)
        methods.add_method("GetSite", |_, this, site_id: String| {
            Ok(this.lock_state()?.get_site(&site_id))
        });

        // 23. GetSiteArea(site_id) -> i32
        methods.add_method("GetSiteArea", |_, this, site_id: String| {
            Ok(this.lock_state()?.get_site_area(&site_id))
        });

        // 24. GetSiteCentroid(site_id) -> (cx, cy)
        methods.add_method("GetSiteCentroid", |_, this, site_id: String| {
            Ok(this.lock_state()?.get_site_centroid(&site_id))
        });

        // 25. GetSitePolygon(site_id) -> (poly_x, poly_y)
        methods.add_method("GetSitePolygon", |lua, this, site_id: String| {
            let (px, py) = this.lock_state()?.get_site_polygon(&site_id);
            Ok((
                vec_f64_to_lua_table(lua, &px)?,
                vec_f64_to_lua_table(lua, &py)?,
            ))
        });

        // 26. GetTile(x, y) -> u16
        methods.add_method("GetTile", |_, this, (x, y): (f64, f64)| {
            Ok(this.lock_state()?.get_tile(x, y))
        });

        // 27. GetVisualTileAtPosition(x, y) -> u16
        methods.add_method("GetVisualTileAtPosition", |_, this, (x, y): (f64, f64)| {
            Ok(this.lock_state()?.get_visual_tile_at_position(x, y))
        });

        // 28. GetWorldSize() -> (width, height)
        methods.add_method("GetWorldSize", |_, this, ()| {
            Ok(this.lock_state()?.get_world_size())
        });

        // 29. GetWormholes(node1_id, node2_id) -> (x1, y1, x2, y2) | (nil, nil, nil, nil)
        methods.add_method_mut(
            "GetWormholes",
            |_, this, (n1, n2): (String, String)| match this.lock_state_mut()?.get_wormholes(&n1, &n2) {
                Some((x1, y1, x2, y2)) => Ok((Some(x1), Some(y1), Some(x2), Some(y2))),
                None => Ok((None, None, None, None)),
            },
        );

        // 30. GetWormholesExtra() -> (wx1, wy1, wx2, wy2)
        methods.add_method("GetWormholesExtra", |lua, this, ()| {
            let ex = this.lock_state()?.get_wormholes_extra();
            Ok((
                vec_f64_to_lua_table(lua, &ex.wx1)?,
                vec_f64_to_lua_table(lua, &ex.wy1)?,
                vec_f64_to_lua_table(lua, &ex.wx2)?,
                vec_f64_to_lua_table(lua, &ex.wy2)?,
            ))
        });

        // 31. InitSaveString() [aliased via sim in dumper.lua]
        methods.add_method_mut("InitSaveString", |_, this, ()| {
            this.lock_state_mut()?.init_save_string();
            Ok(())
        });

        // 32. IsTileReserved(x, y) -> bool [aliased via world in ocean_gen.lua]
        methods.add_method("IsTileReserved", |_, this, (x, y): (f64, f64)| {
            Ok(this.lock_state()?.is_tile_reserved(x, y))
        });

        // 33. LuaPrint(...)
        methods.add_method("LuaPrint", |_, this, args: MultiValue| {
            let msg = format_lua_args(&args);
            if this.echo_lua_print {
                eprintln!("[worldgen] {msg}");
            }
            if let Ok(mut logs) = this.log_lines.lock() {
                // Keep log buffer bounded in case a script prints verbosely.
                if logs.len() >= 2000 {
                    logs.drain(0..500);
                }
                logs.push(msg.clone());
            }
            this.lock_state()?.debug_log(&msg);
            Ok(())
        });

        // 34. MakeSafeFromDisconnect(x, y)
        methods.add_method_mut("MakeSafeFromDisconnect", |_, this, (x, y): (f64, f64)| {
            this.lock_state_mut()?.make_safe_from_disconnect(x, y);
            Ok(())
        });

        // 35. PointInSite(site_id, x, y) -> bool
        methods.add_method(
            "PointInSite",
            |_, this, (site_id, x, y): (String, f64, f64)| {
                Ok(this.lock_state()?.point_in_site(&site_id, x, y))
            },
        );

        // 36. RemoveLastCommaSaveString() [aliased via sim in dumper.lua]
        methods.add_method_mut("RemoveLastCommaSaveString", |_, this, ()| {
            this.lock_state_mut()?.remove_last_comma_save_string();
            Ok(())
        });

        // 37. ReplaceSingleNonLandTiles()
        methods.add_method_mut("ReplaceSingleNonLandTiles", |_, this, ()| {
            this.lock_state_mut()?.replace_single_non_land_tiles();
            Ok(())
        });

        // 38. ReserveSpace(node_id, size, start_mask, fill_mask, layout_position, [tiles])
        //     -> (rcx, rcy) | (nil, nil) [aliased via world in object_layout.lua]
        methods.add_method_mut("ReserveSpace", |_, this, args: MultiValue| {
            let node_id = args.get(0).map(value_to_string_lossy).unwrap_or_default();
            let size = args.get(1).map(|v| value_to_f64(v, 0.5)).unwrap_or(0.5);
            let start_mask = args.get(2).map(|v| value_to_i32(v, 0)).unwrap_or(0);
            let fill_mask = args.get(3).map(|v| value_to_i32(v, 0)).unwrap_or(0);
            let layout_pos = args.get(4).map(|v| value_to_i32(v, 0)).unwrap_or(0);
            let tiles = match args.get(5) {
                Some(v) => read_opt_u16_vec(v)?,
                None => None,
            };
            match this.lock_state_mut()?.reserve_space(
                &node_id,
                size,
                start_mask,
                fill_mask,
                layout_pos,
                tiles.as_deref(),
            ) {
                Some((rcx, rcy)) => Ok((Some(rcx), Some(rcy))),
                None => Ok((None, None)),
            }
        });

        // 39. ReserveTile(x, y)
        methods.add_method_mut("ReserveTile", |_, this, (x, y): (f64, f64)| {
            this.lock_state_mut()?.reserve_tile(x, y);
            Ok(())
        });

        // 40. ResetAll()
        methods.add_method_mut("ResetAll", |_, this, ()| {
            this.lock_state_mut()?.reset_all();
            Ok(())
        });

        // 41. RunCA(site_id, iterations, seed_mode, num_random_points)
        methods.add_method_mut(
            "RunCA",
            |_, this, (site_id, iterations, seed_mode, num_random_points): (String, Value, Value, Value)| {
                let iters = value_to_i32(&iterations, 6);
                let mode = value_to_i32(&seed_mode, 1);
                let pts = value_to_i32(&num_random_points, 1);
                this.lock_state_mut()?.run_ca(&site_id, iters, mode, pts);
                Ok(())
            },
        );

        // 42. RunMaze(maze_type, num_loops, wall_tile, floor_tile, node_ids) -> (xs, ys, types)
        methods.add_method_mut(
            "RunMaze",
            |lua, this, (maze_type_v, num_loops_v, wall_v, floor_v, node_ids_v): (Value, Value, Value, Value, Value)| {
                let mt = value_to_i32(&maze_type_v, 3);
                let loops = value_to_i32(&num_loops_v, 0);
                let wall = value_to_u16(&wall_v, world_tiles::IMPASSABLE);
                let floor = value_to_u16(&floor_v, world_tiles::BRICK);
                let node_ids = read_string_vec(&node_ids_v)?;
                let pts = this
                    .lock_state_mut()?
                    .run_maze(mt, loops, wall, floor, &node_ids);
                Ok((
                    vec_i32_to_lua_table(lua, &pts.xs)?,
                    vec_i32_to_lua_table(lua, &pts.ys)?,
                    vec_i32_to_lua_table(lua, &pts.types)?,
                ))
            },
        );

        // 43. SeparateIslands()
        methods.add_method_mut("SeparateIslands", |_, this, ()| {
            this.lock_state_mut()?.separate_islands();
            Ok(())
        });

        // 44. SetPointsBarrenOrReservedTile(tile_id)
        methods.add_method_mut("SetPointsBarrenOrReservedTile", |_, this, tile_id: Value| {
            this.lock_state_mut()?
                .set_points_barren_or_reserved_tile(value_to_u16(&tile_id, world_tiles::ROAD));
            Ok(())
        });

        // 45. SetResolveNoiseFunction(fn)
        methods.add_method_mut("SetResolveNoiseFunction", |lua, this, func: Value| {
            if let Some(old_key) = this.resolve_noise_fn.take() {
                let _ = lua.remove_registry_value(old_key);
            }
            this.resolve_noise_fn = match func {
                Value::Function(f) => Some(lua.create_registry_value(f)?),
                _ => None,
            };
            Ok(())
        });

        // 46. SetRoadParameters(subdivs, min_w, max_w, min_edge_w, max_edge_w, jitter_scale)
        methods.add_method_mut("SetRoadParameters", |_, this, args: MultiValue| {
            let subdivs = args.get(0).map(|v| value_to_i32(v, 50)).unwrap_or(50);
            let min_w = args.get(1).map(|v| value_to_f64(v, 2.0)).unwrap_or(2.0);
            let max_w = args.get(2).map(|v| value_to_f64(v, 3.0)).unwrap_or(3.0);
            let min_edge_w = args.get(3).map(|v| value_to_f64(v, 0.5)).unwrap_or(0.5);
            let max_edge_w = args.get(4).map(|v| value_to_f64(v, 1.0)).unwrap_or(1.0);
            let jitter = args.get(5).map(|v| value_to_f64(v, 1.0)).unwrap_or(1.0);
            this.lock_state_mut()?
                .set_road_parameters(subdivs, min_w, max_w, min_edge_w, max_edge_w, jitter);
            Ok(())
        });

        // 47. SetSiteFlags(site_id, flags)
        methods.add_method_mut("SetSiteFlags", |_, this, (site_id, flags): (String, Value)| {
            this.lock_state_mut()?
                .set_site_flags(&site_id, value_to_u32(&flags, 0));
            Ok(())
        });

        // 48. SetTile(x, y, tile_id, [reserve])
        methods.add_method_mut("SetTile", |_, this, args: MultiValue| {
            let x = args.get(0).map(|v| value_to_f64(v, 0.0)).unwrap_or(0.0);
            let y = args.get(1).map(|v| value_to_f64(v, 0.0)).unwrap_or(0.0);
            let tile_id = args
                .get(2)
                .map(|v| value_to_u16(v, world_tiles::IMPASSABLE))
                .unwrap_or(world_tiles::IMPASSABLE);
            let reserve = args.get(3).map(|v| value_to_bool(v, false)).unwrap_or(false);
            this.lock_state_mut()?.set_tile(x, y, tile_id, reserve);
            Ok(())
        });

        // 49. SetTileNodeId(x, y, node_index) [aliased via world in ocean_gen.lua]
        methods.add_method_mut("SetTileNodeId", |_, this, (x, y, node_index): (f64, f64, Value)| {
            this.lock_state_mut()?
                .set_tile_node_id(x, y, value_to_u16(&node_index, 0));
            Ok(())
        });

        // 50. SetValidateGroundTileFunction(fn)
        methods.add_method_mut("SetValidateGroundTileFunction", |lua, this, func: Value| {
            if let Some(old_key) = this.validate_ground_fn.take() {
                let _ = lua.remove_registry_value(old_key);
            }
            this.validate_ground_fn = match func {
                Value::Function(f) => Some(lua.create_registry_value(f)?),
                _ => None,
            };
            Ok(())
        });

        // 51. SetWorldSize(width, height)
        methods.add_method_mut("SetWorldSize", |_, this, (w, h): (Value, Value)| {
            this.lock_state_mut()?
                .set_world_size(value_to_i32(&w, 425), value_to_i32(&h, 425));
            Ok(())
        });

        // 52. ShowDebugItems(items)
        methods.add_method("ShowDebugItems", |_, this, _items: Value| {
            this.lock_state()?.show_debug_items();
            Ok(())
        });

        // 53. WorldGen_AddNewPositions()
        methods.add_method_mut("WorldGen_AddNewPositions", |_, this, ()| {
            this.lock_state_mut()?.world_gen_add_new_positions();
            Ok(())
        });

        // 54. WorldGen_Commit() -> bool
        methods.add_method_mut("WorldGen_Commit", |_, this, ()| {
            Ok(this.lock_state_mut()?.world_gen_commit())
        });

        // 55. WorldGen_InitializeNodePoints()
        methods.add_method_mut("WorldGen_InitializeNodePoints", |_, this, ()| {
            this.lock_state_mut()?.world_gen_initialize_node_points();
            Ok(())
        });

        // 56. WorldGen_VoronoiPass(iterations)
        methods.add_method_mut("WorldGen_VoronoiPass", |_, this, iterations: Value| {
            this.lock_state_mut()?
                .world_gen_voronoi_pass(value_to_i32(&iterations, 100));
            Ok(())
        });
    }
}

/// Installs a fresh per-world `WorldSim` userdata global on `lua`.
pub fn install_worldsim(lua: &Lua, seed: u64) -> Result<WorldSimHandle, LuaError> {
    install_worldsim_with_echo(lua, seed, false)
}

/// Installs a fresh per-world `WorldSim` userdata global on `lua`, optionally
/// echoing `WorldSim:LuaPrint(...)` lines to stderr.
pub fn install_worldsim_with_echo(
    lua: &Lua,
    seed: u64,
    echo: bool,
) -> Result<WorldSimHandle, LuaError> {
    let handle = WorldSimHandle::new(seed).with_echo(echo);
    let state_ref = handle.state();
    let gen_ref = handle.state_generation();
    let logs_ref = handle.log_lines();
    let ud = lua.create_userdata(handle)?;
    lua.globals().set("WorldSim", ud)?;
    Ok(WorldSimHandle {
        state: state_ref,
        state_gen: gen_ref,
        resolve_noise_fn: None,
        validate_ground_fn: None,
        log_lines: logs_ref,
        echo_lua_print: echo,
    })
}

/// Executes official unmodified DST `scripts/worldgen_main.lua` inside `lua`
/// using `provider` and returns the extracted [`WorldGenOutput`].
pub(crate) fn run_worldgen_main(
    lua: &Lua,
    config: &WorldGenConfig,
    exec_script: impl FnOnce(&str) -> Result<Value, LuaError>,
) -> Result<WorldGenOutput, LuaError> {
    run_worldgen_main_with_hook(lua, config, |_| Ok(()), exec_script)
}

/// Executes official DST `scripts/worldgen_main.lua` after installing worldgen globals
/// and `WorldSim`, invoking `pre_gen_hook(lua)` inside the prepared worldgen VM before
/// `scripts/worldgen_main.lua` runs.
pub(crate) fn run_worldgen_main_with_hook<F>(
    lua: &Lua,
    config: &WorldGenConfig,
    pre_gen_hook: F,
    exec_script: impl FnOnce(&str) -> Result<Value, LuaError>,
) -> Result<WorldGenOutput, LuaError>
where
    F: FnOnce(&Lua) -> Result<(), LuaError>,
{
    worldgen_env::install_worldgen_globals(lua, config)?;
    let ws_ref = install_worldsim_with_echo(lua, config.seed as u64, false)?;
    pre_gen_hook(lua)?;
    let result = exec_script("scripts/worldgen_main.lua")?;
    match worldgen_env::extract_worldgen_output(lua, result, config) {
        Ok(out) => Ok(out),
        Err(err) => {
            let tail = ws_ref
                .log_lines()
                .lock()
                .map(|lines| {
                    let interesting: Vec<String> = lines
                        .iter()
                        .filter(|l| {
                            !l.starts_with("Removing entity on IMPASSABLE")
                                || l.contains("orchestrina")
                                || l.contains("atrium_gate")
                        })
                        .cloned()
                        .collect();
                    let start = interesting.len().saturating_sub(80);
                    interesting[start..].join("\n")
                })
                .unwrap_or_default();
            if tail.is_empty() {
                Err(err)
            } else {
                Err(LuaError::Runtime(format!("{err}\n--- worldgen log tail ---\n{tail}")))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LuaRuntime, ScriptProvider, WorldGenPreset};
    use std::time::Instant;

    struct EmptyProvider;
    impl ScriptProvider for EmptyProvider {
        fn read_script(&self, path: &str) -> Result<String, LuaError> {
            Err(LuaError::Provider(format!("missing: {path}")))
        }
    }

    #[test]
    fn worldsim_userdata_smoke_and_blended_map_zero_indexed() {
        let rt = LuaRuntime::new(Arc::new(EmptyProvider)).expect("runtime");
        let _ws = install_worldsim(rt.lua(), 1337).expect("install WorldSim");

        let ok: bool = rt
            .lua()
            .load(
                r#"
                WorldSim:SetWorldSize(64, 64)
                local w, h = WorldSim:GetWorldSize()
                assert(w == 64 and h == 64)

                WorldSim:AddChild("root", "TaskA", 6, 0, 1, 0, 1)
                WorldSim:AddChild("TaskA", "TaskA:1:Grass", 6, 0, 1, 0, 1, 0, 1)
                WorldSim:AddChild("TaskA", "TaskA:2:Blank", 1, 0, 0, 0, 1, "blank")
                local kids = WorldSim:GetChildrenForSite("TaskA")
                assert(#kids == 2)

                WorldSim:SetTile(10, 10, 205, 1)
                assert(WorldSim:GetTile(10, 10) == 205)
                assert(WorldSim:IsTileReserved(10, 10) == true)

                -- GenerateBlendedMap MUST return a 0-indexed table: grid[y * w + x]!
                local grid, gw, gh = WorldSim:GenerateBlendedMap(5, 1.5, {{205, 1.0}}, 0.0)
                assert(gw == 64 and gh == 64)
                assert(grid[0] ~= nil, "GenerateBlendedMap must populate index 0")
                assert(grid[10 * 64 + 10] > 0.0)

                -- SaveBuffer methods used by dumper.lua
                WorldSim:InitSaveString()
                WorldSim:AppendSaveString("{a=1,")
                WorldSim:RemoveLastCommaSaveString()
                WorldSim:AppendSaveString("}")
                assert(WorldSim:GetSaveString() == "{a=1}")

                -- Encoded VRSN 5-tuple
                local tiles, tiledata, nav, adj, nodeid = WorldSim:GetEncodedMap(false)
                assert(type(tiles) == "string" and #tiles > 0)
                assert(type(tiledata) == "string" and #tiledata > 0)
                assert(type(nav) == "string" and #nav > 0)
                assert(type(adj) == "string")
                assert(type(nodeid) == "string" and #nodeid > 0)

                -- Session identifier
                local sid = WorldSim:GenerateSessionIdentifier()
                assert(type(sid) == "string" and #sid == 16)
                return true
                "#,
            )
            .eval()
            .expect("WorldSim userdata smoke");
        assert!(ok);
    }

    #[test]
    fn real_steam_worldgen_forest_and_caves_if_installed() {
        let install = match opendst_vfs::DstInstallation::discover() {
            Ok(inst) => inst,
            Err(_) => {
                eprintln!("skipping real Steam worldgen test: DST not found");
                return;
            }
        };
        let vfs = Arc::new(opendst_vfs::VirtualFs::open(install).expect("open VirtualFs"));

        for base_cfg in [
            WorldGenConfig::forest(123456),
            WorldGenConfig::caves(123456),
        ] {
            let label = base_cfg.preset.as_str();
            let t0 = Instant::now();
            // Official DST `scripts/worldgen_main.lua:8` seeds Lua's `math.randomseed`
            // from `os.time()` and iterates `pairs()` tables, so rare tight Cave layouts
            // can miss a required prefab even after DST's 5 internal retries. Retry up to
            // 3 deterministic seeds (`seed`, `seed+1`, `seed+2`) without relaxing any assert.
            let mut last_err = None;
            let mut succeeded = None;
            for offset in 0..3u32 {
                let mut cfg = base_cfg.clone();
                cfg.seed = base_cfg.seed.wrapping_add(offset);
                let rt = LuaRuntime::new(Arc::clone(&vfs) as Arc<dyn ScriptProvider>)
                    .expect("create LuaRuntime");
                match rt.generate_world(&cfg) {
                    Ok(out) => {
                        succeeded = Some((cfg, rt.engine_kind(), out));
                        break;
                    }
                    Err(e) => {
                        eprintln!(
                            "REAL_WORLDGEN[{label}] seed={} attempt={}/3 failed: {e}",
                            cfg.seed,
                            offset + 1
                        );
                        last_err = Some(e);
                    }
                }
            }
            let (cfg, engine_kind, out) = succeeded.unwrap_or_else(|| {
                panic!(
                    "real Steam worldgen_main.lua failed for {label} across 3 deterministic seeds: {}",
                    last_err.unwrap()
                )
            });
            let elapsed_ms = t0.elapsed().as_millis();

            let land_tiles = out
                .world_map
                .tiles
                .iter()
                .filter(|&&t| opendst_world::worldsim::is_land_tile(t))
                .count();
            let ocean_tiles = out
                .world_map
                .tiles
                .iter()
                .filter(|&&t| opendst_world::worldsim::is_ocean_tile(t))
                .count();
            let impassable_tiles = out
                .world_map
                .tiles
                .iter()
                .filter(|&&t| opendst_world::worldsim::is_impassable_tile(t))
                .count();
            let has_portal = out
                .world_map
                .entities
                .iter()
                .any(|e| e.prefab == "multiplayer_portal" || e.prefab == "spawnpoint_multiplayer");

            println!(
                "REAL_WORLDGEN[{label}]: engine={} dims={}x{} seed={} sid={} ents={} prefabs={} land={} ocean={} impassable={} portal={} elapsed_ms={}",
                engine_kind.as_str(),
                out.width,
                out.height,
                out.seed,
                out.session_identifier,
                out.entity_count,
                out.distinct_prefabs,
                land_tiles,
                ocean_tiles,
                impassable_tiles,
                has_portal,
                elapsed_ms
            );

            assert_eq!(out.width, 425);
            assert_eq!(out.height, 425);
            assert!(out.entity_count > 500, "{label} entity count too low: {}", out.entity_count);
            assert!(out.distinct_prefabs > 15, "{label} distinct prefabs too low: {}", out.distinct_prefabs);
            assert!(has_portal, "{label} missing multiplayer_portal / spawnpoint_multiplayer");
            assert!(land_tiles > 5000, "{label} land tile count too low: {land_tiles}");
            if cfg.preset == WorldGenPreset::Forest {
                assert!(ocean_tiles > 20000, "forest ocean tile count too low: {ocean_tiles}");
            }

            if let Ok(dump_dir) = std::env::var("OPENDST_DUMP_WORLDGEN_DIR") {
                let dir = std::path::Path::new(&dump_dir);
                std::fs::create_dir_all(dir).expect("create dump dir");
                let lua_path = dir.join(format!("m1_{label}.lua"));
                let lua_save = out.to_lua_save_string().expect("serialize lua save");
                std::fs::write(&lua_path, lua_save).expect("write lua save");
                println!("DUMPED_WORLDGEN[{label}]: {}", lua_path.display());
            }
        }
    }

    #[test]
    fn sparse_table_cap_and_non_deadlocking_callback_and_registry_cleanup() {
        let lua = Lua::new();
        let ws = install_worldsim_with_echo(&lua, 7, false).expect("install WorldSim");
        let shared_state = ws.state();
        let shared_gen = ws.state_generation();
        let locked_inside = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let locked_inside_cl = Arc::clone(&locked_inside);

        {
            let st = Arc::clone(&shared_state);
            lua.globals()
                .set(
                    "probe_state_lock",
                    lua.create_function(move |_, ()| {
                        let guard = st.try_lock().map_err(|_| {
                            mlua::Error::RuntimeError(
                                "WorldSim mutex still held during callback".into(),
                            )
                        })?;
                        locked_inside_cl.store(true, std::sync::atomic::Ordering::SeqCst);
                        let _ = guard.get_world_size();
                        Ok(())
                    })
                    .unwrap(),
                )
                .unwrap();
        }

        lua.load(
            r#"
            WorldSim:SetWorldSize(16, 16)
            WorldSim:SetResolveNoiseFunction(function(t, n) probe_state_lock(); return 6 end)
            WorldSim:SetResolveNoiseFunction(function(t, n) probe_state_lock(); return 6 end)
            WorldSim:SetValidateGroundTileFunction(function(t) probe_state_lock(); return t end)
            WorldSim:SetValidateGroundTileFunction(function(t) probe_state_lock(); return t end)
            WorldSim:ConvertToTileMap(1)
            WorldSim:SetTile(3, 3, 6)
            WorldSim:SetTile(13, 13, 6)
            WorldSim:ForceConnectivity(true, false, 6)
            "#,
        )
        .exec()
        .expect("callbacks must not deadlock or hold mutex");
        assert!(locked_inside.load(std::sync::atomic::Ordering::SeqCst));

        // Re-entrant mutation during ForceConnectivity callback must fail explicitly and
        // preserve the callback's mutation instead of clobbering it.
        {
            let st = Arc::clone(&shared_state);
            let gen = Arc::clone(&shared_gen);
            lua.globals()
                .set(
                    "mutate_state_inside_cb",
                    lua.create_function(move |_, ()| {
                        let mut guard = st.try_lock().map_err(|_| {
                            mlua::Error::RuntimeError("WorldSim mutex unexpectedly locked".into())
                        })?;
                        guard.set_tile(5.0, 5.0, world_tiles::SAVANNA, false);
                        gen.fetch_add(1, Ordering::SeqCst);
                        Ok(())
                    })
                    .unwrap(),
                )
                .unwrap();
        }
        let reent_err = lua
            .load(
                r#"
                WorldSim:ConvertToTileMap(1)
                WorldSim:SetTile(2, 2, 6)
                WorldSim:SetTile(14, 14, 6)
                WorldSim:SetValidateGroundTileFunction(function(t)
                    mutate_state_inside_cb()
                    return t
                end)
                WorldSim:ForceConnectivity(true, false, 6)
                "#,
            )
            .exec()
            .unwrap_err();
        assert!(
            reent_err.to_string().contains("re-entrantly mutated"),
            "expected re-entrant mutation error, got: {reent_err}"
        );
        assert_eq!(
            shared_state.lock().unwrap().get_tile(5.0, 5.0),
            world_tiles::SAVANNA,
            "callback mutation must not be clobbered"
        );

        // Verify stop-on-nil behavior for holes.
        let hole_tbl = lua.create_table().unwrap();
        hole_tbl.raw_set(1, "a").unwrap();
        hole_tbl.raw_set(2, Value::Nil).unwrap();
        hole_tbl.raw_set(3, "c").unwrap();
        assert_eq!(read_string_vec(&Value::Table(hole_tbl)).unwrap(), vec!["a"]);

        // Deterministically exceed MAX_LUA_SEQ_LEN (1_000_000) and verify rejection.
        let huge_tbl: Table = lua
            .load(
                r#"
                local t = {}
                for i = 1, 1000001 do t[i] = "x" end
                return t
                "#,
            )
            .eval()
            .expect("build huge dense sequence table");
        let cap_err = checked_seq_len(&huge_tbl, "huge_test").unwrap_err();
        assert!(
            cap_err.to_string().contains("exceeds cap"),
            "expected exceeds cap error, got: {cap_err}"
        );
        lua.globals().set("HUGE_IDS", huge_tbl).unwrap();
        let node_err = lua
            .load("WorldSim:CreateNodeIdTileMap(HUGE_IDS)")
            .exec()
            .unwrap_err();
        assert!(
            node_err.to_string().contains("exceeds cap"),
            "expected CreateNodeIdTileMap exceeds cap error, got: {node_err}"
        );
    }

    #[test]
    fn mutating_get_methods_bump_state_generation() {
        let lua = Lua::new();
        let ws = install_worldsim_with_echo(&lua, 9, false).expect("install WorldSim");
        let gen = ws.state_generation();

        lua.load("WorldSim:SetWorldSize(16, 16); WorldSim:InitSaveString(); WorldSim:AppendSaveString('abc')")
            .exec()
            .expect("setup WorldSim");

        let g0 = gen.load(Ordering::SeqCst);
        lua.load("local _ = WorldSim:GetPointsForSite('missing')")
            .exec()
            .expect("GetPointsForSite");
        let g1 = gen.load(Ordering::SeqCst);
        assert!(g1 > g0, "GetPointsForSite must bump state_generation");

        lua.load("local s = WorldSim:GetSaveString(); assert(s == 'abc')")
            .exec()
            .expect("GetSaveString");
        let g2 = gen.load(Ordering::SeqCst);
        assert!(g2 > g1, "GetSaveString must bump state_generation");

        lua.load("local _ = WorldSim:GetWormholes('a', 'b')")
            .exec()
            .expect("GetWormholes");
        let g3 = gen.load(Ordering::SeqCst);
        assert!(g3 > g2, "GetWormholes must bump state_generation");
    }
}
