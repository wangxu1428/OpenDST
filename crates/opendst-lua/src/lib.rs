//! Per-world LuaJIT 2.1 / Lua 5.1 runtime for OpenDST.
//!
//! Each [`LuaRuntime`] owns an isolated `mlua::Lua` state and script provider
//! handle with zero process-global statics, enabling concurrent multi-world
//! simulations (e.g. Forest + Caves) inside a single host process.

pub mod anim_sound_net;
pub mod entity_bridge;
pub mod entity_store;
pub mod netvar_bindings;
pub mod save_loader;
pub mod server_env;
pub mod sim_host;
pub mod worldgen_env;
pub mod worldsim;

pub use anim_sound_net::{install_anim_sound_net, tick_animations_and_dispatch};
pub use entity_bridge::install_entity_bridge;
pub use entity_store::{
    attach_to_lua_inst, extract_guid, install_class_table, lock_entities, make_component_instance,
    AnimStateData, DynamicShadowData, EntityRecord, EntityStore, FollowerData, GroundCreepData,
    ImageWidgetData, LabelData, LightData, LightWatcherData, MiniMapEntityData, NetworkData,
    PhysicsData, PlayingSoundInfo, RegisteredTagSet, SimWorldBridge, SoundEmitterData,
    SoundEventRecord, TextWidgetData, TransformData, UiTransformData, VfxEffectData,
};
pub use netvar_bindings::{flush_dirty_netvars, install_netvar_constructors, NetVarHandle};
pub use save_loader::{PersistentStore, StagedWorldSave};
pub use server_env::{
    install_server_env, install_server_env_with_bridge, ConnectedClient, DedicatedServerConfig,
    MapHandle, PathfinderHandle, ServerRuntimeState,
};
pub use sim_host::{OfficialSimHost, SimTickTelemetry, OFFICIAL_SIM_DT};
pub use worldgen_env::{WorldGenConfig, WorldGenOutput, WorldGenPreset};
pub use worldsim::{install_worldsim, WorldSimHandle};

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use mlua::{Function, Lua, LuaOptions, MultiValue, StdLib, Table, Value};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[cfg(not(any(feature = "luajit", feature = "lua51")))]
compile_error!("opendst-lua requires either the `luajit` or `lua51` feature to be enabled");

/// Errors produced by the OpenDST Lua runtime and script providers.
#[derive(Debug, Error)]
pub enum LuaError {
    #[error("script provider error: {0}")]
    Provider(String),
    #[error("lua error: {0}")]
    Lua(#[from] mlua::Error),
    #[error("lua runtime error: {0}")]
    Runtime(String),
}

/// Abstract read-only source of DST Lua scripts (VFS, in-memory fixture, etc.).
pub trait ScriptProvider: Send + Sync {
    fn read_script(&self, path: &str) -> Result<String, LuaError>;

    fn file_exists(&self, path: &str) -> bool {
        self.read_script(path).is_ok()
    }
}

impl ScriptProvider for opendst_vfs::VirtualFs {
    fn read_script(&self, path: &str) -> Result<String, LuaError> {
        opendst_vfs::VirtualFs::read_script(self, path)
            .map_err(|e| LuaError::Provider(e.to_string()))
    }

    fn file_exists(&self, path: &str) -> bool {
        let norm = normalize_script_path(path);
        self.exists(&norm) || self.exists(path)
    }
}

/// Active Lua VM backend compiled into this crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LuaEngineKind {
    LuaJit21,
    Lua51,
}

impl LuaEngineKind {
    pub fn as_str(self) -> &'static str {
        match self {
            LuaEngineKind::LuaJit21 => "LuaJit21",
            LuaEngineKind::Lua51 => "Lua51",
        }
    }
}

/// Summary returned after booting the official DST core Lua scripts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfficialCoreSummary {
    pub engine_kind: String,
    pub lua_version: String,
    pub jit_version: Option<String>,
    pub gc64: bool,
    pub world_tiles_count: usize,
    pub tuning_entries_count: usize,
    pub class_loaded: bool,
    pub loaded_scripts: Vec<String>,
}

impl OfficialCoreSummary {
    /// Serializes this summary to JSON.
    pub fn to_json(&self) -> Result<String, LuaError> {
        serde_json::to_string(self).map_err(|e| LuaError::Runtime(e.to_string()))
    }
}

/// Strictly per-world Lua runtime (no process-global statics).
pub struct LuaRuntime {
    lua: Lua,
    provider: Arc<dyn ScriptProvider>,
    loaded_scripts: Arc<Mutex<Vec<String>>>,
    engine_kind: LuaEngineKind,
}

impl LuaRuntime {
    /// Creates a fresh isolated Lua VM bound to `provider` and installs minimal
    /// DST engine globals, VFS `package.loaders`, and `kleiloadlua`.
    pub fn new(provider: Arc<dyn ScriptProvider>) -> Result<Self, LuaError> {
        // DST core scripts (`stacktrace.lua`, `strict.lua`, `dumper.lua`,
        // `debugtools.lua`) require Lua's standard `debug` library (`debug.getinfo`,
        // `debug.getlocal`, `debug.getupvalue`, `debug.traceback`). Open
        // `StdLib::ALL_SAFE | StdLib::DEBUG` (without `ffi`).
        let lua =
            unsafe { Lua::unsafe_new_with(StdLib::ALL_SAFE | StdLib::DEBUG, LuaOptions::default()) };
        restrict_debug_sandbox(&lua)?;
        let loaded_scripts = Arc::new(Mutex::new(Vec::new()));
        let engine_kind = compiled_engine_kind();

        install_engine_globals(&lua, Arc::clone(&provider), Arc::clone(&loaded_scripts))?;

        Ok(Self {
            lua,
            provider,
            loaded_scripts,
            engine_kind,
        })
    }

    /// Returns the compiled Lua engine backend (`LuaJit21` or `Lua51`).
    pub fn engine_kind(&self) -> LuaEngineKind {
        self.engine_kind
    }

    /// Exposes the underlying per-world `mlua::Lua` state.
    pub fn lua(&self) -> &Lua {
        &self.lua
    }

    /// Configures this isolated Lua state with all pre-boot globals expected by
    /// official DST `scripts/worldgen_main.lua` (`GEN_PARAMETERS`, `GEN_MODDATA`,
    /// `SEED`, `BRANCH`, `TileGroupManager`, `perlin`, `kleiregistermods`, etc.).
    pub fn prepare_worldgen(&self, config: &WorldGenConfig) -> Result<(), LuaError> {
        worldgen_env::install_worldgen_globals(&self.lua, config)
    }

    /// Runs official unmodified DST `scripts/worldgen_main.lua` end-to-end
    /// inside this isolated Lua VM with a fresh 56-method `WorldSim` userdata
    /// instance and returns the decoded [`WorldGenOutput`].
    pub fn generate_world(&self, config: &WorldGenConfig) -> Result<WorldGenOutput, LuaError> {
        worldsim::run_worldgen_main(&self.lua, config, |path| self.exec_script(path))
    }

    /// Loads and executes a single script path through this runtime's [`ScriptProvider`].
    pub fn exec_script(&self, path: &str) -> Result<Value, LuaError> {
        let canonical = normalize_script_path(path);
        let source = self.provider.read_script(&canonical)?;
        let clean = strip_utf8_bom(&source);
        let chunk_name = format!("@{canonical}");
        let func = load_lua_chunk_with_upval_compat(&self.lua, clean, &chunk_name)?;
        let result: Value = func.call(())?;
        record_loaded(&self.loaded_scripts, &canonical);

        // Mark module as loaded in `package.loaded` so subsequent `require(...)`
        // calls (e.g. `worldtiledefs.lua` requiring `"constants"`) do not re-run it.
        if let Ok(package) = self.lua.globals().get::<Table>("package") {
            if let Ok(loaded) = package.get::<Table>("loaded") {
                let stored = if matches!(result, Value::Nil) {
                    Value::Boolean(true)
                } else {
                    result.clone()
                };
                if let Some(mod_name) = script_path_to_module_key(&canonical) {
                    let _ = loaded.set(mod_name, stored.clone());
                }
                let _ = loaded.set(canonical.as_str(), stored);
            }
        }
        Ok(result)
    }

    /// Boots official unmodified Steam DST core scripts (`scripts/class.lua`,
    /// `scripts/constants.lua`, optional `scripts/tiledefs.lua`, and
    /// `scripts/tuning.lua` along with their transitive `require(...)`
    /// dependencies) and summarizes the verified Lua state.
    pub fn boot_official_core(&self) -> Result<OfficialCoreSummary, LuaError> {
        self.exec_script("scripts/class.lua")?;
        self.exec_script("scripts/constants.lua")?;
        if self.provider.file_exists("scripts/tiledefs.lua") {
            self.exec_script("scripts/tiledefs.lua")?;
        }
        self.exec_script("scripts/tuning.lua")?;

        let globals = self.lua.globals();
        let lua_version: String = globals
            .get::<Value>("_VERSION")?
            .as_string()
            .and_then(|s| s.to_str().ok().map(|v| v.to_string()))
            .unwrap_or_else(|| "unknown".to_string());

        let jit_version: Option<String> = match globals.get::<Value>("jit")? {
            Value::Table(jit_tbl) => jit_tbl.get::<Option<String>>("version")?,
            _ => None,
        };

        let gc64 = detect_gc64(&self.lua, jit_version.is_some());

        let class_loaded = matches!(globals.get::<Value>("Class")?, Value::Function(_));

        let world_tiles_count = match globals.get::<Value>("WORLD_TILES")? {
            Value::Table(tbl) => count_table_entries(&tbl)?,
            _ => 0,
        };

        let tuning_entries_count = match globals.get::<Value>("TUNING")? {
            Value::Table(tbl) => count_table_entries(&tbl)?,
            _ => 0,
        };

        let loaded_scripts = self
            .loaded_scripts
            .lock()
            .map_err(|_| LuaError::Runtime("loaded_scripts lock poisoned".to_string()))?
            .clone();

        Ok(OfficialCoreSummary {
            engine_kind: self.engine_kind.as_str().to_string(),
            lua_version,
            jit_version,
            gc64,
            world_tiles_count,
            tuning_entries_count,
            class_loaded,
            loaded_scripts,
        })
    }
}

fn restrict_debug_sandbox(lua: &Lua) -> Result<(), LuaError> {
    let globals = lua.globals();
    let allowed = lua.create_table()?;
    if let Value::Table(raw_debug) = globals.get::<Value>("debug")? {
        for name in ["getinfo", "getlocal", "getupvalue", "traceback"] {
            let f: Value = raw_debug.get(name)?;
            if !matches!(f, Value::Nil) {
                allowed.raw_set(name, f)?;
            }
        }
    }

    let restricted = lua.create_table()?;
    // Expose read-only `debug.getmetatable` (needed by official `scripts/dumper.lua:200`),
    // while shielding the locked `debug` table's own metatable.
    if let Value::Table(raw_debug) = globals.get::<Value>("debug")? {
        if let Value::Function(raw_gmt) = raw_debug.get::<Value>("getmetatable")? {
            let restricted_ref = restricted.clone();
            allowed.raw_set(
                "getmetatable",
                lua.create_function(move |_, val: Value| -> mlua::Result<Value> {
                    if let Value::Table(ref t) = val {
                        if t == &restricted_ref {
                            return Ok(Value::Boolean(false));
                        }
                    }
                    raw_gmt.call::<Value>(val)
                })?,
            )?;
        }
    }
    let mt = lua.create_table()?;
    mt.raw_set("__index", allowed)?;
    mt.raw_set(
        "__newindex",
        lua.create_function(|_, _args: MultiValue| -> mlua::Result<()> {
            Err(mlua::Error::RuntimeError(
                "debug library table is read-only".to_string(),
            ))
        })?,
    )?;
    mt.raw_set("__metatable", false)?;
    restricted.set_metatable(Some(mt));
    globals.set("debug", restricted.clone())?;

    if let Value::Table(package) = globals.get::<Value>("package")? {
        package.set("loadlib", Value::Nil)?;
        if let Value::Table(loaded) = package.get::<Value>("loaded")? {
            loaded.set("debug", restricted)?;
        }
    }
    Ok(())
}

fn compiled_engine_kind() -> LuaEngineKind {
    #[cfg(feature = "luajit")]
    {
        LuaEngineKind::LuaJit21
    }
    #[cfg(all(not(feature = "luajit"), feature = "lua51"))]
    {
        LuaEngineKind::Lua51
    }
}

fn strip_utf8_bom(src: &str) -> &str {
    src.strip_prefix('\u{feff}').unwrap_or(src)
}

/// Compiles a Lua chunk, transparently boxing read-only `ALL_CAPS` locals into
/// a single local table ONLY when stock LuaJIT/Lua 5.1 rejects the chunk with
/// `"more than 60 upvalues"` (Klei DST ships a raised `MAXUPVALUES` limit).
/// Preserves exact line numbers and leaves all other chunks untouched.
fn load_lua_chunk_with_upval_compat(
    lua: &Lua,
    src: &str,
    chunk_name: &str,
) -> mlua::Result<Function> {
    match lua.load(src).set_name(chunk_name).into_function() {
        Ok(f) => Ok(f),
        Err(err) => {
            if err.to_string().contains("more than 60 upvalues") {
                if let Some(rewritten) = compact_upper_const_upvalues(src) {
                    return lua.load(&rewritten).set_name(chunk_name).into_function();
                }
            }
            Err(err)
        }
    }
}

fn is_upper_const_ident(ident: &str) -> bool {
    ident.len() >= 4
        && ident.as_bytes()[0].is_ascii_uppercase()
        && ident
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

fn compact_upper_const_upvalues(src: &str) -> Option<String> {
    use std::collections::{HashMap, HashSet};

    // 1. Collect candidate `local UPPER_CONST =` declarations and verify each
    //    appears at most once as a declaration and is never reassigned.
    let mut decl_counts: HashMap<String, usize> = HashMap::new();
    let mut non_local_assigns: HashSet<String> = HashSet::new();
    for line in src.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("--") {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("local ") {
            let rest = rest.trim_start();
            let ident_end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            let ident = &rest[..ident_end];
            let after = rest[ident_end..].trim_start();
            if is_upper_const_ident(ident)
                && after.starts_with('=')
                && !after.starts_with("==")
            {
                *decl_counts.entry(ident.to_string()).or_insert(0) += 1;
            }
        } else {
            let ident_end = trimmed
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(trimmed.len());
            let ident = &trimmed[..ident_end];
            let after = trimmed[ident_end..].trim_start();
            if is_upper_const_ident(ident)
                && after.starts_with('=')
                && !after.starts_with("==")
            {
                non_local_assigns.insert(ident.to_string());
            }
        }
    }

    let boxed: HashSet<String> = decl_counts
        .into_iter()
        .filter(|(name, count)| *count == 1 && !non_local_assigns.contains(name))
        .map(|(name, _)| name)
        .collect();
    if boxed.is_empty() {
        return None;
    }

    // 2. Single-pass Lua lexer rewriting comments/strings verbatim and
    //    converting matching `local NAME =` / standalone `NAME` to `__odst_c.NAME`.
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len() + 256);
    out.push_str("local __odst_c = {} ");

    let mut i = 0usize;
    let mut prev_non_ws: u8 = 0;
    while i < bytes.len() {
        let b = bytes[i];
        // Comments: `--[[ ... ]]` or `-- ... \n`
        if b == b'-' && i + 1 < bytes.len() && bytes[i + 1] == b'-' {
            let start = i;
            i += 2;
            if i + 1 < bytes.len() && bytes[i] == b'[' && bytes[i + 1] == b'[' {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b']' && bytes[i + 1] == b']') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
            } else {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            out.push_str(&src[start..i]);
            continue;
        }
        // Quoted strings: `"..."` or `'...'`
        if b == b'"' || b == b'\'' {
            let quote = b;
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push_str(&src[start..i]);
            prev_non_ws = quote;
            continue;
        }
        // Long strings: `[[ ... ]]`
        if b == b'[' && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            let start = i;
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b']' && bytes[i + 1] == b']') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            out.push_str(&src[start..i]);
            prev_non_ws = b']';
            continue;
        }
        // Identifiers / keywords
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &src[start..i];
            if word == "local" && prev_non_ws != b'.' && prev_non_ws != b':' {
                let mut j = i;
                while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                    j += 1;
                }
                let id_start = j;
                while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                    j += 1;
                }
                let next_word = &src[id_start..j];
                let mut k = j;
                while k < bytes.len() && (bytes[k] == b' ' || bytes[k] == b'\t') {
                    k += 1;
                }
                let is_eq = k < bytes.len()
                    && bytes[k] == b'='
                    && !(k + 1 < bytes.len() && bytes[k + 1] == b'=');
                if boxed.contains(next_word) && is_eq {
                    out.push_str("__odst_c.");
                    out.push_str(next_word);
                    i = j;
                    prev_non_ws = next_word.as_bytes()[next_word.len() - 1];
                    continue;
                }
            }
            if prev_non_ws != b'.' && prev_non_ws != b':' && boxed.contains(word) {
                out.push_str("__odst_c.");
                out.push_str(word);
            } else {
                out.push_str(word);
            }
            prev_non_ws = word.as_bytes()[word.len() - 1];
            continue;
        }
        let ch = src[i..].chars().next()?;
        out.push(ch);
        if !b.is_ascii_whitespace() {
            prev_non_ws = b;
        }
        i += ch.len_utf8();
    }

    Some(out)
}

fn normalize_script_path(raw: &str) -> String {
    let mut path = raw.trim().replace('\\', "/");
    while path.contains("//") {
        path = path.replace("//", "/");
    }
    loop {
        if let Some(rest) = path.strip_prefix('/') {
            path = rest.to_owned();
        } else if let Some(rest) = path.strip_prefix("./") {
            path = rest.to_owned();
        } else {
            break;
        }
    }
    if !path.to_ascii_lowercase().starts_with("scripts/") {
        path = format!("scripts/{path}");
    }
    if Path::new(&path).extension().is_none() {
        path.push_str(".lua");
    }
    path
}

fn normalize_module_name(module: &str) -> String {
    let mut replaced = module.trim().replace('\\', "/");
    if !replaced.to_ascii_lowercase().ends_with(".lua") {
        replaced = replaced.replace('.', "/");
    }
    normalize_script_path(&replaced)
}

fn script_path_to_module_key(canonical: &str) -> Option<&str> {
    let rest = canonical
        .strip_prefix("scripts/")
        .or_else(|| canonical.strip_prefix("SCRIPTS/"))?;
    Some(rest.strip_suffix(".lua").unwrap_or(rest))
}

fn record_loaded(loaded: &Arc<Mutex<Vec<String>>>, path: &str) {
    if let Ok(mut guard) = loaded.lock() {
        if !guard.iter().any(|existing| existing.eq_ignore_ascii_case(path)) {
            guard.push(path.to_string());
        }
    }
}

fn count_table_entries(tbl: &Table) -> Result<usize, LuaError> {
    let mut count = 0usize;
    for pair in tbl.pairs::<Value, Value>() {
        pair?;
        count += 1;
    }
    Ok(count)
}

/// Klei-compatible lowercase 32-bit sdbm string hash used by DST `hash(str)`.
fn klei_hash(input: &str) -> u32 {
    let mut h: u32 = 0;
    for b in input.bytes() {
        let lower = b.to_ascii_lowercase() as u32;
        h = lower
            .wrapping_add(h.wrapping_shl(6))
            .wrapping_add(h.wrapping_shl(16))
            .wrapping_sub(h);
    }
    h
}

fn detect_gc64(lua: &Lua, has_jit: bool) -> bool {
    if !has_jit {
        return false;
    }

    // 1. Check ffi.abi("gc64") if ffi happens to be loaded in this state.
    if let Ok(true) = lua
        .load("local ok, ffi = pcall(require, 'ffi'); return ok and ffi and ffi.abi and ffi.abi('gc64') or false")
        .eval::<bool>()
    {
        return true;
    }

    // 2. On GC64 x64, heap pointers printed by tostring({}) use > 8 hex digits when >= 2^32.
    if let Ok(ptr_str) = lua.load("return tostring({})").eval::<String>() {
        if let Some(hex) = ptr_str.split("0x").nth(1) {
            let digits = hex.chars().take_while(|c| c.is_ascii_hexdigit()).count();
            if digits > 8 {
                return true;
            }
        }
    }

    // 3. Authoritative fallback for LuaJIT builds if ASLR placed a GC64 table below 4 GiB.
    #[cfg(feature = "luajit")]
    {
        let probe = unsafe { Lua::unsafe_new() };
        if let Ok(v) = probe
            .load("local ok, ffi = pcall(require, 'ffi'); return ok and ffi.abi('gc64') or false")
            .eval::<bool>()
        {
            return v;
        }
    }

    false
}

fn install_engine_globals(
    lua: &Lua,
    provider: Arc<dyn ScriptProvider>,
    loaded_scripts: Arc<Mutex<Vec<String>>>,
) -> Result<(), LuaError> {
    let globals = lua.globals();

    // Standard DST runtime environment constants.
    globals.set("PLATFORM", "WIN32_STEAM")?;
    globals.set("BRANCH", "release")?;
    globals.set("CONFIGURATION", "PRODUCTION")?;
    globals.set("APP_REGION", "NONE")?;
    globals.set("APP_VERSION", "0")?;
    globals.set("APP_BUILD_DATE", "0")?;
    globals.set("APP_BUILD_TIME", "0")?;
    globals.set("MODS_ENABLED", false)?;
    globals.set("CHEATS_ENABLED", false)?;
    globals.set("DEBUG_MODE", false)?;
    globals.set("MODS_ROOT", "../mods/")?;
    globals.set("IS_STEAM_DECK", false)?;
    globals.set("RUN_GLOBAL_INIT", false)?;
    globals.set("FRAMES", 1.0_f64 / 30.0_f64)?;

    // Writable metatable.__index table required by `scripts/tilegroups.lua`.
    worldgen_env::install_tile_group_manager(lua)?;

    // Global 3D Perlin noise [0.0, 1.0] (`scripts/map/ocean_gen.lua`, weather).
    globals.set(
        "perlin",
        lua.create_function(|_, (x, y, z): (f64, f64, Option<f64>)| {
            Ok(worldgen_env::perlin_3d(x, y, z.unwrap_or(0.0)))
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

    // Klei C++ UTF-8 string helpers wired onto `string.utf8*` by `scripts/util.lua:1570`.
    globals.set(
        "utf8char",
        lua.create_function(|_, args: MultiValue| {
            let mut out = String::new();
            for val in args {
                let cp = match val {
                    Value::Integer(i) if i >= 0 => i as u32,
                    Value::Number(n) if n.is_finite() && n >= 0.0 => n as u32,
                    _ => continue,
                };
                if let Some(ch) = char::from_u32(cp) {
                    out.push(ch);
                }
            }
            Ok(out)
        })?,
    )?;
    globals.set(
        "utf8strlen",
        lua.create_function(|_, s: String| Ok(s.chars().count() as i64))?,
    )?;
    globals.set(
        "utf8substr",
        lua.create_function(|_, (s, start, end): (String, i64, Option<i64>)| {
            let chars: Vec<char> = s.chars().collect();
            let len = chars.len() as i64;
            if len == 0 {
                return Ok(String::new());
            }
            let norm = |idx: i64| -> i64 {
                if idx < 0 {
                    len + idx + 1
                } else {
                    idx
                }
            };
            let s_idx = norm(start).max(1);
            let e_idx = norm(end.unwrap_or(len)).min(len);
            if s_idx > e_idx || s_idx > len || e_idx < 1 {
                return Ok(String::new());
            }
            let slice = &chars[(s_idx - 1) as usize..=(e_idx - 1) as usize];
            Ok(slice.iter().collect::<String>())
        })?,
    )?;
    globals.set(
        "utf8strtoupper",
        lua.create_function(|_, s: String| Ok(s.to_uppercase()))?,
    )?;
    globals.set(
        "utf8strtolower",
        lua.create_function(|_, s: String| Ok(s.to_lowercase()))?,
    )?;
    globals.set(
        "stringidsorter",
        lua.create_function(|_, (a, b): (Option<String>, Option<String>)| {
            Ok(a.unwrap_or_default() < b.unwrap_or_default())
        })?,
    )?;
    // Klei C++ 32-bit lowercase string hash (`smallhash`; `hash` is installed below).
    globals.set(
        "smallhash",
        lua.create_function(|_, s: Option<String>| Ok(klei_hash(&s.unwrap_or_default()) as f64))?,
    )?;
    // Event server module loader (`scripts/entityscript.lua:80`).
    // Official Forge/Gorge `*_event_server` modules are omitted from `scripts.zip`;
    // return an empty table when absent so `event_server_data` callers keep working.
    {
        let prov = Arc::clone(&provider);
        globals.set(
            "requireeventfile",
            lua.create_function(move |lua, path: String| -> mlua::Result<Value> {
                let norm = normalize_script_path(&path);
                if let Ok(src) = prov.read_script(&norm) {
                    let clean = strip_utf8_bom(&src);
                    let val: Value = lua
                        .load(clean)
                        .set_name(format!("@{norm}"))
                        .eval()?;
                    if !matches!(val, Value::Nil) {
                        return Ok(val);
                    }
                }
                Ok(Value::Table(lua.create_table()?))
            })?,
        )?;
    }

    // Klei C++ varargs packing helpers (`debugprint.lua:39`, `scheduler.lua:53`).
    globals.set(
        "toarray",
        lua.create_function(|lua, args: MultiValue| {
            let tbl = lua.create_table_with_capacity(args.len(), 0)?;
            for (idx, val) in args.into_iter().enumerate() {
                tbl.raw_set((idx + 1) as i64, val)?;
            }
            Ok(tbl)
        })?,
    )?;
    globals.set(
        "toarrayornil",
        lua.create_function(|lua, args: MultiValue| -> mlua::Result<Value> {
            if args.is_empty() {
                return Ok(Value::Nil);
            }
            let tbl = lua.create_table_with_capacity(args.len(), 0)?;
            for (idx, val) in args.into_iter().enumerate() {
                tbl.raw_set((idx + 1) as i64, val)?;
            }
            Ok(Value::Table(tbl))
        })?,
    )?;

    // Platform predicate helpers used at top-level by constants.lua / util.lua.
    globals.set("IsConsole", lua.create_function(|_, ()| Ok(false))?)?;
    globals.set("IsNotConsole", lua.create_function(|_, ()| Ok(true))?)?;
    globals.set("IsPS4", lua.create_function(|_, ()| Ok(false))?)?;
    globals.set("IsXB1", lua.create_function(|_, ()| Ok(false))?)?;
    globals.set("IsNX", lua.create_function(|_, ()| Ok(false))?)?;
    globals.set("IsSteam", lua.create_function(|_, ()| Ok(true))?)?;
    globals.set("IsRail", lua.create_function(|_, ()| Ok(false))?)?;
    globals.set("IsWin32", lua.create_function(|_, ()| Ok(true))?)?;
    globals.set("IsLinux", lua.create_function(|_, ()| Ok(false))?)?;
    globals.set("IsOSX", lua.create_function(|_, ()| Ok(false))?)?;
    globals.set("IsSteamDeck", lua.create_function(|_, ()| Ok(false))?)?;

    // Strict-mode global declaration helper and string hash.
    globals.set(
        "global",
        lua.create_function(|lua, name: String| lua.globals().raw_get::<Value>(name))?,
    )?;
    globals.set(
        "hash",
        lua.create_function(|_, s: String| Ok(klei_hash(&s) as f64))?,
    )?;

    // Quiet no-op nolineprint fallback and Asset descriptor constructor.
    globals.set(
        "nolineprint",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;
    globals.set(
        "Asset",
        lua.create_function(|lua, (asset_type, file, param): (Value, Value, Value)| {
            let tbl = lua.create_table()?;
            tbl.set("type", asset_type)?;
            tbl.set("file", file)?;
            tbl.set("param", param)?;
            Ok(tbl)
        })?,
    )?;

    // kleifileexists(path, [manifest, original_path])
    {
        let prov = Arc::clone(&provider);
        globals.set(
            "kleifileexists",
            lua.create_function(move |_, args: MultiValue| {
                let raw = match args.front() {
                    Some(Value::String(s)) => s.to_str()?.to_string(),
                    _ => return Ok(false),
                };
                Ok(prov.file_exists(&raw))
            })?,
        )?;
    }

    // resolvefilepath(path, ...)
    {
        let prov = Arc::clone(&provider);
        globals.set(
            "resolvefilepath",
            lua.create_function(move |_, args: MultiValue| {
                let raw = match args.front() {
                    Some(Value::String(s)) => s.to_str()?.to_string(),
                    _ => String::new(),
                };
                if raw.is_empty() {
                    return Ok(raw);
                }
                let clean = raw.replace('\\', "/");
                if prov.file_exists(&clean) {
                    Ok(clean)
                } else {
                    Ok(normalize_script_path(&clean))
                }
            })?,
        )?;
    }

    // kleiloadlua(filename, [manifest, original_filename])
    // Exact Klei C++ semantics (`worldgen_main.lua:43`, `mods.lua:555`):
    //   - missing file        -> nil
    //   - compile success     -> Lua chunk function
    //   - Lua syntax error    -> error string
    {
        let prov = Arc::clone(&provider);
        let loaded = Arc::clone(&loaded_scripts);
        globals.set(
            "kleiloadlua",
            lua.create_function(move |lua, args: MultiValue| -> mlua::Result<Value> {
                let raw = match args.front() {
                    Some(Value::String(s)) => s.to_str()?.to_string(),
                    _ => return Ok(Value::Nil),
                };
                if raw.is_empty() {
                    return Ok(Value::Nil);
                }
                let canonical = normalize_script_path(&raw);
                let (resolved_path, src) = match prov.read_script(&canonical) {
                    Ok(src) => (canonical, src),
                    Err(_) => match prov.read_script(&raw) {
                        Ok(src) => (raw, src),
                        Err(_) => return Ok(Value::Nil),
                    },
                };
                let clean = strip_utf8_bom(&src);
                let chunk_name = format!("@{resolved_path}");
                match load_lua_chunk_with_upval_compat(lua, clean, &chunk_name) {
                    Ok(func) => {
                        record_loaded(&loaded, &resolved_path);
                        Ok(Value::Function(func))
                    }
                    Err(err) => Ok(Value::String(lua.create_string(err.to_string())?)),
                }
            })?,
        )?;
    }

    // Replace package.loaders (Lua 5.1 / LuaJIT) with a VFS-backed loader so
    // `require(...)` stays strictly deterministic and isolated per world.
    {
        let prov = Arc::clone(&provider);
        let loaded = Arc::clone(&loaded_scripts);
        let package: Table = globals.get("package")?;
        let loaders = lua.create_table()?;
        let vfs_loader: Function = lua.create_function(move |lua, module: String| {
            let canonical = normalize_module_name(&module);
            match prov.read_script(&canonical) {
                Ok(src) => {
                    let clean = strip_utf8_bom(&src);
                    let chunk_name = format!("@{canonical}");
                    let func = load_lua_chunk_with_upval_compat(lua, clean, &chunk_name)?;
                    record_loaded(&loaded, &canonical);
                    Ok(Value::Function(func))
                }
                Err(err) => Ok(Value::String(
                    lua.create_string(format!("\n\tno script '{canonical}' ({err})"))?,
                )),
            }
        })?;
        loaders.set(1, vfs_loader)?;
        package.set("loaders", loaders)?;

        // DST's util.lua `softresolvefilepath_internal` iterates `package.assetpath`.
        let assetpath = lua.create_table()?;
        let root_entry = lua.create_table()?;
        root_entry.set("path", "")?;
        assetpath.set(1, root_entry)?;
        package.set("assetpath", assetpath)?;
    }

    // Minimal TheSim stub.
    {
        let prov = Arc::clone(&provider);
        let the_sim = lua.create_table()?;
        the_sim.set(
            "IsSteamChinaClient",
            lua.create_function(|_, _self: Value| Ok(false))?,
        )?;
        the_sim.set(
            "LoadPrefabs",
            lua.create_function(|_, _args: MultiValue| Ok(()))?,
        )?;
        the_sim.set(
            "UnloadPrefabs",
            lua.create_function(|_, _args: MultiValue| Ok(()))?,
        )?;
        the_sim.set(
            "GetModDirectoryNames",
            lua.create_function(|lua, _self: Value| lua.create_table())?,
        )?;
        the_sim.set(
            "GetUsersName",
            lua.create_function(|_, _self: Value| Ok(""))?,
        )?;
        the_sim.set(
            "LuaPrint",
            lua.create_function(|_, _args: MultiValue| Ok(()))?,
        )?;
        the_sim.set(
            "GetPersistentString",
            lua.create_function(|_, args: MultiValue| {
                // Method signature: TheSim:GetPersistentString(file, callback)
                if let Some(Value::Function(cb)) = args.get(2) {
                    let _: Value = cb.call((false, ""))?;
                }
                Ok(())
            })?,
        )?;
        the_sim.set(
            "CanDownloadWorkshopMods",
            lua.create_function(|_, _self: Value| Ok(false))?,
        )?;
        the_sim.set(
            "ShouldWarnModsLoaded",
            lua.create_function(|_, _self: Value| Ok(false))?,
        )?;
        the_sim.set(
            "AtlasContains",
            lua.create_function(|_, _args: MultiValue| Ok(false))?,
        )?;
        the_sim.set(
            "WorldPointInPoly",
            lua.create_function(|_, (_self, px, pz, poly): (Value, f64, f64, Value)| {
                let Value::Table(poly_tbl) = poly else {
                    return Ok(false);
                };
                let mut verts: Vec<(f64, f64)> = Vec::new();
                for pair in poly_tbl.sequence_values::<Value>() {
                    if let Ok(Value::Table(pt)) = pair {
                        if let (Ok(x), Ok(y)) = (pt.get::<f64>(1), pt.get::<f64>(2)) {
                            verts.push((x, y));
                        }
                    }
                }
                if verts.len() < 3 {
                    return Ok(false);
                }
                let mut inside = false;
                let mut j = verts.len() - 1;
                for i in 0..verts.len() {
                    let (xi, yi) = verts[i];
                    let (xj, yj) = verts[j];
                    let intersects = ((yi > pz) != (yj > pz))
                        && (px < (xj - xi) * (pz - yi) / (yj - yi) + xi);
                    if intersects {
                        inside = !inside;
                    }
                    j = i;
                }
                Ok(inside)
            })?,
        )?;
        the_sim.set(
            "ForceAbort",
            lua.create_function(|_, _self: Value| -> mlua::Result<()> {
                Err(mlua::Error::RuntimeError(
                    "TheSim:ForceAbort called".to_string(),
                ))
            })?,
        )?;
        the_sim.set(
            "SetMemoryTracking",
            lua.create_function(|_, _args: MultiValue| Ok(()))?,
        )?;
        the_sim.set(
            "DumpMemoryStats",
            lua.create_function(|_, _args: MultiValue| Ok(()))?,
        )?;
        the_sim.set(
            "ApplyLocalWordFilter",
            lua.create_function(|_, args: MultiValue| {
                // Method signature: TheSim:ApplyLocalWordFilter(text, ...)
                Ok(args.get(1).cloned().unwrap_or(Value::Nil))
            })?,
        )?;
        the_sim.set(
            "FindEntities",
            lua.create_function(|lua, _args: MultiValue| lua.create_table())?,
        )?;
        the_sim.set(
            "FileExists",
            lua.create_function(move |_, (_self, path): (Value, String)| {
                Ok(prov.file_exists(&path))
            })?,
        )?;
        the_sim.set("GetTick", lua.create_function(|_, _self: Value| Ok(0i64))?)?;
        the_sim.set(
            "GetTickTime",
            lua.create_function(|_, _self: Value| Ok(1.0_f64 / 30.0_f64))?,
        )?;
        the_sim.set(
            "GetTime",
            lua.create_function(|_, _self: Value| Ok(0.0_f64))?,
        )?;
        globals.set("TheSim", the_sim)?;
    }

    // Minimal TheNet stub.
    {
        let the_net = lua.create_table()?;
        the_net.set(
            "GetIsServer",
            lua.create_function(|_, _self: Value| Ok(true))?,
        )?;
        the_net.set(
            "GetIsMasterSimulation",
            lua.create_function(|_, _self: Value| Ok(true))?,
        )?;
        the_net.set(
            "GetIsClient",
            lua.create_function(|_, _self: Value| Ok(false))?,
        )?;
        the_net.set(
            "IsDedicated",
            lua.create_function(|_, _self: Value| Ok(true))?,
        )?;
        the_net.set(
            "GetServerGameMode",
            lua.create_function(|_, _self: Value| Ok("survival"))?,
        )?;
        the_net.set(
            "GetUserID",
            lua.create_function(|_, _self: Value| Ok(""))?,
        )?;
        the_net.set(
            "GetSessionIdentifier",
            lua.create_function(|_, _self: Value| Ok("opendst"))?,
        )?;
        the_net.set(
            "GetServerModNames",
            lua.create_function(|lua, _self: Value| lua.create_table())?,
        )?;
        the_net.set(
            "BeginServerModSetup",
            lua.create_function(|_, _args: MultiValue| Ok(()))?,
        )?;
        the_net.set(
            "DownloadServerMods",
            lua.create_function(|_, _args: MultiValue| Ok(()))?,
        )?;
        the_net.set(
            "ServerModSetup",
            lua.create_function(|_, _args: MultiValue| Ok(()))?,
        )?;
        the_net.set(
            "ServerModCollectionSetup",
            lua.create_function(|_, _args: MultiValue| Ok(()))?,
        )?;
        globals.set("TheNet", the_net)?;
    }

    // Minimal TheInventory stub (CheckOwnership -> false).
    {
        let the_inventory = lua.create_table()?;
        the_inventory.set(
            "CheckOwnership",
            lua.create_function(|_, _args: MultiValue| Ok(false))?,
        )?;
        the_inventory.set(
            "CheckOwnershipGetLatest",
            lua.create_function(|_, _args: MultiValue| Ok((false, 0i64)))?,
        )?;
        the_inventory.set(
            "CheckClientOwnership",
            lua.create_function(|_, _args: MultiValue| Ok(false))?,
        )?;
        the_inventory.set(
            "HasSupportForOfflineSkins",
            lua.create_function(|_, _args: MultiValue| Ok(false))?,
        )?;
        globals.set("TheInventory", the_inventory)?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct MemoryProvider {
        files: HashMap<String, String>,
    }

    impl MemoryProvider {
        fn new(entries: &[(&str, &str)]) -> Self {
            let mut files = HashMap::new();
            for (k, v) in entries {
                files.insert(normalize_script_path(k).to_ascii_lowercase(), (*v).to_string());
            }
            Self { files }
        }
    }

    impl ScriptProvider for MemoryProvider {
        fn read_script(&self, path: &str) -> Result<String, LuaError> {
            let key = normalize_script_path(path).to_ascii_lowercase();
            self.files
                .get(&key)
                .cloned()
                .ok_or_else(|| LuaError::Provider(format!("missing script: {path}")))
        }
    }

    fn mock_provider() -> Arc<dyn ScriptProvider> {
        Arc::new(MemoryProvider::new(&[
            (
                "scripts/class.lua",
                r#"
                function Class(base, _ctor)
                    local c = {}
                    c._base = base
                    c._ctor = _ctor
                    return c
                end
                "#,
            ),
            (
                "scripts/helper.lua",
                r#"
                return { extra_tile = 42 }
                "#,
            ),
            (
                "scripts/constants.lua",
                r#"
                assert(PLATFORM == "WIN32_STEAM")
                assert(BRANCH == "release")
                assert(CONFIGURATION == "PRODUCTION")
                assert(TheInventory:CheckOwnership("test_skin") == false)
                local h = require("helper")
                WORLD_TILES = { GRASS = 1, DIRT = 2, SAVANNA = 3, EXTRA = h.extra_tile }
                "#,
            ),
            (
                "scripts/tuning.lua",
                r#"
                TUNING = {
                    WILSON_HEALTH = 150,
                    WILSON_HUNGER = 150,
                    WILSON_SANITY = 200,
                }
                "#,
            ),
        ]))
    }

    #[test]
    fn mock_core_boot_and_engine_metadata() {
        let rt = LuaRuntime::new(mock_provider()).expect("create LuaRuntime");
        let summary = rt.boot_official_core().expect("boot mock core");

        assert!(summary.class_loaded);
        assert_eq!(summary.world_tiles_count, 4);
        assert_eq!(summary.tuning_entries_count, 3);
        assert!(summary.loaded_scripts.iter().any(|s| s == "scripts/class.lua"));
        assert!(summary.loaded_scripts.iter().any(|s| s == "scripts/constants.lua"));
        assert!(summary.loaded_scripts.iter().any(|s| s == "scripts/tuning.lua"));
        assert!(summary.loaded_scripts.iter().any(|s| s == "scripts/helper.lua"));

        #[cfg(feature = "luajit")]
        {
            assert_eq!(rt.engine_kind(), LuaEngineKind::LuaJit21);
            assert_eq!(summary.engine_kind, "LuaJit21");
            assert!(
                summary.jit_version.as_deref().is_some_and(|v| v.contains("LuaJIT 2.1")),
                "unexpected jit_version: {:?}",
                summary.jit_version
            );
            assert!(summary.gc64, "expected GC64 enabled on x86_64 LuaJIT 2.1");
        }

        #[cfg(all(not(feature = "luajit"), feature = "lua51"))]
        {
            assert_eq!(rt.engine_kind(), LuaEngineKind::Lua51);
            assert_eq!(summary.engine_kind, "Lua51");
            assert!(summary.jit_version.is_none());
            assert!(!summary.gc64);
        }

        // Verify JSON serialization round-trip of OfficialCoreSummary.
        let json = serde_json::to_string(&summary).expect("serialize OfficialCoreSummary");
        let decoded: OfficialCoreSummary =
            serde_json::from_str(&json).expect("deserialize OfficialCoreSummary");
        assert_eq!(decoded.world_tiles_count, summary.world_tiles_count);
        assert_eq!(decoded.tuning_entries_count, summary.tuning_entries_count);
    }

    #[test]
    fn per_world_isolation_no_shared_state() {
        let rt_forest = LuaRuntime::new(mock_provider()).expect("forest runtime");
        let rt_caves = LuaRuntime::new(mock_provider()).expect("caves runtime");

        rt_forest.boot_official_core().expect("boot forest");
        rt_caves.boot_official_core().expect("boot caves");

        rt_forest
            .lua()
            .load("TUNING.WORLD_TAG = 'forest'; WORLD_ONLY = 101")
            .exec()
            .expect("mutate forest");
        rt_caves
            .lua()
            .load("TUNING.WORLD_TAG = 'caves'")
            .exec()
            .expect("mutate caves");

        let forest_tag: String = rt_forest
            .lua()
            .load("return TUNING.WORLD_TAG")
            .eval()
            .expect("read forest tag");
        let caves_tag: String = rt_caves
            .lua()
            .load("return TUNING.WORLD_TAG")
            .eval()
            .expect("read caves tag");
        let caves_leak: Value = rt_caves
            .lua()
            .load("return WORLD_ONLY")
            .eval()
            .expect("check leak");

        assert_eq!(forest_tag, "forest");
        assert_eq!(caves_tag, "caves");
        assert!(caves_leak.is_nil(), "globals leaked across LuaRuntime instances");
    }

    #[test]
    fn kleiloadlua_and_error_handling() {
        let provider = Arc::new(MemoryProvider::new(&[
            ("scripts/helper.lua", "return { extra_tile = 42 }"),
            ("scripts/syntax_err.lua", "function broken( return end"),
        ]));
        let rt = LuaRuntime::new(provider).expect("runtime");

        // 1..3 arg call on valid file -> compiled function.
        let ok_val: i64 = rt
            .lua()
            .load("local fn = kleiloadlua('helper', nil, 'scripts/helper.lua'); assert(type(fn) == 'function'); return fn().extra_tile")
            .eval()
            .expect("kleiloadlua success");
        assert_eq!(ok_val, 42);

        // Missing file -> nil (Klei C++ contract required by worldgen_main.lua & mods.lua).
        let missing_type: String = rt
            .lua()
            .load("local res = kleiloadlua('does_not_exist', nil, 'scripts/does_not_exist.lua'); return type(res)")
            .eval()
            .expect("kleiloadlua missing");
        assert_eq!(missing_type, "nil");

        // Existing file with Lua syntax error -> error string.
        let syntax_err_type: String = rt
            .lua()
            .load("local res = kleiloadlua('syntax_err'); return type(res)")
            .eval()
            .expect("kleiloadlua syntax error");
        assert_eq!(syntax_err_type, "string");
    }

    #[test]
    fn debug_sandbox_restricts_dangerous_apis_and_package_loadlib() {
        let rt = LuaRuntime::new(Arc::new(MemoryProvider::new(&[]))).expect("runtime");
        let ok: bool = rt
            .lua()
            .load(
                r#"
                assert(type(debug.traceback) == "function")
                assert(type(debug.getinfo) == "function")
                assert(type(debug.getlocal) == "function")
                assert(type(debug.getupvalue) == "function")
                assert(type(debug.traceback("ok")) == "string")
                assert(type(debug.getinfo(1)) == "table")

                for _, forbidden in ipairs({
                    "getregistry", "setmetatable", "setupvalue", "upvaluejoin",
                    "sethook", "setlocal", "setfenv", "getfenv",
                    "setuservalue", "getuservalue", "debug"
                }) do
                    assert(debug[forbidden] == nil, "debug." .. forbidden .. " must be nil")
                end
                assert(package.loadlib == nil, "package.loadlib must be nil")
                assert(package.loaded.debug == debug, "package.loaded.debug must match sandboxed debug")
                assert(getmetatable(debug) == false, "debug metatable must be locked")

                local wrote, err = pcall(function() debug.foo = 1 end)
                assert(not wrote and tostring(err):find("read%-only", 1), "writing debug.foo must fail")
                return true
                "#,
            )
            .eval()
            .expect("debug sandbox check");
        assert!(ok);
    }

    #[test]
    fn boot_real_steam_dst_official_core_if_installed() {
        let install = match opendst_vfs::DstInstallation::discover() {
            Ok(inst) => inst,
            Err(_) => {
                eprintln!("skipping real Steam DST test: installation not found");
                return;
            }
        };
        let vfs = Arc::new(opendst_vfs::VirtualFs::open(install).expect("open VirtualFs"));
        let rt = LuaRuntime::new(vfs).expect("create LuaRuntime with VirtualFs");
        let summary = rt
            .boot_official_core()
            .expect("boot official Steam DST core scripts");

        println!(
            "OFFICIAL_CORE_SUMMARY: {}",
            serde_json::to_string(&summary).unwrap()
        );

        assert!(summary.class_loaded, "Class function must be loaded");
        assert!(
            summary.world_tiles_count >= 50,
            "expected WORLD_TILES >= 50, got {}",
            summary.world_tiles_count
        );
        assert!(
            summary.tuning_entries_count >= 1000,
            "expected TUNING >= 1000, got {}",
            summary.tuning_entries_count
        );
        assert!(summary.loaded_scripts.len() >= 3);

        #[cfg(feature = "luajit")]
        {
            assert!(
                summary.jit_version.is_some(),
                "expected jit_version to be Some in luajit mode"
            );
            assert!(summary.gc64, "expected gc64 == true in luajit x64 mode");
        }
    }
}
