// License: LicenseRef-Freeware-Non-Commercial
//! Community Steam Workshop mod runtime (`ModIndex` / `ModManager` / sandboxed mod `env`).
//!
//! Runs strictly per-world with zero process-global statics on top of
//! `opendst_vfs::workshop::WorkshopModRegistry` and `VirtualFs::mount_workshop_mods`.
//!
//! Security & isolation invariants:
//! - Every `modinfo.lua` executes in a dedicated fresh restricted `mlua::Lua` VM
//!   (`StdLib::TABLE | StdLib::STRING | StdLib::MATH`, 16 MiB memory cap, no `os`/`io`/
//!   `debug`/`package`/`load*`/`require`/`pcall`/`xpcall`/`setmetatable`/`getmetatable`),
//!   with LuaJIT disabled and a sticky `AtomicBool` op budget. Only bounded plain Rust
//!   metadata (`<= 2 MiB` aggregate, `<= 64 KiB` per string, `<= 64` tags, `<= 512` options,
//!   `<= 4096` choices) crosses back to the host VM.
//! - Host VM `os` is unconditionally replaced with a locked read-only `{clock,time,difftime,date}`
//!   table (`os.date` format whitelisted); `io`, `dofile`, `package.loadlib`, `package.searchpath`
//!   are stripped, `package.cpath = ""`, `package.loaders` holds only our VFS loader, `loadfile`
//!   is read-only VFS text-only, `load`/`loadstring` enforce `ChunkMode::Text` + reject `\x1b`,
//!   and `TheSim:SetPersistentString` is capped at 4 MiB.
//! - Reentrant VM-wide instruction budgeting (`VmBudget`) shares remaining ops across nested
//!   `modimport` calls so inner exits never clear the outer hook or re-enable JIT early;
//!   `env.pcall` and `env.xpcall` immediately re-raise when the sticky `cancelled` flag is set.
//! - Registered mod postinit/class callbacks run wrapped in per-callback `pcall` + instruction
//!   budget + originating-mod error attribution.
//! - Failed mods immediately roll back `KnownModIndex`, `ModManager`, committed module set,
//!   `package.loaded` entries introduced during load, fallback `ACTIONS`, and `TheInput` handlers.
//! - Note: `modworldgenmain.lua` runs during `load_into_lua` for registration/postinit visibility;
//!   worldgen-phase task/level mutation requires calling `load_into_lua` on the worldgen VM prior
//!   to `scripts/worldgen_main.lua`.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use mlua::{ChunkMode, Function, Lua, LuaOptions, MultiValue, StdLib, Table, Value};
use opendst_vfs::workshop::WorkshopModRegistry;
use opendst_vfs::{VirtualFs, WorkshopModInfo, MAX_MODINFO_BYTES, MAX_MOD_SCRIPT_BYTES};
use opendst_world::map_grid::{Pathfinder, ServerMap};
use opendst_world::netvars::NetVarStore;
use serde::{Deserialize, Serialize};

use crate::anim_sound_net::{install_anim_sound_net, tick_animations_and_dispatch};
use crate::entity_bridge::install_entity_bridge;
use crate::entity_store::{extract_guid, lock_entities, EntityStore, SimWorldBridge};
use crate::netvar_bindings::flush_dirty_netvars;
use crate::save_loader::PersistentStore;
use crate::server_env::{
    install_server_env_with_bridge, ConnectedClient, DedicatedServerConfig, ServerRuntimeState,
};
use crate::sim_host::{SimTickTelemetry, OFFICIAL_SIM_DT};
use crate::worldgen_env::WorldGenConfig;
use crate::{
    load_lua_bytes_with_upval_compat, strip_utf8_bom_bytes, LuaError, LuaRuntime, ScriptProvider,
};

pub type WorkshopModMetadata = WorkshopModInfo;

pub const DEFAULT_MODINFO_MAX_OPS: u32 = 250_000;
pub const MODINFO_MEMORY_LIMIT_BYTES: usize = 16 * 1024 * 1024;
pub const DEFAULT_MODMAIN_MAX_OPS: u32 = 20_000_000;
pub const DEFAULT_CALLBACK_MAX_OPS: u32 = 2_000_000;
pub const HOST_MOD_MEMORY_LIMIT_BYTES: usize = 512 * 1024 * 1024;
pub const MAX_MOD_PERSISTENT_STRING_BYTES: usize = 4 * 1024 * 1024;

const MAX_MODINFO_TOTAL_BYTES: usize = 2 * 1024 * 1024;
const MAX_MODINFO_STR_BYTES: usize = 64 * 1024;
const MAX_MODINFO_FILTER_TAGS: usize = 64;
const MAX_MODINFO_OPTIONS: usize = 512;
const MAX_MODINFO_TOTAL_CHOICES: usize = 4096;
const BUDGET_HOOK_STEP: u32 = 10_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ModConfigValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
}

impl ModConfigValue {
    pub fn to_lua(&self, lua: &Lua) -> mlua::Result<Value> {
        match self {
            ModConfigValue::Bool(b) => Ok(Value::Boolean(*b)),
            ModConfigValue::Int(i) => Ok(Value::Integer(*i as _)),
            ModConfigValue::Float(f) => Ok(Value::Number(*f)),
            ModConfigValue::Str(s) => Ok(Value::String(lua.create_string(s)?)),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModConfigOverride {
    values: HashMap<String, ModConfigValue>,
}

impl ModConfigOverride {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set(&mut self, key: impl Into<String>, value: ModConfigValue) -> &mut Self {
        self.values.insert(key.into(), value);
        self
    }
    pub fn with_bool(mut self, key: impl Into<String>, value: bool) -> Self {
        self.values.insert(key.into(), ModConfigValue::Bool(value));
        self
    }
    pub fn with_int(mut self, key: impl Into<String>, value: i64) -> Self {
        self.values.insert(key.into(), ModConfigValue::Int(value));
        self
    }
    pub fn with_float(mut self, key: impl Into<String>, value: f64) -> Self {
        self.values.insert(key.into(), ModConfigValue::Float(value));
        self
    }
    pub fn with_str(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.values.insert(key.into(), ModConfigValue::Str(value.into()));
        self
    }
    pub fn get(&self, key: &str) -> Option<&ModConfigValue> {
        self.values.get(key)
    }
    pub fn entries(&self) -> &HashMap<String, ModConfigValue> {
        &self.values
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModLoadReport {
    pub workshop_id: String,
    pub mod_name: String,
    pub title: String,
    pub priority: f64,
    pub version: String,
    pub client_only_mod: bool,
    pub all_clients_require_mod: bool,
    pub dst_compatible: bool,
    pub modinfo_loaded: bool,
    pub modmain_loaded: bool,
    pub modworldgenmain_loaded: bool,
    pub prefab_postinits: usize,
    pub component_postinits: usize,
    pub class_postconstructs: usize,
    pub sim_postinits: usize,
    pub game_postinits: usize,
    pub player_postinits: usize,
    pub assets_registered: usize,
    pub prefab_files_registered: usize,
    pub actions_added: usize,
    pub key_handlers_added: usize,
    pub callback_errors: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModRuntimeReport {
    pub enabled_mod_names: Vec<String>,
    pub mods: Vec<ModLoadReport>,
    pub postinit_errors: Vec<String>,
    pub total_errors: usize,
    pub total_prefab_postinits: usize,
    pub total_component_postinits: usize,
    pub total_class_postconstructs: usize,
    pub total_sim_postinits: usize,
    pub total_game_postinits: usize,
    pub total_player_postinits: usize,
}

impl ModRuntimeReport {
    fn recompute_totals(&mut self) {
        self.enabled_mod_names = self
            .mods
            .iter()
            .filter(|m| m.error.is_none() && m.modinfo_loaded)
            .map(|m| m.mod_name.clone())
            .collect();
        let cb_errs: usize = self.mods.iter().map(|m| m.callback_errors.len()).sum();
        self.total_errors =
            self.mods.iter().filter(|m| m.error.is_some()).count() + self.postinit_errors.len() + cb_errs;
        let ok = |m: &&ModLoadReport| m.error.is_none();
        self.total_prefab_postinits = self.mods.iter().filter(ok).map(|m| m.prefab_postinits).sum();
        self.total_component_postinits = self.mods.iter().filter(ok).map(|m| m.component_postinits).sum();
        self.total_class_postconstructs = self.mods.iter().filter(ok).map(|m| m.class_postconstructs).sum();
        self.total_sim_postinits = self.mods.iter().filter(ok).map(|m| m.sim_postinits).sum();
        self.total_game_postinits = self.mods.iter().filter(ok).map(|m| m.game_postinits).sum();
        self.total_player_postinits = self.mods.iter().filter(ok).map(|m| m.player_postinits).sum();
    }

    pub fn find(&self, id_or_name: &str) -> Option<&ModLoadReport> {
        let needle = id_or_name.strip_prefix("workshop-").unwrap_or(id_or_name);
        self.mods
            .iter()
            .find(|m| m.workshop_id == needle || m.mod_name == id_or_name)
    }
}

#[derive(Debug, Clone, Default)]
struct EvaluatedModInfo {
    name: Option<String>,
    version: Option<String>,
    author: Option<String>,
    description: Option<String>,
    priority: Option<f64>,
    api_version: Option<i64>,
    api_version_dst: Option<i64>,
    dst_compatible: Option<bool>,
    client_only_mod: Option<bool>,
    all_clients_require_mod: Option<bool>,
    server_filter_tags: Vec<String>,
    modinfo_message: String,
    forumthread: String,
    configuration_options: Vec<EvaluatedConfigOption>,
}

#[derive(Debug, Clone)]
struct EvaluatedConfigChoice {
    description: PlainVal,
    data: PlainVal,
    hover: Option<PlainVal>,
}

#[derive(Debug, Clone)]
struct EvaluatedConfigOption {
    name: String,
    label: Option<String>,
    hover: Option<String>,
    client: Option<bool>,
    options: Vec<EvaluatedConfigChoice>,
    default: PlainVal,
    saved: Option<PlainVal>,
    saved_server: Option<PlainVal>,
    saved_client: Option<PlainVal>,
}

#[derive(Debug, Clone)]
enum PlainVal {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
}

impl PlainVal {
    fn from_lua_bounded(val: &Value, used_bytes: &mut usize) -> Self {
        match val {
            Value::Boolean(b) => PlainVal::Bool(*b),
            Value::Integer(i) => PlainVal::Int(*i as i64),
            Value::Number(n) if n.is_finite() => PlainVal::Float(*n),
            Value::String(s) => match take_bounded_string(s, used_bytes) {
                Some(text) => PlainVal::Str(text),
                None => PlainVal::Nil,
            },
            _ => PlainVal::Nil,
        }
    }

    fn to_lua(&self, lua: &Lua) -> mlua::Result<Value> {
        match self {
            PlainVal::Nil => Ok(Value::Nil),
            PlainVal::Bool(b) => Ok(Value::Boolean(*b)),
            PlainVal::Int(i) => Ok(Value::Integer(*i as _)),
            PlainVal::Float(f) => Ok(Value::Number(*f)),
            PlainVal::Str(s) => Ok(Value::String(lua.create_string(s)?)),
        }
    }
}

fn take_bounded_string(s: &mlua::String, used_bytes: &mut usize) -> Option<String> {
    let raw = s.as_bytes();
    let capped_len = raw.len().min(MAX_MODINFO_STR_BYTES);
    let next = used_bytes.checked_add(capped_len)?;
    if next > MAX_MODINFO_TOTAL_BYTES {
        return None;
    }
    *used_bytes = next;
    Some(String::from_utf8_lossy(&raw[..capped_len]).into_owned())
}

/// Shared reentrant VM-wide instruction budget state (one per Lua VM).
struct VmBudgetInner {
    depth: usize,
    remaining_ops: u64,
    jit_was_on: bool,
    jit_tbl: Option<Table>,
}

struct VmBudget {
    inner: Mutex<VmBudgetInner>,
    cancelled: AtomicBool,
}

impl VmBudget {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(VmBudgetInner {
                depth: 0,
                remaining_ops: 0,
                jit_was_on: false,
                jit_tbl: None,
            }),
            cancelled: AtomicBool::new(false),
        })
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    fn enter<'a>(self: &Arc<Self>, lua: &'a Lua, max_ops: u32) -> mlua::Result<VmBudgetGuard<'a>> {
        let mut st = self
            .inner
            .lock()
            .map_err(|_| mlua::Error::RuntimeError("vm budget mutex poisoned".to_string()))?;
        if st.depth == 0 {
            self.cancelled.store(false, Ordering::SeqCst);
            st.remaining_ops = max_ops.max(1) as u64;
            let jt = match lua.globals().raw_get::<Value>("jit")? {
                Value::Table(t) => Some(t),
                _ => None,
            };
            let jit_on = jt
                .as_ref()
                .and_then(|t| t.raw_get::<Value>("status").ok())
                .and_then(|v| match v {
                    Value::Function(f) => f.call::<bool>(()).ok(),
                    _ => None,
                })
                .unwrap_or(false);
            if jit_on {
                if let Some(ref t) = jt {
                    if let Ok(Value::Function(off)) = t.raw_get::<Value>("off") {
                        let _ = off.call::<()>(());
                    }
                }
            }
            st.jit_was_on = jit_on;
            st.jit_tbl = jt;
            st.depth = 1;
            drop(st);

            let step = max_ops.clamp(1, BUDGET_HOOK_STEP);
            let b = Arc::clone(self);
            lua.set_hook(
                mlua::HookTriggers::new().every_nth_instruction(step),
                move |_, _| {
                    if b.cancelled.load(Ordering::SeqCst) {
                        return Err(mlua::Error::RuntimeError(
                            "mod instruction budget exceeded".to_string(),
                        ));
                    }
                    let mut g = b
                        .inner
                        .lock()
                        .map_err(|_| mlua::Error::RuntimeError("vm budget mutex poisoned".to_string()))?;
                    if g.remaining_ops <= step as u64 {
                        g.remaining_ops = 0;
                        b.cancelled.store(true, Ordering::SeqCst);
                        return Err(mlua::Error::RuntimeError(
                            "mod instruction budget exceeded".to_string(),
                        ));
                    }
                    g.remaining_ops -= step as u64;
                    Ok(mlua::VmState::Continue)
                },
            );
        } else {
            // Nested call: preserve parent hook and share remaining budget (never widen).
            if self.cancelled.load(Ordering::SeqCst) || st.remaining_ops == 0 {
                self.cancelled.store(true, Ordering::SeqCst);
                return Err(mlua::Error::RuntimeError(
                    "mod instruction budget exceeded".to_string(),
                ));
            }
            st.depth += 1;
        }
        Ok(VmBudgetGuard {
            lua,
            budget: Arc::clone(self),
        })
    }
}

struct VmBudgetGuard<'a> {
    lua: &'a Lua,
    budget: Arc<VmBudget>,
}

impl Drop for VmBudgetGuard<'_> {
    fn drop(&mut self) {
        let restore = if let Ok(mut st) = self.budget.inner.lock() {
            if st.depth > 1 {
                st.depth -= 1;
                None
            } else {
                st.depth = 0;
                st.remaining_ops = 0;
                Some((st.jit_was_on, st.jit_tbl.take()))
            }
        } else {
            None
        };
        if let Some((jit_was_on, jt)) = restore {
            self.lua.remove_hook();
            if jit_was_on {
                if let Some(t) = jt {
                    if let Ok(Value::Function(on)) = t.raw_get::<Value>("on") {
                        let _ = on.call::<()>(());
                    }
                }
            }
        }
    }
}

pub struct WorkshopModRuntime {
    mods: Vec<WorkshopModInfo>,
    evaluated_infos: HashMap<String, Result<EvaluatedModInfo, String>>,
    config_overrides: HashMap<String, ModConfigOverride>,
    locale: String,
    allow_client_only_in_headless: bool,
    modinfo_max_ops: u32,
    modmain_max_ops: u32,
    callback_max_ops: u32,
    report: ModRuntimeReport,
}

impl WorkshopModRuntime {
    /// Builds a runtime from an explicit deterministic list of mod descriptors,
    /// deduplicating canonical Workshop IDs and sorting by `(priority desc, workshop_id asc)`.
    pub fn from_mods(mods: Vec<WorkshopModInfo>) -> Self {
        let mut seen = HashSet::new();
        let mut deduped = Vec::with_capacity(mods.len());
        for m in mods {
            let cid = m
                .workshop_id
                .strip_prefix("workshop-")
                .unwrap_or(&m.workshop_id)
                .to_string();
            if seen.insert(cid) {
                deduped.push(m);
            }
        }
        sort_mods_deterministic(&mut deduped);
        Self {
            mods: deduped,
            evaluated_infos: HashMap::new(),
            config_overrides: HashMap::new(),
            locale: "en".to_string(),
            allow_client_only_in_headless: true,
            modinfo_max_ops: DEFAULT_MODINFO_MAX_OPS,
            modmain_max_ops: DEFAULT_MODMAIN_MAX_OPS,
            callback_max_ops: DEFAULT_CALLBACK_MAX_OPS,
            report: ModRuntimeReport::default(),
        }
    }

    pub fn from_workshop_dir(
        workshop_root: &Path,
        enabled_ids: Option<&[&str]>,
    ) -> Result<Self, LuaError> {
        let registry = WorkshopModRegistry::scan(workshop_root)
            .map_err(|e| LuaError::Provider(e.to_string()))?;
        let selected: Vec<WorkshopModInfo> = match enabled_ids {
            None => registry.mods().to_vec(),
            Some(ids) => {
                let mut seen = HashSet::new();
                let mut out = Vec::new();
                for id in ids {
                    let norm = id.strip_prefix("workshop-").unwrap_or(id);
                    if seen.insert(norm.to_string()) {
                        if let Some(m) = registry.find_by_id(id) {
                            out.push(m.clone());
                        }
                    }
                }
                out
            }
        };
        Ok(Self::from_mods(selected))
    }

    pub fn with_config_override(
        mut self,
        workshop_id_or_modname: impl Into<String>,
        cfg: ModConfigOverride,
    ) -> Self {
        let key = workshop_id_or_modname.into();
        let norm = key.strip_prefix("workshop-").unwrap_or(&key).to_string();
        self.config_overrides.insert(norm, cfg);
        self
    }

    pub fn with_locale(mut self, locale: impl Into<String>) -> Self {
        self.locale = locale.into();
        self
    }

    pub fn with_client_only_mods(mut self, enabled: bool) -> Self {
        self.allow_client_only_in_headless = enabled;
        self
    }

    pub fn with_modinfo_max_ops(mut self, max_ops: u32) -> Self {
        self.modinfo_max_ops = max_ops.max(1);
        self
    }

    pub fn with_modmain_max_ops(mut self, max_ops: u32) -> Self {
        self.modmain_max_ops = max_ops.max(1);
        self
    }

    pub fn with_callback_max_ops(mut self, max_ops: u32) -> Self {
        self.callback_max_ops = max_ops.max(1);
        self
    }

    pub fn mods(&self) -> &[WorkshopModInfo] {
        &self.mods
    }

    pub fn report(&self) -> &ModRuntimeReport {
        &self.report
    }

    pub fn evaluate_and_sort_modinfos(&mut self) {
        self.evaluated_infos.clear();
        for m in &mut self.mods {
            let mod_name = canonical_mod_name(&m.workshop_id);
            let modinfo_path = m.root_path.join("modinfo.lua");
            let res = read_disk_file_bounded(&modinfo_path, &m.root_path, MAX_MODINFO_BYTES)
                .and_then(|bytes| {
                    exec_modinfo_in_isolated_vm(
                        &bytes,
                        &format!("@mods/{mod_name}/modinfo.lua"),
                        &mod_name,
                        &self.locale,
                        self.modinfo_max_ops,
                    )
                })
                .map_err(|e| e.to_string());
            if let Ok(ref info) = res {
                if let Some(p) = info.priority {
                    if p.is_finite() {
                        m.priority = p;
                    }
                }
                if let Some(ref name) = info.name {
                    if !name.is_empty() {
                        m.name = name.clone();
                    }
                }
                if let Some(ref ver) = info.version {
                    m.version = ver.clone();
                }
                if let Some(b) = info.dst_compatible {
                    m.dst_compatible = b;
                }
                if let Some(b) = info.client_only_mod {
                    m.client_only_mod = b;
                }
                if let Some(b) = info.all_clients_require_mod {
                    m.all_clients_require_mod = b;
                }
            }
            self.evaluated_infos.insert(m.workshop_id.clone(), res);
        }
        sort_mods_deterministic(&mut self.mods);
    }

    pub fn mount_into_vfs(&mut self, vfs: &mut VirtualFs) -> Result<(), LuaError> {
        if self.evaluated_infos.is_empty() {
            self.evaluate_and_sort_modinfos();
        }
        vfs.mount_workshop_mods(&self.mods)
            .map_err(|e| LuaError::Provider(e.to_string()))
    }

    pub fn load_into_lua(
        &mut self,
        lua: &Lua,
        vfs: Arc<VirtualFs>,
    ) -> Result<&ModRuntimeReport, LuaError> {
        let base_vfs = Arc::new(
            VirtualFs::open(vfs.install().clone())
                .map_err(|e| LuaError::Provider(e.to_string()))?,
        );
        self.load_into_lua_with_base(lua, vfs, base_vfs)
    }

    fn load_into_lua_with_base(
        &mut self,
        lua: &Lua,
        vfs: Arc<VirtualFs>,
        base_vfs: Arc<VirtualFs>,
    ) -> Result<&ModRuntimeReport, LuaError> {
        if self.evaluated_infos.is_empty() {
            self.evaluate_and_sort_modinfos();
        }

        // Propagate real memory-limit errors; only tolerate platforms/builds where control is absent.
        match lua.set_memory_limit(HOST_MOD_MEMORY_LIMIT_BYTES) {
            Ok(_) | Err(mlua::Error::MemoryControlNotAvailable) => {}
            Err(e) => return Err(LuaError::Lua(e)),
        }

        // Build per-mod file index propagating real directory/I/O errors.
        let mod_file_index = Arc::new(build_mod_file_index(&self.mods)?);
        let ordered_mod_names: Vec<String> = self
            .mods
            .iter()
            .map(|m| canonical_mod_name(&m.workshop_id))
            .collect();
        let active_mod_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let active_report_slot: Arc<Mutex<Option<Arc<Mutex<ModLoadReport>>>>> =
            Arc::new(Mutex::new(None));
        let active_input_handles: Arc<Mutex<Vec<Table>>> = Arc::new(Mutex::new(Vec::new()));
        let active_added_actions: Arc<Mutex<Vec<(String, Value)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let committed_mods: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
        let budget = VmBudget::new();

        // RAII guard restoring the exact original `TheNet` table methods on every exit path,
        // including direct callers of `load_into_lua`.
        let _net_guard = if self.allow_client_only_in_headless {
            TheNetOverrideGuard::capture(lua)?
        } else {
            None
        };

        install_mod_vfs_hooks(
            lua,
            Arc::clone(&vfs),
            Arc::clone(&base_vfs),
            Arc::clone(&mod_file_index),
            Arc::clone(&committed_mods),
            ordered_mod_names.clone(),
            Arc::clone(&active_mod_slot),
        )?;
        install_safe_mod_globals(
            lua,
            Arc::clone(&base_vfs),
            self.allow_client_only_in_headless,
            Arc::clone(&active_report_slot),
            Arc::clone(&active_input_handles),
        )?;
        ensure_mod_index_and_manager(lua)?;

        // Install centralized config override lookup shared by `GetModConfigData` and
        // `KnownModIndex:GetModConfigurationOption`.
        let shared_overrides = Arc::new(self.config_overrides.clone());
        install_shared_kmi_config_getter(lua, Arc::clone(&shared_overrides))?;

        // Phase 2: move/take evaluated plain Rust metadata into host Lua tables (no unnecessary clone).
        let mut staged: Vec<(WorkshopModInfo, Table, Arc<Mutex<ModLoadReport>>, bool)> =
            Vec::with_capacity(self.mods.len());
        for m in &self.mods {
            let mod_name = canonical_mod_name(&m.workshop_id);
            let mut report = ModLoadReport {
                workshop_id: m.workshop_id.clone(),
                mod_name: mod_name.clone(),
                title: m.name.clone(),
                priority: m.priority,
                version: m.version.clone(),
                client_only_mod: m.client_only_mod,
                all_clients_require_mod: m.all_clients_require_mod,
                dst_compatible: m.dst_compatible,
                ..ModLoadReport::default()
            };

            let eval_res = match self.evaluated_infos.remove(&m.workshop_id) {
                Some(r) => r,
                None => read_mod_script_bytes(&vfs, &mod_name, "modinfo.lua", MAX_MODINFO_BYTES)
                    .and_then(|bytes| {
                        exec_modinfo_in_isolated_vm(
                            &bytes,
                            &format!("@mods/{mod_name}/modinfo.lua"),
                            &mod_name,
                            &self.locale,
                            self.modinfo_max_ops,
                        )
                    })
                    .map_err(|e| e.to_string()),
            };

            let info_tbl = lua.create_table()?;
            let ok = match eval_res {
                Ok(info) => {
                    report.modinfo_loaded = true;
                    materialize_modinfo_table(lua, &info_tbl, &info, m)?;
                    true
                }
                Err(err) => {
                    report.error = Some(format!("modinfo.lua error: {err}"));
                    ensure_modinfo_defaults(lua, &info_tbl, m)?;
                    false
                }
            };
            staged.push((m.clone(), info_tbl, Arc::new(Mutex::new(report)), ok));
        }

        let mod_manager: Table = lua.globals().get("ModManager")?;
        let mm_mods: Table = mod_manager.get("mods")?;
        let mm_modnames: Table = mod_manager.get("modnames")?;
        let mm_enabledmods: Table = mod_manager.get("enabledmods")?;
        let kmi_known: Option<Table> = lua
            .globals()
            .get::<Table>("KnownModIndex")
            .ok()
            .and_then(|kmi| kmi.get::<Table>("savedata").ok())
            .and_then(|sd| sd.get::<Table>("known_mods").ok());

        let mut env_entries: Vec<(WorkshopModInfo, Table, Table, Arc<Mutex<ModLoadReport>>, bool)> =
            Vec::with_capacity(staged.len());

        // Phase 3: execute mods in strict priority order; immediately roll back any failed mod
        // BEFORE advancing to the next mod so subsequent mods never see half-loaded state.
        for (m, modinfo_tbl, rep, modinfo_ok) in staged {
            let mod_name = canonical_mod_name(&m.workshop_id);
            let cfg_override = self.config_overrides.get(&m.workshop_id).cloned();
            let env = create_mod_environment(
                lua,
                Arc::clone(&vfs),
                &mod_name,
                &modinfo_tbl,
                cfg_override,
                Arc::clone(&rep),
                Arc::clone(&active_mod_slot),
                Arc::clone(&active_added_actions),
                Arc::clone(&budget),
                self.modmain_max_ops,
                self.callback_max_ops,
            )?;

            let mut succeeded = modinfo_ok;
            let loaded_keys_before = snapshot_package_loaded_keys(lua);
            if let Ok(mut ih) = active_input_handles.lock() {
                ih.clear();
            }
            if let Ok(mut aa) = active_added_actions.lock() {
                aa.clear();
            }

            if succeeded {
                // Temporarily expose this mod while its own `modmain.lua` executes (matching Klei).
                if let Some(ref km) = kmi_known {
                    let temp_entry = lua.create_table()?;
                    temp_entry.raw_set("enabled", true)?;
                    temp_entry.raw_set("disabled_bad", false)?;
                    temp_entry.raw_set("modinfo", modinfo_tbl.clone())?;
                    km.raw_set(mod_name.as_str(), temp_entry)?;
                }
                let temp_idx = (mm_mods.raw_len() + 1) as i64;
                mm_mods.raw_set(temp_idx, env.clone())?;
                mm_modnames.raw_set(temp_idx, mod_name.clone())?;
                mm_enabledmods.raw_set(temp_idx, mod_name.clone())?;
                if let Ok(mut cm) = committed_mods.lock() {
                    cm.insert(mod_name.clone());
                }

                let _active_guard = ActiveModGuard::enter(
                    &active_mod_slot,
                    &active_report_slot,
                    mod_name.clone(),
                    Arc::clone(&rep),
                );

                // Optional `modworldgenmain.lua`.
                if lookup_indexed_mod_file(&mod_file_index, &mod_name, "modworldgenmain.lua")
                    .is_some()
                {
                    match read_mod_script_bytes(
                        &vfs,
                        &mod_name,
                        "modworldgenmain.lua",
                        MAX_MOD_SCRIPT_BYTES,
                    ) {
                        Ok(bytes) => {
                            match run_chunk_in_mod_env_with_budget(
                                lua,
                                &bytes,
                                &format!("@mods/{mod_name}/modworldgenmain.lua"),
                                &env,
                                &budget,
                                self.modmain_max_ops,
                            ) {
                                Ok(()) => {
                                    if let Ok(mut r) = rep.lock() {
                                        r.modworldgenmain_loaded = true;
                                    }
                                }
                                Err(err) => {
                                    succeeded = false;
                                    if let Ok(mut r) = rep.lock() {
                                        r.error = Some(format!("modworldgenmain.lua error: {err}"));
                                    }
                                }
                            }
                        }
                        Err(err) => {
                            succeeded = false;
                            if let Ok(mut r) = rep.lock() {
                                r.error = Some(format!("modworldgenmain.lua read error: {err}"));
                            }
                        }
                    }
                }

                // `modmain.lua`.
                if succeeded
                    && lookup_indexed_mod_file(&mod_file_index, &mod_name, "modmain.lua").is_some()
                {
                    let prev_pkg_path: Option<String> = lua
                        .globals()
                        .get::<Table>("package")
                        .ok()
                        .and_then(|p| p.get::<Option<String>>("path").ok().flatten());
                    if let Ok(pkg) = lua.globals().get::<Table>("package") {
                        let mod_path = format!(
                            "mods/{mod_name}/scripts/?.lua;mods/{mod_name}/?.lua;scripts/?.lua"
                        );
                        let _ = pkg.set("path", mod_path);
                    }
                    let _ = mod_manager.set("currentlyloadingmod", mod_name.as_str());

                    match read_mod_script_bytes(
                        &vfs,
                        &mod_name,
                        "modmain.lua",
                        MAX_MOD_SCRIPT_BYTES,
                    ) {
                        Ok(bytes) => {
                            match run_chunk_in_mod_env_with_budget(
                                lua,
                                &bytes,
                                &format!("@mods/{mod_name}/modmain.lua"),
                                &env,
                                &budget,
                                self.modmain_max_ops,
                            ) {
                                Ok(()) => {
                                    let assets_len =
                                        table_len_opt(env.raw_get::<Value>("Assets").ok());
                                    let prefabs_len =
                                        table_len_opt(env.raw_get::<Value>("PrefabFiles").ok());
                                    if let Ok(mut r) = rep.lock() {
                                        r.modmain_loaded = true;
                                        r.assets_registered = assets_len;
                                        r.prefab_files_registered = prefabs_len;
                                    }
                                }
                                Err(err) => {
                                    succeeded = false;
                                    if let Ok(mut r) = rep.lock() {
                                        r.error = Some(format!("modmain.lua error: {err}"));
                                    }
                                }
                            }
                        }
                        Err(err) => {
                            succeeded = false;
                            if let Ok(mut r) = rep.lock() {
                                r.error = Some(format!("modmain.lua read error: {err}"));
                            }
                        }
                    }

                    let _ = mod_manager.set("currentlyloadingmod", Value::Nil);
                    if let (Ok(pkg), Some(old_path)) =
                        (lua.globals().get::<Table>("package"), prev_pkg_path)
                    {
                        let _ = pkg.set("path", old_path);
                    }
                }

                // Immediately roll back THIS failed mod before advancing to the next mod.
                if !succeeded {
                    mm_mods.raw_set(temp_idx, Value::Nil)?;
                    mm_modnames.raw_set(temp_idx, Value::Nil)?;
                    mm_enabledmods.raw_set(temp_idx, Value::Nil)?;
                    if let Ok(mut cm) = committed_mods.lock() {
                        cm.remove(&mod_name);
                    }
                    if let Some(ref km) = kmi_known {
                        let bad_entry = lua.create_table()?;
                        bad_entry.raw_set("enabled", false)?;
                        bad_entry.raw_set("disabled_bad", true)?;
                        bad_entry.raw_set("modinfo", modinfo_tbl.clone())?;
                        km.raw_set(mod_name.as_str(), bad_entry)?;
                    }
                    invalidate_new_package_loaded_keys(lua, &loaded_keys_before);
                    rollback_added_actions(lua, &active_added_actions);
                    rollback_input_handlers(&active_input_handles);
                    if let Ok(mut r) = rep.lock() {
                        r.key_handlers_added = 0;
                        r.actions_added = 0;
                    }
                }
            }

            if !succeeded {
                let _ = env.raw_set("postinitfns", lua.create_table()?);
                let _ = env.raw_set("postinitdata", lua.create_table()?);
                let _ = env.raw_set("Assets", lua.create_table()?);
                let _ = env.raw_set("PrefabFiles", lua.create_table()?);
            }
            if let Ok(mut ih) = active_input_handles.lock() {
                ih.clear();
            }
            if let Ok(mut aa) = active_added_actions.lock() {
                aa.clear();
            }
            env_entries.push((m, modinfo_tbl, env, rep, succeeded));
        }

        // Phase 4: compact `ModManager` arrays with ONLY succeeded mods and finalize `KnownModIndex`.
        for tbl in [&mm_mods, &mm_modnames, &mm_enabledmods] {
            let n = tbl.raw_len();
            for i in 1..=n {
                tbl.raw_set(i as i64, Value::Nil)?;
            }
        }
        let mut enabled_idx = 1i64;
        let mut enabled_names: Vec<String> = Vec::new();
        for (m, _info_tbl, env, _rep, succeeded) in &env_entries {
            if *succeeded {
                let mn = canonical_mod_name(&m.workshop_id);
                mm_mods.raw_set(enabled_idx, env.clone())?;
                mm_modnames.raw_set(enabled_idx, mn.clone())?;
                mm_enabledmods.raw_set(enabled_idx, mn.clone())?;
                enabled_names.push(mn);
                enabled_idx += 1;
            }
        }
        populate_known_mod_index(lua, &env_entries, &self.config_overrides)?;
        install_mod_name_queries(lua, &enabled_names)?;

        lua.globals().set("MODS_ENABLED", true)?;

        let mut reports = Vec::with_capacity(env_entries.len());
        for (_, _, _, rep, _) in env_entries {
            let guard = rep
                .lock()
                .map_err(|_| LuaError::Runtime("mod report mutex poisoned".to_string()))?;
            reports.push(guard.clone());
        }
        self.report = ModRuntimeReport {
            mods: reports,
            ..ModRuntimeReport::default()
        };
        self.report.recompute_totals();
        Ok(&self.report)
    }

    /// Fires `ModManager:RegisterPrefabs()`, `SetPostEnv()`, and `SimPostInit()`,
    /// running each mod hook under `pcall` + per-callback instruction budget and
    /// attributing any error cleanly to the originating mod.
    pub fn fire_post_inits(&mut self, lua: &Lua, wilson: Option<Value>) -> Result<(), LuaError> {
        let errs: Table = lua
            .load(
                r#"
                local wilson = ...
                local errors = {}
                local mm = rawget(_G, "ModManager")
                if mm == nil then return errors end
                if type(mm.RegisterPrefabs) == "function" then
                    local ok, err = pcall(function() mm:RegisterPrefabs() end)
                    if not ok then table.insert(errors, "RegisterPrefabs: " .. tostring(err)) end
                end
                if type(mm.SetPostEnv) == "function" then
                    local ok, err = pcall(function() mm:SetPostEnv() end)
                    if not ok then table.insert(errors, "SetPostEnv: " .. tostring(err)) end
                elseif type(mm.mods) == "table" then
                    for _, mod in ipairs(mm.mods) do
                        if mod.postinitfns and mod.postinitfns.GamePostInit then
                            for _, fn in ipairs(mod.postinitfns.GamePostInit) do
                                local ok, err = pcall(fn)
                                if not ok then
                                    table.insert(errors, tostring(mod.modname) .. " GamePostInit: " .. tostring(err))
                                end
                            end
                        end
                    end
                end
                if type(mm.SimPostInit) == "function" then
                    local ok, err = pcall(function() mm:SimPostInit(wilson) end)
                    if not ok then table.insert(errors, "SimPostInit: " .. tostring(err)) end
                elseif type(mm.mods) == "table" then
                    for _, mod in ipairs(mm.mods) do
                        if mod.postinitfns and mod.postinitfns.SimPostInit then
                            for _, fn in ipairs(mod.postinitfns.SimPostInit) do
                                local ok, err = pcall(fn, wilson)
                                if not ok then
                                    table.insert(errors, tostring(mod.modname) .. " SimPostInit: " .. tostring(err))
                                end
                            end
                        end
                    end
                end
                return errors
                "#,
            )
            .call(wilson.unwrap_or(Value::Nil))?;

        let mut recorded = Vec::new();
        for pair in errs.sequence_values::<String>() {
            recorded.push(pair?);
        }
        if !recorded.is_empty() {
            let summary = recorded.join("; ");
            self.report.postinit_errors.extend(recorded);
            self.report.recompute_totals();
            return Err(LuaError::Runtime(format!(
                "mod postinit error(s): {summary}"
            )));
        }
        Ok(())
    }
}

struct ActiveModGuard<'a> {
    mod_slot: &'a Arc<Mutex<Option<String>>>,
    report_slot: &'a Arc<Mutex<Option<Arc<Mutex<ModLoadReport>>>>>,
    prev_mod: Option<String>,
    prev_report: Option<Arc<Mutex<ModLoadReport>>>,
}

impl<'a> ActiveModGuard<'a> {
    fn enter(
        mod_slot: &'a Arc<Mutex<Option<String>>>,
        report_slot: &'a Arc<Mutex<Option<Arc<Mutex<ModLoadReport>>>>>,
        mod_name: String,
        report: Arc<Mutex<ModLoadReport>>,
    ) -> Self {
        let prev_mod = mod_slot.lock().ok().and_then(|mut g| g.replace(mod_name));
        let prev_report = report_slot.lock().ok().and_then(|mut g| g.replace(report));
        Self {
            mod_slot,
            report_slot,
            prev_mod,
            prev_report,
        }
    }
}

impl Drop for ActiveModGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut g) = self.mod_slot.lock() {
            *g = self.prev_mod.take();
        }
        if let Ok(mut g) = self.report_slot.lock() {
            *g = self.prev_report.take();
        }
    }
}

struct ModNameGuard<'a> {
    slot: &'a Arc<Mutex<Option<String>>>,
    prev: Option<String>,
}

impl<'a> ModNameGuard<'a> {
    fn enter(slot: &'a Arc<Mutex<Option<String>>>, name: String) -> Self {
        let prev = slot.lock().ok().and_then(|mut g| g.replace(name));
        Self { slot, prev }
    }
}

impl Drop for ModNameGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut g) = self.slot.lock() {
            *g = self.prev.take();
        }
    }
}

/// Captures the actual `TheNet` table reference and restores all overridden methods on drop.
struct TheNetOverrideGuard {
    the_net: Table,
    saved: Vec<(&'static str, Value)>,
}

impl TheNetOverrideGuard {
    fn capture(lua: &Lua) -> mlua::Result<Option<Self>> {
        let Value::Table(tn) = lua.globals().raw_get::<Value>("TheNet")? else {
            return Ok(None);
        };
        let mut saved = Vec::with_capacity(5);
        for key in [
            "IsDedicated",
            "GetServerIsDedicated",
            "GetIsServer",
            "GetIsServerAdmin",
            "GetIsMasterSimulation",
        ] {
            saved.push((key, tn.raw_get::<Value>(key)?));
        }
        Ok(Some(Self { the_net: tn, saved }))
    }
}

impl Drop for TheNetOverrideGuard {
    fn drop(&mut self) {
        for (k, v) in self.saved.drain(..) {
            let _ = self.the_net.raw_set(k, v);
        }
    }
}

fn snapshot_package_loaded_keys(lua: &Lua) -> HashSet<String> {
    let mut keys = HashSet::new();
    if let Ok(Value::Table(pkg)) = lua.globals().raw_get::<Value>("package") {
        if let Ok(Value::Table(loaded)) = pkg.raw_get::<Value>("loaded") {
            for pair in loaded.pairs::<Value, Value>().flatten() {
                if let Value::String(s) = pair.0 {
                    keys.insert(String::from_utf8_lossy(&s.as_bytes()).into_owned());
                }
            }
        }
    }
    keys
}

fn invalidate_new_package_loaded_keys(lua: &Lua, before: &HashSet<String>) {
    if let Ok(Value::Table(pkg)) = lua.globals().raw_get::<Value>("package") {
        if let Ok(Value::Table(loaded)) = pkg.raw_get::<Value>("loaded") {
            let mut to_clear = Vec::new();
            for pair in loaded.pairs::<Value, Value>().flatten() {
                if let Value::String(s) = pair.0 {
                    let k = String::from_utf8_lossy(&s.as_bytes()).into_owned();
                    if !before.contains(&k) {
                        to_clear.push(k);
                    }
                }
            }
            for k in to_clear {
                let _ = loaded.raw_set(k.as_str(), Value::Nil);
            }
        }
    }
}

fn rollback_added_actions(lua: &Lua, added: &Arc<Mutex<Vec<(String, Value)>>>) {
    let Ok(mut entries) = added.lock() else {
        return;
    };
    if let Ok(Value::Table(actions)) = lua.globals().raw_get::<Value>("ACTIONS") {
        for (id, prev) in entries.drain(..).rev() {
            let _ = actions.raw_set(id.as_str(), prev);
        }
    } else {
        entries.clear();
    }
}

fn rollback_input_handlers(handles: &Arc<Mutex<Vec<Table>>>) {
    let Ok(mut list) = handles.lock() else {
        return;
    };
    for h in list.drain(..) {
        if let Ok(Value::Function(rm)) = h.raw_get::<Value>("Remove") {
            let _ = rm.call::<()>(h);
        }
    }
}

pub struct ModdedSimHost {
    runtime: LuaRuntime,
    bridge: SimWorldBridge,
    server_cfg: DedicatedServerConfig,
    mod_runtime: WorkshopModRuntime,
    phases_observed: Vec<String>,
}

impl ModdedSimHost {
    pub fn boot_from_worldgen(
        vfs: Arc<VirtualFs>,
        worldgen_cfg: &WorldGenConfig,
        server_cfg: &DedicatedServerConfig,
        mod_runtime: WorkshopModRuntime,
    ) -> Result<Self, LuaError> {
        let base_vfs = Arc::new(
            VirtualFs::open(vfs.install().clone())
                .map_err(|e| LuaError::Provider(e.to_string()))?,
        );
        let provider: Arc<dyn ScriptProvider> = Arc::clone(&base_vfs) as Arc<dyn ScriptProvider>;
        let wg_rt = LuaRuntime::new(provider)?;
        let output = wg_rt.generate_world(worldgen_cfg)?;
        let world_save_lua = assemble_worldgen_save_lua_compat_inner(&output)?;
        Self::boot_from_save_lua_with_base(vfs, base_vfs, &world_save_lua, server_cfg, mod_runtime)
    }

    pub fn boot_from_save_lua(
        vfs: Arc<VirtualFs>,
        world_save_lua: &str,
        server_cfg: &DedicatedServerConfig,
        mod_runtime: WorkshopModRuntime,
    ) -> Result<Self, LuaError> {
        let base_vfs = Arc::new(
            VirtualFs::open(vfs.install().clone())
                .map_err(|e| LuaError::Provider(e.to_string()))?,
        );
        Self::boot_from_save_lua_with_base(vfs, base_vfs, world_save_lua, server_cfg, mod_runtime)
    }

    fn boot_from_save_lua_with_base(
        vfs: Arc<VirtualFs>,
        base_vfs: Arc<VirtualFs>,
        world_save_lua: &str,
        server_cfg: &DedicatedServerConfig,
        mut mod_runtime: WorkshopModRuntime,
    ) -> Result<Self, LuaError> {
        mod_runtime.evaluate_and_sort_modinfos();
        let mut ordered_vfs = VirtualFs::open(vfs.install().clone())
            .map_err(|e| LuaError::Provider(e.to_string()))?;
        mod_runtime.mount_into_vfs(&mut ordered_vfs)?;
        let ordered_vfs = Arc::new(ordered_vfs);

        let provider: Arc<dyn ScriptProvider> = Arc::clone(&base_vfs) as Arc<dyn ScriptProvider>;
        let runtime = LuaRuntime::new(provider)?;
        let persistent_store = PersistentStore::new();
        persistent_store.set(&server_cfg.world_save_lua, world_save_lua.to_string(), false);

        let entities = Arc::new(Mutex::new(EntityStore::new()));
        let map = Arc::new(Mutex::new(ServerMap::from_raw(0, 0, Vec::new())));
        let pathfinder = Arc::new(Mutex::new(Pathfinder::new()));
        let netvars = Arc::new(Mutex::new(NetVarStore::new()));
        let state = Arc::new(Mutex::new(ServerRuntimeState::from_config(server_cfg)));
        let bridge = SimWorldBridge::new(
            entities,
            map,
            pathfinder,
            netvars,
            state,
            persistent_store,
        );

        let lua = runtime.lua();
        install_entity_bridge(lua, &bridge)?;
        install_anim_sound_net(lua, &bridge)?;
        install_server_env_with_bridge(lua, server_cfg, &bridge)?;

        runtime.exec_script("scripts/main.lua")?;
        install_sandbox_catch_loops_compat(lua)?;

        // `TheNetOverrideGuard` now lives inside `load_into_lua_with_base`, guaranteeing restore.
        mod_runtime.load_into_lua_with_base(lua, ordered_vfs, base_vfs)?;

        let start_fn: Function = lua.globals().get("Start").map_err(|e| {
            LuaError::Runtime(format!("missing global Start() after main.lua: {e}"))
        })?;
        start_fn.call::<()>(())?;

        lua.load(
            r#"
            if type(rawget(_G, "SetPause")) == "function" then
                SetPause(false)
            end
            if rawget(_G, "TheNet") ~= nil and type(TheNet.SetServerPaused) == "function" then
                TheNet:SetServerPaused(false)
            end
            "#,
        )
        .exec()?;
        if let Ok(mut st) = bridge.state.lock() {
            st.paused = false;
            st.debug_paused = false;
        }

        let (has_world, is_master, num_ents): (bool, bool, i64) = lua
            .load(
                r#"
                local w = rawget(_G, "TheWorld")
                if w == nil then return false, false, 0 end
                local n = 0
                if type(rawget(_G, "Ents")) == "table" then
                    if type(rawget(_G, "GetTableSize")) == "function" then
                        n = GetTableSize(Ents)
                    else
                        for _ in pairs(Ents) do n = n + 1 end
                    end
                end
                return true, w.ismastersim == true, n
                "#,
            )
            .eval()?;
        if !has_world || !is_master {
            return Err(LuaError::Runtime(format!(
                "modded boot failed: has_world={has_world} is_master={is_master}"
            )));
        }
        if num_ents == 0 {
            return Err(LuaError::Runtime(
                "modded boot failed: Ents is empty after Start()".to_string(),
            ));
        }

        Ok(Self {
            runtime,
            bridge,
            server_cfg: server_cfg.clone(),
            mod_runtime,
            phases_observed: Vec::new(),
        })
    }

    pub fn runtime(&self) -> &LuaRuntime {
        &self.runtime
    }
    pub fn bridge(&self) -> &SimWorldBridge {
        &self.bridge
    }
    pub fn server_cfg(&self) -> &DedicatedServerConfig {
        &self.server_cfg
    }
    pub fn mod_runtime(&self) -> &WorkshopModRuntime {
        &self.mod_runtime
    }
    pub fn mod_report(&self) -> &ModRuntimeReport {
        self.mod_runtime.report()
    }

    pub fn spawn_player(
        &mut self,
        prefab: &str,
        userid: &str,
        display_name: &str,
    ) -> Result<u32, LuaError> {
        let rollback_state: (Option<(usize, ConnectedClient)>, bool) = {
            let mut st = self
                .bridge
                .state
                .lock()
                .map_err(|_| LuaError::Runtime("ServerRuntimeState mutex poisoned".to_string()))?;
            let prev_in_world = st.client_in_world;
            let prev_client = if let Some((idx, existing)) = st
                .connected_clients
                .iter_mut()
                .enumerate()
                .find(|(_, c)| c.userid == userid)
            {
                let old = existing.clone();
                existing.name = display_name.to_string();
                existing.prefab = prefab.to_string();
                Some((idx, old))
            } else {
                st.connected_clients.push(ConnectedClient {
                    userid: userid.to_string(),
                    name: display_name.to_string(),
                    prefab: prefab.to_string(),
                    admin: true,
                    performance: 0,
                    colour: [1.0, 1.0, 1.0, 1.0],
                });
                None
            };
            st.client_in_world = true;
            (prev_client, prev_in_world)
        };

        // Lua call cleans up spawned entity & AllPlayers entry on any failure.
        let spawn_res: Result<u32, LuaError> = (|| {
            let guid_val: Value = self
                .runtime
                .lua()
                .load(
                    r#"
                    local prefab, userid, display_name = ...
                    local player = nil
                    local added_to_all = false
                    local ok, err = xpcall(function()
                        player = SpawnPrefab(prefab)
                        assert(player ~= nil, "SpawnPrefab(" .. tostring(prefab) .. ") returned nil")
                        player.userid = userid
                        player.name = display_name
                        if player.Network ~= nil and player.Network.SetClassifiedTarget ~= nil then
                            player.Network:SetClassifiedTarget(player)
                        end
                        if player.player_classified ~= nil and player.player_classified.Network ~= nil and player.player_classified.Network.SetClassifiedTarget ~= nil then
                            player.player_classified.Network:SetClassifiedTarget(player)
                        end
                        if player.components ~= nil and player.components.playercontroller == nil and player.AddComponent ~= nil then
                            player:AddComponent("playercontroller")
                        end
                        if type(rawget(_G, "SpawnNewPlayerOnServerFromSim")) == "function" then
                            SpawnNewPlayerOnServerFromSim(player.GUID, "", "", "", "", "", {}, {0}, nil)
                        elseif TheWorld.components ~= nil and TheWorld.components.playerspawner ~= nil then
                            TheWorld.components.playerspawner:SpawnAtNextLocation(TheWorld, player)
                        elseif player.Transform ~= nil then
                            player.Transform:SetPosition(0, 0, 0)
                        end
                        TheWorld:PushEvent("ms_playerspawn", player)
                        if type(AllPlayers) == "table" then
                            local found = false
                            for _, p in ipairs(AllPlayers) do
                                if p == player then found = true break end
                            end
                            if not found then
                                table.insert(AllPlayers, player)
                                added_to_all = true
                            end
                        end
                    end, function(e) return tostring(e) end)
                    if not ok then
                        if added_to_all and type(AllPlayers) == "table" then
                            for i = #AllPlayers, 1, -1 do
                                if AllPlayers[i] == player then table.remove(AllPlayers, i) end
                            end
                        end
                        if player ~= nil and player.Remove ~= nil then
                            pcall(function() player:Remove() end)
                        end
                        error(err)
                    end
                    return player.GUID
                    "#,
                )
                .call((prefab, userid, display_name))?;
            extract_guid(&guid_val)
                .map_err(|e| LuaError::Runtime(format!("invalid player GUID: {e}")))
        })();

        if spawn_res.is_err() {
            if let Ok(mut st) = self.bridge.state.lock() {
                st.client_in_world = rollback_state.1;
                match rollback_state.0 {
                    Some((idx, old)) if idx < st.connected_clients.len() => {
                        st.connected_clients[idx] = old;
                    }
                    _ => {
                        st.connected_clients.retain(|c| c.userid != userid);
                    }
                }
            }
        }
        spawn_res
    }

    pub fn step_ticks(
        &mut self,
        ticks: u64,
        player_guid: Option<u32>,
    ) -> Result<SimTickTelemetry, LuaError> {
        let start = Instant::now();
        let dt_f64 = OFFICIAL_SIM_DT;
        let dt_f32 = OFFICIAL_SIM_DT as f32;
        let lua = self.runtime.lua();

        let update_fn: Option<Function> = match lua.globals().get::<Value>("Update")? {
            Value::Function(f) => Some(f),
            _ => None,
        };
        let static_update_fn: Option<Function> = match lua.globals().get::<Value>("StaticUpdate")? {
            Value::Function(f) => Some(f),
            _ => None,
        };
        let wall_update_fn: Option<Function> = match lua.globals().get::<Value>("WallUpdate")? {
            Value::Function(f) => Some(f),
            _ => None,
        };
        let mut anim_events_dispatched = 0usize;
        let mut netvar_flushes = 0usize;

        for _ in 0..ticks {
            let paused = {
                let mut st = self.bridge.state.lock().map_err(|_| {
                    LuaError::Runtime("ServerRuntimeState mutex poisoned".to_string())
                })?;
                st.tick = st.tick.saturating_add(1);
                st.static_tick = st.static_tick.saturating_add(1);
                st.time_sec += dt_f64;
                st.paused || st.debug_paused
            };
            if !paused {
                let map_guard = self
                    .bridge
                    .map
                    .lock()
                    .map_err(|_| LuaError::Runtime("ServerMap mutex poisoned".to_string()))?;
                let mut ent_guard = lock_entities(&self.bridge.entities)?;
                let map_opt = if map_guard.get_size().0 > 0 && map_guard.get_size().1 > 0 {
                    Some(&*map_guard)
                } else {
                    None
                };
                ent_guard.step_physics(dt_f32, map_opt);
            }
            anim_events_dispatched +=
                tick_animations_and_dispatch(lua, &self.bridge.entities, dt_f32, paused)?;
            netvar_flushes += flush_dirty_netvars(lua, &self.bridge.netvars)?;
            if !paused {
                if let Some(ref f) = update_fn {
                    f.call::<()>(dt_f64)?;
                }
            }
            if let Some(ref f) = static_update_fn {
                f.call::<()>(dt_f64)?;
            }
            if let Some(ref f) = wall_update_fn {
                f.call::<()>(dt_f64)?;
            }
            let phase: String = lua
                .load(
                    "local w = rawget(_G, 'TheWorld'); return tostring(w and w.state and w.state.phase or '')",
                )
                .eval()?;
            if !phase.is_empty() && !self.phases_observed.iter().any(|p| p == &phase) {
                self.phases_observed.push(phase);
            }
        }

        let sim_time_sec = self
            .bridge
            .state
            .lock()
            .map_err(|_| LuaError::Runtime("ServerRuntimeState mutex poisoned".to_string()))?
            .time_sec;
        let (live_entities_rust, sound_events_emitted) = {
            let store = lock_entities(&self.bridge.entities)?;
            (store.live_count(), store.sound_events.len())
        };
        let num_ents_lua: i64 = lua
            .load(
                r#"
                if type(rawget(_G, "Ents")) ~= "table" then return 0 end
                if type(rawget(_G, "GetTableSize")) == "function" then return GetTableSize(Ents) end
                local n = 0; for _ in pairs(Ents) do n = n + 1 end; return n
                "#,
            )
            .eval()?;
        Ok(SimTickTelemetry {
            ticks_executed: ticks,
            sim_time_sec,
            wall_time_ms: start.elapsed().as_secs_f64() * 1000.0,
            world_cycles: lua
                .load("local w = rawget(_G, 'TheWorld'); return tonumber(w and w.state and w.state.cycles) or 0")
                .eval()?,
            world_phase: lua
                .load("local w = rawget(_G, 'TheWorld'); return tostring(w and w.state and w.state.phase or '')")
                .eval()?,
            phases_observed: self.phases_observed.clone(),
            world_season: lua
                .load("local w = rawget(_G, 'TheWorld'); return tostring(w and w.state and w.state.season or '')")
                .eval()?,
            num_ents_lua,
            live_entities_rust,
            player_guid: player_guid.unwrap_or(0),
            sound_events_emitted,
            anim_events_dispatched,
            netvar_flushes,
            ..SimTickTelemetry::default()
        })
    }
}

fn is_safe_os_date_format(fmt: &str) -> bool {
    if fmt.len() > 64 {
        return false;
    }
    if fmt == "*t" || fmt == "!*t" {
        return true;
    }
    let bytes = fmt.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let Some(&spec) = bytes.get(i + 1) else {
                return false;
            };
            if !matches!(
                spec,
                b'Y' | b'y'
                    | b'm'
                    | b'd'
                    | b'H'
                    | b'I'
                    | b'M'
                    | b'S'
                    | b'p'
                    | b'j'
                    | b'w'
                    | b'W'
                    | b'U'
                    | b'x'
                    | b'X'
                    | b'c'
                    | b'Z'
                    | b'z'
                    | b'a'
                    | b'A'
                    | b'b'
                    | b'B'
                    | b'%'
            ) {
                return false;
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    true
}

fn canonical_mod_name(workshop_id: &str) -> String {
    if workshop_id.starts_with("workshop-") {
        workshop_id.to_string()
    } else {
        format!("workshop-{workshop_id}")
    }
}

fn sort_mods_deterministic(mods: &mut [WorkshopModInfo]) {
    mods.sort_by(|a, b| {
        b.priority
            .total_cmp(&a.priority)
            .then_with(|| a.workshop_id.cmp(&b.workshop_id))
    });
}

fn table_len_opt(val: Option<Value>) -> usize {
    match val {
        Some(Value::Table(t)) => t.raw_len(),
        _ => 0,
    }
}

fn parse_mod_vfs_path(raw: &str) -> Option<(String, String)> {
    let mut norm = raw.trim().replace('\\', "/");
    while norm.contains("//") {
        norm = norm.replace("//", "/");
    }
    while let Some(rest) = norm.strip_prefix("../").or_else(|| norm.strip_prefix("./")) {
        norm = rest.to_string();
    }
    while let Some(rest) = norm.strip_prefix('/') {
        norm = rest.to_string();
    }
    let bytes = norm.as_bytes();
    if bytes.len() < 5 || !bytes[..5].eq_ignore_ascii_case(b"mods/") {
        return None;
    }
    let rest = &norm[5..];
    let (mod_name, inner) = rest.split_once('/')?;
    if mod_name.is_empty() || inner.is_empty() {
        return None;
    }
    if inner.split('/').any(|seg| seg == "..") || inner.contains('\0') {
        return None;
    }
    Some((mod_name.to_string(), inner.to_string()))
}

fn read_disk_file_bounded(path: &Path, mod_root: &Path, max_bytes: usize) -> Result<Vec<u8>, LuaError> {
    let canon_root = std::fs::canonicalize(mod_root)
        .map_err(|e| LuaError::Provider(format!("mod root error: {e}")))?;
    let canon_file = std::fs::canonicalize(path)
        .map_err(|e| LuaError::NotFound(format!("{}: {e}", path.display())))?;
    if !canon_file.starts_with(&canon_root) {
        return Err(LuaError::Provider(format!(
            "modinfo escapes mod root: {}",
            path.display()
        )));
    }
    let file = std::fs::File::open(&canon_file)
        .map_err(|e| LuaError::Provider(format!("open {}: {e}", path.display())))?;
    let mut bytes = Vec::new();
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| LuaError::Provider(format!("read {}: {e}", path.display())))?;
    if bytes.len() > max_bytes {
        return Err(LuaError::Provider(format!(
            "file exceeds {max_bytes} byte limit: {}",
            path.display()
        )));
    }
    if bytes.starts_with(b"\xef\xbb\xbf") {
        bytes.drain(..3);
    }
    if bytes.first() == Some(&0x1b) {
        return Err(LuaError::Provider(format!(
            "compiled Lua bytecode is prohibited: {}",
            path.display()
        )));
    }
    Ok(bytes)
}

fn read_mod_script_bytes(
    vfs: &VirtualFs,
    mod_name: &str,
    rel_path: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, LuaError> {
    let mut clean_rel = rel_path.trim().replace('\\', "/");
    while let Some(rest) = clean_rel.strip_prefix("./").or_else(|| clean_rel.strip_prefix('/')) {
        clean_rel = rest.to_string();
    }
    if clean_rel.is_empty() || clean_rel.split('/').any(|s| s == "..") || clean_rel.contains('\0') {
        return Err(LuaError::NotFound(format!("mods/{mod_name}/{rel_path}")));
    }
    let mut bytes = vfs
        .resolve_mod_file_bounded(mod_name, &clean_rel, max_bytes)
        .map_err(|e| match e {
            opendst_vfs::VfsError::NotFound(p) => LuaError::NotFound(p),
            other => LuaError::Provider(other.to_string()),
        })?;
    if bytes.starts_with(b"\xef\xbb\xbf") {
        bytes.drain(..3);
    }
    if bytes.first() == Some(&0x1b) {
        return Err(LuaError::Provider(format!(
            "compiled Lua bytecode is prohibited: mods/{mod_name}/{clean_rel}"
        )));
    }
    Ok(bytes)
}

fn exec_modinfo_in_isolated_vm(
    bytes: &[u8],
    chunk_name: &str,
    mod_name: &str,
    locale: &str,
    max_ops: u32,
) -> Result<EvaluatedModInfo, LuaError> {
    let clean = strip_utf8_bom_bytes(bytes);
    if clean.first() == Some(&0x1b) {
        return Err(LuaError::Provider(format!(
            "compiled Lua bytecode is prohibited: {chunk_name}"
        )));
    }

    let sandbox_lua = Lua::new_with(
        StdLib::TABLE | StdLib::STRING | StdLib::MATH,
        LuaOptions::default(),
    )?;
    match sandbox_lua.set_memory_limit(MODINFO_MEMORY_LIMIT_BYTES) {
        Ok(_) | Err(mlua::Error::MemoryControlNotAvailable) => {}
        Err(e) => return Err(LuaError::Lua(e)),
    }

    let g = sandbox_lua.globals();
    for forbidden in [
        "os",
        "io",
        "debug",
        "package",
        "coroutine",
        "require",
        "module",
        "dofile",
        "loadfile",
        "load",
        "loadstring",
        "pcall",
        "xpcall",
        "setmetatable",
        "getmetatable",
        "collectgarbage",
        "newproxy",
    ] {
        g.raw_set(forbidden, Value::Nil)?;
    }
    g.raw_set("locale", locale)?;
    g.raw_set("folder_name", mod_name)?;
    g.raw_set("language", locale)?;
    g.raw_set("BRANCH", "release")?;
    g.raw_set("PLATFORM", "WIN32_STEAM")?;
    g.raw_set("CONFIGURATION", "PRODUCTION")?;
    g.raw_set(
        "ChooseTranslationTable",
        sandbox_lua.create_function({
            let loc = locale.to_string();
            move |lua, tbl: Table| -> mlua::Result<Value> {
                for key in [loc.as_str(), "en"] {
                    let v: Value = tbl.raw_get(key)?;
                    if !matches!(v, Value::Nil) {
                        return Ok(v);
                    }
                }
                let first: Value = tbl.raw_get(1)?;
                if !matches!(first, Value::Nil) {
                    return Ok(first);
                }
                Ok(Value::String(lua.create_string("")?))
            }
        })?,
    )?;

    if let Ok(Value::Table(jt)) = g.raw_get::<Value>("jit") {
        if let Ok(Value::Function(off_fn)) = jt.raw_get::<Value>("off") {
            let _ = off_fn.call::<()>(());
        }
    }

    let budget_exceeded = Arc::new(AtomicBool::new(false));
    let flag_hook = Arc::clone(&budget_exceeded);
    sandbox_lua.set_hook(
        mlua::HookTriggers::new().every_nth_instruction(max_ops.max(1)),
        move |_, _| {
            flag_hook.store(true, Ordering::SeqCst);
            Err(mlua::Error::RuntimeError(
                "modinfo infinite loop detected".to_string(),
            ))
        },
    );

    let func = load_mod_lua_with_compat(&sandbox_lua, clean, chunk_name)?;
    let exec_res = func.call::<()>(());
    sandbox_lua.remove_hook();

    if budget_exceeded.load(Ordering::SeqCst) {
        return Err(LuaError::Runtime(
            "modinfo infinite loop detected".to_string(),
        ));
    }
    exec_res?;

    Ok(extract_evaluated_modinfo(&g))
}

fn extract_evaluated_modinfo(g: &Table) -> EvaluatedModInfo {
    let mut used_bytes = 0usize;
    let get_str = |k: &str, used: &mut usize| -> Option<String> {
        match g.raw_get::<Value>(k).ok()? {
            Value::String(s) => take_bounded_string(&s, used),
            _ => None,
        }
    };
    let get_bool = |k: &str| -> Option<bool> {
        match g.raw_get::<Value>(k).ok()? {
            Value::Boolean(b) => Some(b),
            _ => None,
        }
    };
    let get_f64 = |k: &str| -> Option<f64> {
        match g.raw_get::<Value>(k).ok()? {
            Value::Number(n) if n.is_finite() => Some(n),
            Value::Integer(i) => Some(i as f64),
            _ => None,
        }
    };
    let get_i64 = |k: &str| -> Option<i64> {
        match g.raw_get::<Value>(k).ok()? {
            Value::Integer(i) => Some(i as i64),
            Value::Number(n) if n.is_finite() => Some(n as i64),
            _ => None,
        }
    };

    let mut server_filter_tags = Vec::new();
    if let Ok(Value::Table(tags)) = g.raw_get::<Value>("server_filter_tags") {
        for (i, v) in tags.sequence_values::<Value>().flatten().enumerate() {
            if i >= MAX_MODINFO_FILTER_TAGS {
                break;
            }
            if let Value::String(s) = v {
                if let Some(tag) = take_bounded_string(&s, &mut used_bytes) {
                    server_filter_tags.push(tag);
                } else {
                    break;
                }
            }
        }
    }

    let mut configuration_options = Vec::new();
    let mut total_choices = 0usize;
    if let Ok(Value::Table(opts)) = g.raw_get::<Value>("configuration_options") {
        let mut entries: Vec<(i64, usize, Table)> = Vec::new();
        for (idx, pair) in opts.pairs::<Value, Value>().flatten().enumerate() {
            if idx >= MAX_MODINFO_OPTIONS {
                break;
            }
            if let Value::Table(opt_tbl) = pair.1 {
                let sort_key = match pair.0 {
                    Value::Integer(i) => i as i64,
                    Value::Number(n) if n.is_finite() => n as i64,
                    _ => idx as i64,
                };
                entries.push((sort_key, idx, opt_tbl));
            }
        }
        entries.sort_by_key(|(k, i, _)| (*k, *i));
        for (_, _, opt_tbl) in entries {
            let Ok(Value::String(name_s)) = opt_tbl.raw_get::<Value>("name") else {
                continue;
            };
            let Some(name) = take_bounded_string(&name_s, &mut used_bytes) else {
                break;
            };
            let label = match opt_tbl.raw_get::<Value>("label").ok() {
                Some(Value::String(s)) => take_bounded_string(&s, &mut used_bytes),
                _ => None,
            };
            let hover = match opt_tbl.raw_get::<Value>("hover").ok() {
                Some(Value::String(s)) => take_bounded_string(&s, &mut used_bytes),
                _ => None,
            };
            let client = match opt_tbl.raw_get::<Value>("client").ok() {
                Some(Value::Boolean(b)) => Some(b),
                _ => None,
            };
            let mut options = Vec::new();
            if let Ok(Value::Table(choices_tbl)) = opt_tbl.raw_get::<Value>("options") {
                // Parse sparse choice tables via raw `pairs()` + deterministic sort (not `sequence_values()`).
                let mut raw_choices: Vec<(i64, usize, Table)> = Vec::new();
                for (cidx, cpair) in choices_tbl.pairs::<Value, Value>().flatten().enumerate() {
                    if cidx >= 256 || total_choices + raw_choices.len() >= MAX_MODINFO_TOTAL_CHOICES {
                        break;
                    }
                    if let Value::Table(ct) = cpair.1 {
                        let sk = match cpair.0 {
                            Value::Integer(i) => i as i64,
                            Value::Number(n) if n.is_finite() => n as i64,
                            _ => cidx as i64,
                        };
                        raw_choices.push((sk, cidx, ct));
                    }
                }
                raw_choices.sort_by_key(|(k, i, _)| (*k, *i));
                for (_, _, ct) in raw_choices {
                    if total_choices >= MAX_MODINFO_TOTAL_CHOICES {
                        break;
                    }
                    let description = ct
                        .raw_get::<Value>("description")
                        .map(|v| PlainVal::from_lua_bounded(&v, &mut used_bytes))
                        .unwrap_or(PlainVal::Nil);
                    let data = ct
                        .raw_get::<Value>("data")
                        .map(|v| PlainVal::from_lua_bounded(&v, &mut used_bytes))
                        .unwrap_or(PlainVal::Nil);
                    let c_hover = ct
                        .raw_get::<Value>("hover")
                        .ok()
                        .filter(|v| !matches!(v, Value::Nil))
                        .map(|v| PlainVal::from_lua_bounded(&v, &mut used_bytes));
                    options.push(EvaluatedConfigChoice {
                        description,
                        data,
                        hover: c_hover,
                    });
                    total_choices += 1;
                }
            }
            let default = opt_tbl
                .raw_get::<Value>("default")
                .map(|v| PlainVal::from_lua_bounded(&v, &mut used_bytes))
                .unwrap_or(PlainVal::Nil);
            let saved = opt_tbl
                .raw_get::<Value>("saved")
                .ok()
                .filter(|v| !matches!(v, Value::Nil))
                .map(|v| PlainVal::from_lua_bounded(&v, &mut used_bytes));
            let saved_server = opt_tbl
                .raw_get::<Value>("saved_server")
                .ok()
                .filter(|v| !matches!(v, Value::Nil))
                .map(|v| PlainVal::from_lua_bounded(&v, &mut used_bytes));
            let saved_client = opt_tbl
                .raw_get::<Value>("saved_client")
                .ok()
                .filter(|v| !matches!(v, Value::Nil))
                .map(|v| PlainVal::from_lua_bounded(&v, &mut used_bytes));
            configuration_options.push(EvaluatedConfigOption {
                name,
                label,
                hover,
                client,
                options,
                default,
                saved,
                saved_server,
                saved_client,
            });
        }
    }

    EvaluatedModInfo {
        name: get_str("name", &mut used_bytes),
        version: get_str("version", &mut used_bytes),
        author: get_str("author", &mut used_bytes),
        description: get_str("description", &mut used_bytes),
        priority: get_f64("priority"),
        api_version: get_i64("api_version"),
        api_version_dst: get_i64("api_version_dst"),
        dst_compatible: get_bool("dst_compatible"),
        client_only_mod: get_bool("client_only_mod"),
        all_clients_require_mod: get_bool("all_clients_require_mod"),
        server_filter_tags,
        modinfo_message: get_str("modinfo_message", &mut used_bytes).unwrap_or_default(),
        forumthread: get_str("forumthread", &mut used_bytes).unwrap_or_default(),
        configuration_options,
    }
}

fn materialize_modinfo_table(
    lua: &Lua,
    info: &Table,
    eval: &EvaluatedModInfo,
    meta: &WorkshopModInfo,
) -> mlua::Result<()> {
    info.raw_set("name", eval.name.as_deref().unwrap_or(meta.name.as_str()))?;
    info.raw_set(
        "version",
        eval.version.as_deref().unwrap_or(meta.version.as_str()),
    )?;
    info.raw_set(
        "author",
        eval.author.as_deref().unwrap_or(meta.author.as_str()),
    )?;
    if let Some(ref desc) = eval.description {
        info.raw_set("description", desc.as_str())?;
    }
    info.raw_set("priority", eval.priority.unwrap_or(meta.priority))?;
    info.raw_set(
        "api_version",
        eval.api_version.unwrap_or(meta.api_version.unwrap_or(10) as i64),
    )?;
    info.raw_set(
        "api_version_dst",
        eval.api_version_dst
            .unwrap_or(meta.api_version.unwrap_or(10) as i64),
    )?;
    info.raw_set(
        "dst_compatible",
        eval.dst_compatible.unwrap_or(meta.dst_compatible),
    )?;
    info.raw_set(
        "client_only_mod",
        eval.client_only_mod.unwrap_or(meta.client_only_mod),
    )?;
    info.raw_set(
        "all_clients_require_mod",
        eval.all_clients_require_mod
            .unwrap_or(meta.all_clients_require_mod),
    )?;
    let tags = lua.create_table()?;
    for (i, t) in eval.server_filter_tags.iter().enumerate() {
        tags.raw_set((i + 1) as i64, t.as_str())?;
    }
    info.raw_set("server_filter_tags", tags)?;
    info.raw_set("modinfo_message", eval.modinfo_message.as_str())?;
    info.raw_set("forumthread", eval.forumthread.as_str())?;

    if !eval.configuration_options.is_empty() {
        let opts_tbl = lua.create_table()?;
        for (i, opt) in eval.configuration_options.iter().enumerate() {
            let entry = lua.create_table()?;
            entry.raw_set("name", opt.name.as_str())?;
            if let Some(ref lbl) = opt.label {
                entry.raw_set("label", lbl.as_str())?;
            }
            if let Some(ref hv) = opt.hover {
                entry.raw_set("hover", hv.as_str())?;
            }
            if let Some(c) = opt.client {
                entry.raw_set("client", c)?;
            }
            let choices_tbl = lua.create_table()?;
            for (ci, ch) in opt.options.iter().enumerate() {
                let ct = lua.create_table()?;
                ct.raw_set("description", ch.description.to_lua(lua)?)?;
                ct.raw_set("data", ch.data.to_lua(lua)?)?;
                if let Some(ref hv) = ch.hover {
                    ct.raw_set("hover", hv.to_lua(lua)?)?;
                }
                choices_tbl.raw_set((ci + 1) as i64, ct)?;
            }
            entry.raw_set("options", choices_tbl)?;
            entry.raw_set("default", opt.default.to_lua(lua)?)?;
            if let Some(ref v) = opt.saved {
                entry.raw_set("saved", v.to_lua(lua)?)?;
            }
            if let Some(ref v) = opt.saved_server {
                entry.raw_set("saved_server", v.to_lua(lua)?)?;
            }
            if let Some(ref v) = opt.saved_client {
                entry.raw_set("saved_client", v.to_lua(lua)?)?;
            }
            opts_tbl.raw_set((i + 1) as i64, entry)?;
        }
        info.raw_set("configuration_options", opts_tbl)?;
    }
    Ok(())
}

fn ensure_modinfo_defaults(lua: &Lua, info: &Table, meta: &WorkshopModInfo) -> mlua::Result<()> {
    info.raw_set("name", meta.name.as_str())?;
    info.raw_set("version", meta.version.as_str())?;
    info.raw_set("author", meta.author.as_str())?;
    info.raw_set("priority", meta.priority)?;
    info.raw_set("api_version", meta.api_version.unwrap_or(10) as i64)?;
    info.raw_set("api_version_dst", meta.api_version.unwrap_or(10) as i64)?;
    info.raw_set("dst_compatible", meta.dst_compatible)?;
    info.raw_set("client_only_mod", meta.client_only_mod)?;
    info.raw_set("all_clients_require_mod", meta.all_clients_require_mod)?;
    info.raw_set("server_filter_tags", lua.create_table()?)?;
    info.raw_set("modinfo_message", "")?;
    info.raw_set("forumthread", "")?;
    Ok(())
}

/// Propagates real directory/file-index I/O errors instead of silently treating
/// inaccessible mod directories as empty mods.
fn build_mod_file_index(
    mods: &[WorkshopModInfo],
) -> Result<HashMap<String, HashMap<String, String>>, LuaError> {
    let mut index = HashMap::with_capacity(mods.len());
    for m in mods {
        let mod_name = canonical_mod_name(&m.workshop_id);
        let mut files = HashMap::new();
        let canon_root = std::fs::canonicalize(&m.root_path).map_err(|e| {
            LuaError::Provider(format!("canonicalize mod root '{}': {e}", m.root_path.display()))
        })?;
        let mut stack = vec![canon_root.clone()];
        while let Some(dir) = stack.pop() {
            let entries = std::fs::read_dir(&dir)
                .map_err(|e| LuaError::Provider(format!("read_dir '{}': {e}", dir.display())))?;
            for entry_res in entries {
                let entry = entry_res.map_err(|e| {
                    LuaError::Provider(format!("dir entry in '{}': {e}", dir.display()))
                })?;
                let ft = entry.file_type().map_err(|e| {
                    LuaError::Provider(format!("file_type '{}': {e}", entry.path().display()))
                })?;
                if ft.is_symlink() {
                    continue;
                }
                let p = entry.path();
                if ft.is_dir() {
                    stack.push(p);
                } else if ft.is_file() {
                    if let Ok(rel) = p.strip_prefix(&canon_root) {
                        let rel_str = rel.to_string_lossy().replace('\\', "/");
                        files.insert(rel_str.to_ascii_lowercase(), rel_str);
                    }
                }
            }
        }
        index.insert(mod_name, files);
    }
    Ok(index)
}

fn lookup_indexed_mod_file(
    index: &HashMap<String, HashMap<String, String>>,
    mod_name: &str,
    rel_path: &str,
) -> Option<String> {
    let key = canonical_mod_name(mod_name);
    let mut clean = rel_path.trim().replace('\\', "/");
    while let Some(rest) = clean.strip_prefix("./").or_else(|| clean.strip_prefix('/')) {
        clean = rest.to_string();
    }
    let lower = clean.to_ascii_lowercase();
    index.get(&key).and_then(|files| files.get(&lower)).cloned()
}

fn install_mod_vfs_hooks(
    lua: &Lua,
    vfs: Arc<VirtualFs>,
    base_vfs: Arc<VirtualFs>,
    mod_index: Arc<HashMap<String, HashMap<String, String>>>,
    committed_mods: Arc<Mutex<HashSet<String>>>,
    mod_names: Vec<String>,
    active_mod_slot: Arc<Mutex<Option<String>>>,
) -> Result<(), LuaError> {
    let globals = lua.globals();

    let is_committed = move |mn: &str| -> bool {
        let cname = canonical_mod_name(mn);
        committed_mods
            .lock()
            .map(|set| set.contains(&cname))
            .unwrap_or(false)
    };

    {
        let idx = Arc::clone(&mod_index);
        let bv = Arc::clone(&base_vfs);
        let cm = is_committed.clone();
        globals.set(
            "kleifileexists",
            lua.create_function(move |_, args: MultiValue| {
                let raw = match args.front() {
                    Some(Value::String(s)) => s.to_str()?.to_string(),
                    _ => return Ok(false),
                };
                if let Some((mn, inner)) = parse_mod_vfs_path(&raw) {
                    if !cm(&mn) {
                        return Ok(false);
                    }
                    return Ok(lookup_indexed_mod_file(&idx, &mn, &inner).is_some());
                }
                Ok(bv.file_exists(&raw))
            })?,
        )?;
    }

    {
        let idx = Arc::clone(&mod_index);
        let bv = Arc::clone(&base_vfs);
        let mod_list = mod_names.clone();
        let cm = is_committed.clone();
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
                if let Some((mn, inner)) = parse_mod_vfs_path(&raw) {
                    if cm(&mn) {
                        if let Some(exact) = lookup_indexed_mod_file(&idx, &mn, &inner) {
                            return Ok(format!("mods/{mn}/{exact}"));
                        }
                    }
                }
                for mn in &mod_list {
                    if !cm(mn) {
                        continue;
                    }
                    if let Some(exact) = lookup_indexed_mod_file(&idx, mn, &raw) {
                        return Ok(format!("mods/{mn}/{exact}"));
                    }
                }
                let clean = raw.replace('\\', "/");
                if bv.file_exists(&clean) {
                    Ok(clean)
                } else {
                    Ok(crate::normalize_script_path(&clean))
                }
            })?,
        )?;
    }

    {
        let v = Arc::clone(&vfs);
        let idx = Arc::clone(&mod_index);
        let bv = Arc::clone(&base_vfs);
        let cm = is_committed.clone();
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
                let (chunk_name, bytes) = if let Some((mn, inner)) = parse_mod_vfs_path(&raw) {
                    if !cm(&mn) {
                        return Ok(Value::Nil);
                    }
                    let Some(exact) = lookup_indexed_mod_file(&idx, &mn, &inner) else {
                        return Ok(Value::Nil);
                    };
                    match read_mod_script_bytes(&v, &mn, &exact, MAX_MOD_SCRIPT_BYTES) {
                        Ok(b) => (format!("@mods/{mn}/{exact}"), b),
                        Err(LuaError::NotFound(_)) => return Ok(Value::Nil),
                        Err(e) => return Ok(Value::String(lua.create_string(e.to_string())?)),
                    }
                } else {
                    let canonical = crate::normalize_script_path(&raw);
                    match bv.read_script_bytes(&canonical) {
                        Ok(b) => (format!("@{canonical}"), b),
                        Err(opendst_vfs::VfsError::NotFound(_)) => return Ok(Value::Nil),
                        Err(e) => return Ok(Value::String(lua.create_string(e.to_string())?)),
                    }
                };
                let clean = strip_utf8_bom_bytes(&bytes);
                match load_mod_lua_with_compat(lua, clean, &chunk_name) {
                    Ok(func) => Ok(Value::Function(func)),
                    Err(err) => Ok(Value::String(lua.create_string(err.to_string())?)),
                }
            })?,
        )?;
    }

    {
        let v = Arc::clone(&vfs);
        let idx = mod_index;
        let bv = base_vfs;
        let mods_order = mod_names;
        let active = active_mod_slot;
        let cm = is_committed;
        let package: Table = globals.get("package")?;
        let loaders = lua.create_table()?;
        let loader = lua.create_function(move |lua, module: String| -> mlua::Result<Value> {
            let rel_mod = module.trim().replace('\\', "/");
            let rel_script = if rel_mod.to_ascii_lowercase().ends_with(".lua") {
                rel_mod.clone()
            } else {
                format!("{}.lua", rel_mod.replace('.', "/"))
            };
            let cand_scripts = format!("scripts/{rel_script}");

            let active_mod = active.lock().ok().and_then(|g| g.clone());
            if let Some(ref cur) = active_mod {
                if cm(cur) {
                    for candidate in [&cand_scripts, &rel_script] {
                        if let Some(exact) = lookup_indexed_mod_file(&idx, cur, candidate) {
                            match read_mod_script_bytes(&v, cur, &exact, MAX_MOD_SCRIPT_BYTES) {
                                Ok(bytes) => {
                                    let clean = strip_utf8_bom_bytes(&bytes);
                                    let chunk = format!("@mods/{cur}/{exact}");
                                    let func = load_mod_lua_with_compat(lua, clean, &chunk)?;
                                    return Ok(Value::Function(func));
                                }
                                Err(LuaError::NotFound(_)) => continue,
                                Err(err) => {
                                    return Err(mlua::Error::RuntimeError(format!(
                                        "error loading mod module 'mods/{cur}/{exact}': {err}"
                                    )));
                                }
                            }
                        }
                    }
                }
            }

            let canonical = crate::normalize_module_name(&module);
            match bv.read_script_bytes(&canonical) {
                Ok(bytes) => {
                    let clean = strip_utf8_bom_bytes(&bytes);
                    let chunk = format!("@{canonical}");
                    let func = load_lua_bytes_with_upval_compat(lua, clean, &chunk)?;
                    return Ok(Value::Function(func));
                }
                Err(opendst_vfs::VfsError::NotFound(_)) => {}
                Err(err) => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "error loading base script '{canonical}': {err}"
                    )));
                }
            }

            for mn in &mods_order {
                if active_mod.as_deref() == Some(mn.as_str()) || !cm(mn) {
                    continue;
                }
                for candidate in [&cand_scripts, &rel_script] {
                    if let Some(exact) = lookup_indexed_mod_file(&idx, mn, candidate) {
                        match read_mod_script_bytes(&v, mn, &exact, MAX_MOD_SCRIPT_BYTES) {
                            Ok(bytes) => {
                                let clean = strip_utf8_bom_bytes(&bytes);
                                let chunk = format!("@mods/{mn}/{exact}");
                                let func = load_mod_lua_with_compat(lua, clean, &chunk)?;
                                return Ok(Value::Function(func));
                            }
                            Err(LuaError::NotFound(_)) => continue,
                            Err(err) => {
                                return Err(mlua::Error::RuntimeError(format!(
                                    "error loading mod module 'mods/{mn}/{exact}': {err}"
                                )));
                            }
                        }
                    }
                }
            }

            Ok(Value::String(
                lua.create_string(format!("\n\tno mod or base script '{canonical}'"))?,
            ))
        })?;
        loaders.raw_set(1, loader)?;
        package.raw_set("loaders", loaders)?;
    }

    Ok(())
}

fn install_safe_mod_globals(
    lua: &Lua,
    base_vfs: Arc<VirtualFs>,
    allow_client_only_in_headless: bool,
    active_report: Arc<Mutex<Option<Arc<Mutex<ModLoadReport>>>>>,
    active_input_handles: Arc<Mutex<Vec<Table>>>,
) -> Result<(), LuaError> {
    let globals = lua.globals();

    let orig_date: Option<Function> = match globals.raw_get::<Value>("os")? {
        Value::Table(orig_os) => match orig_os.raw_get::<Value>("date")? {
            Value::Function(f) => Some(f),
            _ => None,
        },
        _ => None,
    };
    let start = Instant::now();
    let safe_os_backing = lua.create_table()?;
    safe_os_backing.raw_set(
        "clock",
        lua.create_function(move |_, ()| Ok(start.elapsed().as_secs_f64()))?,
    )?;
    safe_os_backing.raw_set(
        "time",
        lua.create_function(|_, ()| {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as f64)
                .unwrap_or(0.0);
            Ok(secs)
        })?,
    )?;
    safe_os_backing.raw_set(
        "difftime",
        lua.create_function(|_, (t2, t1): (f64, f64)| Ok(t2 - t1))?,
    )?;
    if let Some(date_fn) = orig_date {
        safe_os_backing.raw_set(
            "date",
            lua.create_function(
                move |lua, (fmt, ts): (Option<String>, Option<f64>)| -> mlua::Result<Value> {
                    if let Some(ref f) = fmt {
                        if !is_safe_os_date_format(f) {
                            return Err(mlua::Error::RuntimeError(
                                "unsupported os.date format directive".to_string(),
                            ));
                        }
                    }
                    let mut args = MultiValue::new();
                    if let Some(f) = fmt {
                        args.push_back(Value::String(lua.create_string(&f)?));
                        if let Some(t) = ts {
                            if t.is_finite() {
                                args.push_back(Value::Number(t));
                            }
                        }
                    }
                    date_fn.call::<Value>(args)
                },
            )?,
        )?;
    }
    let safe_os = lua.create_table()?;
    let os_mt = lua.create_table()?;
    os_mt.raw_set("__index", safe_os_backing)?;
    os_mt.raw_set(
        "__newindex",
        lua.create_function(|_, _args: MultiValue| -> mlua::Result<()> {
            Err(mlua::Error::RuntimeError(
                "os library table is read-only".to_string(),
            ))
        })?,
    )?;
    os_mt.raw_set("__metatable", false)?;
    safe_os.set_metatable(Some(os_mt));
    globals.raw_set("os", safe_os.clone())?;

    globals.raw_set("io", Value::Nil)?;
    globals.raw_set("dofile", Value::Nil)?;
    {
        let bv = base_vfs;
        globals.raw_set(
            "loadfile",
            lua.create_function(
                move |lua, path: Option<String>| -> mlua::Result<(Value, Value)> {
                    let Some(raw) = path else {
                        return Ok((
                            Value::Nil,
                            Value::String(lua.create_string("loadfile requires a VFS path")?),
                        ));
                    };
                    if raw.contains('\0') || raw.contains("..") {
                        return Ok((
                            Value::Nil,
                            Value::String(lua.create_string("loadfile path denied")?),
                        ));
                    }
                    let canonical = crate::normalize_script_path(&raw);
                    let bytes = match bv.read_script_bytes(&canonical) {
                        Ok(b) => b,
                        Err(e) => {
                            return Ok((
                                Value::Nil,
                                Value::String(lua.create_string(e.to_string())?),
                            ));
                        }
                    };
                    let clean = strip_utf8_bom_bytes(&bytes);
                    match load_lua_bytes_with_upval_compat(lua, clean, &format!("@{canonical}")) {
                        Ok(func) => Ok((Value::Function(func), Value::Nil)),
                        Err(e) => Ok((
                            Value::Nil,
                            Value::String(lua.create_string(e.to_string())?),
                        )),
                    }
                },
            )?,
        )?;
    }
    if let Value::Table(package) = globals.raw_get::<Value>("package")? {
        package.raw_set("loadlib", Value::Nil)?;
        package.raw_set("searchpath", Value::Nil)?;
        package.raw_set("cpath", "")?;
        if let Value::Table(loaded) = package.raw_get::<Value>("loaded")? {
            loaded.raw_set("os", safe_os)?;
            loaded.raw_set("io", Value::Nil)?;
        }
    }

    // `load` and `loadstring`: enforce `ChunkMode::Text` + reject `\x1b` + Lua 5.1 safe env.
    globals.raw_set(
        "loadstring",
        lua.create_function(
            |lua, (src, chunk_name): (mlua::String, Option<String>)| -> mlua::Result<(Value, Value)> {
                let bytes = src.as_bytes();
                if bytes.first() == Some(&0x1b) {
                    return Ok((
                        Value::Nil,
                        Value::String(lua.create_string("binary bytecode is prohibited")?),
                    ));
                }
                let name = chunk_name.unwrap_or_else(|| "=(loadstring)".to_string());
                match lua
                    .load(&*bytes)
                    .set_name(&name)
                    .set_mode(ChunkMode::Text)
                    .into_function()
                {
                    Ok(f) => Ok((Value::Function(f), Value::Nil)),
                    Err(e) => Ok((Value::Nil, Value::String(lua.create_string(e.to_string())?))),
                }
            },
        )?,
    )?;
    globals.raw_set(
        "load",
        lua.create_function(
            |lua,
             (chunk, chunk_name, mode, env): (
                Value,
                Option<String>,
                Option<String>,
                Option<Table>,
            )|
             -> mlua::Result<(Value, Value)> {
                if let Some(ref m) = mode {
                    if m.contains('b') {
                        return Ok((
                            Value::Nil,
                            Value::String(lua.create_string("binary bytecode mode is prohibited")?),
                        ));
                    }
                }
                let buf: Vec<u8> = match chunk {
                    Value::String(ref s) => {
                        let b = s.as_bytes();
                        if b.first() == Some(&0x1b) {
                            return Ok((
                                Value::Nil,
                                Value::String(lua.create_string("binary bytecode is prohibited")?),
                            ));
                        }
                        if b.len() > MAX_MOD_SCRIPT_BYTES {
                            return Ok((
                                Value::Nil,
                                Value::String(lua.create_string("load() chunk exceeded size limit")?),
                            ));
                        }
                        b.to_vec()
                    }
                    Value::Function(reader) => {
                        let mut acc = Vec::new();
                        loop {
                            let part: Value = reader.call(())?;
                            match part {
                                Value::Nil => break,
                                Value::String(s) => {
                                    let b = s.as_bytes();
                                    if acc.is_empty() && b.first() == Some(&0x1b) {
                                        return Ok((
                                            Value::Nil,
                                            Value::String(lua.create_string(
                                                "binary bytecode is prohibited",
                                            )?),
                                        ));
                                    }
                                    if acc.len() + b.len() > MAX_MOD_SCRIPT_BYTES {
                                        return Ok((
                                            Value::Nil,
                                            Value::String(lua.create_string(
                                                "load() chunk exceeded size limit",
                                            )?),
                                        ));
                                    }
                                    acc.extend_from_slice(&b);
                                }
                                _ => break,
                            }
                        }
                        acc
                    }
                    _ => {
                        return Ok((
                            Value::Nil,
                            Value::String(lua.create_string("load() requires string or reader function")?),
                        ));
                    }
                };
                let name = chunk_name.unwrap_or_else(|| "=(load)".to_string());
                let mut builder = lua.load(&buf).set_name(&name).set_mode(ChunkMode::Text);
                if let Some(e) = env {
                    builder = builder.set_environment(e);
                }
                match builder.into_function() {
                    Ok(f) => Ok((Value::Function(f), Value::Nil)),
                    Err(e) => Ok((Value::Nil, Value::String(lua.create_string(e.to_string())?))),
                }
            },
        )?,
    )?;

    if let Value::Table(the_sim) = globals.raw_get::<Value>("TheSim")? {
        the_sim.raw_set(
            "GetGameID",
            lua.create_function(|_, _self: Value| Ok("DST"))?,
        )?;
        // Cap mod-accessible persistent string writes at 4 MiB.
        if let Value::Function(orig_sps) = the_sim.raw_get::<Value>("SetPersistentString")? {
            let orig = orig_sps.clone();
            the_sim.raw_set(
                "SetPersistentString",
                lua.create_function(move |_, args: MultiValue| -> mlua::Result<Value> {
                    if let Some(Value::String(data)) = args.get(2) {
                        if data.as_bytes().len() > MAX_MOD_PERSISTENT_STRING_BYTES {
                            return Err(mlua::Error::RuntimeError(format!(
                                "SetPersistentString exceeds {MAX_MOD_PERSISTENT_STRING_BYTES} byte cap"
                            )));
                        }
                    }
                    orig.call::<Value>(args)
                })?,
            )?;
        }
    }

    if allow_client_only_in_headless {
        if let Value::Table(the_net) = globals.raw_get::<Value>("TheNet")? {
            the_net.raw_set(
                "IsDedicated",
                lua.create_function(|_, _self: Value| Ok(false))?,
            )?;
            the_net.raw_set(
                "GetServerIsDedicated",
                lua.create_function(|_, _self: Value| Ok(false))?,
            )?;
            the_net.raw_set(
                "GetIsServer",
                lua.create_function(|_, _self: Value| Ok(true))?,
            )?;
            the_net.raw_set(
                "GetIsServerAdmin",
                lua.create_function(|_, _self: Value| Ok(true))?,
            )?;
            the_net.raw_set(
                "GetIsMasterSimulation",
                lua.create_function(|_, _self: Value| Ok(true))?,
            )?;
        }
    }

    if matches!(globals.raw_get::<Value>("TheFrontEnd")?, Value::Nil) {
        let fe = lua.create_table()?;
        fe.raw_set(
            "GetHUDScale",
            lua.create_function(|_, _self: Value| Ok(1.0_f64))?,
        )?;
        fe.raw_set(
            "GetActiveScreen",
            lua.create_function(|_, _self: Value| Ok(Value::Nil))?,
        )?;
        fe.raw_set(
            "GetScreenStackSize",
            lua.create_function(|_, _self: Value| Ok(0i64))?,
        )?;
        fe.raw_set(
            "PushScreen",
            lua.create_function(|_, _args: MultiValue| Ok(()))?,
        )?;
        fe.raw_set(
            "PopScreen",
            lua.create_function(|_, _args: MultiValue| Ok(()))?,
        )?;
        globals.raw_set("TheFrontEnd", fe)?;
    }

    let existing_input = globals.raw_get::<Value>("TheInput")?;
    let the_input = match existing_input {
        Value::Table(t) => t,
        _ => {
            let t = lua.create_table()?;
            t.raw_set(
                "IsKeyDown",
                lua.create_function(|_, _args: MultiValue| Ok(false))?,
            )?;
            t.raw_set(
                "IsControlPressed",
                lua.create_function(|_, _args: MultiValue| Ok(false))?,
            )?;
            t.raw_set(
                "ControllerAttached",
                lua.create_function(|_, _self: Value| Ok(false))?,
            )?;
            t.raw_set(
                "GetWorldPosition",
                lua.create_function(|lua, _self: Value| {
                    let pt = lua.create_table()?;
                    pt.raw_set("x", 0.0_f64)?;
                    pt.raw_set("y", 0.0_f64)?;
                    pt.raw_set("z", 0.0_f64)?;
                    Ok(pt)
                })?,
            )?;
            t.raw_set(
                "GetWorldEntityUnderMouse",
                lua.create_function(|_, _self: Value| Ok(Value::Nil))?,
            )?;
            t.raw_set(
                "GetHUDEntityUnderMouse",
                lua.create_function(|_, _self: Value| Ok(Value::Nil))?,
            )?;
            globals.raw_set("TheInput", t.clone())?;
            t
        }
    };
    for method in [
        "AddKeyUpHandler",
        "AddKeyDownHandler",
        "AddKeyHandler",
        "AddControlHandler",
        "AddGeneralControlHandler",
    ] {
        let orig = the_input.raw_get::<Value>(method)?;
        let ar = Arc::clone(&active_report);
        let ih = Arc::clone(&active_input_handles);
        the_input.raw_set(
            method,
            lua.create_function(move |lua, args: MultiValue| -> mlua::Result<Value> {
                if let Ok(guard) = ar.lock() {
                    if let Some(ref rep) = *guard {
                        if let Ok(mut r) = rep.lock() {
                            r.key_handlers_added += 1;
                        }
                    }
                }
                let res = if let Value::Function(ref f) = orig {
                    f.call::<Value>(args)?
                } else {
                    let h = lua.create_table()?;
                    h.raw_set("Remove", lua.create_function(|_, _s: Value| Ok(()))?)?;
                    Value::Table(h)
                };
                if let Value::Table(ref handle_tbl) = res {
                    if let Ok(mut list) = ih.lock() {
                        list.push(handle_tbl.clone());
                    }
                }
                Ok(res)
            })?,
        )?;
    }

    Ok(())
}

/// Centralized config lookup shared by `GetModConfigData` and `KnownModIndex:GetModConfigurationOption`.
fn lookup_mod_config_value(
    lua: &Lua,
    opts_tbl: Option<&Table>,
    overrides: Option<&ModConfigOverride>,
    optname: &str,
    want_local: bool,
) -> mlua::Result<Value> {
    if let Some(ov) = overrides {
        if let Some(val) = ov.get(optname) {
            return val.to_lua(lua);
        }
    }
    if let Some(opts) = opts_tbl {
        for pair in opts.pairs::<Value, Value>() {
            if let Ok((_, Value::Table(opt))) = pair {
                if let Ok(name) = opt.raw_get::<String>("name") {
                    if name == optname {
                        if want_local {
                            let sc: Value = opt.raw_get("saved_client")?;
                            if !matches!(sc, Value::Nil) {
                                return Ok(sc);
                            }
                        } else {
                            let ss: Value = opt.raw_get("saved_server")?;
                            if !matches!(ss, Value::Nil) {
                                return Ok(ss);
                            }
                        }
                        let saved: Value = opt.raw_get("saved")?;
                        if !matches!(saved, Value::Nil) {
                            return Ok(saved);
                        }
                        return opt.raw_get("default");
                    }
                }
            }
        }
    }
    Ok(Value::Nil)
}

fn install_shared_kmi_config_getter(
    lua: &Lua,
    overrides: Arc<HashMap<String, ModConfigOverride>>,
) -> Result<(), LuaError> {
    let kmi: Table = lua.globals().get("KnownModIndex")?;
    let kmi_ref = kmi.clone();
    kmi.raw_set(
        "GetModConfigurationOption",
        lua.create_function(
            move |lua,
                  (_self, modname, optname, get_local): (
                Value,
                String,
                String,
                Option<bool>,
            )|
                  -> mlua::Result<Value> {
                let norm_id = modname.strip_prefix("workshop-").unwrap_or(&modname);
                let ov = overrides.get(norm_id);
                let opts_opt = match kmi_ref.raw_get::<Value>("savedata")? {
                    Value::Table(sd) => match sd.raw_get::<Value>("known_mods")? {
                        Value::Table(km) => match km.raw_get::<Value>(modname.as_str())? {
                            Value::Table(entry) => match entry.raw_get::<Value>("modinfo")? {
                                Value::Table(info) => {
                                    match info.raw_get::<Value>("configuration_options")? {
                                        Value::Table(opts) => Some(opts),
                                        _ => None,
                                    }
                                }
                                _ => None,
                            },
                            _ => None,
                        },
                        _ => None,
                    },
                    _ => None,
                };
                lookup_mod_config_value(
                    lua,
                    opts_opt.as_ref(),
                    ov,
                    &optname,
                    get_local.unwrap_or(false),
                )
            },
        )?,
    )?;
    Ok(())
}

fn ensure_mod_index_and_manager(lua: &Lua) -> Result<(), LuaError> {
    lua.load(
        r#"
        if rawget(_G, "KnownModIndex") == nil then
            local kmi = {
                savedata = { known_mods = {} },
                modsettings = {
                    forceenable = {},
                    initdebugprint = false,
                    moderror = false,
                    localmodwarning = false,
                    disablemods = false,
                },
            }
            function kmi:GetModInfo(modname)
                local entry = self.savedata.known_mods[modname]
                return (entry and entry.modinfo) or {}
            end
            function kmi:IsModEnabled(modname)
                local entry = self.savedata.known_mods[modname]
                return entry ~= nil and entry.enabled == true
            end
            function kmi:IsModTempEnabled(modname) return false end
            function kmi:IsModForceEnabled(modname) return false end
            function kmi:IsModEnabledAny(modname) return self:IsModEnabled(modname) end
            function kmi:IsModCompatibleWithMode(modname) return true end
            function kmi:GetModActualName(fancyname)
                for k, v in pairs(self.savedata.known_mods) do
                    if v.modinfo and v.modinfo.name == fancyname then return k end
                end
                return nil
            end
            function kmi:GetModFancyName(modname)
                local entry = self.savedata.known_mods[modname]
                return (entry and entry.modinfo and entry.modinfo.name) or modname
            end
            function kmi:GetModsToLoad()
                local out = {}
                for k, v in pairs(self.savedata.known_mods) do
                    if v.enabled then table.insert(out, k) end
                end
                return out
            end
            function kmi:GetEnabledMods() return self:GetModsToLoad() end
            function kmi:GetModConfigurationOptions_Internal(modname)
                local info = self:GetModInfo(modname)
                return info.configuration_options
            end
            rawset(_G, "KnownModIndex", kmi)
        else
            if KnownModIndex.savedata == nil then KnownModIndex.savedata = {} end
            if KnownModIndex.savedata.known_mods == nil then KnownModIndex.savedata.known_mods = {} end
            if KnownModIndex.modsettings == nil then KnownModIndex.modsettings = {} end
            if KnownModIndex.modsettings.forceenable == nil then KnownModIndex.modsettings.forceenable = {} end
            if KnownModIndex.modsettings.initdebugprint == nil then KnownModIndex.modsettings.initdebugprint = false end
            if KnownModIndex.modsettings.moderror == nil then KnownModIndex.modsettings.moderror = false end
            if KnownModIndex.modsettings.localmodwarning == nil then KnownModIndex.modsettings.localmodwarning = false end
            if KnownModIndex.modsettings.disablemods == nil then KnownModIndex.modsettings.disablemods = false end
            if KnownModIndex.GetEnabledMods == nil then
                function KnownModIndex:GetEnabledMods() return self:GetModsToLoad() end
            end
        end

        if rawget(_G, "ModManager") == nil then
            local mm = {
                mods = {},
                modnames = {},
                enabledmods = {},
                failedmods = {},
                loadedprefabs = {},
                worldgen = false,
            }
            function mm:GetMod(modname)
                for _, mod in ipairs(self.mods) do
                    if mod.modname == modname then return mod end
                end
                return nil
            end
            function mm:GetEnabledModNames() return self.enabledmods end
            function mm:GetEnabledServerModNames()
                local out = {}
                for _, mn in ipairs(self.enabledmods) do
                    local info = KnownModIndex:GetModInfo(mn)
                    if not info.client_only_mod then table.insert(out, mn) end
                end
                return out
            end
            function mm:GetPostInitFns(ftype, id)
                local ret = {}
                for _, mn in ipairs(self.enabledmods) do
                    local mod = self:GetMod(mn)
                    if mod and mod.postinitfns and mod.postinitfns[ftype] then
                        local fns = id and mod.postinitfns[ftype][id] or mod.postinitfns[ftype]
                        if fns ~= nil then
                            for _, fn in ipairs(fns) do table.insert(ret, fn) end
                        end
                    end
                end
                return ret
            end
            function mm:GetPostInitData(ftype, id)
                local ret = {}
                for _, mn in ipairs(self.enabledmods) do
                    local mod = self:GetMod(mn)
                    if mod and mod.postinitdata and mod.postinitdata[ftype] then
                        local data = id and mod.postinitdata[ftype][id] or mod.postinitdata[ftype]
                        if data ~= nil then table.insert(ret, data) end
                    end
                end
                return ret
            end
            function mm:SimPostInit(wilson)
                for _, mn in ipairs(self.enabledmods) do
                    local mod = self:GetMod(mn)
                    if mod and mod.postinitfns and mod.postinitfns.SimPostInit then
                        for _, fn in ipairs(mod.postinitfns.SimPostInit) do fn(wilson) end
                    end
                end
            end
            function mm:RegisterPrefabs() end
            function mm:SetPostEnv()
                for _, mn in ipairs(self.enabledmods) do
                    local mod = self:GetMod(mn)
                    if mod and mod.postinitfns and mod.postinitfns.GamePostInit then
                        for _, fn in ipairs(mod.postinitfns.GamePostInit) do fn() end
                    end
                end
            end
            rawset(_G, "ModManager", mm)
        else
            if ModManager.mods == nil then ModManager.mods = {} end
            if ModManager.modnames == nil then ModManager.modnames = {} end
            if ModManager.enabledmods == nil then ModManager.enabledmods = {} end
            if ModManager.failedmods == nil then ModManager.failedmods = {} end
        end

        if rawget(_G, "ModInfoname") == nil then
            function ModInfoname(name)
                local info = KnownModIndex:GetModInfo(name)
                if info and info.name then return info.name end
                return tostring(name)
            end
        end
        "#,
    )
    .exec()?;
    Ok(())
}

fn populate_known_mod_index(
    lua: &Lua,
    entries: &[(WorkshopModInfo, Table, Table, Arc<Mutex<ModLoadReport>>, bool)],
    config_overrides: &HashMap<String, ModConfigOverride>,
) -> Result<(), LuaError> {
    let kmi: Table = lua.globals().get("KnownModIndex")?;
    let savedata: Table = kmi.get("savedata")?;
    let known_mods: Table = savedata.get("known_mods")?;

    let order_tbl = lua.create_table()?;
    let mut order_idx = 1i64;
    for (m, modinfo_tbl, _env, _rep, succeeded) in entries {
        let mod_name = canonical_mod_name(&m.workshop_id);
        if let Some(ov) = config_overrides.get(&m.workshop_id) {
            if let Ok(Value::Table(opts)) = modinfo_tbl.raw_get::<Value>("configuration_options") {
                for pair in opts.pairs::<Value, Value>() {
                    if let Ok((_, Value::Table(opt_tbl))) = pair {
                        if let Ok(opt_name) = opt_tbl.raw_get::<String>("name") {
                            if let Some(val) = ov.get(&opt_name) {
                                opt_tbl.raw_set("saved", val.to_lua(lua)?)?;
                            }
                        }
                    }
                }
            }
        }
        let entry = lua.create_table()?;
        entry.raw_set("enabled", *succeeded)?;
        entry.raw_set("disabled_bad", !*succeeded)?;
        entry.raw_set("disabled_incompatible_with_mode", false)?;
        entry.raw_set("temp_enabled", false)?;
        entry.raw_set("temp_disabled", false)?;
        entry.raw_set("modinfo", modinfo_tbl.clone())?;
        known_mods.raw_set(mod_name.clone(), entry)?;
        if *succeeded {
            order_tbl.raw_set(order_idx, mod_name)?;
            order_idx += 1;
        }
    }

    let ord_copy = order_tbl.clone();
    kmi.raw_set(
        "GetModsToLoad",
        lua.create_function(move |lua, _args: MultiValue| {
            let out = lua.create_table()?;
            for (i, v) in ord_copy.sequence_values::<String>().enumerate() {
                out.raw_set((i + 1) as i64, v?)?;
            }
            Ok(out)
        })?,
    )?;
    kmi.raw_set(
        "GetEnabledMods",
        lua.create_function(move |lua, _args: MultiValue| {
            let out = lua.create_table()?;
            for (i, v) in order_tbl.sequence_values::<String>().enumerate() {
                out.raw_set((i + 1) as i64, v?)?;
            }
            Ok(out)
        })?,
    )?;
    Ok(())
}

fn install_mod_name_queries(lua: &Lua, mod_names: &[String]) -> Result<(), LuaError> {
    let globals = lua.globals();
    let names_vec = mod_names.to_vec();
    if let Value::Table(the_sim) = globals.raw_get::<Value>("TheSim")? {
        let nv = names_vec.clone();
        the_sim.raw_set(
            "GetModDirectoryNames",
            lua.create_function(move |lua, _self: Value| {
                let tbl = lua.create_table()?;
                for (i, n) in nv.iter().enumerate() {
                    tbl.raw_set((i + 1) as i64, n.as_str())?;
                }
                Ok(tbl)
            })?,
        )?;
        the_sim.raw_set(
            "ShouldWarnModsLoaded",
            lua.create_function(|_, _self: Value| Ok(false))?,
        )?;
    }
    if let Value::Table(the_net) = globals.raw_get::<Value>("TheNet")? {
        let nv = names_vec;
        the_net.raw_set(
            "GetServerModNames",
            lua.create_function(move |lua, _self: Value| {
                let tbl = lua.create_table()?;
                for (i, n) in nv.iter().enumerate() {
                    tbl.raw_set((i + 1) as i64, n.as_str())?;
                }
                Ok(tbl)
            })?,
        )?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn create_mod_environment(
    lua: &Lua,
    vfs: Arc<VirtualFs>,
    mod_name: &str,
    modinfo_tbl: &Table,
    cfg_override: Option<ModConfigOverride>,
    rep: Arc<Mutex<ModLoadReport>>,
    active_mod_slot: Arc<Mutex<Option<String>>>,
    active_added_actions: Arc<Mutex<Vec<(String, Value)>>>,
    budget: Arc<VmBudget>,
    max_ops: u32,
    callback_max_ops: u32,
) -> Result<Table, LuaError> {
    let g = lua.globals();
    let env = lua.create_table()?;
    let modroot = format!("mods/{mod_name}/");

    for key in [
        "pairs",
        "ipairs",
        "next",
        "print",
        "math",
        "table",
        "type",
        "string",
        "tostring",
        "tonumber",
        "select",
        "unpack",
        "error",
        "assert",
        "require",
        "Class",
        "Asset",
        "Prefab",
        "TUNING",
        "STRINGS",
        "LEVELCATEGORY",
        "GROUND",
        "WORLD_TILES",
        "LOCKS",
        "KEYS",
        "LEVELTYPE",
        "ACTIONS",
        "TECH",
        "EQUIPSLOTS",
        "CHARACTERLIST",
    ] {
        let v: Value = g.raw_get(key)?;
        if !matches!(v, Value::Nil) {
            env.raw_set(key, v)?;
        }
    }

    // Non-bypassable sticky cancellation wrappers around `pcall`/`xpcall` inside mod env.
    if let Value::Function(orig_pcall) = g.raw_get::<Value>("pcall")? {
        let b1 = Arc::clone(&budget);
        env.raw_set(
            "pcall",
            lua.create_function(move |_, args: MultiValue| -> mlua::Result<MultiValue> {
                if b1.is_cancelled() {
                    return Err(mlua::Error::RuntimeError(
                        "mod instruction budget exceeded".to_string(),
                    ));
                }
                let res = orig_pcall.call::<MultiValue>(args)?;
                if b1.is_cancelled() {
                    return Err(mlua::Error::RuntimeError(
                        "mod instruction budget exceeded".to_string(),
                    ));
                }
                Ok(res)
            })?,
        )?;
    }
    if let Value::Function(orig_xpcall) = g.raw_get::<Value>("xpcall")? {
        let b2 = Arc::clone(&budget);
        env.raw_set(
            "xpcall",
            lua.create_function(move |_, args: MultiValue| -> mlua::Result<MultiValue> {
                if b2.is_cancelled() {
                    return Err(mlua::Error::RuntimeError(
                        "mod instruction budget exceeded".to_string(),
                    ));
                }
                let res = orig_xpcall.call::<MultiValue>(args)?;
                if b2.is_cancelled() {
                    return Err(mlua::Error::RuntimeError(
                        "mod instruction budget exceeded".to_string(),
                    ));
                }
                Ok(res)
            })?,
        )?;
    }

    env.raw_set("GLOBAL", g.clone())?;
    env.raw_set("modname", mod_name)?;
    env.raw_set("MODROOT", modroot.as_str())?;
    env.raw_set("modinfo", modinfo_tbl.clone())?;
    env.raw_set("env", env.clone())?;
    env.raw_set("Assets", lua.create_table()?)?;
    env.raw_set("PrefabFiles", lua.create_table()?)?;
    env.raw_set("postinitfns", lua.create_table()?)?;
    env.raw_set("postinitdata", lua.create_table()?)?;

    // Reentrant `modimport(modulename)` sharing the parent `VmBudget` (never clears outer hook!).
    {
        let v = Arc::clone(&vfs);
        let mn = mod_name.to_string();
        let env_ref = env.clone();
        let active = Arc::clone(&active_mod_slot);
        let b = Arc::clone(&budget);
        env.raw_set(
            "modimport",
            lua.create_function(move |lua, mut modulename: String| -> mlua::Result<()> {
                if !modulename.to_ascii_lowercase().ends_with(".lua") {
                    modulename.push_str(".lua");
                }
                let bytes = match read_mod_script_bytes(&v, &mn, &modulename, MAX_MOD_SCRIPT_BYTES)
                {
                    Ok(b) => b,
                    Err(e) => {
                        return Err(mlua::Error::RuntimeError(format!(
                            "Error in modimport({modulename}) for {mn}: {e}"
                        )));
                    }
                };
                let _guard = ModNameGuard::enter(&active, mn.clone());
                run_chunk_in_mod_env_with_budget(
                    lua,
                    &bytes,
                    &format!("@mods/{mn}/{modulename}"),
                    &env_ref,
                    &b,
                    max_ops,
                )
                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))
            })?,
        )?;
    }

    let used_official_modutil: bool = lua
        .load(
            r#"
            local env = ...
            if package ~= nil and package.loaded ~= nil and type(package.loaded.modutil) == "table" then
                local mu = package.loaded.modutil
                if type(mu.InsertPostInitFunctions) == "function" then
                    mu.InsertPostInitFunctions(env, false, false)
                    return true
                end
            end
            return false
            "#,
        )
        .call(env.clone())?;

    if !used_official_modutil {
        install_fallback_modutil_env(lua, &env)?;
    }

    // Wrap fallback `AddAction` to record previous `ACTIONS[id]` for rollback on failure.
    if let Value::Function(orig_add_action) = env.raw_get::<Value>("AddAction")? {
        let rep_c = Arc::clone(&rep);
        let aa = Arc::clone(&active_added_actions);
        env.raw_set(
            "AddAction",
            lua.create_function(move |lua, args: MultiValue| -> mlua::Result<Value> {
                if let Ok(mut r) = rep_c.lock() {
                    r.actions_added += 1;
                }
                let action_id = match args.front() {
                    Some(Value::String(s)) => Some(s.to_str()?.to_string()),
                    Some(Value::Table(t)) => t.raw_get::<Option<String>>("id").ok().flatten(),
                    _ => None,
                };
                let prev = match (&action_id, lua.globals().raw_get::<Value>("ACTIONS")?) {
                    (Some(id), Value::Table(actions)) => {
                        Some((id.clone(), actions.raw_get::<Value>(id.as_str())?))
                    }
                    _ => None,
                };
                let ret = orig_add_action.call::<Value>(args)?;
                if let Some(pair) = prev {
                    if let Ok(mut list) = aa.lock() {
                        list.push(pair);
                    }
                }
                Ok(ret)
            })?,
        )?;
    }

    // Centralized `GetModConfigData` matching `KnownModIndex:GetModConfigurationOption`.
    {
        let info = modinfo_tbl.clone();
        let ov = cfg_override;
        env.raw_set(
            "GetModConfigData",
            lua.create_function(
                move |lua, (optname, get_local): (String, Option<bool>)| -> mlua::Result<Value> {
                    let opts_opt = match info.raw_get::<Value>("configuration_options")? {
                        Value::Table(t) => Some(t),
                        _ => None,
                    };
                    lookup_mod_config_value(
                        lua,
                        opts_opt.as_ref(),
                        ov.as_ref(),
                        &optname,
                        get_local.unwrap_or(false),
                    )
                },
            )?,
        )?;
    }

    // Wrap registration hooks with counters AND per-callback `pcall` + op budget + mod attribution.
    wrap_hook_with_budgeted_callback(lua, &env, "AddPrefabPostInit", mod_name, &rep, &budget, callback_max_ops, |r| r.prefab_postinits += 1)?;
    wrap_hook_with_budgeted_callback(lua, &env, "AddPrefabPostInitAny", mod_name, &rep, &budget, callback_max_ops, |r| r.prefab_postinits += 1)?;
    wrap_hook_with_budgeted_callback(lua, &env, "AddPlayerPostInit", mod_name, &rep, &budget, callback_max_ops, |r| r.player_postinits += 1)?;
    wrap_hook_with_budgeted_callback(lua, &env, "AddComponentPostInit", mod_name, &rep, &budget, callback_max_ops, |r| r.component_postinits += 1)?;
    wrap_hook_with_budgeted_callback(lua, &env, "AddClassPostConstruct", mod_name, &rep, &budget, callback_max_ops, |r| r.class_postconstructs += 1)?;
    wrap_hook_with_budgeted_callback(lua, &env, "AddGlobalClassPostConstruct", mod_name, &rep, &budget, callback_max_ops, |r| r.class_postconstructs += 1)?;
    wrap_hook_with_budgeted_callback(lua, &env, "AddSimPostInit", mod_name, &rep, &budget, callback_max_ops, |r| r.sim_postinits += 1)?;
    wrap_hook_with_budgeted_callback(lua, &env, "AddGamePostInit", mod_name, &rep, &budget, callback_max_ops, |r| r.game_postinits += 1)?;

    if matches!(env.raw_get::<Value>("LoadPrefabFile")?, Value::Nil) {
        let g_lpf: Value = g.raw_get("LoadPrefabFile")?;
        if matches!(g_lpf, Value::Function(_)) {
            env.raw_set("LoadPrefabFile", g_lpf)?;
        } else {
            env.raw_set(
                "LoadPrefabFile",
                lua.create_function(|lua, _args: MultiValue| lua.create_table())?,
            )?;
        }
    }

    Ok(env)
}

#[allow(clippy::too_many_arguments)]
fn wrap_hook_with_budgeted_callback<F>(
    lua: &Lua,
    env: &Table,
    fn_name: &str,
    mod_name: &str,
    rep: &Arc<Mutex<ModLoadReport>>,
    budget: &Arc<VmBudget>,
    callback_max_ops: u32,
    inc: F,
) -> Result<(), LuaError>
where
    F: Fn(&mut ModLoadReport) + Send + Sync + 'static,
{
    let orig: Value = env.raw_get(fn_name)?;
    let rep_c = Arc::clone(rep);
    let budget_c = Arc::clone(budget);
    let mod_label = mod_name.to_string();
    let hook_label = fn_name.to_string();

    let wrapped = lua.create_function(move |lua, mut args: MultiValue| -> mlua::Result<Value> {
        if let Ok(mut r) = rep_c.lock() {
            inc(&mut r);
        }
        // Wrap the trailing callback function so invocations are budgeted & isolated per mod.
        if let Some(last) = args.pop_back() {
            if let Value::Function(cb) = last {
                let rep_cb = Arc::clone(&rep_c);
                let b_cb = Arc::clone(&budget_c);
                let label = format!("{mod_label}:{hook_label}");
                let guarded_cb = lua.create_function(
                    move |lua, cb_args: MultiValue| -> mlua::Result<MultiValue> {
                        let _guard = match b_cb.enter(lua, callback_max_ops) {
                            Ok(g) => g,
                            Err(e) => {
                                if let Ok(mut r) = rep_cb.lock() {
                                    if r.callback_errors.len() < 32 {
                                        r.callback_errors.push(format!("{label}: {e}"));
                                    }
                                }
                                return Ok(MultiValue::new());
                            }
                        };
                        match cb.call::<MultiValue>(cb_args) {
                            Ok(vals) => Ok(vals),
                            Err(e) => {
                                if let Ok(mut r) = rep_cb.lock() {
                                    if r.callback_errors.len() < 32 {
                                        r.callback_errors.push(format!("{label}: {e}"));
                                    }
                                }
                                Ok(MultiValue::new())
                            }
                        }
                    },
                )?;
                args.push_back(Value::Function(guarded_cb));
            } else {
                args.push_back(last);
            }
        }
        if let Value::Function(ref f) = orig {
            f.call::<Value>(args)
        } else {
            Ok(Value::Nil)
        }
    })?;
    env.raw_set(fn_name, wrapped)?;
    Ok(())
}

fn install_fallback_modutil_env(lua: &Lua, env: &Table) -> Result<(), LuaError> {
    lua.load(
        r#"
        local env = ...
        local pif = env.postinitfns
        local pid = env.postinitdata
        local function ensure_list(tbl, key)
            if tbl[key] == nil then tbl[key] = {} end
            return tbl[key]
        end
        pif.GamePostInit = {}
        pif.SimPostInit = {}
        pif.PrefabPostInit = {}
        pif.PrefabPostInitAny = {}
        pif.ComponentPostInit = {}
        pif.StategraphPostInit = {}
        pif.StategraphActionHandler = {}
        pif.StategraphState = {}
        pif.StategraphEvent = {}
        pif.BrainPostInit = {}
        pif.ClassPostConstruct = {}
        pif.TaskPreInit = {}
        pif.LevelPreInit = {}
        pif.RoomPreInit = {}
        pif.MinimapAtlas = {}
        pif.ComponentAction = {}
        pid.Actions = {}
        pid.Recipes = {}
        pid.PrototyperDef = {}

        env.AddGamePostInit = function(fn) table.insert(pif.GamePostInit, fn) end
        env.AddSimPostInit = function(fn) table.insert(pif.SimPostInit, fn) end
        env.AddPrefabPostInitAny = function(fn) table.insert(pif.PrefabPostInitAny, fn) end
        env.AddPrefabPostInit = function(prefab, fn) table.insert(ensure_list(pif.PrefabPostInit, prefab), fn) end
        env.AddPlayerPostInit = function(fn)
            env.AddPrefabPostInitAny(function(inst)
                if inst and inst:HasTag("player") then fn(inst) end
            end)
        end
        env.AddComponentPostInit = function(comp, fn) table.insert(ensure_list(pif.ComponentPostInit, comp), fn) end
        env.AddClassPostConstruct = function(pkg, fn) table.insert(ensure_list(pif.ClassPostConstruct, pkg), fn) end
        env.AddGlobalClassPostConstruct = function(pkg, cls, fn) table.insert(ensure_list(pif.ClassPostConstruct, pkg .. "." .. cls), fn) end
        env.AddStategraphPostInit = function(sg, fn) table.insert(ensure_list(pif.StategraphPostInit, sg), fn) end
        env.AddStategraphActionHandler = function(sg, h) table.insert(ensure_list(pif.StategraphActionHandler, sg), h) end
        env.AddStategraphState = function(sg, s) table.insert(ensure_list(pif.StategraphState, sg), s) end
        env.AddStategraphEvent = function(sg, e) table.insert(ensure_list(pif.StategraphEvent, sg), e) end
        env.AddBrainPostInit = function(b, fn) table.insert(ensure_list(pif.BrainPostInit, b), fn) end
        env.AddAction = function(id, str, fn)
            local act = type(id) == "table" and id or { id = id, str = str, fn = fn }
            table.insert(pid.Actions, act)
            if ACTIONS and act.id then ACTIONS[act.id] = act end
            return act
        end
        env.AddComponentAction = function(atype, comp, fn) table.insert(ensure_list(pif.ComponentAction, atype .. ":" .. comp), fn) end
        env.AddRecipe = function(...) table.insert(pid.Recipes, {...}) end
        env.AddRecipe2 = function(name, ...) pid.Recipes[name] = {...} end
        env.AddPrototyperDef = function(prefab, data) pid.PrototyperDef[prefab] = data end
        env.AddMinimapAtlas = function(path) table.insert(pif.MinimapAtlas, path) end
        env.AddReplicableComponent = function(_) end
        env.AddModRPCHandler = function(_, _, _) end
        env.AddClientModRPCHandler = function(_, _, _) end
        env.AddShardModRPCHandler = function(_, _, _) end
        env.AddPopup = function(_) end
        env.AddUserCommand = function(_, _) end
        env.AddTaskPreInit = function(name, fn) table.insert(ensure_list(pif.TaskPreInit, name), fn) end
        env.AddLevelPreInit = function(name, fn) table.insert(ensure_list(pif.LevelPreInit, name), fn) end
        env.AddRoomPreInit = function(name, fn) table.insert(ensure_list(pif.RoomPreInit, name), fn) end
        env.RemapSoundEvent = function(_, _) end
        "#,
    )
    .call::<()>(env.clone())?;
    Ok(())
}

fn load_mod_lua_with_compat(
    lua: &Lua,
    src: &[u8],
    chunk_name: &str,
) -> mlua::Result<Function> {
    match load_lua_bytes_with_upval_compat(lua, src, chunk_name) {
        Ok(f) => Ok(f),
        Err(err) if err.to_string().contains("invalid escape sequence") => {
            let sanitized = sanitize_lua51_escapes_in_strings(src);
            load_lua_bytes_with_upval_compat(lua, &sanitized, chunk_name).or(Err(err))
        }
        Err(err) => Err(err),
    }
}

fn sanitize_lua51_escapes_in_strings(src: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(src.len());
    let mut i = 0usize;
    while i < src.len() {
        let b = src[i];
        if b == b'-' && src.get(i + 1) == Some(&b'-') {
            out.push(b);
            out.push(b'-');
            i += 2;
            if let Some(eqs) = match_mod_long_bracket(src, i) {
                let end = skip_mod_long_bracket(src, i, eqs);
                out.extend_from_slice(&src[i..end]);
                i = end;
            } else {
                while i < src.len() && src[i] != b'\n' {
                    out.push(src[i]);
                    i += 1;
                }
            }
            continue;
        }
        if let Some(eqs) = match_mod_long_bracket(src, i) {
            let end = skip_mod_long_bracket(src, i, eqs);
            out.extend_from_slice(&src[i..end]);
            i = end;
            continue;
        }
        if b == b'"' || b == b'\'' {
            let quote = b;
            out.push(quote);
            i += 1;
            while i < src.len() {
                let c = src[i];
                if c == b'\\' {
                    if let Some(&next) = src.get(i + 1) {
                        let valid = matches!(
                            next,
                            b'a' | b'b'
                                | b'f'
                                | b'n'
                                | b'r'
                                | b't'
                                | b'v'
                                | b'\\'
                                | b'"'
                                | b'\''
                                | b'\n'
                                | b'\r'
                                | b'0'..=b'9'
                                | b'x'
                                | b'z'
                        );
                        if valid {
                            out.push(b'\\');
                            out.push(next);
                        } else {
                            out.push(next);
                        }
                        i += 2;
                        continue;
                    }
                }
                out.push(c);
                i += 1;
                if c == quote {
                    break;
                }
            }
            continue;
        }
        out.push(b);
        i += 1;
    }
    out
}

fn match_mod_long_bracket(bytes: &[u8], pos: usize) -> Option<usize> {
    if bytes.get(pos) != Some(&b'[') {
        return None;
    }
    let mut j = pos + 1;
    while bytes.get(j) == Some(&b'=') {
        j += 1;
    }
    (bytes.get(j) == Some(&b'[')).then_some(j - pos - 1)
}

fn skip_mod_long_bracket(bytes: &[u8], pos: usize, eq_count: usize) -> usize {
    let mut i = pos + 2 + eq_count;
    while i < bytes.len() {
        if bytes[i] == b']' {
            let mut j = i + 1;
            let mut eqs = 0usize;
            while eqs < eq_count && bytes.get(j) == Some(&b'=') {
                eqs += 1;
                j += 1;
            }
            if eqs == eq_count && bytes.get(j) == Some(&b']') {
                return j + 1;
            }
        }
        i += 1;
    }
    bytes.len()
}

fn run_chunk_in_mod_env_with_budget(
    lua: &Lua,
    bytes: &[u8],
    chunk_name: &str,
    env: &Table,
    budget: &Arc<VmBudget>,
    max_ops: u32,
) -> Result<(), LuaError> {
    let clean = strip_utf8_bom_bytes(bytes);
    let func = load_mod_lua_with_compat(lua, clean, chunk_name)?;
    func.set_environment(env.clone())?;

    let _guard = budget.enter(lua, max_ops)?;
    let res = func.call::<()>(());
    drop(_guard);

    if budget.is_cancelled() {
        return Err(LuaError::Runtime(
            "mod instruction budget exceeded".to_string(),
        ));
    }
    res?;
    Ok(())
}

fn install_sandbox_catch_loops_compat(lua: &Lua) -> mlua::Result<()> {
    if !matches!(
        lua.globals()
            .raw_get::<Value>("RunInSandboxSafeCatchInfiniteLoops")?,
        Value::Function(_)
    ) {
        let f = lua.create_function(
            |lua,
             (code, error_handler, maxops): (mlua::String, Option<Function>, Option<i64>)|
             -> mlua::Result<(bool, Value)> {
                let bytes = code.as_bytes();
                if bytes.first() == Some(&0x1b) {
                    return Ok((
                        false,
                        Value::String(lua.create_string("binary bytecode prohibited")?),
                    ));
                }
                let empty_env = lua.create_table()?;
                let chunk = match lua
                    .load(&*bytes)
                    .set_name("=sandbox")
                    .set_mode(ChunkMode::Text)
                    .set_environment(empty_env)
                    .into_function()
                {
                    Ok(func) => func,
                    Err(err) => {
                        return Ok((false, Value::String(lua.create_string(err.to_string())?)));
                    }
                };
                let limit: u32 = maxops.unwrap_or(20_000).clamp(1, 10_000_000) as u32;
                let jit_tbl: Option<Table> = match lua.globals().raw_get::<Value>("jit")? {
                    Value::Table(t) => Some(t),
                    _ => None,
                };
                struct Guard<'a> {
                    lua: &'a Lua,
                    jit_tbl: Option<Table>,
                    jit_was_on: bool,
                }
                impl Drop for Guard<'_> {
                    fn drop(&mut self) {
                        self.lua.remove_hook();
                        if self.jit_was_on {
                            if let Some(ref jt) = self.jit_tbl {
                                if let Ok(Value::Function(on_fn)) = jt.raw_get::<Value>("on") {
                                    let _ = on_fn.call::<()>(());
                                }
                            }
                        }
                    }
                }
                let mut guard = Guard {
                    lua,
                    jit_tbl,
                    jit_was_on: false,
                };
                let jit_on = guard
                    .jit_tbl
                    .as_ref()
                    .and_then(|jt| jt.raw_get::<Value>("status").ok())
                    .and_then(|v| match v {
                        Value::Function(st) => st.call::<bool>(()).ok(),
                        _ => None,
                    })
                    .unwrap_or(false);
                if jit_on {
                    guard.jit_was_on = true;
                    if let Some(ref jt) = guard.jit_tbl {
                        if let Ok(Value::Function(off_fn)) = jt.raw_get::<Value>("off") {
                            let _ = off_fn.call::<()>(());
                        }
                    }
                }
                let exceeded = Arc::new(AtomicBool::new(false));
                let flag = Arc::clone(&exceeded);
                lua.set_hook(
                    mlua::HookTriggers::new().every_nth_instruction(limit),
                    move |_, _| {
                        flag.store(true, Ordering::SeqCst);
                        Err(mlua::Error::RuntimeError("infinite loop detected".to_string()))
                    },
                );
                let res = chunk.call::<Value>(());
                drop(guard);
                if exceeded.load(Ordering::SeqCst) {
                    let es = Value::String(lua.create_string("infinite loop detected")?);
                    let handled = if let Some(eh) = error_handler {
                        eh.call::<Value>(es)?
                    } else {
                        es
                    };
                    return Ok((false, handled));
                }
                match res {
                    Ok(v) => Ok((true, v)),
                    Err(err) => {
                        let es = Value::String(lua.create_string(err.to_string())?);
                        let handled = if let Some(eh) = error_handler {
                            eh.call::<Value>(es)?
                        } else {
                            es
                        };
                        Ok((false, handled))
                    }
                }
            },
        )?;
        lua.globals()
            .raw_set("RunInSandboxSafeCatchInfiniteLoops", f)?;
    }
    Ok(())
}

fn assemble_worldgen_save_lua_compat_inner(
    output: &crate::WorldGenOutput,
) -> Result<String, LuaError> {
    let sections = &output.raw_savedata_lua_sections;
    if !sections.contains_key("map") {
        return output.to_lua_save_string();
    }
    let mut out = String::from("local _s = {}\n_s[\"ents\"] = {}\n");
    let has_per_prefab_ents = sections.keys().any(|k| k.starts_with("ents/"));
    for (key, chunk) in sections {
        if let Some(prefab) = key.strip_prefix("ents/") {
            let pf_lit = format!("{prefab:?}");
            out.push_str(&format!(
                "_s[\"ents\"][{pf_lit}] = (function()\n{chunk}\nend)()\n"
            ));
        } else if key == "ents" && has_per_prefab_ents {
            continue;
        } else {
            let key_lit = format!("{key:?}");
            out.push_str(&format!("_s[{key_lit}] = (function()\n{chunk}\nend)()\n"));
        }
    }
    out.push_str("return _s\n");
    Ok(out)
}
