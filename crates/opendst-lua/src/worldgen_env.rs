//! Pre-boot environment, `GEN_PARAMETERS` builders, and `savedata` extractor
//! for executing official unmodified DST `scripts/worldgen_main.lua`.
//!
//! Strictly follows `docs/M1_WORLDSIM_CONTRACT.md` §1 and §3 with zero
//! process-global statics so Forest and Caves worlds can be generated
//! concurrently in isolated [`crate::LuaRuntime`] instances.

use std::collections::{BTreeMap, HashMap};
use std::time::{SystemTime, UNIX_EPOCH};

use mlua::{Lua, Table, Value};
use opendst_world::world::ShardKind;
use opendst_formats::save::{
    decode_vrsn_tiles, serialize_world_map_as_dnhmap_json, serialize_world_map_as_lua_save,
    WorldEntityRecord, WorldMapData,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::LuaError;

/// Official DST world generation presets supported by OpenDST M1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorldGenPreset {
    /// Standard DST overworld (`SURVIVAL_TOGETHER`, `location = "forest"`).
    Forest,
    /// Standard DST caves (`DST_CAVE`, `location = "cave"`).
    Caves,
}

impl WorldGenPreset {
    /// DST `level_data.location` identifier (`"forest"` or `"cave"`).
    pub fn location(self) -> &'static str {
        match self {
            WorldGenPreset::Forest => "forest",
            WorldGenPreset::Caves => "cave",
        }
    }

    /// Official DST level preset identifier (`"SURVIVAL_TOGETHER"` or `"DST_CAVE"`).
    pub fn level_id(self) -> &'static str {
        match self {
            WorldGenPreset::Forest => "SURVIVAL_TOGETHER",
            WorldGenPreset::Caves => "DST_CAVE",
        }
    }

    /// Default DST task set name (`"default"` or `"cave_default"`).
    pub fn task_set(self) -> &'static str {
        match self {
            WorldGenPreset::Forest => "default",
            WorldGenPreset::Caves => "cave_default",
        }
    }

    /// Short lowercase CLI/display identifier (`"forest"` or `"cave"`).
    pub fn as_str(self) -> &'static str {
        self.location()
    }

    /// Corresponding engine shard role (`Forest -> Master`, `Caves -> Caves`).
    pub fn shard_kind(self) -> ShardKind {
        match self {
            WorldGenPreset::Forest => ShardKind::Master,
            WorldGenPreset::Caves => ShardKind::Caves,
        }
    }
}

/// Configuration for booting `scripts/worldgen_main.lua`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldGenConfig {
    pub preset: WorldGenPreset,
    pub seed: u32,
    /// Optional raw JSON override for `GEN_PARAMETERS`. When `None`, the
    /// canonical preset JSON from [`build_default_gen_parameters`] is used.
    pub custom_gen_parameters: Option<String>,
    /// Optional raw JSON override for `GEN_MODDATA`. Defaults to `"{}"`.
    pub gen_moddata: Option<String>,
    /// DST `BRANCH` value (`"release"` uses `DataDumper` fast-mode SaveBuffer).
    pub branch: String,
}

impl WorldGenConfig {
    /// Standard Forest (`SURVIVAL_TOGETHER`) generation config.
    pub fn forest(seed: u32) -> Self {
        Self {
            preset: WorldGenPreset::Forest,
            seed,
            custom_gen_parameters: None,
            gen_moddata: None,
            branch: "release".to_string(),
        }
    }

    /// Standard Caves (`DST_CAVE`) generation config.
    pub fn caves(seed: u32) -> Self {
        Self {
            preset: WorldGenPreset::Caves,
            seed,
            custom_gen_parameters: None,
            gen_moddata: None,
            branch: "release".to_string(),
        }
    }

    /// Resolves the exact `GEN_PARAMETERS` JSON string to bind into `_G`.
    pub fn resolved_gen_parameters_json(&self) -> String {
        self.custom_gen_parameters
            .clone()
            .unwrap_or_else(|| build_default_gen_parameters(self.preset))
    }

    /// Resolves the exact `GEN_MODDATA` JSON string to bind into `_G`.
    pub fn resolved_gen_moddata_json(&self) -> String {
        self.gen_moddata
            .clone()
            .unwrap_or_else(|| "{}".to_string())
    }
}

/// Parsed and validated output of a completed `scripts/worldgen_main.lua` run.
#[derive(Debug, Clone)]
pub struct WorldGenOutput {
    pub width: u32,
    pub height: u32,
    pub world_map: WorldMapData,
    pub encoded_tiles: String,
    pub encoded_tiledata: String,
    pub encoded_nav: String,
    pub encoded_nodeidtilemap: String,
    pub session_identifier: String,
    /// Raw serialized Lua chunks returned by `worldgen_main.lua` (e.g. `"map"`,
    /// `"meta"`, `"mods"`, `"world_network"`, and `"ents/<prefab>"`).
    pub raw_savedata_lua_sections: BTreeMap<String, String>,
    pub entity_count: usize,
    pub distinct_prefabs: usize,
    pub seed: u32,
    pub preset: WorldGenPreset,
}

impl WorldGenOutput {
    /// Exports `self.world_map` as a Klei-compatible Lua save record readable by
    /// `opendst-client --save` and `opendst_formats::save::parse_save_bytes`.
    pub fn to_lua_save_string(&self) -> Result<String, LuaError> {
        serialize_world_map_as_lua_save(&self.world_map)
            .map_err(|e| LuaError::Runtime(format!("failed to serialize Lua save: {e}")))
    }

    /// Exports `self.world_map` as a `dnh_blueprint_v1` JSON map readable by
    /// `opendst-client --save` and `tools/worldgen_diff.py`.
    pub fn to_dnhmap_json(&self) -> Result<String, LuaError> {
        serialize_world_map_as_dnhmap_json(&self.world_map)
            .map_err(|e| LuaError::Runtime(format!("failed to serialize DNH JSON: {e}")))
    }
}

/// Builds the canonical `GEN_PARAMETERS` JSON string for default Forest
/// (`SURVIVAL_TOGETHER`) or Caves (`DST_CAVE`) world generation, matching
/// `scripts/map/locations.lua` merged with `scripts/map/levels/{forest,caves}.lua`.
pub fn build_default_gen_parameters(preset: WorldGenPreset) -> String {
    let payload = match preset {
        WorldGenPreset::Forest => json!({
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
        }),
        WorldGenPreset::Caves => json!({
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
        }),
    };

    payload.to_string()
}

/// Deterministic improved 3D Perlin noise mapped to `[0.0, 1.0]`, delegating
/// directly to the shared pure-Rust engine implementation
/// [`opendst_world::worldsim::perlin_3d`].
#[inline]
pub fn perlin_3d(x: f64, y: f64, z: f64) -> f64 {
    opendst_world::worldsim::perlin_3d(x, y, z)
}

/// Installs all pre-boot globals required by `scripts/worldgen_main.lua` on an
/// isolated per-world [`mlua::Lua`] state (`GEN_PARAMETERS`, `GEN_MODDATA`,
/// `SEED`, `BRANCH`, `MODS_ROOT`, `IS_STEAM_DECK`, `RUN_GLOBAL_INIT`,
/// `TileGroupManager`, `perlin`, `kleiregistermods`, `getrealtime`).
pub fn install_worldgen_globals(lua: &Lua, config: &WorldGenConfig) -> Result<(), LuaError> {
    let globals = lua.globals();

    globals.set("GEN_PARAMETERS", config.resolved_gen_parameters_json())?;
    globals.set("GEN_MODDATA", config.resolved_gen_moddata_json())?;
    globals.set("SEED", config.seed as f64)?;
    globals.set("BRANCH", config.branch.as_str())?;
    globals.set("MODS_ROOT", "../mods/")?;
    globals.set("IS_STEAM_DECK", false)?;
    globals.set("RUN_GLOBAL_INIT", false)?;

    // Ensure TileGroupManager has a writable Lua table metatable.__index so
    // `scripts/tilegroups.lua` can populate its 7 predicates and early-return.
    install_tile_group_manager(lua)?;

    globals.set(
        "perlin",
        lua.create_function(|_, (x, y, z): (f64, f64, Option<f64>)| {
            Ok(perlin_3d(x, y, z.unwrap_or(0.0)))
        })?,
    )?;
    globals.set(
        "kleiregistermods",
        lua.create_function(|_, _mods: Value| Ok(()))?,
    )?;
    globals.set(
        "getrealtime",
        lua.create_function(|_, ()| {
            let secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0);
            Ok(secs)
        })?,
    )?;
    globals.set(
        "walltime",
        lua.create_function(|_, ()| {
            let secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0);
            Ok(secs)
        })?,
    )?;

    Ok(())
}

/// Creates a fresh `TileGroupManager` table with a writable `__index` table on
/// its metatable (`scripts/tilegroups.lua:1` writes predicates directly to
/// `getmetatable(TileGroupManager).__index`).
pub(crate) fn install_tile_group_manager(lua: &Lua) -> Result<(), LuaError> {
    let globals = lua.globals();
    // Preserve an already-populated TileGroupManager (e.g. after `boot_official_core()`
    // ran `scripts/tilegroups.lua` which writes predicates into `mt.__index`).
    if let Value::Table(existing) = globals.get::<Value>("TileGroupManager")? {
        if let Some(mt) = existing.metatable() {
            if let Ok(Value::Table(idx)) = mt.get::<Value>("__index") {
                if idx.pairs::<Value, Value>().next().is_some() {
                    return Ok(());
                }
            }
        }
    }
    let tgm = lua.create_table()?;
    let mt = lua.create_table()?;
    let index_tbl = lua.create_table()?;
    mt.set("__index", index_tbl)?;
    tgm.set_metatable(Some(mt));
    globals.set("TileGroupManager", tgm)?;
    if let Ok(Value::Table(package)) = globals.get::<Value>("package") {
        if let Ok(Value::Table(loaded)) = package.get::<Value>("loaded") {
            let _ = loaded.set("tilegroups", Value::Nil);
        }
    }
    Ok(())
}

/// Evaluates a Lua `DataDumper` string section (e.g. `"return { ... }"`) or
/// accepts an already-decoded Lua table directly.
fn eval_or_table(
    lua: &Lua,
    value: Value,
    label: &str,
    raw_sections: &mut BTreeMap<String, String>,
) -> Result<Table, LuaError> {
    match value {
        Value::Table(tbl) => Ok(tbl),
        Value::String(s) => {
            let text = s.to_str()?.to_string();
            raw_sections.insert(label.to_string(), text.clone());
            let decoded: Value = lua
                .load(&text)
                .set_name(format!("@worldgen_output:{label}"))
                .eval()?;
            match decoded {
                Value::Table(tbl) => Ok(tbl),
                other => Err(LuaError::Runtime(format!(
                    "worldgen section '{label}' evaluated to {:?}, expected table",
                    other.type_name()
                ))),
            }
        }
        other => Err(LuaError::Runtime(format!(
            "worldgen section '{label}' has unexpected type {}, expected string or table",
            other.type_name()
        ))),
    }
}

fn read_u32_field(tbl: &Table, key: &str) -> Result<u32, LuaError> {
    let v: f64 = tbl
        .get(key)
        .map_err(|e| LuaError::Runtime(format!("missing numeric field '{key}': {e}")))?;
    if !v.is_finite() || v <= 0.0 || v > u32::MAX as f64 {
        return Err(LuaError::Runtime(format!(
            "field '{key}' out of u32 range: {v}"
        )));
    }
    Ok(v.round() as u32)
}

fn read_optional_string(tbl: &Table, key: &str) -> Result<String, LuaError> {
    match tbl.get::<Value>(key)? {
        Value::String(s) => Ok(s.to_str()?.to_string()),
        _ => Ok(String::new()),
    }
}

/// Extracts a strongly-typed [`WorldGenOutput`] (including decoded
/// [`WorldMapData`] tiles and entities) from the return value of
/// `scripts/worldgen_main.lua`.
///
/// Accepts both the serialized `worldgen_main.lua` format (where `data.map`,
/// `data.meta`, `data.mods`, `data.world_network`, and `data.ents[prefab]` are
/// `DataDumper` strings `"return {...}"`) and already-materialized Lua tables.
pub fn extract_worldgen_output(
    lua: &Lua,
    worldgen_return: Value,
    config: &WorldGenConfig,
) -> Result<WorldGenOutput, LuaError> {
    let root = match worldgen_return {
        Value::Table(t) => t,
        Value::Nil => {
            return Err(LuaError::Runtime(
                "worldgen_main.lua returned nil (generation failed after retries)".to_string(),
            ));
        }
        other => {
            return Err(LuaError::Runtime(format!(
                "worldgen_main.lua returned unexpected type {}, expected table",
                other.type_name()
            )));
        }
    };

    let mut raw_sections = BTreeMap::new();

    // Capture optional serialized top-level chunks (`mods`, `world_network`, etc.).
    for section in ["mods", "world_network"] {
        if let Value::String(s) = root.get::<Value>(section)? {
            raw_sections.insert(section.to_string(), s.to_str()?.to_string());
        }
    }

    // Decode `map` section.
    let map_val: Value = root.get("map")?;
    let map_tbl = eval_or_table(lua, map_val, "map", &mut raw_sections)?;

    let width = read_u32_field(&map_tbl, "width")?;
    let height = read_u32_field(&map_tbl, "height")?;
    let encoded_tiles = read_optional_string(&map_tbl, "tiles")?;
    if encoded_tiles.is_empty() {
        return Err(LuaError::Runtime(
            "worldgen output map.tiles is empty".to_string(),
        ));
    }
    let encoded_tiledata = read_optional_string(&map_tbl, "tiledata")?;
    let encoded_nav = read_optional_string(&map_tbl, "nav")?;
    let encoded_nodeidtilemap = read_optional_string(&map_tbl, "nodeidtilemap")?;

    let tiles = decode_vrsn_tiles(&encoded_tiles, width, height)
        .map_err(|e| LuaError::Runtime(format!("failed to decode VRSN map.tiles: {e}")))?;

    // Invert `map.world_tile_map` (`name -> id`) into `tile_id_to_name` (`id -> name`).
    let mut tile_id_to_name = HashMap::new();
    if let Value::Table(wtm) = map_tbl.get::<Value>("world_tile_map")? {
        for pair in wtm.pairs::<Value, Value>() {
            let (k, v) = pair?;
            if let (Value::String(name), Some(id_f)) = (k, value_as_f64(&v)) {
                if id_f.is_finite() && id_f >= 0.0 && id_f <= u16::MAX as f64 {
                    tile_id_to_name.insert(id_f.round() as u16, name.to_str()?.to_string());
                }
            }
        }
    }

    // Decode optional `meta` section for session_identifier & seed.
    let mut session_identifier = String::new();
    let mut seed = config.seed;
    let meta_val: Value = root.get("meta")?;
    if !meta_val.is_nil() {
        let meta_tbl = eval_or_table(lua, meta_val, "meta", &mut raw_sections)?;
        session_identifier = read_optional_string(&meta_tbl, "session_identifier")?;
        if let Some(meta_seed) = value_as_f64(&meta_tbl.get::<Value>("seed")?) {
            if meta_seed.is_finite() && meta_seed >= 0.0 && meta_seed <= u32::MAX as f64 {
                seed = meta_seed.round() as u32;
            }
        }
    }

    let world_name = {
        let prefab = read_optional_string(&map_tbl, "prefab")?;
        if !prefab.is_empty() {
            prefab
        } else {
            config.preset.location().to_string()
        }
    };

    // Decode `ents` section (per-prefab table of `{ x, [y], z, ... }` or DataDumper strings).
    let mut entities: Vec<WorldEntityRecord> = Vec::new();
    let mut distinct_prefabs = 0usize;
    let ents_val: Value = root.get("ents")?;
    if !ents_val.is_nil() {
        let ents_tbl = eval_or_table(lua, ents_val, "ents", &mut raw_sections)?;
        // Sort prefab keys deterministically when iterating for stable output order.
        let mut prefab_entries: Vec<(String, Value)> = Vec::new();
        for pair in ents_tbl.pairs::<Value, Value>() {
            let (k, v) = pair?;
            if let Value::String(prefab_s) = k {
                let prefab = prefab_s.to_str()?.to_string();
                if !prefab.is_empty() {
                    prefab_entries.push((prefab, v));
                }
            }
        }
        prefab_entries.sort_by(|a, b| a.0.cmp(&b.0));

        for (prefab, ent_list_val) in prefab_entries {
            let label = format!("ents/{prefab}");
            let ent_list = eval_or_table(lua, ent_list_val, &label, &mut raw_sections)?;
            let mut count_for_prefab = 0usize;
            for pair in ent_list.pairs::<Value, Value>() {
                let (_, item) = pair?;
                if let Value::Table(rec) = item {
                    let x = value_as_f64(&rec.get::<Value>("x")?).unwrap_or(0.0) as f32;
                    let y = value_as_f64(&rec.get::<Value>("y")?).unwrap_or(0.0) as f32;
                    let z = value_as_f64(&rec.get::<Value>("z")?).unwrap_or(0.0) as f32;
                    entities.push(WorldEntityRecord {
                        prefab: prefab.clone(),
                        x,
                        y,
                        z,
                    });
                    count_for_prefab += 1;
                }
            }
            if count_for_prefab > 0 {
                distinct_prefabs += 1;
            }
        }
    }

    let entity_count = entities.len();
    let world_map = WorldMapData {
        width,
        height,
        tile_scale: 4.0,
        tiles,
        tile_id_to_name,
        entities,
        seed: Some(seed as u64),
        world_name,
    };

    Ok(WorldGenOutput {
        width,
        height,
        world_map,
        encoded_tiles,
        encoded_tiledata,
        encoded_nav,
        encoded_nodeidtilemap,
        session_identifier,
        raw_savedata_lua_sections: raw_sections,
        entity_count,
        distinct_prefabs,
        seed,
        preset: config.preset,
    })
}

fn value_as_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Integer(i) => Some(*i as f64),
        Value::Number(n) => Some(*n),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opendst_formats::save::{encode_vrsn_tiles, parse_save_bytes};
    use std::sync::Arc;

    use crate::{LuaRuntime, ScriptProvider};

    struct EmptyProvider;
    impl ScriptProvider for EmptyProvider {
        fn read_script(&self, path: &str) -> Result<String, LuaError> {
            Err(LuaError::Provider(format!("missing: {path}")))
        }
    }

    #[test]
    fn default_gen_parameters_forest_and_caves_schemas() {
        let forest_str = build_default_gen_parameters(WorldGenPreset::Forest);
        let forest: serde_json::Value =
            serde_json::from_str(&forest_str).expect("valid forest GEN_PARAMETERS JSON");
        assert_eq!(forest["level_type"], "SURVIVAL");
        assert_eq!(forest["DLCEnabled"], json!([true]));
        assert_eq!(forest["level_data"]["id"], "SURVIVAL_TOGETHER");
        assert_eq!(forest["level_data"]["location"], "forest");
        assert_eq!(forest["level_data"]["overrides"]["task_set"], "default");
        assert_eq!(forest["level_data"]["overrides"]["has_ocean"], true);
        assert_eq!(
            forest["level_data"]["overrides"]["keep_disconnected_tiles"],
            true
        );

        let caves_str = build_default_gen_parameters(WorldGenPreset::Caves);
        let caves: serde_json::Value =
            serde_json::from_str(&caves_str).expect("valid caves GEN_PARAMETERS JSON");
        assert_eq!(caves["level_type"], "SURVIVAL");
        assert_eq!(caves["DLCEnabled"], json!([true]));
        assert_eq!(caves["level_data"]["id"], "DST_CAVE");
        assert_eq!(caves["level_data"]["location"], "cave");
        assert_eq!(caves["level_data"]["overrides"]["task_set"], "cave_default");
        assert_eq!(caves["level_data"]["overrides"]["roads"], "never");
        assert_eq!(caves["level_data"]["background_node_range"], json!([0, 1]));
    }

    #[test]
    fn perlin_3d_is_deterministic_and_bounded_in_unit_interval() {
        let mut min_v = f64::INFINITY;
        let mut max_v = f64::NEG_INFINITY;
        for ix in -10..=10 {
            for iy in -10..=10 {
                let x = ix as f64 * 0.37;
                let y = iy as f64 * 0.41;
                let v1 = perlin_3d(x, y, 0.0);
                let v2 = perlin_3d(x, y, 0.0);
                assert_eq!(v1, v2, "perlin_3d must be deterministic");
                assert!(
                    (0.0..=1.0).contains(&v1),
                    "perlin_3d out of [0,1]: {v1} at ({x},{y})"
                );
                min_v = min_v.min(v1);
                max_v = max_v.max(v1);
            }
        }
        assert!(max_v - min_v > 0.25, "perlin_3d appears flat: {min_v}..{max_v}");
    }

    #[test]
    fn install_worldgen_globals_satisfies_strict_and_tilegroups_contract() {
        let rt = LuaRuntime::new(Arc::new(EmptyProvider)).expect("runtime");
        let cfg = WorldGenConfig::forest(424242);
        rt.prepare_worldgen(&cfg).expect("prepare_worldgen");

        let ok: bool = rt
            .lua()
            .load(
                r#"
                assert(type(GEN_PARAMETERS) == "string" and #GEN_PARAMETERS > 50)
                assert(GEN_MODDATA == "{}")
                assert(SEED == 424242)
                assert(BRANCH == "release")
                assert(MODS_ROOT == "../mods/")
                assert(IS_STEAM_DECK == false)
                assert(RUN_GLOBAL_INIT == false)
                assert(type(getrealtime()) == "number")
                kleiregistermods({})

                -- Verify TileGroupManager metatable.__index is writable (tilegroups.lua:1).
                local mt_idx = getmetatable(TileGroupManager).__index
                assert(type(mt_idx) == "table")
                function mt_idx:IsLandTile(tile) return tile == 6 end
                assert(TileGroupManager:IsLandTile(6) == true)
                assert(TileGroupManager:IsLandTile(1) == false)

                -- Verify perlin(x, y, z) in [0, 1].
                local p = perlin(1.25, -3.5, 0)
                assert(type(p) == "number" and p >= 0.0 and p <= 1.0)

                -- Verify TheSim:WorldPointInPoly and TheNet:GetServerModNames.
                local sq = { {0, 0}, {10, 0}, {10, 10}, {0, 10} }
                assert(TheSim:WorldPointInPoly(5, 5, sq) == true)
                assert(TheSim:WorldPointInPoly(15, 5, sq) == false)
                assert(type(TheNet:GetServerModNames()) == "table")
                return true
                "#,
            )
            .eval()
            .expect("verify worldgen globals");
        assert!(ok);
    }

    #[test]
    fn extract_worldgen_output_decodes_dumper_sections_and_vrsn_tiles() {
        let rt = LuaRuntime::new(Arc::new(EmptyProvider)).expect("runtime");
        let cfg = WorldGenConfig::forest(998877);
        rt.prepare_worldgen(&cfg).expect("prepare_worldgen");

        let tiles = vec![1u16, 6, 7, 201, 6, 6, 203, 204, 1, 5, 6, 201];
        let b64_tiles = encode_vrsn_tiles(4, 3, &tiles).expect("encode VRSN tiles");
        let b64_nav = encode_vrsn_tiles(4, 3, &[0x7FFF; 12]).expect("encode nav");
        let b64_nodeid = encode_vrsn_tiles(4, 3, &[0, 1, 1, 0, 1, 2, 0, 0, 0, 2, 2, 0])
            .expect("encode nodeidtilemap");

        let chunk = format!(
            r#"
            return {{
                map = [[return {{
                    prefab = "forest",
                    width = 4,
                    height = 3,
                    tiles = "{b64_tiles}",
                    tiledata = "{b64_nav}",
                    nav = "{b64_nav}",
                    nodeidtilemap = "{b64_nodeid}",
                    world_tile_map = {{ IMPASSABLE = 1, SAVANNA = 5, GRASS = 6, FOREST = 7, OCEAN_COASTAL = 201, OCEAN_SWELL = 203, OCEAN_ROUGH = 204 }},
                }}]],
                meta = [[return {{ seed = 998877, session_identifier = "ABCD1234EF567890" }}]],
                mods = [[return {{}}]],
                world_network = [[return {{ persistdata = {{}} }}]],
                ents = {{
                    multiplayer_portal = [[return {{ {{ x = 0, z = 0 }} }}]],
                    evergreen = [[return {{ {{ x = -4.5, z = 2.25 }}, {{ x = 3.0, z = -1.5 }} }}]],
                }},
            }}
            "#
        );

        let returned: Value = rt.lua().load(&chunk).eval().expect("eval mock worldgen output");
        let out = extract_worldgen_output(rt.lua(), returned, &cfg).expect("extract output");

        assert_eq!(out.width, 4);
        assert_eq!(out.height, 3);
        assert_eq!(out.seed, 998877);
        assert_eq!(out.preset, WorldGenPreset::Forest);
        assert_eq!(out.session_identifier, "ABCD1234EF567890");
        assert_eq!(out.world_map.tiles, tiles);
        assert_eq!(out.world_map.tile_name_at(1, 0), "GRASS");
        assert_eq!(out.world_map.tile_name_at(3, 0), "OCEAN_COASTAL");
        assert_eq!(out.entity_count, 3);
        assert_eq!(out.distinct_prefabs, 2);
        assert!(out.raw_savedata_lua_sections.contains_key("map"));
        assert!(out.raw_savedata_lua_sections.contains_key("ents/evergreen"));

        // Verify exported Lua save & DNH JSON both round-trip cleanly through opendst-formats!
        let lua_save = out.to_lua_save_string().expect("export lua save");
        let parsed_lua = parse_save_bytes(lua_save.as_bytes()).expect("reparse lua save");
        assert_eq!(parsed_lua.width, 4);
        assert_eq!(parsed_lua.height, 3);
        assert_eq!(parsed_lua.tiles, tiles);
        assert_eq!(parsed_lua.entities.len(), 3);

        let dnh_json = out.to_dnhmap_json().expect("export dnh json");
        let parsed_json = parse_save_bytes(dnh_json.as_bytes()).expect("reparse dnh json");
        assert_eq!(parsed_json.width, 4);
        assert_eq!(parsed_json.height, 3);
        assert_eq!(parsed_json.tiles, tiles);
        assert_eq!(parsed_json.entities.len(), 3);
    }

    #[test]
    fn boot_real_steam_worldgen_prerequisites_if_installed() {
        let install = match opendst_vfs::DstInstallation::discover() {
            Ok(inst) => inst,
            Err(_) => {
                eprintln!("skipping real Steam worldgen prereq test: DST not found");
                return;
            }
        };
        let vfs = Arc::new(opendst_vfs::VirtualFs::open(install).expect("open VirtualFs"));
        for preset in [WorldGenPreset::Forest, WorldGenPreset::Caves] {
            let cfg = match preset {
                WorldGenPreset::Forest => WorldGenConfig::forest(123456),
                WorldGenPreset::Caves => WorldGenConfig::caves(123456),
            };
            assert_eq!(
                cfg.preset.shard_kind(),
                if preset == WorldGenPreset::Forest {
                    ShardKind::Master
                } else {
                    ShardKind::Caves
                }
            );
            let rt = LuaRuntime::new(Arc::clone(&vfs) as Arc<dyn ScriptProvider>)
                .expect("create LuaRuntime");
            rt.prepare_worldgen(&cfg).expect("prepare_worldgen");

            // Boot the real Steam DST prerequisite chain that runs at top of worldgen_main.lua
            // before WorldSim:LuaPrint / GenerateNew are called.
            let verified: bool = rt
                .lua()
                .load(
                    r#"
                    WORLDGEN_MAIN = 1
                    POT_GENERATION = false
                    function ValidateLineNumber(_) end
                    require("stacktrace")
                    require("simutil")
                    require("strict")
                    require("debugprint")
                    require("debugtools")
                    require("json")
                    require("vector3")
                    require("class")
                    require("util")
                    require("datagrid")
                    require("ocean_util")
                    require("dlcsupport_worldgen")
                    require("constants")
                    require("tuning")
                    require("strings")
                    require("dlcsupport_strings")
                    require("prefabs")
                    require("tiledefs")
                    require("tilegroups")
                    require("dumper")
                    require("mods")
                    require("modindex")
                    local tasks = require("map/tasks")
                    local levels = require("map/levels")
                    local rooms = require("map/rooms")
                    local tasksets = require("map/tasksets")
                    local forest_map = require("map/forest_map")
                    local startlocations = require("map/startlocations")
                    local PrefabSwaps = require("prefabswaps")
                    assert(tasks and levels and rooms and tasksets and forest_map and startlocations and PrefabSwaps)

                    assert(IsDLCEnabled(REIGN_OF_GIANTS) == true)
                    assert(TileGroupManager:IsLandTile(WORLD_TILES.GRASS) == true)
                    assert(TileGroupManager:IsOceanTile(WORLD_TILES.OCEAN_COASTAL) == true)
                    assert(TileGroupManager:IsImpassableTile(WORLD_TILES.IMPASSABLE) == true)
                    assert(TileGroupManager:IsInvalidTile(WORLD_TILES.INVALID) == true)

                    local moddata = json.decode(GEN_MODDATA)
                    assert(type(moddata) == "table")
                    KnownModIndex:RestoreCachedSaveData(moddata.index)
                    ModManager:LoadMods(true)

                    local params = json.decode(GEN_PARAMETERS)
                    assert(params.level_type == "SURVIVAL")
                    assert(params.level_data ~= nil and params.level_data.overrides ~= nil)
                    assert(params.level_data.overrides.task_set ~= nil)
                    return true
                    "#,
                )
                .eval()
                .expect("real Steam worldgen prereq chain");
            assert!(verified);
        }
    }

    #[test]
    fn preserve_populated_tile_group_manager_across_boot_and_worldgen() {
        struct StaticProvider;
        impl ScriptProvider for StaticProvider {
            fn read_script(&self, path: &str) -> Result<String, LuaError> {
                match path {
                    "scripts/class.lua" => {
                        Ok("function Class() return function() return {} end end".to_string())
                    }
                    "scripts/constants.lua" => Ok("WORLD_TILES = { GRASS = 6 }".to_string()),
                    "scripts/tuning.lua" => Ok("TUNING = { TEST = 1 }".to_string()),
                    _ => Err(LuaError::Provider(format!("missing: {path}"))),
                }
            }
        }

        let rt = LuaRuntime::new(Arc::new(StaticProvider)).expect("runtime");

        rt.boot_official_core().expect("boot core");
        rt.lua()
            .load(
                r#"
                local tgm = {}
                local idx = { CustomPredicate = function(self) return true end }
                setmetatable(tgm, { __index = idx })
                TileGroupManager = tgm
                package.loaded["tilegroups"] = true
                "#,
            )
            .exec()
            .unwrap();

        install_tile_group_manager(rt.lua()).expect("install_tile_group_manager");
        let preserved: bool = rt
            .lua()
            .load("return TileGroupManager:CustomPredicate() and package.loaded['tilegroups'] == true")
            .eval()
            .unwrap();
        assert!(preserved, "populated TileGroupManager must not be clobbered");

        // Replacing an unpopulated stub must clear package.loaded["tilegroups"].
        let rt2 = LuaRuntime::new(Arc::new(EmptyProvider)).expect("runtime2");
        rt2.lua()
            .load(
                r#"
                local tgm = {}
                setmetatable(tgm, { __index = {} })
                TileGroupManager = tgm
                package.loaded["tilegroups"] = true
                "#,
            )
            .exec()
            .unwrap();
        install_tile_group_manager(rt2.lua()).expect("replace empty tgm");
        let cleared: bool = rt2
            .lua()
            .load("return package.loaded['tilegroups'] == nil")
            .eval()
            .unwrap();
        assert!(cleared, "replacing TileGroupManager must clear package.loaded['tilegroups']");

        // Full real Steam boot_official_core() -> generate_world() on the same LuaRuntime if installed.
        if let Ok(install) = opendst_vfs::DstInstallation::discover() {
            let vfs = Arc::new(opendst_vfs::VirtualFs::open(install).expect("open VirtualFs"));
            let rt_real = LuaRuntime::new(vfs).expect("real runtime");
            rt_real.boot_official_core().expect("boot official core");
            let out = rt_real
                .generate_world(&WorldGenConfig::forest(123456))
                .expect("generate_world after boot_official_core");
            assert_eq!(out.width, 425);
        }
    }
}
