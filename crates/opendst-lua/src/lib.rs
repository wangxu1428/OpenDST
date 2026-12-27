//! Per-world LuaJIT 2.1 / Lua 5.1 runtime for OpenDST.
//!
//! Each [`LuaRuntime`] owns an isolated `mlua::Lua` state and script provider
//! handle with zero process-global statics, enabling concurrent multi-world
//! simulations (e.g. Forest + Caves) inside a single host process.

pub mod anim_sound_net;
pub mod entity_bridge;
pub mod entity_store;
pub mod mod_runtime;
pub mod mp_shard;
pub mod netvar_bindings;
pub mod save_loader;
pub mod server_env;
pub mod sim_host;
pub mod snapshot;
pub mod ui_widgets;
pub mod worldgen_env;
pub mod worldsim;

pub use anim_sound_net::{install_anim_sound_net, tick_animations_and_dispatch};
pub use entity_bridge::install_entity_bridge;
pub use mod_runtime::{
    ModConfigOverride, ModConfigValue, ModLoadReport, ModRuntimeReport, ModdedSimHost,
    WorkshopModMetadata, WorkshopModRuntime,
};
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
    install_server_env, install_server_env_with_bridge, set_client_frontend_mode, ConnectedClient,
    DedicatedServerConfig, MapHandle, PathfinderHandle, ServerRuntimeState,
};
pub use sim_host::{OfficialSimHost, SimTickTelemetry, SteamClusterBootInfo, OFFICIAL_SIM_DT};
pub use snapshot::{
    compute_day_phase_01, export_hybrid_frame_from_store, HybridEntitySnapshot, HybridLightSnapshot,
    HybridSimFrame, HybridSoundEvent, HybridWorldTerrain, MAX_SNAPSHOT_ENTITIES,
};
pub use ui_widgets::{
    activate_local_player_hud, compute_text_cursor_at_local_point, compute_text_cursor_local_xy,
    dispatch_ui_input, dispatch_ui_input_with_outcome, dispatch_ui_input_with_viewport,
    ensure_ui_bridge_handles, export_ui_draw_list, get_ui_bridge_handles, hit_test_ui,
    install_production_client_globals, install_shared_client_ui_router, query_lua_camera_state,
    query_ui_capture_state, set_anim_clip_meta_resolver, set_world_pointer_hit, FontRegistry,
    HAnchor, ImageWidgetNode, ScaleMode, ScissorRect,
    TextEditWidgetNode, TextWidgetNode, UiAnimNode, UiBridgeHandles, UiCaptureState,
    UiDispatchOutcome, UiDrawCmd, UiDrawList, UiInputEvent, UiInputQueue, UiNodeRecord,
    UiTransformNode, UiWidgetGraph, VAnchor, DST_UI_HEIGHT, DST_UI_WIDTH, KEY_BACKSPACE,
    KEY_ENTER, KEY_ESCAPE,
};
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
    #[error("script not found: {0}")]
    NotFound(String),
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

    /// Reads raw script bytes (stripping a UTF-8 BOM and rejecting `\x1b` compiled
    /// Lua bytecode) so non-UTF-8 bytes (`0x80..=0xFF`) are never inflated to UTF-8.
    fn read_script_bytes(&self, path: &str) -> Result<Vec<u8>, LuaError> {
        let mut bytes = self.read_script(path)?.into_bytes();
        if bytes.starts_with(b"\xef\xbb\xbf") {
            bytes.drain(..3);
        }
        if bytes.first() == Some(&0x1b) {
            return Err(LuaError::Provider(format!(
                "compiled Lua bytecode is prohibited: {path}"
            )));
        }
        Ok(bytes)
    }

    /// Reads raw asset bytes (e.g. atlas XML / KTEX headers from `images.zip`).
    fn read_asset_bytes(&self, path: &str) -> Result<Vec<u8>, LuaError> {
        self.read_script_bytes(path)
    }

    fn file_exists(&self, path: &str) -> bool {
        self.read_script_bytes(path).is_ok()
    }
}

impl ScriptProvider for opendst_vfs::VirtualFs {
    fn read_script(&self, path: &str) -> Result<String, LuaError> {
        opendst_vfs::VirtualFs::read_script(self, path).map_err(|e| match e {
            opendst_vfs::VfsError::NotFound(p) => LuaError::NotFound(p),
            other => LuaError::Provider(other.to_string()),
        })
    }

    fn read_script_bytes(&self, path: &str) -> Result<Vec<u8>, LuaError> {
        opendst_vfs::VirtualFs::read_script_bytes(self, path).map_err(|e| match e {
            opendst_vfs::VfsError::NotFound(p) => LuaError::NotFound(p),
            other => LuaError::Provider(other.to_string()),
        })
    }

    fn read_asset_bytes(&self, path: &str) -> Result<Vec<u8>, LuaError> {
        opendst_vfs::VirtualFs::read_file(self, path).map_err(|e| match e {
            opendst_vfs::VfsError::NotFound(p) => LuaError::NotFound(p),
            other => LuaError::Provider(other.to_string()),
        })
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

/// Wrapper storing the per-world [`ScriptProvider`] in `mlua::Lua::app_data`
/// so `ImageWidget:SetTexture` can resolve real atlas XML/KTEX element sizes.
#[derive(Clone)]
pub struct ScriptProviderHandle(pub Arc<dyn ScriptProvider>);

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
        lua.set_app_data(ScriptProviderHandle(Arc::clone(&provider)));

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

    /// Runs `scripts/worldgen_main.lua` after installing worldgen globals and `WorldSim`,
    /// invoking `pre_gen_hook` inside the prepared worldgen VM before generation begins.
    pub fn generate_world_with_hook<F>(
        &self,
        config: &WorldGenConfig,
        pre_gen_hook: F,
    ) -> Result<WorldGenOutput, LuaError>
    where
        F: FnOnce(&Lua) -> Result<(), LuaError>,
    {
        worldsim::run_worldgen_main_with_hook(&self.lua, config, pre_gen_hook, |path| {
            self.exec_script(path)
        })
    }

    /// Loads and executes a single script path through this runtime's [`ScriptProvider`].
    pub fn exec_script(&self, path: &str) -> Result<Value, LuaError> {
        let canonical = normalize_script_path(path);
        let source = self.provider.read_script_bytes(&canonical)?;
        let clean = strip_utf8_bom_bytes(&source);
        let chunk_name = format!("@{canonical}");
        let func = load_lua_bytes_with_upval_compat(&self.lua, clean, &chunk_name)?;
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

/// Trusted host-only access to raw Lua `debug.getupvalue` / `debug.setupvalue`, captured
/// before [`restrict_debug_sandbox`] locks down `_G.debug` for Lua scripts.
#[derive(Clone)]
pub(crate) struct RawDebugUpvalues {
    pub getup: Function,
    pub setup: Function,
}

fn restrict_debug_sandbox(lua: &Lua) -> Result<(), LuaError> {
    let globals = lua.globals();
    if let Value::Table(raw_debug) = globals.get::<Value>("debug")? {
        if let (Ok(Value::Function(getup)), Ok(Value::Function(setup))) = (
            raw_debug.get::<Value>("getupvalue"),
            raw_debug.get::<Value>("setupvalue"),
        ) {
            lua.set_app_data(RawDebugUpvalues { getup, setup });
        }
    }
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
    // while shielding userdata and any table whose raw metatable locks `__metatable = false`.
    if let Value::Table(raw_debug) = globals.get::<Value>("debug")? {
        if let Value::Function(raw_gmt) = raw_debug.get::<Value>("getmetatable")? {
            let restricted_ref = restricted.clone();
            allowed.raw_set(
                "getmetatable",
                lua.create_function(move |_, val: Value| -> mlua::Result<Value> {
                    match val {
                        Value::UserData(_) => return Ok(Value::Boolean(false)),
                        Value::Table(ref t) if t == &restricted_ref => {
                            return Ok(Value::Boolean(false));
                        }
                        _ => {}
                    }
                    let mt_val = raw_gmt.call::<Value>(val)?;
                    if let Value::Table(ref raw_mt) = mt_val {
                        let protected = raw_mt.raw_get::<Value>("__metatable")?;
                        if !matches!(protected, Value::Nil) {
                            return Ok(protected);
                        }
                    }
                    Ok(mt_val)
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

fn strip_utf8_bom_bytes(src: &[u8]) -> &[u8] {
    src.strip_prefix(b"\xef\xbb\xbf").unwrap_or(src)
}

/// Compiles raw Lua script bytes (preserving Latin-1 bytes verbatim and rejecting
/// `\x1b` compiled bytecode), transparently boxing verified read-only `ALL_CAPS`
/// locals into a single local table ONLY when stock LuaJIT/Lua 5.1 rejects the
/// chunk with `"more than 60 upvalues"`. Returns the original error if fallback
/// rewriting is unsafe or still fails to compile.
fn load_lua_bytes_with_upval_compat(
    lua: &Lua,
    src: &[u8],
    chunk_name: &str,
) -> mlua::Result<Function> {
    if src.first() == Some(&0x1b) {
        return Err(mlua::Error::RuntimeError(format!(
            "compiled Lua bytecode is prohibited: {chunk_name}"
        )));
    }
    match lua.load(src).set_name(chunk_name).into_function() {
        Ok(f) => Ok(f),
        Err(err) => {
            if err.to_string().contains("more than 60 upvalues") {
                for target_depth in [0usize, 1usize] {
                    if let Some(rewritten) = compact_upper_const_upvalues_bytes(src, target_depth) {
                        if let Ok(func) = lua.load(&rewritten).set_name(chunk_name).into_function() {
                            return Ok(func);
                        }
                    }
                }
            }
            Err(err)
        }
    }
}

fn is_upper_const_ident(ident: &[u8]) -> bool {
    ident.len() >= 4
        && ident[0].is_ascii_uppercase()
        && ident
            .iter()
            .all(|&b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

/// Matches a Lua long bracket opener `[=* [` starting at `pos`.
/// Returns `Some(eq_count)` where `eq_count` is the number of `=` signs.
fn match_long_bracket_open(bytes: &[u8], pos: usize) -> Option<usize> {
    if pos >= bytes.len() || bytes[pos] != b'[' {
        return None;
    }
    let mut j = pos + 1;
    while j < bytes.len() && bytes[j] == b'=' {
        j += 1;
    }
    if j < bytes.len() && bytes[j] == b'[' {
        Some(j - pos - 1)
    } else {
        None
    }
}

/// Advances past a Lua long bracket body starting at the opening `[` at `pos`
/// with `eq_count` `=` signs. Returns byte offset immediately after closing `]=*]`.
fn skip_long_bracket(bytes: &[u8], pos: usize, eq_count: usize) -> usize {
    let mut i = pos + 2 + eq_count;
    while i < bytes.len() {
        if bytes[i] == b']' {
            let mut j = i + 1;
            let mut eqs = 0usize;
            while j < bytes.len() && bytes[j] == b'=' && eqs < eq_count {
                j += 1;
                eqs += 1;
            }
            if eqs == eq_count && j < bytes.len() && bytes[j] == b']' {
                return j + 1;
            }
        }
        i += 1;
    }
    bytes.len()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LexTokKind<'a> {
    Word(&'a [u8]),
    Eq,
    EqEq,
    Punct(u8),
}

#[derive(Debug, Clone, Copy)]
struct LexTok<'a> {
    kind: LexTokKind<'a>,
    start: usize,
    end: usize,
}

fn lex_lua_tokens(bytes: &[u8]) -> Vec<LexTok<'_>> {
    let mut toks = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Comments: `--[=* [...]=*]` or `--...\n`
        if b == b'-' && i + 1 < bytes.len() && bytes[i + 1] == b'-' {
            if let Some(eqs) = match_long_bracket_open(bytes, i + 2) {
                i = skip_long_bracket(bytes, i + 2, eqs);
            } else {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            continue;
        }
        // Quoted strings
        if b == b'"' || b == b'\'' {
            let quote = b;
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
            continue;
        }
        // Long strings: `[=* [...]=*]`
        if let Some(eqs) = match_long_bracket_open(bytes, i) {
            i = skip_long_bracket(bytes, i, eqs);
            continue;
        }
        // Identifiers / keywords
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            toks.push(LexTok {
                kind: LexTokKind::Word(&bytes[start..i]),
                start,
                end: i,
            });
            continue;
        }
        // Skip numbers (including leading-dot floats like `.1`, `.9`, so `.` is
        // never mistaken for a field-access operator before the next keyword).
        if b.is_ascii_digit()
            || (b == b'.' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit())
        {
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.')
            {
                i += 1;
            }
            continue;
        }
        // Comparison operators vs single `=`
        if (b == b'=' || b == b'~' || b == b'<' || b == b'>')
            && i + 1 < bytes.len()
            && bytes[i + 1] == b'='
        {
            toks.push(LexTok {
                kind: LexTokKind::EqEq,
                start: i,
                end: i + 2,
            });
            i += 2;
            continue;
        }
        if b == b'=' {
            toks.push(LexTok {
                kind: LexTokKind::Eq,
                start: i,
                end: i + 1,
            });
            i += 1;
            continue;
        }
        if matches!(b, b'.' | b':' | b',' | b';' | b'(' | b')' | b'{' | b'}' | b'[' | b']') {
            toks.push(LexTok {
                kind: LexTokKind::Punct(b),
                start: i,
                end: i + 1,
            });
        }
        i += 1;
    }
    toks
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScopeKind {
    Root,
    Func,
    If,
    Do,
    For { awaiting_do: bool },
    While { awaiting_do: bool },
    Repeat,
}

#[derive(Debug, Clone, Copy)]
struct ScopeFrame {
    id: usize,
    depth: usize,
    kind: ScopeKind,
    start_tok: usize,
    base_brace: usize,
    base_paren: usize,
    base_bracket: usize,
}

#[derive(Debug, Clone)]
struct ConstDecl<'a> {
    name: &'a [u8],
    scope_id: usize,
    scope_depth: usize,
    local_tok_idx: usize,
    name_tok_idx: usize,
}

/// Boxes verified read-only `ALL_CAPS` `local NAME = ...` declarations sitting
/// directly in chunk scope (`target_depth == 0`) or, when a DST module wraps
/// its body in a single outer `Class(function(...) ... end)` (`target_depth == 1`),
/// directly inside that single outer function body. Never rewrites comments,
/// strings (incl. arbitrary `[=*[...]=*]`), table keys, params, `for` vars,
/// multi-assignments, nested locals, or reassigned names.
fn compact_upper_const_upvalues_bytes(src: &[u8], target_depth: usize) -> Option<Vec<u8>> {
    use std::collections::{HashMap, HashSet};

    let toks = lex_lua_tokens(src);
    if toks.is_empty() {
        return None;
    }

    let mut next_scope_id = 1usize;
    let mut stack = vec![ScopeFrame {
        id: 0,
        depth: 0,
        kind: ScopeKind::Root,
        start_tok: 0,
        base_brace: 0,
        base_paren: 0,
        base_bracket: 0,
    }];
    let mut scope_spans: HashMap<usize, (usize, usize)> = HashMap::new();
    let mut brace_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;

    let mut decls: Vec<ConstDecl<'_>> = Vec::new();
    let mut decl_counts: HashMap<&[u8], usize> = HashMap::new();
    let mut forbidden: HashSet<&[u8]> = HashSet::new();
    // Map scope_id -> byte offset right after `function(...)` closing `)`.
    let mut func_body_insert: HashMap<usize, usize> = HashMap::new();
    let mut scope_has_depth1_func_count = 0usize;
    let mut awaiting_func_params = false;
    let mut awaiting_func_id: Option<usize> = None;
    let mut func_paren_depth = 0usize;
    let mut awaiting_for_vars = false;

    let prev_punct = |idx: usize| -> Option<u8> {
        if idx == 0 {
            None
        } else if let LexTokKind::Punct(c) = toks[idx - 1].kind {
            Some(c)
        } else {
            None
        }
    };
    let is_field_access = |idx: usize| -> bool { matches!(prev_punct(idx), Some(b'.' | b':')) };

    let mut idx = 0usize;
    while idx < toks.len() {
        let tok = toks[idx];
        // Handle `function [name](params...)` header parameter list collection.
        if awaiting_func_params {
            match tok.kind {
                LexTokKind::Punct(b'(') => {
                    func_paren_depth += 1;
                    paren_depth += 1;
                    idx += 1;
                    continue;
                }
                LexTokKind::Punct(b')') if func_paren_depth > 0 => {
                    func_paren_depth -= 1;
                    paren_depth = paren_depth.saturating_sub(1);
                    if func_paren_depth == 0 {
                        awaiting_func_params = false;
                        if let Some(fid) = awaiting_func_id.take() {
                            func_body_insert.insert(fid, tok.end);
                            if let Some(frame) = stack.last_mut() {
                                if frame.id == fid {
                                    frame.start_tok = idx + 1;
                                }
                            }
                        }
                    }
                    idx += 1;
                    continue;
                }
                LexTokKind::Word(w) if func_paren_depth == 1 => {
                    forbidden.insert(w);
                    idx += 1;
                    continue;
                }
                LexTokKind::Word(w) if func_paren_depth == 0 => {
                    if !is_field_access(idx) {
                        forbidden.insert(w);
                    }
                    idx += 1;
                    continue;
                }
                LexTokKind::Punct(b'.') | LexTokKind::Punct(b':') | LexTokKind::Punct(b',') | LexTokKind::Word(_) => {
                    idx += 1;
                    continue;
                }
                _ => {
                    awaiting_func_params = false;
                    awaiting_func_id = None;
                }
            }
        }

        match tok.kind {
            LexTokKind::Punct(b'{') => brace_depth += 1,
            LexTokKind::Punct(b'}') => brace_depth = brace_depth.saturating_sub(1),
            LexTokKind::Punct(b'(') => paren_depth += 1,
            LexTokKind::Punct(b')') => paren_depth = paren_depth.saturating_sub(1),
            LexTokKind::Punct(b'[') => bracket_depth += 1,
            LexTokKind::Punct(b']') => bracket_depth = bracket_depth.saturating_sub(1),
            LexTokKind::Eq => {
        // Check table-literal keys (`brace_depth > top.base_brace`) vs LHS assignments.
        let top_brace = stack.last().map(|f| f.base_brace).unwrap_or(0);
        if brace_depth > top_brace {
                    if idx > 0 {
                        if let LexTokKind::Word(w) = toks[idx - 1].kind {
                            forbidden.insert(w);
                        }
                    }
                } else {
                    // Check whether this `=` belongs to a clean single `local NAME =`.
                    let is_clean_single_local = idx >= 2
                        && matches!(toks[idx - 2].kind, LexTokKind::Word(b"local"))
                        && !is_field_access(idx - 2)
                        && matches!(toks[idx - 1].kind, LexTokKind::Word(w) if is_upper_const_ident(w));
                    if !is_clean_single_local {
                        let mut k = idx;
                        let mut expect_ident = true;
                        while k > 0 {
                            k -= 1;
                            match toks[k].kind {
                                LexTokKind::Word(b"local")
                                | LexTokKind::Word(b"for")
                                | LexTokKind::Word(b"then")
                                | LexTokKind::Word(b"do")
                                | LexTokKind::Word(b"else")
                                | LexTokKind::Word(b"repeat")
                                | LexTokKind::Punct(b';') => break,
                                LexTokKind::Punct(b',') => expect_ident = true,
                                LexTokKind::Word(w) if expect_ident && !is_field_access(k) => {
                                    forbidden.insert(w);
                                    expect_ident = false;
                                }
                                _ => {
                                    if matches!(toks[k].kind, LexTokKind::Word(_)) {
                                        expect_ident = false;
                                    } else {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            LexTokKind::Word(w) if !is_field_access(idx) => {
                if awaiting_for_vars {
                    if w == b"do" || w == b"in" {
                        awaiting_for_vars = false;
                    } else {
                        forbidden.insert(w);
                    }
                }
                match w {
                    b"function" => {
                        let depth = stack.len();
                        if depth == 1 {
                            scope_has_depth1_func_count += 1;
                        }
                        let id = next_scope_id;
                        next_scope_id += 1;
                        stack.push(ScopeFrame {
                            id,
                            depth,
                            kind: ScopeKind::Func,
                            start_tok: idx,
                            base_brace: brace_depth,
                            base_paren: paren_depth,
                            base_bracket: bracket_depth,
                        });
                        awaiting_func_params = true;
                        awaiting_func_id = Some(id);
                        func_paren_depth = 0;
                    }
                    b"if" => {}
                    b"elseif" => {
                        if matches!(stack.last().map(|f| f.kind), Some(ScopeKind::If)) {
                            if let Some(popped) = stack.pop() {
                                scope_spans.insert(popped.id, (popped.start_tok, idx));
                            }
                        }
                    }
                    b"then" => {
                        let depth = stack.len();
                        let id = next_scope_id;
                        next_scope_id += 1;
                        stack.push(ScopeFrame {
                            id,
                            depth,
                            kind: ScopeKind::If,
                            start_tok: idx,
                            base_brace: brace_depth,
                            base_paren: paren_depth,
                            base_bracket: bracket_depth,
                        });
                    }
                    b"for" => {
                        let depth = stack.len();
                        let id = next_scope_id;
                        next_scope_id += 1;
                        stack.push(ScopeFrame {
                            id,
                            depth,
                            kind: ScopeKind::For { awaiting_do: true },
                            start_tok: idx,
                            base_brace: brace_depth,
                            base_paren: paren_depth,
                            base_bracket: bracket_depth,
                        });
                        awaiting_for_vars = true;
                    }
                    b"while" => {
                        let depth = stack.len();
                        let id = next_scope_id;
                        next_scope_id += 1;
                        stack.push(ScopeFrame {
                            id,
                            depth,
                            kind: ScopeKind::While { awaiting_do: true },
                            start_tok: idx,
                            base_brace: brace_depth,
                            base_paren: paren_depth,
                            base_bracket: bracket_depth,
                        });
                    }
                    b"do" => {
                        if let Some(top) = stack.last_mut() {
                            match top.kind {
                                ScopeKind::For { awaiting_do } if awaiting_do => {
                                    top.kind = ScopeKind::For { awaiting_do: false };
                                }
                                ScopeKind::While { awaiting_do } if awaiting_do => {
                                    top.kind = ScopeKind::While { awaiting_do: false };
                                }
                                _ => {
                                    let depth = stack.len();
                                    let id = next_scope_id;
                                    next_scope_id += 1;
                                    stack.push(ScopeFrame {
                                        id,
                                        depth,
                                        kind: ScopeKind::Do,
                                        start_tok: idx,
                                        base_brace: brace_depth,
                                        base_paren: paren_depth,
                                        base_bracket: bracket_depth,
                                    });
                                }
                            }
                        }
                    }
                    b"repeat" => {
                        let depth = stack.len();
                        let id = next_scope_id;
                        next_scope_id += 1;
                        stack.push(ScopeFrame {
                            id,
                            depth,
                            kind: ScopeKind::Repeat,
                            start_tok: idx,
                            base_brace: brace_depth,
                            base_paren: paren_depth,
                            base_bracket: bracket_depth,
                        });
                    }
                    b"until" => {
                        if matches!(stack.last().map(|f| f.kind), Some(ScopeKind::Repeat)) {
                            if let Some(popped) = stack.pop() {
                                scope_spans.insert(popped.id, (popped.start_tok, idx + 1));
                            }
                        }
                    }
                    b"end" => {
                        if stack.len() > 1 {
                            if let Some(popped) = stack.pop() {
                                scope_spans.insert(popped.id, (popped.start_tok, idx + 1));
                            }
                        }
                    }
                    b"local" => {
                        // Track `local` declarations for boxing vs shadowing/multi-local rejection.
                        if idx + 1 < toks.len() {
                            match toks[idx + 1].kind {
                                LexTokKind::Word(b"function") => {
                                    if idx + 2 < toks.len() {
                                        if let LexTokKind::Word(fn_name) = toks[idx + 2].kind {
                                            forbidden.insert(fn_name);
                                        }
                                    }
                                }
                                LexTokKind::Word(name) => {
                                    let single_assign = idx + 2 < toks.len()
                                        && matches!(toks[idx + 2].kind, LexTokKind::Eq);
                                    let frame = *stack.last().unwrap();
                                    if single_assign
                                        && brace_depth == frame.base_brace
                                        && paren_depth == frame.base_paren
                                        && bracket_depth == frame.base_bracket
                                        && is_upper_const_ident(name)
                                    {
                                        *decl_counts.entry(name).or_insert(0) += 1;
                                        decls.push(ConstDecl {
                                            name,
                                            scope_id: frame.id,
                                            scope_depth: frame.depth,
                                            local_tok_idx: idx,
                                            name_tok_idx: idx + 1,
                                        });
                                    } else {
                                        // Multi-local declaration or nested/non-const local: forbid all names.
                                        forbidden.insert(name);
                                        let mut k = idx + 2;
                                        while k + 1 < toks.len()
                                            && matches!(toks[k].kind, LexTokKind::Punct(b','))
                                        {
                                            if let LexTokKind::Word(extra) = toks[k + 1].kind {
                                                forbidden.insert(extra);
                                            }
                                            k += 2;
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        idx += 1;
    }

    while let Some(frame) = stack.pop() {
        scope_spans.entry(frame.id).or_insert((frame.start_tok, toks.len()));
    }

    // Also forbid any identifier that sits immediately before `=` inside a table literal
    // (already handled above) and choose exact target scope.
    let (target_scope_id, insert_offset) = if target_depth == 0 {
        (0usize, 0usize)
    } else if target_depth == 1 && scope_has_depth1_func_count == 1 {
        let mut chosen = None;
        for d in &decls {
            if d.scope_depth == 1 {
                if let Some(&off) = func_body_insert.get(&d.scope_id) {
                    chosen = Some((d.scope_id, off));
                    break;
                }
            }
        }
        chosen?
    } else {
        return None;
    };

    let (span_start, span_end) = *scope_spans.get(&target_scope_id)?;

    // Exclude any candidate referenced outside `target_scope_id` (e.g. outer global
    // `local OUTER = CONST_00` when boxing depth-1 `Class(function(...) ... end)`).
    if target_depth > 0 {
        let candidate_names: HashSet<&[u8]> = decls
            .iter()
            .filter(|d| d.scope_id == target_scope_id && d.scope_depth == target_depth)
            .map(|d| d.name)
            .collect();
        for (ti, tok) in toks.iter().enumerate() {
            if ti < span_start || ti >= span_end {
                if let LexTokKind::Word(w) = tok.kind {
                    if candidate_names.contains(w) && !is_field_access(ti) {
                        forbidden.insert(w);
                    }
                }
            }
        }
    }

    // Exclude any candidate with a self-referential RHS initializer
    // (`local CONST_00 = CONST_00 or 10`).
    for d in &decls {
        if d.scope_id != target_scope_id || d.scope_depth != target_depth {
            continue;
        }
        let mut k = d.name_tok_idx + 2; // first token after `=`
        let mut rhs_brace = 0usize;
        let mut rhs_paren = 0usize;
        let mut rhs_bracket = 0usize;
        while k < span_end {
            match toks[k].kind {
                LexTokKind::Punct(b'{') => rhs_brace += 1,
                LexTokKind::Punct(b'}') => rhs_brace = rhs_brace.saturating_sub(1),
                LexTokKind::Punct(b'(') => rhs_paren += 1,
                LexTokKind::Punct(b')') => rhs_paren = rhs_paren.saturating_sub(1),
                LexTokKind::Punct(b'[') => rhs_bracket += 1,
                LexTokKind::Punct(b']') => rhs_bracket = rhs_bracket.saturating_sub(1),
                LexTokKind::Punct(b';') if rhs_brace == 0 && rhs_paren == 0 && rhs_bracket == 0 => {
                    break;
                }
                LexTokKind::Word(w) if !is_field_access(k) => {
                    let at_rhs_top = rhs_brace == 0 && rhs_paren == 0 && rhs_bracket == 0;
                    if at_rhs_top && w == b"function" {
                        if k + 1 < span_end
                            && matches!(toks[k + 1].kind, LexTokKind::Punct(b'('))
                        {
                            // Unparenthesized anonymous function expression on RHS
                            // (`local X = function() return X end` or
                            // `local X = cond and function() ... end or X`):
                            // conservatively forbid boxing so outer/self references stay intact.
                            forbidden.insert(d.name);
                        }
                        break;
                    }
                    if at_rhs_top
                        && matches!(
                            w,
                            b"local"
                                | b"return"
                                | b"if"
                                | b"elseif"
                                | b"else"
                                | b"for"
                                | b"while"
                                | b"repeat"
                                | b"until"
                                | b"end"
                        )
                    {
                        break;
                    }
                    if at_rhs_top
                        && k + 1 < span_end
                        && matches!(toks[k + 1].kind, LexTokKind::Eq)
                    {
                        break;
                    }
                    if w == d.name {
                        forbidden.insert(d.name);
                        break;
                    }
                }
                _ => {}
            }
            k += 1;
        }
    }

    let boxed: HashSet<&[u8]> = decls
        .iter()
        .filter(|d| {
            d.scope_id == target_scope_id
                && d.scope_depth == target_depth
                && decl_counts.get(d.name).copied() == Some(1)
                && !forbidden.contains(d.name)
        })
        .map(|d| d.name)
        .collect();
    if boxed.is_empty() {
        return None;
    }

    // Collect exact byte edits `(start, end, replacement)`.
    let mut edits: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    edits.push((insert_offset, insert_offset, b"local __odst_c = {} ".to_vec()));

    let mut decl_local_indices: HashSet<usize> = HashSet::new();
    let mut decl_name_indices: HashSet<usize> = HashSet::new();
    for d in &decls {
        if d.scope_id == target_scope_id && boxed.contains(d.name) {
            decl_local_indices.insert(d.local_tok_idx);
            decl_name_indices.insert(d.name_tok_idx);
            let mut rep = b"__odst_c.".to_vec();
            rep.extend_from_slice(d.name);
            edits.push((toks[d.local_tok_idx].start, toks[d.name_tok_idx].end, rep));
        }
    }

    // Rewrite standalone references strictly within `[span_start, span_end)`
    // (never after `.` / `:`, never table keys, never decl tokens, never outside scope).
    for (ti, tok) in toks.iter().enumerate().take(span_end).skip(span_start) {
        if decl_local_indices.contains(&ti) || decl_name_indices.contains(&ti) {
            continue;
        }
        if let LexTokKind::Word(w) = tok.kind {
            if boxed.contains(w) && !is_field_access(ti) {
                let mut rep = b"__odst_c.".to_vec();
                rep.extend_from_slice(w);
                edits.push((tok.start, tok.end, rep));
            }
        }
    }

    edits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut out = Vec::with_capacity(src.len() + edits.len() * 10);
    let mut cursor = 0usize;
    for (start, end, rep) in edits {
        if start < cursor {
            return None;
        }
        out.extend_from_slice(&src[cursor..start]);
        out.extend_from_slice(&rep);
        cursor = end;
    }
    out.extend_from_slice(&src[cursor..]);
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
    // return an empty table ONLY when absent, propagating real read/compile errors.
    {
        let prov = Arc::clone(&provider);
        globals.set(
            "requireeventfile",
            lua.create_function(move |lua, path: String| -> mlua::Result<Value> {
                let norm = normalize_script_path(&path);
                let bytes = match prov.read_script_bytes(&norm) {
                    Ok(b) => b,
                    Err(LuaError::NotFound(_)) => return Ok(Value::Table(lua.create_table()?)),
                    Err(err) => return Err(mlua::Error::RuntimeError(err.to_string())),
                };
                let clean = strip_utf8_bom_bytes(&bytes);
                let chunk_name = format!("@{norm}");
                let func = load_lua_bytes_with_upval_compat(lua, clean, &chunk_name)?;
                let val: Value = func.call(())?;
                if matches!(val, Value::Nil) {
                    return Ok(Value::Table(lua.create_table()?));
                }
                Ok(val)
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
                let (resolved_path, src) = match prov.read_script_bytes(&canonical) {
                    Ok(b) => (canonical, b),
                    Err(LuaError::NotFound(_)) => match prov.read_script_bytes(&raw) {
                        Ok(b) => (raw, b),
                        Err(LuaError::NotFound(_)) => return Ok(Value::Nil),
                        Err(e) => return Ok(Value::String(lua.create_string(e.to_string())?)),
                    },
                    Err(e) => return Ok(Value::String(lua.create_string(e.to_string())?)),
                };
                let clean = strip_utf8_bom_bytes(&src);
                let chunk_name = format!("@{resolved_path}");
                match load_lua_bytes_with_upval_compat(lua, clean, &chunk_name) {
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
            match prov.read_script_bytes(&canonical) {
                Ok(src) => {
                    let clean = strip_utf8_bom_bytes(&src);
                    let chunk_name = format!("@{canonical}");
                    let func = load_lua_bytes_with_upval_compat(lua, clean, &chunk_name)?;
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
                .ok_or_else(|| LuaError::NotFound(format!("missing script: {path}")))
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

    #[test]
    fn debug_getmetatable_shields_userdata_and_locked_tables() {
        struct DummyUd;
        impl mlua::UserData for DummyUd {}
        let rt = LuaRuntime::new(Arc::new(MemoryProvider::new(&[]))).unwrap();
        let lua = rt.lua();
        lua.globals()
            .set(
                "TEST_UD",
                lua.create_userdata(DummyUd).expect("create userdata"),
            )
            .unwrap();
        let ok: bool = lua
            .load(
                r#"
                -- Userdata must always return false.
                assert(debug.getmetatable(TEST_UD) == false)
                -- Locked table (__metatable = false) must return false.
                local locked = setmetatable({}, { __metatable = false, secret = 1 })
                assert(debug.getmetatable(locked) == false)
                -- Non-false __metatable string and sentinel table must return the sentinel, never the raw metatable.
                local locked_str = setmetatable({}, { __metatable = "locked", secret = 2 })
                assert(debug.getmetatable(locked_str) == "locked")
                local sentinel = { public = true }
                local locked_tbl = setmetatable({}, { __metatable = sentinel, secret = 3 })
                assert(debug.getmetatable(locked_tbl) == sentinel)
                -- Locked debug table must return false.
                assert(debug.getmetatable(debug) == false)
                -- Unlocked table must still expose its metatable (required by dumper.lua:200).
                local mt = { tag = "ok" }
                local unlocked = setmetatable({}, mt)
                assert(debug.getmetatable(unlocked) == mt)
                return true
                "#,
            )
            .eval()
            .unwrap();
        assert!(ok);
    }

    #[test]
    fn upvalue_compactor_handles_long_brackets_scopes_and_rejects_unsafe_rewrites() {
        let rt = LuaRuntime::new(Arc::new(MemoryProvider::new(&[]))).unwrap();
        let lua = rt.lua();

        // Build a chunk with 65 read-only top-level ALL_CAPS constants plus
        // tricky constructs: `[=[...]=]`, `--[=[...]=]`, `{ KEY = 1 }`,
        // `function f(CONST_01)`, `for CONST_02 = 1, 3 do`, nested local shadowing,
        // and multi-assignment `a, CONST_03 = 1, 2`.
        let mut src = String::new();
        for i in 0..65 {
            src.push_str(&format!("local CONST_{i:02} = {}\n", i + 1));
        }
        src.push_str(
            r#"
            local LONG_STR = [=[CONST_00 CONST_01 [[nested]]]=]
            --[=[ CONST_00 CONST_02 comment ]=]
            local TBL = { CONST_04 = 99 }
            local function takes_param(CONST_01)
                return CONST_01
            end
            local function shadows_nested()
                local CONST_05 = 777
                return CONST_05
            end
            local function loop_var()
                local acc = 0
                for CONST_02 = 1, 3 do
                    acc = acc + CONST_02
                end
                return acc
            end
            local x, CONST_03 = 10, 20
            local function sum_all()
                return 0
            "#,
        );
        for i in 0..65 {
            src.push_str(&format!(" + CONST_{i:02}"));
        }
        src.push_str(
            r#"
            end
            return sum_all(), LONG_STR, TBL.CONST_04, takes_param(5), shadows_nested(), loop_var(), CONST_03, x
            "#,
        );
        let func = load_lua_bytes_with_upval_compat(lua, src.as_bytes(), "@test_upval.lua")
            .expect("compile >60 upvalue chunk safely");
        let (sum, long_str, tbl_v, param_v, shadow_v, loop_v, multi_v, x_v): (
            i64,
            String,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
        ) = func.call(()).expect("execute >60 upvalue chunk");
        // `local x, CONST_03 = 10, 20` shadows `CONST_03` (value 4 -> 20, delta +16),
        // proving multi-assigned locals remain unboxed and preserve Lua semantics.
        assert_eq!(sum, (1..=65).sum::<i64>() - 4 + 20);
        assert_eq!(long_str, "CONST_00 CONST_01 [[nested]]");
        assert_eq!(tbl_v, 99);
        assert_eq!(param_v, 5);
        assert_eq!(shadow_v, 777);
        assert_eq!(loop_v, 6);
        assert_eq!(multi_v, 20);
        assert_eq!(x_v, 10);

        // Class(function(self, inst) ... end) wrapper scope (depth 1, like weather.lua).
        let mut cls_src = String::from("return function(self)\n");
        for i in 0..65 {
            cls_src.push_str(&format!("    local CVAL_{i:02} = {}\n", i + 1));
        }
        cls_src.push_str("    return function()\n        return 0");
        for i in 0..65 {
            cls_src.push_str(&format!(" + CVAL_{i:02}"));
        }
        cls_src.push_str("\n    end\nend\n");
        let cls_fn = load_lua_bytes_with_upval_compat(lua, cls_src.as_bytes(), "@test_cls.lua")
            .expect("compile depth-1 class >60 upvalue chunk");
        let outer: Function = cls_fn.call(()).expect("load class factory");
        let inner: Function = outer.call(Value::Nil).expect("call class ctor");
        let cls_sum: i64 = inner.call(()).expect("call inner closure");
        assert_eq!(cls_sum, (1..=65).sum::<i64>());

        // Depth-1 wrapper where an outer global reference uses the same name as a
        // depth-1 constant AND a depth-1 local uses a self-referential initializer.
        let mut cls_edge = String::from("CVAL_00 = 1000\nCVAL_01 = 10\nreturn function(self)\n");
        for i in 0..65 {
            if i == 1 {
                cls_edge.push_str("    local CVAL_01 = CVAL_01 or 2\n");
            } else {
                cls_edge.push_str(&format!("    local CVAL_{i:02} = {}\n", i + 1));
            }
        }
        cls_edge.push_str("    return function()\n        return 0");
        for i in 0..65 {
            cls_edge.push_str(&format!(" + CVAL_{i:02}"));
        }
        cls_edge.push_str("\n    end\nend, CVAL_00\n");
        let cls_edge_fn =
            load_lua_bytes_with_upval_compat(lua, cls_edge.as_bytes(), "@test_cls_edge.lua")
                .expect("compile depth-1 class with outer ref and self-ref initializer");
        let (outer_e, outer_cval00): (Function, i64) =
            cls_edge_fn.call(()).expect("load edge class factory");
        let inner_e: Function = outer_e.call(Value::Nil).expect("call edge class ctor");
        let edge_sum: i64 = inner_e.call(()).expect("call edge inner closure");
        assert_eq!(outer_cval00, 1000, "outer CVAL_00 must stay untouched");
        // CVAL_01 resolves to outer global 10 (instead of nil -> 2), delta +8.
        assert_eq!(edge_sum, (1..=65).sum::<i64>() + 8);

        // Unparenthesized anonymous `function(...)` on RHS must NOT mis-box outer refs
        // (seeded via `rawset(_G, ...)` so bare LHS `=` never masks the RHS guard),
        // and named functions must NOT rewrite their header name at depth 1 or depth 0.
        let mut fn_rhs_src = String::from(
            "rawset(_G, 'FN_SELF', 42)\nrawset(_G, 'FN_TRAIL', 77)\nlocal FN_SELF = function() return FN_SELF end\nlocal FN_TRAIL = false and function() return 1 end or FN_TRAIL\n",
        );
        for i in 0..65 {
            fn_rhs_src.push_str(&format!("local FVAL_{i:02} = {}\n", i + 1));
        }
        fn_rhs_src.push_str("return function()\n    return FN_SELF(), FN_TRAIL, 0");
        for i in 0..65 {
            fn_rhs_src.push_str(&format!(" + FVAL_{i:02}"));
        }
        fn_rhs_src.push_str("\nend\n");
        let fn_rhs_chunk =
            load_lua_bytes_with_upval_compat(lua, fn_rhs_src.as_bytes(), "@test_fn_rhs.lua")
                .expect("compile chunk with function RHS expressions");
        let fn_rhs_inner: Function = fn_rhs_chunk.call(()).expect("load fn_rhs inner");
        let (fn_self_v, fn_trail_v, fn_sum): (i64, i64, i64) =
            fn_rhs_inner.call(()).expect("call fn_rhs inner");
        assert_eq!(fn_self_v, 42, "closure must read outer global FN_SELF, not itself");
        assert_eq!(fn_trail_v, 77, "trailing `or FN_TRAIL` must read outer global");
        assert_eq!(fn_sum, (1..=65).sum::<i64>());

        // Depth-1 named function: fetched via `rawget(_G, ...)` so no outer `NAMED_FN`
        // identifier token masks `frame.start_tok = idx + 1` or `func_paren_depth == 0`.
        let mut named_src = String::from("function NAMED_FN(self)\n    local NAMED_FN = 99\n");
        for i in 0..65 {
            named_src.push_str(&format!("    local NVAL_{i:02} = {}\n", i + 1));
        }
        named_src.push_str("    return function()\n        return NAMED_FN");
        for i in 0..65 {
            named_src.push_str(&format!(" + NVAL_{i:02}"));
        }
        named_src.push_str("\n    end\nend\nreturn rawget(_G, 'NAMED_FN')\n");
        let named_chunk =
            load_lua_bytes_with_upval_compat(lua, named_src.as_bytes(), "@test_named_fn.lua")
                .expect("compile named depth-1 function with >60 upvalues");
        let named_outer: Function = named_chunk.call(()).expect("register NAMED_FN");
        let named_inner: Function = named_outer.call(Value::Nil).expect("call NAMED_FN");
        let named_sum: i64 = named_inner.call(()).expect("call named inner");
        assert_eq!(named_sum, 99 + (1..=65).sum::<i64>());

        // Depth-0 chunk with a global named `function GLOBAL_FN()` + `local GLOBAL_FN = 99`
        // + >60 constants directly exercises `func_paren_depth == 0` when `target_depth == 0`.
        let mut global_named_src = String::from("function GLOBAL_FN() return 11 end\nlocal GLOBAL_FN = 99\n");
        for i in 0..65 {
            global_named_src.push_str(&format!("local GVAL_{i:02} = {}\n", i + 1));
        }
        global_named_src.push_str("return function()\n    return rawget(_G, 'GLOBAL_FN')(), GLOBAL_FN, 0");
        for i in 0..65 {
            global_named_src.push_str(&format!(" + GVAL_{i:02}"));
        }
        global_named_src.push_str("\nend\n");
        let global_named_chunk = load_lua_bytes_with_upval_compat(
            lua,
            global_named_src.as_bytes(),
            "@test_global_named_fn.lua",
        )
        .expect("compile depth-0 chunk with global named function");
        let global_named_inner: Function =
            global_named_chunk.call(()).expect("load global named inner");
        let (g_fn_v, g_loc_v, g_sum): (i64, i64, i64) =
            global_named_inner.call(()).expect("call global named inner");
        assert_eq!(g_fn_v, 11, "global function GLOBAL_FN must remain untouched");
        assert_eq!(g_loc_v, 99, "local GLOBAL_FN must remain intact");
        assert_eq!(g_sum, (1..=65).sum::<i64>());

        // Original compile error must be preserved when rewrite cannot fix an invalid chunk.
        let bad_err =
            load_lua_bytes_with_upval_compat(lua, b"local a = (", "@bad.lua").unwrap_err();
        assert!(bad_err.to_string().contains("bad.lua"));

        // Verify unmodified official Steam `scripts/components/weather.lua` (if installed)
        // compiles cleanly via the hardened depth-1 Class constructor scope compactor.
        if let Ok(install) = opendst_vfs::DstInstallation::discover() {
            if let Ok(vfs) = opendst_vfs::VirtualFs::open(install) {
                let bytes = vfs
                    .read_script_bytes("scripts/components/weather.lua")
                    .expect("read official weather.lua bytes");
                let _wf = load_lua_bytes_with_upval_compat(
                    lua,
                    &bytes,
                    "@scripts/components/weather.lua",
                )
                .expect("official weather.lua must compile under hardened upvalue compactor");
            }
        }
    }

    #[test]
    fn requireeventfile_propagates_read_errors_and_raw_latin1_bytes() {
        // Provider relying on DEFAULT `file_exists` and returning typed `LuaError::NotFound`
        // vs IO failure (`LuaError::Provider`).
        struct DefaultExistsProvider;
        impl ScriptProvider for DefaultExistsProvider {
            fn read_script(&self, path: &str) -> Result<String, LuaError> {
                if path.contains("broken_event") {
                    Err(LuaError::Provider("simulated IO failure".to_string()))
                } else {
                    Err(LuaError::NotFound(path.to_string()))
                }
            }
        }
        let rt = LuaRuntime::new(Arc::new(DefaultExistsProvider)).unwrap();
        let empty_ok: bool = rt
            .lua()
            .load("local t = requireeventfile('absent/mod'); return type(t) == 'table' and next(t) == nil")
            .eval()
            .unwrap();
        assert!(empty_ok);
        let err = rt
            .lua()
            .load("return requireeventfile('broken_event/mod')")
            .exec()
            .unwrap_err();
        assert!(
            err.to_string().contains("simulated IO failure"),
            "expected propagated error, got: {err}"
        );
        let klei_nil: bool = rt
            .lua()
            .load("return kleiloadlua('absent/mod') == nil")
            .eval()
            .unwrap();
        assert!(klei_nil);
        let klei_err: String = rt
            .lua()
            .load("return kleiloadlua('broken_event/mod')")
            .eval()
            .unwrap();
        assert!(
            klei_err.contains("simulated IO failure"),
            "expected kleiloadlua IO error string, got: {klei_err}"
        );

        // Verify Latin-1 byte 0xA9 loads as single byte 0xA9 (not UTF-8 0xC2 0xA9)
        // and `\x1bLuaQ` bytecode is rejected.
        struct ByteProvider;
        impl ScriptProvider for ByteProvider {
            fn read_script(&self, _path: &str) -> Result<String, LuaError> {
                Err(LuaError::Provider("use bytes".to_string()))
            }
            fn read_script_bytes(&self, path: &str) -> Result<Vec<u8>, LuaError> {
                if path.contains("latin1") {
                    Ok(b"local s = \"\xa9\"; return #s, string.byte(s, 1)".to_vec())
                } else {
                    Ok(b"\x1bLuaQ\x00\x01".to_vec())
                }
            }
            fn file_exists(&self, _path: &str) -> bool {
                true
            }
        }
        let rt_bytes = LuaRuntime::new(Arc::new(ByteProvider)).unwrap();
        let (len, byte1): (i64, i64) = rt_bytes
            .lua()
            .load("return dofile('scripts/latin1.lua')")
            .eval()
            .or_else(|_| -> mlua::Result<(i64, i64)> {
                let v = rt_bytes
                    .exec_script("scripts/latin1.lua")
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                let _ = v;
                let func = load_lua_bytes_with_upval_compat(
                    rt_bytes.lua(),
                    &rt_bytes.provider.read_script_bytes("scripts/latin1.lua").unwrap(),
                    "@scripts/latin1.lua",
                )?;
                func.call(())
            })
            .unwrap();
        assert_eq!((len, byte1), (1, 0xa9));

        let bc_err = rt_bytes.exec_script("scripts/bc.lua").unwrap_err();
        assert!(
            bc_err.to_string().contains("bytecode"),
            "expected bytecode rejection, got: {bc_err}"
        );
    }
}
