//! Runtime tuning values extracted from the player's local DST installation.
//!
//! The repository deliberately does not ship a copy of Klei's data.  The
//! clean-room values below are only a small, deterministic fallback for tests
//! and for callers that want to construct a world without an installation.
//! [`OfficialTuning::extract_from_vfs`] opens a short-lived [`LuaHost`], runs
//! the seven core scripts, copies the numeric values out of the Lua tables and
//! then drops the VM.

use crate::SimError;
use mlua::{Lua, MultiValue, Table, Value};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

/// The strongly typed subset used by the native simulation systems.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreTuning {
    pub wilson_health: f64,
    pub wilson_hunger: f64,
    pub wilson_sanity: f64,
    pub wilson_run_speed: f64,
    pub wilson_hunger_rate: f64,
    pub total_day_time: f64,
    pub seg_time: f64,
    pub default_temp: f64,
    pub freezing_temp: f64,
    pub overheat_temp: f64,
    pub evergreen_chops_small: f64,
    pub evergreen_chops_normal: f64,
    pub evergreen_chops_tall: f64,
    pub rock_mine_work: f64,
    pub spider_health: f64,
    pub spider_damage: f64,
    pub spider_attack_period: f64,
    pub spider_run_speed: f64,
    pub hound_health: f64,
    pub hound_damage: f64,
    pub hound_attack_period: f64,
    pub hound_run_speed: f64,
    pub pig_health: f64,
    pub pig_damage: f64,
    pub pig_run_speed: f64,
    pub beefalo_health: f64,
    pub beefalo_damage: f64,
    pub beefalo_run_speed: f64,
    pub rabbit_health: f64,
    pub rabbit_run_speed: f64,
    pub tentacle_health: f64,
    pub tentacle_damage: f64,
    pub tentacle_attack_period: f64,
    pub deerclops_health: f64,
    pub deerclops_damage: f64,
    pub deerclops_run_speed: f64,
    pub dragonfly_health: f64,
    pub dragonfly_damage: f64,
    pub dragonfly_run_speed: f64,
    pub perish_superfast: f64,
    pub perish_fast: f64,
    pub perish_med: f64,
    pub perish_slow: f64,
    pub perish_preserved: f64,
    pub campfire_fuel_max: f64,
    pub firepit_fuel_max: f64,
    pub torch_fuel_max: f64,
    pub axe_damage: f64,
    pub pickaxe_damage: f64,
    pub spear_damage: f64,
    pub logsuit_absorb: f64,
    pub footballhat_absorb: f64,
    pub night_darkness_charlie_delay: f64,
    pub night_charlie_damage: f64,
}

impl Default for CoreTuning {
    fn default() -> Self {
        // These values are deliberately ordinary, documented gameplay-safe
        // fallbacks.  They are not read from, nor copied from, an installation.
        Self {
            wilson_health: 150.0,
            wilson_hunger: 150.0,
            wilson_sanity: 200.0,
            wilson_run_speed: 6.0,
            wilson_hunger_rate: 1.0 / 75.0,
            total_day_time: 480.0,
            seg_time: 30.0,
            default_temp: 20.0,
            freezing_temp: 0.0,
            overheat_temp: 70.0,
            evergreen_chops_small: 4.0,
            evergreen_chops_normal: 6.0,
            evergreen_chops_tall: 8.0,
            rock_mine_work: 4.0,
            spider_health: 100.0,
            spider_damage: 20.0,
            spider_attack_period: 3.0,
            spider_run_speed: 5.0,
            hound_health: 150.0,
            hound_damage: 20.0,
            hound_attack_period: 2.0,
            hound_run_speed: 10.0,
            pig_health: 250.0,
            pig_damage: 33.0,
            pig_run_speed: 3.0,
            beefalo_health: 500.0,
            beefalo_damage: 34.0,
            beefalo_run_speed: 7.0,
            rabbit_health: 25.0,
            rabbit_run_speed: 5.0,
            tentacle_health: 500.0,
            tentacle_damage: 34.0,
            tentacle_attack_period: 2.0,
            deerclops_health: 4_000.0,
            deerclops_damage: 75.0,
            deerclops_run_speed: 3.0,
            dragonfly_health: 27_500.0,
            dragonfly_damage: 150.0,
            dragonfly_run_speed: 4.0,
            perish_superfast: 0.5,
            perish_fast: 1.0,
            perish_med: 3.0,
            perish_slow: 10.0,
            perish_preserved: 20.0,
            campfire_fuel_max: 240.0,
            firepit_fuel_max: 240.0,
            torch_fuel_max: 75.0,
            axe_damage: 27.2,
            pickaxe_damage: 17.0,
            spear_damage: 34.0,
            logsuit_absorb: 0.8,
            footballhat_absorb: 0.8,
            night_darkness_charlie_delay: 5.0,
            night_charlie_damage: 100.0,
        }
    }
}

/// Official values copied from a temporary Lua VM, plus the clean-room core
/// subset used by native systems.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfficialTuning {
    pub core: CoreTuning,
    pub raw_numbers: FxHashMap<String, f64>,
    pub world_tiles: FxHashMap<String, u16>,
}

impl Default for OfficialTuning {
    fn default() -> Self {
        Self::default_cleanroom()
    }
}

impl OfficialTuning {
    /// Construct a usable tuning object without reading any copyrighted data.
    pub fn default_cleanroom() -> Self {
        Self {
            core: CoreTuning::default(),
            raw_numbers: FxHashMap::default(),
            world_tiles: FxHashMap::default(),
        }
    }

    /// Extract `TUNING` and `WORLD_TILES` from the seven official core scripts.
    ///
    /// A temporary Lua VM installs the same read-only script loader and native
    /// stubs as normal `LuaHost` simulation, including
    /// `TheInventory.CheckOwnership == false`; it is dropped before this
    /// function returns.
    pub fn extract_from_vfs(vfs: &opendst_vfs::VirtualFs) -> Result<Self, SimError> {
        // Lua is deliberately local to this call.  `scope` gives the VFS
        // callbacks a temporary borrow without putting a borrowed callback in
        // a long-lived host; the VM is dropped immediately after `scope`
        // returns, including on an error path.
        let lua = unsafe { Lua::unsafe_new() };
        let result: mlua::Result<Self> = lua.scope(|scope| -> mlua::Result<Self> {
            install_sandbox(&lua, scope, vfs)?;
            for name in CORE_SCRIPTS {
                let source = vfs
                    .read_script(name)
                    .map_err(|error| mlua::Error::external(error.to_string()))?;
                lua.load(&source).set_name(*name).exec()?;
            }

            let globals = lua.globals();
            let raw_numbers = match globals.get::<Value>("TUNING")? {
                Value::Table(table) => flatten_numbers(&table)?,
                _ => FxHashMap::default(),
            };
            let world_tiles = match globals.get::<Value>("WORLD_TILES")? {
                Value::Table(table) => extract_world_tiles(&table)?,
                _ => FxHashMap::default(),
            };

            let mut tuning = Self {
                core: CoreTuning::default(),
                raw_numbers,
                world_tiles,
            };
            tuning.refresh_core_from_raw();
            Ok(tuning)
        });
        drop(lua);
        result.map_err(SimError::from)
    }

    /// Return a flattened `TUNING` number.  Both `FOO` and `TUNING.FOO`
    /// spellings are accepted for callers that use Lua-style paths.
    pub fn get_number(&self, key: &str) -> Option<f64> {
        let normalized = normalize_key(key);
        self.raw_numbers
            .get(&normalized)
            .copied()
            .or_else(|| {
                self.raw_numbers
                    .iter()
                    .find(|(candidate, _)| candidate.eq_ignore_ascii_case(&normalized))
                    .map(|(_, value)| *value)
            })
            .or_else(|| core_value(&self.core, &normalized))
    }

    /// Set a flattened number and immediately update the typed core subset.
    pub fn set_number(&mut self, key: &str, value: f64) {
        let normalized = normalize_key(key);
        self.raw_numbers.insert(normalized, value);
        self.refresh_core_from_raw();
    }

    /// Rebuild the strongly typed subset from `raw_numbers`.
    pub fn refresh_core_from_raw(&mut self) {
        let defaults = CoreTuning::default();
        let mut core = defaults;
        macro_rules! assign {
            ($field:ident, $key:literal) => {
                if let Some(value) = lookup_raw(&self.raw_numbers, $key) {
                    core.$field = value;
                }
            };
        }
        assign!(wilson_health, "WILSON_HEALTH");
        assign!(wilson_hunger, "WILSON_HUNGER");
        assign!(wilson_sanity, "WILSON_SANITY");
        assign!(wilson_run_speed, "WILSON_RUN_SPEED");
        assign!(wilson_hunger_rate, "WILSON_HUNGER_RATE");
        assign!(total_day_time, "TOTAL_DAY_TIME");
        assign!(seg_time, "SEG_TIME");
        assign!(default_temp, "DEFAULT_TEMP");
        assign!(freezing_temp, "FREEZING_TEMP");
        assign!(overheat_temp, "OVERHEAT_TEMP");
        assign!(evergreen_chops_small, "EVERGREEN_CHOPS_SMALL");
        assign!(evergreen_chops_normal, "EVERGREEN_CHOPS_NORMAL");
        assign!(evergreen_chops_tall, "EVERGREEN_CHOPS_TALL");
        assign!(rock_mine_work, "ROCK_MINE_WORK");
        assign!(spider_health, "SPIDER_HEALTH");
        assign!(spider_damage, "SPIDER_DAMAGE");
        assign!(spider_attack_period, "SPIDER_ATTACK_PERIOD");
        assign!(spider_run_speed, "SPIDER_RUN_SPEED");
        assign!(hound_health, "HOUND_HEALTH");
        assign!(hound_damage, "HOUND_DAMAGE");
        assign!(hound_attack_period, "HOUND_ATTACK_PERIOD");
        assign!(hound_run_speed, "HOUND_RUN_SPEED");
        assign!(pig_health, "PIG_HEALTH");
        assign!(pig_damage, "PIG_DAMAGE");
        assign!(pig_run_speed, "PIG_RUN_SPEED");
        assign!(beefalo_health, "BEEFALO_HEALTH");
        assign!(beefalo_damage, "BEEFALO_DAMAGE");
        assign!(beefalo_run_speed, "BEEFALO_RUN_SPEED");
        assign!(rabbit_health, "RABBIT_HEALTH");
        assign!(rabbit_run_speed, "RABBIT_RUN_SPEED");
        assign!(tentacle_health, "TENTACLE_HEALTH");
        assign!(tentacle_damage, "TENTACLE_DAMAGE");
        assign!(tentacle_attack_period, "TENTACLE_ATTACK_PERIOD");
        assign!(deerclops_health, "DEERCLOPS_HEALTH");
        assign!(deerclops_damage, "DEERCLOPS_DAMAGE");
        assign!(deerclops_run_speed, "DEERCLOPS_RUN_SPEED");
        assign!(dragonfly_health, "DRAGONFLY_HEALTH");
        assign!(dragonfly_damage, "DRAGONFLY_DAMAGE");
        assign!(dragonfly_run_speed, "DRAGONFLY_RUN_SPEED");
        assign!(perish_superfast, "PERISH_SUPERFAST");
        assign!(perish_fast, "PERISH_FAST");
        assign!(perish_med, "PERISH_MED");
        assign!(perish_slow, "PERISH_SLOW");
        assign!(perish_preserved, "PERISH_PRESERVED");
        assign!(campfire_fuel_max, "CAMPFIRE_FUEL_MAX");
        assign!(firepit_fuel_max, "FIREPIT_FUEL_MAX");
        assign!(torch_fuel_max, "TORCH_FUEL_MAX");
        assign!(axe_damage, "AXE_DAMAGE");
        assign!(pickaxe_damage, "PICKAXE_DAMAGE");
        assign!(spear_damage, "SPEAR_DAMAGE");
        assign!(logsuit_absorb, "LOGSUIT_ABSORB");
        assign!(footballhat_absorb, "FOOTBALLHAT_ABSORB");
        assign!(night_darkness_charlie_delay, "NIGHT_DARKNESS_CHARLIE_DELAY");
        assign!(night_charlie_damage, "NIGHT_CHARLIE_DAMAGE");
        self.core = core;
    }
}

const CORE_SCRIPTS: &[&str] = &[
    "scripts/strict.lua",
    "scripts/class.lua",
    "scripts/constants.lua",
    "scripts/tuning.lua",
    "scripts/vecutil.lua",
    "scripts/util.lua",
    "scripts/tiledefs.lua",
];

fn normalize_script_path(path: &str) -> Vec<String> {
    let path = path.trim_start_matches('/').replace('\\', "/");
    if path.ends_with(".lua") {
        let with_prefix = if path.starts_with("scripts/") {
            path.clone()
        } else {
            format!("scripts/{path}")
        };
        vec![with_prefix, path]
    } else {
        let module = if path.contains('/') {
            path
        } else {
            path.replace('.', "/")
        };
        let with_prefix = if module.starts_with("scripts/") {
            format!("{module}.lua")
        } else {
            format!("scripts/{module}.lua")
        };
        vec![with_prefix, format!("{module}.lua")]
    }
}

/// Install the same harmless globals and read-only VFS loader as `LuaHost`.
/// The callback lifetime is scoped to the extraction VM, so no VFS reference
/// can escape this function.
fn install_sandbox<'scope, 'env: 'scope>(
    lua: &'scope Lua,
    scope: &'scope mlua::Scope<'scope, 'env>,
    vfs: &'env opendst_vfs::VirtualFs,
) -> mlua::Result<()> {
    let globals = lua.globals();
    globals.set("PLATFORM", "WIN32_STEAM")?;
    globals.set("BRANCH", "release")?;
    globals.set("CONFIGURATION", "PRODUCTION")?;
    globals.set("APP_VERSION", "768999")?;
    globals.set("APP_BUILD_DATE", "2026-12-24")?;
    globals.set("APP_BUILD_TIME", "00:00:00")?;
    globals.set("APP_REGION", "US")?;
    globals.set("APP_ARCHITECTURE", "x64")?;
    globals.set("RUN_GLOBAL_INIT", true)?;
    globals.set("SHOWLOG", false)?;
    globals.set("CHEATS_ENABLED", false)?;
    globals.set("ENCODE_SAVES", true)?;

    let inventory = lua.create_table()?;
    inventory.set(
        "CheckOwnership",
        lua.create_function(|_, _: MultiValue| Ok(false))?,
    )?;
    globals.set("TheInventory", inventory)?;
    globals.set("TheShard", lua.create_table()?)?;

    let net = lua.create_table()?;
    net.set(
        "GetIsServer",
        lua.create_function(|_, _: MultiValue| Ok(true))?,
    )?;
    net.set(
        "GetIsMasterSimulation",
        lua.create_function(|_, _: MultiValue| Ok(true))?,
    )?;
    net.set(
        "IsDedicated",
        lua.create_function(|_, _: MultiValue| Ok(true))?,
    )?;
    net.set(
        "GetServerGameMode",
        lua.create_function(|_, _: MultiValue| Ok("survival"))?,
    )?;
    globals.set("TheNet", net)?;

    let exists_vfs = vfs;
    let file_exists = scope.create_function(move |_, args: MultiValue| {
        let path = args.into_iter().rev().find_map(value_string);
        Ok(path.is_some_and(|path| {
            exists_vfs.exists(&path)
                || normalize_script_path(&path)
                    .into_iter()
                    .any(|candidate| exists_vfs.exists(&candidate))
        }))
    })?;

    let sim = lua.create_table()?;
    sim.set("FileExists", file_exists)?;
    sim.set(
        "PersistentStringExists",
        lua.create_function(|_, _: MultiValue| Ok(false))?,
    )?;
    sim.set(
        "SetPersistentString",
        lua.create_function(|_, _: MultiValue| Ok(()))?,
    )?;
    sim.set(
        "GetTick",
        lua.create_function(|_, _: MultiValue| Ok(0u64))?,
    )?;
    sim.set(
        "GetTickTime",
        lua.create_function(|_, _: MultiValue| Ok(1.0f64 / 30.0))?,
    )?;
    sim.set(
        "GetRealTime",
        lua.create_function(|_, _: MultiValue| Ok(0.0f64))?,
    )?;
    sim.set(
        "GetLightAtPoint",
        lua.create_function(|_, _: MultiValue| Ok((1.0f32, 1.0f32, 1.0f32, 1.0f32)))?,
    )?;
    sim.set(
        "GetGroundTile",
        lua.create_function(|_, _: MultiValue| Ok(0i32))?,
    )?;
    sim.set(
        "CreateEntity",
        lua.create_function(|lua, _: MultiValue| {
            let entity = lua.create_table()?;
            let transform = lua.create_table()?;
            transform.set(
                "SetPosition",
                lua.create_function(|_, _: MultiValue| Ok(()))?,
            )?;
            transform.set(
                "GetWorldPosition",
                lua.create_function(|_, _: MultiValue| Ok((0.0f32, 0.0f32, 0.0f32)))?,
            )?;
            entity.set("Transform", transform.clone())?;
            entity.set("GetTransform", transform)?;
            entity.set(
                "AddTag",
                lua.create_function(|_, _: MultiValue| Ok(()))?,
            )?;
            entity.set(
                "HasTag",
                lua.create_function(|_, _: MultiValue| Ok(false))?,
            )?;
            Ok(entity)
        })?,
    )?;
    sim.set(
        "FindEntities",
        lua.create_function(|lua, _: MultiValue| lua.create_table())?,
    )?;
    sim.set(
        "GetEntitiesInRadius",
        lua.create_function(|lua, _: MultiValue| lua.create_table())?,
    )?;
    globals.set("TheSim", sim)?;

    let tiles: Arc<Mutex<FxHashMap<(i32, i32), i32>>> = Arc::new(Mutex::new(FxHashMap::default()));
    let world_size = Arc::new(Mutex::new((0i32, 0i32)));
    let world_sim = lua.create_table()?;
    let size_for_set = Arc::clone(&world_size);
    world_sim.set(
        "SetWorldSize",
        lua.create_function(move |_, args: MultiValue| {
            let values = numeric_args(args);
            if values.len() >= 2 {
                *size_for_set.lock().unwrap() = (values[values.len() - 2] as i32, values[values.len() - 1] as i32);
            }
            Ok(())
        })?,
    )?;
    let size_for_get = Arc::clone(&world_size);
    world_sim.set(
        "GetWorldSize",
        lua.create_function(move |_, _: MultiValue| Ok(*size_for_get.lock().unwrap()))?,
    )?;
    let tiles_for_set = Arc::clone(&tiles);
    world_sim.set(
        "SetTile",
        lua.create_function(move |_, args: MultiValue| {
            let values = numeric_args(args);
            if values.len() >= 3 {
                tiles_for_set.lock().unwrap().insert(
                    (values[values.len() - 3] as i32, values[values.len() - 2] as i32),
                    values[values.len() - 1] as i32,
                );
            }
            Ok(())
        })?,
    )?;
    let tiles_for_get = Arc::clone(&tiles);
    world_sim.set(
        "GetTile",
        lua.create_function(move |_, args: MultiValue| {
            let values = numeric_args(args);
            let tile = if values.len() >= 2 {
                *tiles_for_get
                    .lock()
                    .unwrap()
                    .get(&(values[values.len() - 2] as i32, values[values.len() - 1] as i32))
                    .unwrap_or(&0)
            } else {
                0
            };
            Ok(tile)
        })?,
    )?;
    let tiles_for_visual = Arc::clone(&tiles);
    world_sim.set(
        "GetVisualTileAtPosition",
        lua.create_function(move |_, args: MultiValue| {
            let values = numeric_args(args);
            let tile = if values.len() >= 2 {
                *tiles_for_visual
                    .lock()
                    .unwrap()
                    .get(&(values[values.len() - 2] as i32, values[values.len() - 1] as i32))
                    .unwrap_or(&0)
            } else {
                0
            };
            Ok(tile)
        })?,
    )?;
    world_sim.set(
        "ReserveTile",
        lua.create_function(|_, _: MultiValue| Ok(true))?,
    )?;
    world_sim.set(
        "GenerateSessionIdentifier",
        lua.create_function(|_, _: MultiValue| Ok("opendst-headless"))?,
    )?;
    world_sim.set(
        "LuaPrint",
        lua.create_function(|_, _: MultiValue| Ok(()))?,
    )?;
    let tiles_for_reset = Arc::clone(&tiles);
    world_sim.set(
        "ResetAll",
        lua.create_function(move |_, _: MultiValue| {
            tiles_for_reset.lock().unwrap().clear();
            Ok(())
        })?,
    )?;
    globals.set("WorldSim", world_sim)?;

    let package: Table = globals.get("package")?;
    let assetpath = lua.create_table()?;
    let root_entry = lua.create_table()?;
    root_entry.set("path", "")?;
    assetpath.raw_set(1, root_entry)?;
    package.set("assetpath", assetpath)?;
    let loaders: Table = package.get("loaders")?;
    let loader_vfs = vfs;
    let loader = scope.create_function(move |lua, path: String| {
        for candidate in normalize_script_path(&path) {
            if let Ok(source) = loader_vfs.read_script(&candidate) {
                let function = lua.load(&source).set_name(candidate.as_str()).into_function()?;
                return Ok(Value::Function(function));
            }
        }
        Ok(Value::Nil)
    })?;
    loaders.raw_set(1, loader)?;

    let load_vfs = vfs;
    globals.set(
        "kleiloadlua",
        scope.create_function(move |lua, path: String| {
            for candidate in normalize_script_path(&path) {
                if let Ok(source) = load_vfs.read_script(&candidate) {
                    let function = lua.load(&source).set_name(candidate.as_str()).into_function()?;
                    return Ok(Value::Function(function));
                }
            }
            Ok(Value::Nil)
        })?,
    )?;
    for name in ["softresolvefilepath", "resolvefilepath"] {
        let resolve_vfs = vfs;
        globals.set(
            name,
            scope.create_function(move |_, path: String| {
                for candidate in normalize_script_path(&path) {
                    if resolve_vfs.read_script(&candidate).is_ok() {
                        return Ok(Some(candidate));
                    }
                }
                Ok(None::<String>)
            })?,
        )?;
    }
    let exists_vfs = vfs;
    globals.set(
        "kleifileexists",
        scope.create_function(move |_, path: String| {
            Ok(exists_vfs.exists(&path)
                || normalize_script_path(&path)
                    .into_iter()
                    .any(|candidate| exists_vfs.exists(&candidate)))
        })?,
    )?;

    for name in ["print", "nolineprint"] {
        globals.set(
            name,
            lua.create_function(|_, _: MultiValue| Ok(()))?,
        )?;
    }
    globals.set(
        "utf8char",
        lua.create_function(|_, cp: u32| Ok(char::from_u32(cp).map(|c| c.to_string()).unwrap_or_default()))?,
    )?;
    globals.set(
        "utf8strlen",
        lua.create_function(|_, value: String| Ok(value.chars().count()))?,
    )?;
    globals.set(
        "utf8substr",
        lua.create_function(|_, (value, start, end): (String, isize, Option<isize>)| {
            let chars: Vec<char> = value.chars().collect();
            let len = chars.len() as isize;
            let start = (if start < 0 { len + start } else { start - 1 }).max(0) as usize;
            let end = match end {
                Some(value) if value < 0 => (len + value + 1).max(0) as usize,
                Some(value) => value.max(0) as usize,
                None => chars.len(),
            };
            Ok(if start >= chars.len() || start >= end {
                String::new()
            } else {
                chars[start..end.min(chars.len())].iter().collect()
            })
        })?,
    )?;
    globals.set(
        "utf8strtoupper",
        lua.create_function(|_, value: String| Ok(value.to_uppercase()))?,
    )?;
    globals.set(
        "utf8strtolower",
        lua.create_function(|_, value: String| Ok(value.to_lowercase()))?,
    )?;
    for name in ["hash", "smallhash"] {
        globals.set(
            name,
            lua.create_function(|_, value: String| Ok(lua_hash(&value)))?,
        )?;
    }
    globals.set("GetTime", lua.create_function(|_, _: MultiValue| Ok(0.0f64))?)?;
    globals.set("GetTimeReal", lua.create_function(|_, _: MultiValue| Ok(0.0f64))?)?;
    globals.set("GetTick", lua.create_function(|_, _: MultiValue| Ok(0u64))?)?;
    globals.set("GetTickTime", lua.create_function(|_, _: MultiValue| Ok(1.0f64 / 30.0))?)?;
    globals.set("IsConsole", lua.create_function(|_, _: MultiValue| Ok(false))?)?;
    globals.set("IsNotConsole", lua.create_function(|_, _: MultiValue| Ok(true))?)?;
    globals.set("IsSteam", lua.create_function(|_, _: MultiValue| Ok(true))?)?;
    globals.set("IsRail", lua.create_function(|_, _: MultiValue| Ok(false))?)?;
    globals.set("IsPS4", lua.create_function(|_, _: MultiValue| Ok(false))?)?;
    globals.set("IsXB1", lua.create_function(|_, _: MultiValue| Ok(false))?)?;
    globals.set("IsNX", lua.create_function(|_, _: MultiValue| Ok(false))?)?;
    globals.set("IsWin32", lua.create_function(|_, _: MultiValue| Ok(true))?)?;
    globals.set("IsLinux", lua.create_function(|_, _: MultiValue| Ok(false))?)?;
    globals.set("IsOSX", lua.create_function(|_, _: MultiValue| Ok(false))?)?;
    globals.set(
        "Asset",
        lua.create_function(|lua, (asset_type, file, param): (String, String, Option<Value>)| {
            let table = lua.create_table()?;
            table.set("type", asset_type)?;
            table.set("file", file)?;
            if let Some(param) = param {
                table.set("param", param)?;
            }
            Ok(table)
        })?,
    )?;
    Ok(())
}

fn value_string(value: Value) -> Option<String> {
    match value {
        Value::String(value) => value.to_str().ok().map(|value| value.to_string()),
        _ => None,
    }
}

fn numeric_args(args: MultiValue) -> Vec<f64> {
    args.into_iter()
        .filter_map(|value| match value {
            Value::Integer(value) => Some(value as f64),
            Value::Number(value) => Some(value),
            _ => None,
        })
        .collect()
}

fn lua_hash(value: &str) -> u32 {
    let mut hash = 0u32;
    for byte in value.bytes() {
        let byte = byte.to_ascii_lowercase() as u32;
        hash = byte
            .wrapping_add(hash.wrapping_shl(6))
            .wrapping_add(hash.wrapping_shl(16))
            .wrapping_sub(hash);
    }
    hash
}

fn normalize_key(key: &str) -> String {
    let key = key.trim().trim_start_matches('.');
    let key = key
        .strip_prefix("TUNING.")
        .or_else(|| key.strip_prefix("tuning."))
        .unwrap_or(key);
    key.to_owned()
}

fn lookup_raw(raw: &FxHashMap<String, f64>, key: &str) -> Option<f64> {
    raw.get(key).copied().or_else(|| {
        raw.iter()
            .find(|(candidate, _)| candidate.eq_ignore_ascii_case(key))
            .map(|(_, value)| *value)
    })
}

fn core_value(core: &CoreTuning, key: &str) -> Option<f64> {
    Some(match key.to_ascii_uppercase().as_str() {
        "WILSON_HEALTH" => core.wilson_health,
        "WILSON_HUNGER" => core.wilson_hunger,
        "WILSON_SANITY" => core.wilson_sanity,
        "WILSON_RUN_SPEED" => core.wilson_run_speed,
        "WILSON_HUNGER_RATE" => core.wilson_hunger_rate,
        "TOTAL_DAY_TIME" => core.total_day_time,
        "SEG_TIME" => core.seg_time,
        "DEFAULT_TEMP" => core.default_temp,
        "FREEZING_TEMP" => core.freezing_temp,
        "OVERHEAT_TEMP" => core.overheat_temp,
        "EVERGREEN_CHOPS_SMALL" => core.evergreen_chops_small,
        "EVERGREEN_CHOPS_NORMAL" => core.evergreen_chops_normal,
        "EVERGREEN_CHOPS_TALL" => core.evergreen_chops_tall,
        "ROCK_MINE_WORK" => core.rock_mine_work,
        "SPIDER_HEALTH" => core.spider_health,
        "SPIDER_DAMAGE" => core.spider_damage,
        "SPIDER_ATTACK_PERIOD" => core.spider_attack_period,
        "SPIDER_RUN_SPEED" => core.spider_run_speed,
        "HOUND_HEALTH" => core.hound_health,
        "HOUND_DAMAGE" => core.hound_damage,
        "HOUND_ATTACK_PERIOD" => core.hound_attack_period,
        "HOUND_RUN_SPEED" => core.hound_run_speed,
        "PIG_HEALTH" => core.pig_health,
        "PIG_DAMAGE" => core.pig_damage,
        "PIG_RUN_SPEED" => core.pig_run_speed,
        "BEEFALO_HEALTH" => core.beefalo_health,
        "BEEFALO_DAMAGE" => core.beefalo_damage,
        "BEEFALO_RUN_SPEED" => core.beefalo_run_speed,
        "RABBIT_HEALTH" => core.rabbit_health,
        "RABBIT_RUN_SPEED" => core.rabbit_run_speed,
        "TENTACLE_HEALTH" => core.tentacle_health,
        "TENTACLE_DAMAGE" => core.tentacle_damage,
        "TENTACLE_ATTACK_PERIOD" => core.tentacle_attack_period,
        "DEERCLOPS_HEALTH" => core.deerclops_health,
        "DEERCLOPS_DAMAGE" => core.deerclops_damage,
        "DEERCLOPS_RUN_SPEED" => core.deerclops_run_speed,
        "DRAGONFLY_HEALTH" => core.dragonfly_health,
        "DRAGONFLY_DAMAGE" => core.dragonfly_damage,
        "DRAGONFLY_RUN_SPEED" => core.dragonfly_run_speed,
        "PERISH_SUPERFAST" => core.perish_superfast,
        "PERISH_FAST" => core.perish_fast,
        "PERISH_MED" => core.perish_med,
        "PERISH_SLOW" => core.perish_slow,
        "PERISH_PRESERVED" => core.perish_preserved,
        "CAMPFIRE_FUEL_MAX" => core.campfire_fuel_max,
        "FIREPIT_FUEL_MAX" => core.firepit_fuel_max,
        "TORCH_FUEL_MAX" => core.torch_fuel_max,
        "AXE_DAMAGE" => core.axe_damage,
        "PICKAXE_DAMAGE" => core.pickaxe_damage,
        "SPEAR_DAMAGE" => core.spear_damage,
        "LOGSUIT_ABSORB" => core.logsuit_absorb,
        "FOOTBALLHAT_ABSORB" => core.footballhat_absorb,
        "NIGHT_DARKNESS_CHARLIE_DELAY" => core.night_darkness_charlie_delay,
        "NIGHT_CHARLIE_DAMAGE" => core.night_charlie_damage,
        _ => return None,
    })
}

fn flatten_numbers(table: &Table) -> Result<FxHashMap<String, f64>, mlua::Error> {
    let mut out = FxHashMap::default();
    flatten_table(table, "", &mut out)?;
    Ok(out)
}

fn flatten_table(
    table: &Table,
    prefix: &str,
    out: &mut FxHashMap<String, f64>,
) -> Result<(), mlua::Error> {
    for pair in table.clone().pairs::<Value, Value>() {
        let (key, value) = pair?;
        let Some(key) = lua_key(&key) else { continue };
        let path = if prefix.is_empty() {
            key
        } else {
            format!("{prefix}.{key}")
        };
        match value {
            Value::Integer(value) => {
                out.insert(path, value as f64);
            }
            Value::Number(value) => {
                out.insert(path, value);
            }
            Value::Boolean(value) => {
                out.insert(path, if value { 1.0 } else { 0.0 });
            }
            Value::Table(value) => flatten_table(&value, &path, out)?,
            _ => {}
        }
    }
    Ok(())
}

fn extract_world_tiles(table: &Table) -> Result<FxHashMap<String, u16>, mlua::Error> {
    let mut out = FxHashMap::default();
    for pair in table.clone().pairs::<Value, Value>() {
        let (key, value) = pair?;
        let Some(key) = lua_key(&key) else { continue };
        let number = match value {
            Value::Integer(value) if value >= 0 && value <= u16::MAX as i64 => Some(value as u16),
            Value::Number(value) if value.is_finite() && value >= 0.0 && value <= u16::MAX as f64 => {
                Some(value as u16)
            }
            _ => None,
        };
        if let Some(value) = number {
            out.insert(key, value);
        }
    }
    Ok(out)
}

fn lua_key(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => value.to_str().ok().map(|value| value.to_string()),
        Value::Integer(value) => Some(value.to_string()),
        Value::Number(value) if value.is_finite() => Some(value.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanroom_defaults_are_finite_and_nonempty() {
        let tuning = OfficialTuning::default_cleanroom();
        assert!(tuning.core.wilson_health.is_finite());
        assert!(tuning.core.total_day_time.is_finite());
        assert!(tuning.core.total_day_time > 0.0);
        assert!(tuning.raw_numbers.is_empty());
        assert!(tuning.world_tiles.is_empty());
    }

    #[test]
    fn setting_a_raw_wilson_value_refreshes_core() {
        let mut tuning = OfficialTuning::default_cleanroom();
        tuning.set_number("TUNING.WILSON_HEALTH", 321.0);
        assert_eq!(tuning.get_number("WILSON_HEALTH"), Some(321.0));
        assert_eq!(tuning.core.wilson_health, 321.0);
    }

    #[test]
    fn official_scripts_extract_when_dst_is_installed() {
        let Ok(install) = opendst_vfs::DstInstallation::discover() else {
            return;
        };
        let vfs = opendst_vfs::VirtualFs::open(install).unwrap();
        let tuning = OfficialTuning::extract_from_vfs(&vfs).unwrap();
        assert!(tuning.world_tiles.len() >= 50);
        assert!(tuning.raw_numbers.len() >= 500);
    }
}
