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
//!   routes strictly through read-only VFS (mod-aware for `LoadPrefabFile` / Workshop prefabs,
//!   text-only, traversal/`\0`/`\x1b` blocked), `load`/`loadstring` enforce `ChunkMode::Text`,
//!   and `TheSim:SetPersistentString` is capped at 4 MiB.
//! - Reentrant VM-wide instruction budgeting (`VmBudget`) shares remaining ops across nested
//!   `modimport` calls so inner exits never clear the outer hook or re-enable JIT early;
//!   `env.pcall` and `env.xpcall` immediately re-raise when the sticky `cancelled` flag is set.
//! - Registered mod callbacks (postinits & class postconstructs) are gated by per-mod
//!   `mod_active: Arc<AtomicBool>`, wrapped in `pcall` + instruction budget + originating-mod
//!   error attribution, and synced live into `WorkshopModRuntime::report()`.
//! - Failed mods immediately roll back `KnownModIndex`, `ModManager`, committed module set,
//!   `package.loaded` entries, class `_ctor` patches, `ACTIONS`/`ACTION_MOD_IDS`/
//!   `MOD_ACTIONS_BY_ACTION_CODE`/`STRINGS.ACTIONS`, staged `AddComponentAction` registrations
//!   (flushed only on commit), and `TheInput` handlers (using metatable-aware `.get(...)`).

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use mlua::{ChunkMode, Function, Lua, LuaOptions, MultiValue, ObjectLike, StdLib, Table, Value};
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
/// Bounded host VM heap cap while running official Forest worldgen + heavy Workshop modpacks.
pub const HOST_MOD_MEMORY_LIMIT_BYTES: usize = 1024 * 1024 * 1024;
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
    #[serde(default)]
    pub total_callback_errors: usize,
    #[serde(default)]
    pub errors_truncated: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModRuntimeReport {
    pub enabled_mod_names: Vec<String>,
    pub mods: Vec<ModLoadReport>,
    pub postinit_errors: Vec<String>,
    pub total_errors: usize,
    #[serde(default)]
    pub errors_truncated: bool,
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
        let cb_errs: usize = self
            .mods
            .iter()
            .map(|m| m.total_callback_errors.max(m.callback_errors.len()))
            .sum();
        self.total_errors = self.mods.iter().filter(|m| m.error.is_some()).count()
            + self.postinit_errors.len()
            + cb_errs;
        self.errors_truncated = self.mods.iter().any(|m| m.errors_truncated);
        let ok = |m: &&ModLoadReport| m.error.is_none();
        self.total_prefab_postinits = self.mods.iter().filter(ok).map(|m| m.prefab_postinits).sum();
        self.total_component_postinits =
            self.mods.iter().filter(ok).map(|m| m.component_postinits).sum();
        self.total_class_postconstructs = self
            .mods
            .iter()
            .filter(ok)
            .map(|m| m.class_postconstructs)
            .sum();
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

    fn is_active_and_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
            && self.inner.lock().map(|st| st.depth > 0).unwrap_or(false)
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
                    let mut g = b.inner.lock().map_err(|_| {
                        mlua::Error::RuntimeError("vm budget mutex poisoned".to_string())
                    })?;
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

struct CtorPatchRecord {
    classdef: Table,
    wrapped_ctor: Function,
    prior_ctor: Value,
}

struct ActionDeltaEntry {
    id: String,
    owner: String,
    prev_action: Value,
    prev_action_clone: Value,
    written_action: Value,
    prev_str: Option<Value>,
    prev_str_clone: Option<Value>,
    written_str: Option<Value>,
    target_tbl: Option<Table>,
    target_tbl_snapshot: Option<Table>,
}

#[derive(Default)]
struct ActionKeyDeltaLedger {
    by_key: HashMap<String, Vec<ActionDeltaEntry>>,
}

impl ActionKeyDeltaLedger {
    fn push(&mut self, entry: ActionDeltaEntry) {
        self.by_key.entry(entry.id.clone()).or_default().push(entry);
    }

    fn remove_owner_without_restore(&mut self, owner: &str) {
        self.by_key.retain(|_, stack| {
            let mut i = 0;
            while i < stack.len() {
                if stack[i].owner == owner {
                    let removed = stack.remove(i);
                    if i < stack.len() {
                        stack[i].prev_action = removed.prev_action;
                        stack[i].prev_action_clone = removed.prev_action_clone;
                        stack[i].prev_str = removed.prev_str;
                        stack[i].prev_str_clone = removed.prev_str_clone;
                        if stack[i].target_tbl == removed.target_tbl
                            && removed.target_tbl_snapshot.is_some()
                        {
                            stack[i].target_tbl_snapshot = removed.target_tbl_snapshot;
                        }
                    }
                } else {
                    i += 1;
                }
            }
            !stack.is_empty()
        });
    }

    fn rollback_owner(&mut self, lua: &Lua, owner: &str) {
        let actions = lua.globals().raw_get::<Value>("ACTIONS").ok();
        let str_actions = lua
            .globals()
            .raw_get::<Value>("STRINGS")
            .ok()
            .and_then(|v| match v {
                Value::Table(s) => s.raw_get::<Value>("ACTIONS").ok(),
                _ => None,
            });
        let keys: Vec<String> = self
            .by_key
            .iter()
            .filter_map(|(k, stack)| stack.iter().any(|e| e.owner == owner).then(|| k.clone()))
            .collect();
        for key in keys {
            let Some(stack) = self.by_key.get_mut(&key) else {
                continue;
            };
            let mut idx = stack.len();
            while idx > 0 {
                idx -= 1;
                if stack[idx].owner != owner {
                    continue;
                }
                let is_top = idx + 1 == stack.len();
                let removed = stack.remove(idx);
                if is_top {
                    if let Some(Value::Table(ref tbl)) = actions {
                        let cur = tbl.raw_get::<Value>(key.as_str()).unwrap_or(Value::Nil);
                        if cur == removed.written_action {
                            if let (Some(ref target), Some(ref snap)) =
                                (&removed.target_tbl, &removed.target_tbl_snapshot)
                            {
                                restore_table_from_snapshot(target, snap);
                            }
                            let _ = tbl.raw_set(key.as_str(), removed.prev_action);
                        }
                    }
                    if let (Some(Value::Table(ref stbl)), Some(prev_s), Some(written_s)) =
                        (&str_actions, removed.prev_str, removed.written_str)
                    {
                        let cur_s = stbl.raw_get::<Value>(key.as_str()).unwrap_or(Value::Nil);
                        if cur_s == written_s {
                            let _ = stbl.raw_set(key.as_str(), prev_s);
                        }
                    }
                } else {
                    // Splice removed owner's baseline underneath the surviving later entry so
                    // if that later mod also fails, this dead mod's action is never resurrected.
                    stack[idx].prev_action = removed.prev_action;
                    stack[idx].prev_action_clone = removed.prev_action_clone;
                    stack[idx].prev_str = removed.prev_str;
                    stack[idx].prev_str_clone = removed.prev_str_clone;
                    if stack[idx].target_tbl == removed.target_tbl
                        && removed.target_tbl_snapshot.is_some()
                    {
                        stack[idx].target_tbl_snapshot = removed.target_tbl_snapshot;
                    }
                }
            }
            if stack.is_empty() {
                self.by_key.remove(&key);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModuleSource {
    BaseVfs,
    ModPrivate,
}

#[derive(Default)]
struct ModuleProvenanceLedger {
    loaded_sources: HashMap<String, (Option<String>, ModuleSource)>,
    initialized_base_vfs: HashSet<String>,
    consumers: HashMap<String, HashSet<String>>,
}

impl ModuleProvenanceLedger {
    fn record_load(&mut self, module: &str, owner: Option<String>, source: ModuleSource) {
        self.loaded_sources
            .insert(module.to_string(), (owner, source));
    }

    fn mark_initialized(&mut self, module: &str) {
        if let Some((_, ModuleSource::BaseVfs)) = self.loaded_sources.get(module) {
            self.initialized_base_vfs.insert(module.to_string());
        }
    }

    fn mark_consumer(&mut self, module: &str, consumer: &str) {
        self.consumers
            .entry(module.to_string())
            .or_default()
            .insert(consumer.to_string());
    }

    fn should_evict(
        &self,
        module: &str,
        cur_val: &Value,
        failing_owner: &str,
        actives: &HashMap<String, Arc<AtomicBool>>,
    ) -> bool {
        // P2-02: always evict LuaJIT failed-load sentinel `lightuserdata` even for BaseVfs keys.
        if matches!(cur_val, Value::LightUserData(_)) {
            return true;
        }
        if self.initialized_base_vfs.contains(module) {
            return false;
        }
        if let Some(users) = self.consumers.get(module) {
            for u in users {
                if u != failing_owner {
                    // P2-02: unknown/failed consumers MUST be treated as dead (never true).
                    let is_alive = actives
                        .get(u)
                        .map(|f| f.load(Ordering::SeqCst))
                        .unwrap_or(false);
                    if is_alive {
                        return false;
                    }
                }
            }
        }
        true
    }

    fn orphaned_mod_private_modules(
        &self,
        actives: &HashMap<String, Arc<AtomicBool>>,
    ) -> Vec<String> {
        let mut out = Vec::new();
        for (module, (owner_opt, source)) in &self.loaded_sources {
            if *source != ModuleSource::ModPrivate {
                continue;
            }
            let owner_alive = owner_opt
                .as_deref()
                .and_then(|o| actives.get(o))
                .map(|f| f.load(Ordering::SeqCst))
                .unwrap_or(false);
            if owner_alive {
                continue;
            }
            let any_consumer_alive = self
                .consumers
                .get(module)
                .map(|users| {
                    users.iter().any(|u| {
                        actives
                            .get(u)
                            .map(|f| f.load(Ordering::SeqCst))
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false);
            if !any_consumer_alive {
                out.push(module.clone());
            }
        }
        out
    }
}

fn evict_orphaned_mod_private_modules(
    lua: &Lua,
    provenance: &Arc<Mutex<ModuleProvenanceLedger>>,
    actives: &HashMap<String, Arc<AtomicBool>>,
) {
    let orphans = provenance
        .lock()
        .map(|pl| pl.orphaned_mod_private_modules(actives))
        .unwrap_or_default();
    if orphans.is_empty() {
        return;
    }
    if let Ok(Value::Table(pkg)) = lua.globals().raw_get::<Value>("package") {
        if let Ok(Value::Table(loaded)) = pkg.raw_get::<Value>("loaded") {
            for k in orphans {
                let _ = loaded.raw_set(k.as_str(), Value::Nil);
            }
        }
    }
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct RpcLedgerKey {
    family: String,
    ns_key: String,
    rpc_key: String,
}

struct RpcDeltaEntry {
    key: RpcLedgerKey,
    owner: String,
    rpc_root_tbl: Table,
    handlers_root_tbl: Table,
    prev_ns_existed: bool,
    rpc_ns_tbl: Table,
    prev_rpc_entry: Value,
    written_rpc_entry: Value,
    handlers_ns_tbl: Table,
    added_index: i64,
    added_fn: Function,
    global_rate_limit_delta: Option<f64>,
    upval_rate_limit_delta: Option<(Function, i64, f64)>,
}

#[derive(Default)]
struct RpcDeltaLedger {
    by_key: HashMap<RpcLedgerKey, Vec<RpcDeltaEntry>>,
    noop_placeholder: Option<Function>,
}

impl RpcDeltaLedger {
    fn push(&mut self, entry: RpcDeltaEntry) {
        self.by_key.entry(entry.key.clone()).or_default().push(entry);
    }

    fn rollback_owner(&mut self, lua: &Lua, owner: &str) {
        let noop = match self.noop_placeholder.clone() {
            Some(f) => Some(f),
            None => {
                let f = lua.create_function(|_, _args: MultiValue| Ok(())).ok();
                self.noop_placeholder = f.clone();
                f
            }
        };
        let raw_dbg = lua.app_data_ref::<crate::RawDebugUpvalues>().map(|r| r.clone());
        let keys: Vec<RpcLedgerKey> = self
            .by_key
            .iter()
            .filter_map(|(k, stack)| stack.iter().any(|e| e.owner == owner).then(|| k.clone()))
            .collect();
        for key in keys {
            let Some(stack) = self.by_key.get_mut(&key) else {
                continue;
            };
            let mut idx = stack.len();
            while idx > 0 {
                idx -= 1;
                if stack[idx].owner != owner {
                    continue;
                }
                let is_top = idx + 1 == stack.len();
                let rec = stack.remove(idx);
                if let Ok(Value::Function(cur)) =
                    rec.handlers_ns_tbl.raw_get::<Value>(rec.added_index)
                {
                    if cur == rec.added_fn {
                        let tail = rec.handlers_ns_tbl.raw_len() as i64;
                        if rec.added_index == tail {
                            let _ = rec.handlers_ns_tbl.raw_set(rec.added_index, Value::Nil);
                        } else if let Some(ref nf) = noop {
                            let _ = rec.handlers_ns_tbl.raw_set(rec.added_index, nf.clone());
                        } else {
                            let _ = rec.handlers_ns_tbl.raw_set(rec.added_index, Value::Nil);
                        }
                    }
                }
                // Trim any trailing dead noop placeholders left behind by earlier rolled-back mods
                // so IDs stay stable while later mods are alive, yet namespaces clean up completely
                // when all mods in that namespace roll back!
                if let Some(ref nf) = noop {
                    let mut tail = rec.handlers_ns_tbl.raw_len() as i64;
                    while tail > 0 {
                        match rec.handlers_ns_tbl.raw_get::<Value>(tail) {
                            Ok(Value::Function(f)) if f == *nf => {
                                let _ = rec.handlers_ns_tbl.raw_set(tail, Value::Nil);
                                tail -= 1;
                            }
                            _ => break,
                        }
                    }
                }
                if is_top {
                    if let Ok(cur_rpc) = rec.rpc_ns_tbl.get::<Value>(rec.key.rpc_key.as_str()) {
                        if cur_rpc == rec.written_rpc_entry {
                            let _ = rec
                                .rpc_ns_tbl
                                .set(rec.key.rpc_key.as_str(), rec.prev_rpc_entry);
                        }
                    }
                    if !rec.prev_ns_existed && rec.handlers_ns_tbl.raw_len() == 0 {
                        let mut has_rpc_keys = false;
                        for pair in rec.rpc_ns_tbl.pairs::<Value, Value>() {
                            if pair.is_ok() {
                                has_rpc_keys = true;
                                break;
                            }
                        }
                        if !has_rpc_keys {
                            let _ = rec.rpc_root_tbl.set(rec.key.ns_key.as_str(), Value::Nil);
                            let _ = rec
                                .handlers_root_tbl
                                .set(rec.key.ns_key.as_str(), Value::Nil);
                        }
                    }
                } else {
                    // Splice removed owner's baseline underneath the surviving later entry so
                    // sequential A+B failures never resurrect A or leak an empty namespace.
                    stack[idx].prev_rpc_entry = rec.prev_rpc_entry;
                    stack[idx].prev_ns_existed = rec.prev_ns_existed;
                }
                if let (Some(ref rd), Some((orig_fn, uidx, delta))) =
                    (&raw_dbg, rec.upval_rate_limit_delta)
                {
                    if delta != 0.0 {
                        if let Ok((_, cur_v)) =
                            rd.getup.call::<(Value, Value)>((orig_fn.clone(), uidx))
                        {
                            if let Some(updated) = subtract_lua_numeric(cur_v, delta) {
                                let _ = rd.setup.call::<()>((orig_fn, uidx, updated));
                            }
                        }
                    }
                } else if let Some(delta) = rec.global_rate_limit_delta {
                    if delta != 0.0 {
                        if let Ok(cur_v) = lua.globals().get::<Value>("RPC_QUEUE_RATE_LIMIT") {
                            if let Some(updated) = subtract_lua_numeric(cur_v, delta) {
                                let _ = lua.globals().set("RPC_QUEUE_RATE_LIMIT", updated);
                            }
                        }
                    }
                }
            }
            if stack.is_empty() {
                self.by_key.remove(&key);
            }
        }
    }
}

struct BrainPatchRecord {
    brain_tbl: Table,
    added_fn: Function,
}

#[derive(Clone)]
struct ActiveCtxSlot(
    Arc<Mutex<Option<ActiveModCtx>>>,
    Arc<Mutex<Option<String>>>,
    Arc<AtomicBool>,
);

#[derive(Clone)]
struct ActiveModCtx {
    mod_name: String,
    report: Arc<Mutex<ModLoadReport>>,
    mod_active: Arc<AtomicBool>,
    loading_phase: Arc<AtomicBool>,
    budget: Arc<VmBudget>,
    callback_max_ops: u32,
    input_handles: Option<Arc<Mutex<Vec<Table>>>>,
}

/// P1-01 / P1-03: retained per-mod ownership-aware rollback bundle kept alive until
/// `ModManager:RegisterPrefabs()` completes, so a late prefab failure rolls back only this
/// mod's deltas without overwriting healthy later mods!
struct ModRollbackBundle {
    mod_name: String,
    client_only_mod: bool,
    env: Table,
    modinfo_tbl: Table,
    owned_loaded_keys: Vec<(String, Value)>,
    action_mod_ids_before: Value,
    mod_actions_by_code_before: Value,
    brain_patches: Vec<BrainPatchRecord>,
    ctor_patches: Vec<CtorPatchRecord>,
    input_handles: Arc<Mutex<Vec<Table>>>,
    comp_action_snaps: Vec<(Table, Value)>,
    mod_active: Arc<AtomicBool>,
    mod_committed: Arc<AtomicBool>,
    rep: Arc<Mutex<ModLoadReport>>,
}

struct StagedComponentAction {
    actiontype: Value,
    component: Value,
    fn_val: Value,
    mod_name: String,
}

pub struct WorkshopModRuntime {
    mods: Vec<WorkshopModInfo>,
    evaluated_infos: HashMap<String, Result<EvaluatedModInfo, String>>,
    worldgen_reports: HashMap<String, Result<bool, String>>,
    worldgen_callback_errors: Arc<Mutex<Vec<String>>>,
    live_reports: Vec<Arc<Mutex<ModLoadReport>>>,
    config_overrides: HashMap<String, ModConfigOverride>,
    locale: String,
    allow_client_only_in_headless: bool,
    modinfo_max_ops: u32,
    modmain_max_ops: u32,
    callback_max_ops: u32,
    report: ModRuntimeReport,
}

impl WorkshopModRuntime {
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
            worldgen_reports: HashMap::new(),
            worldgen_callback_errors: Arc::new(Mutex::new(Vec::new())),
            live_reports: Vec::new(),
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

    pub fn worldgen_callback_errors(&self) -> Vec<String> {
        self.worldgen_callback_errors
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn report(&self) -> &ModRuntimeReport {
        &self.report
    }

    /// Synchronizes `self.report` from the live `Arc<Mutex<ModLoadReport>>` backing handles
    /// so callback errors recorded during boot, spawn, or ticks are immediately visible.
    pub fn sync_report(&mut self) -> &ModRuntimeReport {
        if !self.live_reports.is_empty() {
            let mut mods = Vec::with_capacity(self.live_reports.len());
            for handle in &self.live_reports {
                if let Ok(guard) = handle.lock() {
                    mods.push(guard.clone());
                }
            }
            self.report.mods = mods;
        }
        // P2-06: always recompute aggregate totals even when `live_reports` is empty.
        self.report.recompute_totals();
        &self.report
    }

    /// Returns an up-to-date snapshot straight from the live per-mod report handles.
    pub fn report_live(&self) -> ModRuntimeReport {
        if self.live_reports.is_empty() {
            let mut snap = self.report.clone();
            snap.recompute_totals();
            return snap;
        }
        let mut snap = ModRuntimeReport {
            postinit_errors: self.report.postinit_errors.clone(),
            ..ModRuntimeReport::default()
        };
        for handle in &self.live_reports {
            if let Ok(guard) = handle.lock() {
                snap.mods.push(guard.clone());
            }
        }
        snap.recompute_totals();
        snap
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
                // P2-07: evaluated Lua `modinfo.lua` is authoritative; apply official DST
                // defaults for `nil` fields instead of retaining speculative static-scan flags.
                m.priority = info.priority.filter(|p| p.is_finite()).unwrap_or(0.0);
                m.name = info
                    .name
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| mod_name.clone());
                m.version = info.version.clone().unwrap_or_default();
                m.author = info.author.clone().unwrap_or_default();
                m.api_version = info.api_version_dst.or(info.api_version).map(|v| v as u32);
                m.dst_compatible = info.dst_compatible.unwrap_or(false);
                m.client_only_mod = info.client_only_mod.unwrap_or(false);
                m.all_clients_require_mod = info.all_clients_require_mod.unwrap_or(false);
            }
            self.evaluated_infos.insert(m.workshop_id.clone(), res);
        }
        // P2-05: When client-only mods are disabled, exclude them before mounting/loading.
        if !self.allow_client_only_in_headless {
            self.mods.retain(|m| !m.client_only_mod);
        }
        sort_mods_deterministic(&mut self.mods);
    }

    pub fn mount_into_vfs(&mut self, vfs: &mut VirtualFs) -> Result<(), LuaError> {
        if self.evaluated_infos.is_empty() {
            self.evaluate_and_sort_modinfos();
        }
        // P2-05: exclude mods whose `modinfo.lua` evaluation failed from mounting eligibility
        // while keeping them in `self.mods` so diagnostic error reports remain intact.
        let eligible: Vec<WorkshopModInfo> = self
            .mods
            .iter()
            .filter(|m| {
                !self
                    .evaluated_infos
                    .get(&m.workshop_id)
                    .is_some_and(Result::is_err)
            })
            .cloned()
            .collect();
        vfs.mount_workshop_mods(&eligible)
            .map_err(|e| LuaError::Provider(e.to_string()))
    }

    /// P1-02 / P1-04 / P2-01 / P2-05: executes evaluated Workshop mods' `modworldgenmain.lua`
    /// inside the prepared worldgen VM (mod-aware `require` loader excluding failed-`modinfo`
    /// mods, `WorldSim` live, `modimport`, `GetModConfigData`, and budgeted/attributed worldgen
    /// preinit callbacks wired into `ModManager`).
    pub fn run_worldgen_mods(&mut self, lua: &Lua, vfs: &Arc<VirtualFs>) -> Result<(), LuaError> {
        self.worldgen_reports.clear();
        if let Ok(mut errs) = self.worldgen_callback_errors.lock() {
            errs.clear();
        }
        let eligible_mods: Vec<WorkshopModInfo> = self
            .mods
            .iter()
            .filter(|m| {
                !self
                    .evaluated_infos
                    .get(&m.workshop_id)
                    .is_some_and(Result::is_err)
            })
            .cloned()
            .collect();
        let eligible_index = Arc::new(build_mod_file_index(&eligible_mods)?);
        let eligible_names: Vec<String> = eligible_mods
            .iter()
            .map(|m| canonical_mod_name(&m.workshop_id))
            .collect();
        let committed_wg: Arc<Mutex<HashSet<String>>> =
            Arc::new(Mutex::new(eligible_names.iter().cloned().collect()));
        let wg_prov: Arc<Mutex<ModuleProvenanceLedger>> =
            Arc::new(Mutex::new(ModuleProvenanceLedger::default()));
        let mut wg_actives: HashMap<String, Arc<AtomicBool>> = eligible_names
            .iter()
            .map(|n| (n.clone(), Arc::new(AtomicBool::new(true))))
            .collect();
        let active_mod_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let budget = VmBudget::new();

        // P2-01: install mod-aware VFS `require` loader BEFORE executing `modworldgenmain.lua`
        // (excluding failed-`modinfo` mods & preserving base-script isolation).
        let base_vfs_wg = Arc::new(
            VirtualFs::open(vfs.install().clone())
                .map_err(|e| LuaError::Provider(e.to_string()))?,
        );
        install_mod_vfs_package_loader(
            lua,
            Arc::clone(vfs),
            base_vfs_wg,
            Arc::clone(&eligible_index),
            Arc::clone(&committed_wg),
            eligible_names,
            Arc::clone(&active_mod_slot),
            Some(Arc::clone(&wg_prov)),
        )?;

        // P1 / P2: install sticky-cancellation-aware `pcall`/`xpcall` wrappers onto `_G` in the
        // worldgen VM, scoped strictly to active budgeted execution (`depth > 0`) so host-side
        // `pcall`/`xpcall` after a timed-out worldgen callback succeed normally.
        if let Value::Function(orig_pcall) = lua.globals().raw_get::<Value>("pcall")? {
            let b1 = Arc::clone(&budget);
            lua.globals().raw_set(
                "pcall",
                lua.create_function(move |_, args: MultiValue| -> mlua::Result<MultiValue> {
                    if b1.is_active_and_cancelled() {
                        return Err(mlua::Error::RuntimeError(
                            "mod instruction budget exceeded".to_string(),
                        ));
                    }
                    let res = orig_pcall.call::<MultiValue>(args)?;
                    if b1.is_active_and_cancelled() {
                        return Err(mlua::Error::RuntimeError(
                            "mod instruction budget exceeded".to_string(),
                        ));
                    }
                    Ok(res)
                })?,
            )?;
        }
        if let Value::Function(orig_xpcall) = lua.globals().raw_get::<Value>("xpcall")? {
            let b2 = Arc::clone(&budget);
            lua.globals().raw_set(
                "xpcall",
                lua.create_function(move |_, args: MultiValue| -> mlua::Result<MultiValue> {
                    if b2.is_active_and_cancelled() {
                        return Err(mlua::Error::RuntimeError(
                            "mod instruction budget exceeded".to_string(),
                        ));
                    }
                    let res = orig_xpcall.call::<MultiValue>(args)?;
                    if b2.is_active_and_cancelled() {
                        return Err(mlua::Error::RuntimeError(
                            "mod instruction budget exceeded".to_string(),
                        ));
                    }
                    Ok(res)
                })?,
            )?;
        }

        // P2-01 & P2-02: record worldgen `require(...)` consumer and initialized BaseVfs status
        // ONLY AFTER `orig_require` returns `Ok(...)` (never on failed probes).
        if let Value::Function(orig_req) = lua.globals().raw_get::<Value>("require")? {
            let prov_req = Arc::clone(&wg_prov);
            let act_req = Arc::clone(&active_mod_slot);
            lua.globals().raw_set(
                "require",
                lua.create_function(move |_, args: MultiValue| -> mlua::Result<MultiValue> {
                    let mod_key = args.front().and_then(|v| match v {
                        Value::String(s) => s.to_str().ok().map(|x| x.to_string()),
                        _ => None,
                    });
                    let res = orig_req.call::<MultiValue>(args)?;
                    if let Some(mname) = mod_key {
                        let consumer = act_req.lock().ok().and_then(|g| g.clone());
                        if let Ok(mut pl) = prov_req.lock() {
                            pl.mark_initialized(&mname);
                            if let Some(mn) = consumer {
                                pl.mark_consumer(&mname, &mn);
                            }
                        }
                    }
                    Ok(res)
                })?,
            )?;
        }

        let mut wg_envs: Vec<(String, Table)> = Vec::new();
        for m in &self.mods {
            if self
                .evaluated_infos
                .get(&m.workshop_id)
                .is_some_and(Result::is_err)
            {
                self.worldgen_reports
                    .insert(m.workshop_id.clone(), Ok(false));
                continue;
            }
            let mod_name = canonical_mod_name(&m.workshop_id);
            if lookup_indexed_mod_file(&eligible_index, &mod_name, "modworldgenmain.lua").is_none()
            {
                self.worldgen_reports.insert(m.workshop_id.clone(), Ok(false));
                continue;
            }
            let info_tbl = lua.create_table()?;
            if let Some(Ok(eval)) = self.evaluated_infos.get(&m.workshop_id) {
                materialize_modinfo_table(lua, &info_tbl, eval, m)?;
            } else {
                ensure_modinfo_defaults(lua, &info_tbl, m)?;
            }
            let env = lua.create_table()?;
            env.raw_set("GLOBAL", lua.globals())?;
            env.raw_set("env", env.clone())?;
            env.raw_set("modname", mod_name.as_str())?;
            env.raw_set("MODROOT", format!("mods/{mod_name}/"))?;
            env.raw_set("modinfo", info_tbl.clone())?;
            env.raw_set("worldgen", true)?;
            env.raw_set("postinitfns", lua.create_table()?)?;
            env.raw_set("postinitdata", lua.create_table()?)?;
            let mt = lua.create_table()?;
            mt.raw_set("__index", lua.globals())?;
            env.set_metatable(Some(mt));

            {
                let v = Arc::clone(vfs);
                let mn = mod_name.clone();
                let env_ref = env.clone();
                let active = Arc::clone(&active_mod_slot);
                let b = Arc::clone(&budget);
                let max_ops = self.modmain_max_ops;
                env.raw_set(
                    "modimport",
                    lua.create_function(move |lua, mut modulename: String| -> mlua::Result<()> {
                        if !modulename.to_ascii_lowercase().ends_with(".lua") {
                            modulename.push_str(".lua");
                        }
                        let bytes =
                            read_mod_script_bytes(&v, &mn, &modulename, MAX_MOD_SCRIPT_BYTES)
                                .map_err(|e| {
                                    mlua::Error::RuntimeError(format!(
                                        "Error in modimport({modulename}) for {mn}: {e}"
                                    ))
                                })?;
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
            {
                let info = info_tbl.clone();
                let ov = self.config_overrides.get(&m.workshop_id).cloned();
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
            let used_official_modutil: bool = lua
                .load(
                    r#"
                    local env = ...
                    if package ~= nil and package.loaded ~= nil and type(package.loaded.modutil) == "table" then
                        local mu = package.loaded.modutil
                        if type(mu.InsertPostInitFunctions) == "function" then
                            mu.InsertPostInitFunctions(env, true, false)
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

            let wg_loaded_before = snapshot_package_loaded_keys(lua);
            let res = read_mod_script_bytes(vfs, &mod_name, "modworldgenmain.lua", MAX_MOD_SCRIPT_BYTES)
                .and_then(|bytes| {
                    let _guard = ModNameGuard::enter(&active_mod_slot, mod_name.clone());
                    run_chunk_in_mod_env_with_budget(
                        lua,
                        &bytes,
                        &format!("@mods/{mod_name}/modworldgenmain.lua"),
                        &env,
                        &budget,
                        self.modmain_max_ops,
                    )
                });
            match res {
                Ok(()) => {
                    self.worldgen_reports.insert(m.workshop_id.clone(), Ok(true));
                    wg_envs.push((mod_name, env));
                }
                Err(err) => {
                    // P2-01: immediately de-commit failed worldgen mod and evict its private
                    // `package.loaded` entries (including failed-load sentinels) without touching `BaseVfs`.
                    if let Ok(mut cm) = committed_wg.lock() {
                        cm.remove(&mod_name);
                    }
                    if let Some(flag) = wg_actives.get_mut(&mod_name) {
                        flag.store(false, Ordering::SeqCst);
                    } else {
                        wg_actives.insert(mod_name.clone(), Arc::new(AtomicBool::new(false)));
                    }
                    let wg_owned = collect_owned_package_loaded_entries(lua, &wg_loaded_before);
                    invalidate_owned_package_loaded_keys(
                        lua,
                        &mod_name,
                        &wg_owned,
                        &wg_prov,
                        &wg_actives,
                    );
                    evict_orphaned_mod_private_modules(lua, &wg_prov, &wg_actives);
                    self.worldgen_reports
                        .insert(m.workshop_id.clone(), Err(err.to_string()));
                }
            }
        }
        if !wg_envs.is_empty() {
            let envs_tbl = lua.create_table()?;
            for (i, (mn, env)) in wg_envs.into_iter().enumerate() {
                let entry = lua.create_table()?;
                entry.raw_set("modname", mn)?;
                entry.raw_set("env", env)?;
                envs_tbl.raw_set((i + 1) as i64, entry)?;
            }
            // P1-02: wrap every worldgen preinit callback with `VmBudget::enter`, originating-mod
            // attribution, and controlled pcall handling so faulty callbacks cannot hang worldgen.
            let cb_budget = Arc::clone(&budget);
            let cb_max_ops = self.callback_max_ops;
            let cb_active = Arc::clone(&active_mod_slot);
            let cb_errs = Arc::clone(&self.worldgen_callback_errors);
            let wrap_wg_cb = lua.create_function(
                move |lua, (mn, ftype, orig_fn): (String, String, Function)| -> mlua::Result<Function> {
                    let b = Arc::clone(&cb_budget);
                    let act = Arc::clone(&cb_active);
                    let errs = Arc::clone(&cb_errs);
                    let wrapped = lua.create_function(move |lua, args: MultiValue| -> mlua::Result<MultiValue> {
                        let _mod_guard = ModNameGuard::enter(&act, mn.clone());
                        let _budget_guard = match b.enter(lua, cb_max_ops) {
                            Ok(g) => g,
                            Err(e) => {
                                if let Ok(mut g) = errs.lock() {
                                    g.push(format!("{mn}:worldgen:{ftype}: {e}"));
                                }
                                return Ok(MultiValue::new());
                            }
                        };
                        match orig_fn.call::<MultiValue>(args) {
                            Ok(vals) => {
                                // P1: attribute sticky cancellation even if `pcall` swallowed the hook error.
                                if b.is_cancelled() {
                                    if let Ok(mut g) = errs.lock() {
                                        g.push(format!(
                                            "{mn}:worldgen:{ftype}: mod instruction budget exceeded"
                                        ));
                                    }
                                    return Ok(MultiValue::new());
                                }
                                Ok(vals)
                            }
                            Err(e) => {
                                if let Ok(mut g) = errs.lock() {
                                    g.push(format!("{mn}:worldgen:{ftype}: {e}"));
                                }
                                Ok(MultiValue::new())
                            }
                        }
                    })?;
                    Ok(wrapped)
                },
            )?;
            lua.load(
                r#"
                local wg_envs, wrap_wg_cb = ...
                local function attach_worldgen_mods(mm)
                    if type(mm) ~= "table" then return end
                    mm.mods = mm.mods or {}
                    mm.modnames = mm.modnames or {}
                    mm.enabledmods = mm.enabledmods or {}
                    mm.worldgen = true
                    local existing = {}
                    for _, n in ipairs(mm.modnames) do existing[n] = true end
                    for _, item in ipairs(wg_envs) do
                        if not existing[item.modname] then
                            table.insert(mm.mods, item.env)
                            table.insert(mm.modnames, item.modname)
                            table.insert(mm.enabledmods, item.modname)
                            existing[item.modname] = true
                        end
                    end
                    local orig_load = mm.LoadMods
                    mm.LoadMods = function(self_mm, is_worldgen, ...)
                        if is_worldgen then
                            self_mm.worldgen = true
                            return
                        end
                        if type(orig_load) == "function" then
                            return orig_load(self_mm, is_worldgen, ...)
                        end
                    end
                    mm.GetPostInitFns = function(self_mm, ftype, id)
                        local ret = {}
                        for _, modenv in ipairs(self_mm.mods or {}) do
                            local mn = type(modenv) == "table" and tostring(modenv.modname or "unknown") or "unknown"
                            local pif = type(modenv) == "table" and modenv.postinitfns or nil
                            local bucket = type(pif) == "table" and pif[ftype] or nil
                            if type(bucket) == "table" then
                                if id ~= nil then
                                    local list = bucket[id]
                                    if type(list) == "table" then
                                        for _, fn in ipairs(list) do
                                            if type(fn) == "function" then
                                                table.insert(ret, wrap_wg_cb(mn, tostring(ftype), fn))
                                            end
                                        end
                                    end
                                else
                                    for _, fn in ipairs(bucket) do
                                        if type(fn) == "function" then
                                            table.insert(ret, wrap_wg_cb(mn, tostring(ftype), fn))
                                        end
                                    end
                                end
                            end
                        end
                        return ret
                    end
                end
                local mm = rawget(_G, "ModManager")
                if type(mm) == "table" then
                    attach_worldgen_mods(mm)
                else
                    local orig_require = rawget(_G, "require")
                    if type(orig_require) == "function" then
                        rawset(_G, "require", function(modname, ...)
                            local r1, r2, r3 = orig_require(modname, ...)
                            if modname == "mods" then
                                local loaded_mm = rawget(_G, "ModManager")
                                if type(loaded_mm) == "table" then
                                    attach_worldgen_mods(loaded_mm)
                                    rawset(_G, "require", orig_require)
                                end
                            end
                            return r1, r2, r3
                        end)
                    end
                end
                "#,
            )
            .call::<()>((envs_tbl, wrap_wg_cb))?;
        }
        Ok(())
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

        match lua.set_memory_limit(HOST_MOD_MEMORY_LIMIT_BYTES) {
            Ok(_) | Err(mlua::Error::MemoryControlNotAvailable) => {}
            Err(e) => return Err(LuaError::Lua(e)),
        }

        let mod_file_index = Arc::new(build_mod_file_index(&self.mods)?);
        let ordered_mod_names: Vec<String> = self
            .mods
            .iter()
            .map(|m| canonical_mod_name(&m.workshop_id))
            .collect();
        let active_mod_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let active_ctx_slot: Arc<Mutex<Option<ActiveModCtx>>> = Arc::new(Mutex::new(None));
        let loading_phase_active = Arc::new(AtomicBool::new(true));
        lua.set_app_data(ActiveCtxSlot(
            Arc::clone(&active_ctx_slot),
            Arc::clone(&active_mod_slot),
            Arc::clone(&loading_phase_active),
        ));
        let active_input_handles: Arc<Mutex<Vec<Table>>> = Arc::new(Mutex::new(Vec::new()));
        let action_delta_ledger: Arc<Mutex<ActionKeyDeltaLedger>> =
            Arc::new(Mutex::new(ActionKeyDeltaLedger::default()));
        let rpc_delta_ledger: Arc<Mutex<RpcDeltaLedger>> =
            Arc::new(Mutex::new(RpcDeltaLedger::default()));
        let provenance_ledger: Arc<Mutex<ModuleProvenanceLedger>> =
            Arc::new(Mutex::new(ModuleProvenanceLedger::default()));
        let active_ctor_patches: Arc<Mutex<Vec<CtorPatchRecord>>> =
            Arc::new(Mutex::new(Vec::new()));
        let active_brain_patches: Arc<Mutex<Vec<BrainPatchRecord>>> =
            Arc::new(Mutex::new(Vec::new()));
        let active_comp_actions: Arc<Mutex<Vec<StagedComponentAction>>> =
            Arc::new(Mutex::new(Vec::new()));
        let committed_mods: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
        let budget = VmBudget::new();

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
            Arc::clone(&provenance_ledger),
        )?;
        // P2-01 & P2-02: record `require(...)` consumer and initialized BaseVfs status ONLY
        // AFTER `orig_require` returns `Ok(...)` (never on failed probes).
        if let Value::Function(orig_req) = lua.globals().raw_get::<Value>("require")? {
            let prov_req = Arc::clone(&provenance_ledger);
            let act_req = Arc::clone(&active_mod_slot);
            lua.globals().raw_set(
                "require",
                lua.create_function(move |_, args: MultiValue| -> mlua::Result<MultiValue> {
                    let mod_key = args.front().and_then(|v| match v {
                        Value::String(s) => s.to_str().ok().map(|x| x.to_string()),
                        _ => None,
                    });
                    let res = orig_req.call::<MultiValue>(args)?;
                    if let Some(mname) = mod_key {
                        let consumer = act_req.lock().ok().and_then(|g| g.clone());
                        if let Ok(mut pl) = prov_req.lock() {
                            pl.mark_initialized(&mname);
                            if let Some(mn) = consumer {
                                pl.mark_consumer(&mname, &mn);
                            }
                        }
                    }
                    Ok(res)
                })?,
            )?;
        }
        install_safe_mod_globals(
            lua,
            Arc::clone(&vfs),
            Arc::clone(&base_vfs),
            Arc::clone(&mod_file_index),
            Arc::clone(&committed_mods),
            ordered_mod_names.clone(),
            Arc::clone(&active_mod_slot),
            self.allow_client_only_in_headless,
            Arc::clone(&active_ctx_slot),
            Arc::clone(&active_input_handles),
        )?;
        ensure_mod_index_and_manager(lua)?;

        let shared_overrides = Arc::new(self.config_overrides.clone());
        install_shared_kmi_config_getter(lua, Arc::clone(&shared_overrides))?;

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

        let mut env_entries: Vec<(
            WorkshopModInfo,
            Table,
            Table,
            Arc<Mutex<ModLoadReport>>,
            Arc<AtomicBool>,
            bool,
        )> = Vec::with_capacity(staged.len());
        let rollback_bundles: Arc<Mutex<HashMap<String, ModRollbackBundle>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let mut live_actives_map: HashMap<String, Arc<AtomicBool>> = HashMap::new();

        for (m, modinfo_tbl, rep, modinfo_ok) in staged {
            let mod_name = canonical_mod_name(&m.workshop_id);
            let cfg_override = self.config_overrides.get(&m.workshop_id).cloned();
            let mod_active = Arc::new(AtomicBool::new(modinfo_ok));
            live_actives_map.insert(mod_name.clone(), Arc::clone(&mod_active));
            let mod_committed = Arc::new(AtomicBool::new(false));
            let mod_input_handles: Arc<Mutex<Vec<Table>>> = Arc::new(Mutex::new(Vec::new()));
            let env = create_mod_environment(
                lua,
                Arc::clone(&vfs),
                &mod_name,
                &modinfo_tbl,
                cfg_override,
                Arc::clone(&rep),
                Arc::clone(&mod_active),
                Arc::clone(&mod_committed),
                Arc::clone(&active_mod_slot),
                Arc::clone(&action_delta_ledger),
                Arc::clone(&active_ctor_patches),
                Arc::clone(&active_brain_patches),
                Arc::clone(&rpc_delta_ledger),
                Arc::clone(&active_comp_actions),
                Arc::clone(&budget),
                self.modmain_max_ops,
                self.callback_max_ops,
            )?;

            let mut succeeded = modinfo_ok;
            let loaded_keys_before = snapshot_package_loaded_keys(lua);
            let action_mod_ids_before =
                deep_snapshot_mod_table_entry(lua, "ACTION_MOD_IDS", &mod_name);
            let mod_actions_by_code_before =
                deep_snapshot_mod_table_entry(lua, "MOD_ACTIONS_BY_ACTION_CODE", &mod_name);
            let actions_reg_before = snapshot_actions_registry(lua)?;
            if let Ok(mut ih) = active_input_handles.lock() {
                ih.clear();
            }
            if let Ok(mut cp) = active_ctor_patches.lock() {
                cp.clear();
            }
            if let Ok(mut bp) = active_brain_patches.lock() {
                bp.clear();
            }
            if let Ok(mut ca) = active_comp_actions.lock() {
                ca.clear();
            }

            if succeeded {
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
                    &active_ctx_slot,
                    mod_name.clone(),
                    ActiveModCtx {
                        mod_name: mod_name.clone(),
                        report: Arc::clone(&rep),
                        mod_active: Arc::clone(&mod_active),
                        loading_phase: Arc::clone(&loading_phase_active),
                        budget: Arc::clone(&budget),
                        callback_max_ops: self.callback_max_ops,
                        input_handles: Some(Arc::clone(&mod_input_handles)),
                    },
                );

                // P2-07: if `boot_from_worldgen` already ran `modworldgenmain.lua`, reflect that
                // outcome cleanly instead of re-executing worldgen scripts inside the sim VM.
                if let Some(wg_res) = self.worldgen_reports.get(&m.workshop_id) {
                    match wg_res {
                        Ok(ran) => {
                            if let Ok(mut r) = rep.lock() {
                                r.modworldgenmain_loaded = *ran;
                            }
                        }
                        Err(err) => {
                            succeeded = false;
                            if let Ok(mut r) = rep.lock() {
                                r.error = Some(format!("modworldgenmain.lua error: {err}"));
                            }
                        }
                    }
                } else if lookup_indexed_mod_file(&mod_file_index, &mod_name, "modworldgenmain.lua")
                    .is_some()
                {
                    match read_mod_script_bytes(
                        &vfs,
                        &mod_name,
                        "modworldgenmain.lua",
                        MAX_MOD_SCRIPT_BYTES,
                    ) {
                        Ok(bytes) => match run_chunk_in_mod_env_with_budget(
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
                        },
                        Err(err) => {
                            succeeded = false;
                            if let Ok(mut r) = rep.lock() {
                                r.error = Some(format!("modworldgenmain.lua read error: {err}"));
                            }
                        }
                    }
                }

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
                        Ok(bytes) => match run_chunk_in_mod_env_with_budget(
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
                                if let Ok(mut r) = rep.lock() {
                                    r.modmain_loaded = true;
                                    r.assets_registered = assets_len;
                                    // P2-07: `prefab_files_registered` is incremented only after
                                    // validated registration in `ModManager:RegisterPrefabs()`.
                                    r.prefab_files_registered = 0;
                                }
                            }
                            Err(err) => {
                                succeeded = false;
                                if let Ok(mut r) = rep.lock() {
                                    r.error = Some(format!("modmain.lua error: {err}"));
                                }
                            }
                        },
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

                let mut comp_action_snaps: Vec<(Table, Value)> = Vec::new();
                if succeeded {
                    // P2-02: flush staged `AddComponentAction` registrations; undo partial writes
                    // and fail the mod cleanly if flushing errors.
                    match flush_staged_component_actions(lua, &mod_name, &active_comp_actions) {
                        Ok(snaps) => {
                            comp_action_snaps = snaps;
                            mod_committed.store(true, Ordering::SeqCst);
                        }
                        Err(err) => {
                            succeeded = false;
                            if let Ok(mut r) = rep.lock() {
                                r.error = Some(format!("AddComponentAction flush error: {err}"));
                            }
                        }
                    }
                }
                if !succeeded {
                    mod_active.store(false, Ordering::SeqCst);
                    mod_committed.store(false, Ordering::SeqCst);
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
                    // P2-02 & P2-03: provenance-aware eviction on immediate modmain rollback too
                    // (never wiping `BaseVfs` modules, and evicting newly orphaned ModPrivate ones).
                    let owned_failed = collect_owned_package_loaded_entries(lua, &loaded_keys_before);
                    invalidate_owned_package_loaded_keys(
                        lua,
                        &mod_name,
                        &owned_failed,
                        &provenance_ledger,
                        &live_actives_map,
                    );
                    evict_orphaned_mod_private_modules(lua, &provenance_ledger, &live_actives_map);
                    rollback_brain_patches(&active_brain_patches);
                    if let Ok(mut rledger) = rpc_delta_ledger.lock() {
                        rledger.rollback_owner(lua, &mod_name);
                    }
                    rollback_ctor_patches(&active_ctor_patches);
                    if let Ok(mut ledger) = action_delta_ledger.lock() {
                        ledger.remove_owner_without_restore(&mod_name);
                    }
                    restore_actions_registry(lua, actions_reg_before);
                    restore_mod_table_entry(lua, "ACTION_MOD_IDS", &mod_name, action_mod_ids_before);
                    restore_mod_table_entry(
                        lua,
                        "MOD_ACTIONS_BY_ACTION_CODE",
                        &mod_name,
                        mod_actions_by_code_before,
                    );
                    rollback_input_handlers(&mod_input_handles);
                    rollback_input_handlers(&active_input_handles);
                    if let Ok(mut ca) = active_comp_actions.lock() {
                        ca.clear();
                    }
                    if let Ok(mut r) = rep.lock() {
                        r.key_handlers_added = 0;
                        r.actions_added = 0;
                    }
                } else {
                    // P1-01 / P2-02: capture package.loaded entries created while this mod ran,
                    // and retain ownership-aware rollback bundle until `RegisterPrefabs()`.
                    let owned_loaded_keys =
                        collect_owned_package_loaded_entries(lua, &loaded_keys_before);
                    let bundle = ModRollbackBundle {
                        mod_name: mod_name.clone(),
                        client_only_mod: m.client_only_mod,
                        env: env.clone(),
                        modinfo_tbl: modinfo_tbl.clone(),
                        owned_loaded_keys,
                        action_mod_ids_before,
                        mod_actions_by_code_before,
                        brain_patches: active_brain_patches
                            .lock()
                            .map(|mut g| g.drain(..).collect())
                            .unwrap_or_default(),
                        ctor_patches: active_ctor_patches
                            .lock()
                            .map(|mut g| g.drain(..).collect())
                            .unwrap_or_default(),
                        input_handles: Arc::clone(&mod_input_handles),
                        comp_action_snaps,
                        mod_active: Arc::clone(&mod_active),
                        mod_committed: Arc::clone(&mod_committed),
                        rep: Arc::clone(&rep),
                    };
                    if let Ok(mut map) = rollback_bundles.lock() {
                        map.insert(mod_name.clone(), bundle);
                    }
                }
            } else {
                mod_active.store(false, Ordering::SeqCst);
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
            if let Ok(mut cp) = active_ctor_patches.lock() {
                cp.clear();
            }
            if let Ok(mut bp) = active_brain_patches.lock() {
                bp.clear();
            }
            if let Ok(mut ca) = active_comp_actions.lock() {
                ca.clear();
            }
            env_entries.push((m, modinfo_tbl, env, rep, mod_active, succeeded));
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
        let mut server_enabled_names: Vec<String> = Vec::new();
        let mut mod_reports_map: HashMap<String, Arc<Mutex<ModLoadReport>>> = HashMap::new();
        let mut mod_active_map: HashMap<String, Arc<AtomicBool>> = HashMap::new();
        for (m, _info_tbl, env, rep, active, succeeded) in &env_entries {
            if *succeeded {
                let mn = canonical_mod_name(&m.workshop_id);
                mm_mods.raw_set(enabled_idx, env.clone())?;
                mm_modnames.raw_set(enabled_idx, mn.clone())?;
                mm_enabledmods.raw_set(enabled_idx, mn.clone())?;
                enabled_names.push(mn.clone());
                if !m.client_only_mod {
                    server_enabled_names.push(mn.clone());
                }
                mod_reports_map.insert(mn.clone(), Arc::clone(rep));
                mod_active_map.insert(mn, Arc::clone(active));
                enabled_idx += 1;
            }
        }
        populate_known_mod_index(lua, &env_entries, &self.config_overrides)?;
        install_mod_name_queries(lua, &enabled_names, &server_enabled_names)?;
        install_load_prefab_file_mod_guard(
            lua,
            Arc::clone(&active_mod_slot),
            Arc::clone(&active_ctx_slot),
            mod_reports_map,
            mod_active_map,
            Arc::clone(&rollback_bundles),
            Arc::clone(&action_delta_ledger),
            Arc::clone(&rpc_delta_ledger),
            Arc::clone(&provenance_ledger),
            Arc::clone(&committed_mods),
            Arc::clone(&budget),
            self.modmain_max_ops,
            self.callback_max_ops,
        )?;

        lua.globals().set("MODS_ENABLED", true)?;
        loading_phase_active.store(false, Ordering::SeqCst);
        // Reclaim transient mod-load / deep-snapshot Lua tables before official `Start()` builds the world.
        let _ = lua.gc_collect();

        self.live_reports = env_entries
            .into_iter()
            .map(|(_, _, _, rep, _, _)| rep)
            .collect();
        self.report.postinit_errors.clear();
        self.sync_report();
        Ok(&self.report)
    }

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
            self.sync_report();
            return Err(LuaError::Runtime(format!(
                "mod postinit error(s): {summary}"
            )));
        }
        self.sync_report();
        Ok(())
    }
}

struct ActiveModGuard<'a> {
    mod_slot: &'a Arc<Mutex<Option<String>>>,
    ctx_slot: &'a Arc<Mutex<Option<ActiveModCtx>>>,
    prev_mod: Option<String>,
    prev_ctx: Option<ActiveModCtx>,
}

impl<'a> ActiveModGuard<'a> {
    fn enter(
        mod_slot: &'a Arc<Mutex<Option<String>>>,
        ctx_slot: &'a Arc<Mutex<Option<ActiveModCtx>>>,
        mod_name: String,
        ctx: ActiveModCtx,
    ) -> Self {
        let prev_mod = mod_slot.lock().ok().and_then(|mut g| g.replace(mod_name));
        let prev_ctx = ctx_slot.lock().ok().and_then(|mut g| g.replace(ctx));
        Self {
            mod_slot,
            ctx_slot,
            prev_mod,
            prev_ctx,
        }
    }
}

impl Drop for ActiveModGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut g) = self.mod_slot.lock() {
            *g = self.prev_mod.take();
        }
        if let Ok(mut g) = self.ctx_slot.lock() {
            *g = self.prev_ctx.take();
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

fn collect_owned_package_loaded_entries(
    lua: &Lua,
    before: &HashSet<String>,
) -> Vec<(String, Value)> {
    let mut owned = Vec::new();
    if let Ok(Value::Table(pkg)) = lua.globals().raw_get::<Value>("package") {
        if let Ok(Value::Table(loaded)) = pkg.raw_get::<Value>("loaded") {
            for pair in loaded.pairs::<Value, Value>().flatten() {
                if let Value::String(s) = pair.0 {
                    let k = String::from_utf8_lossy(&s.as_bytes()).into_owned();
                    if !before.contains(&k) {
                        owned.push((k, pair.1));
                    }
                }
            }
        }
    }
    owned
}

fn invalidate_owned_package_loaded_keys(
    lua: &Lua,
    owner: &str,
    owned: &[(String, Value)],
    provenance: &Arc<Mutex<ModuleProvenanceLedger>>,
    actives: &HashMap<String, Arc<AtomicBool>>,
) {
    if let Ok(Value::Table(pkg)) = lua.globals().raw_get::<Value>("package") {
        if let Ok(Value::Table(loaded)) = pkg.raw_get::<Value>("loaded") {
            let pl_guard = provenance.lock().ok();
            for (k, written) in owned {
                if let Ok(cur) = loaded.raw_get::<Value>(k.as_str()) {
                    if let Some(ref pl) = pl_guard {
                        if !pl.should_evict(k, &cur, owner, actives) {
                            continue;
                        }
                    }
                    if cur == *written {
                        let _ = loaded.raw_set(k.as_str(), Value::Nil);
                    }
                }
            }
        }
    }
}

fn lua_num_to_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(f) => Some(*f),
        Value::Integer(i) => Some(*i as f64),
        _ => None,
    }
}

fn subtract_lua_numeric(cur: Value, delta: f64) -> Option<Value> {
    match cur {
        Value::Integer(i) if delta.fract() == 0.0 => {
            Some(Value::Integer((i - delta as i64).max(0)))
        }
        Value::Integer(i) => Some(Value::Number(((i as f64) - delta).max(0.0))),
        Value::Number(f) => Some(Value::Number((f - delta).max(0.0))),
        _ => None,
    }
}

fn is_lua_callable_or_nil(val: &Value) -> bool {
    match val {
        Value::Nil | Value::Function(_) => true,
        Value::Table(t) => {
            let mut cur = t.clone();
            for _ in 0..4 {
                let Some(mt) = cur.metatable() else {
                    return false;
                };
                let Ok(call_val) = mt.raw_get::<Value>("__call") else {
                    return false;
                };
                match call_val {
                    Value::Function(_) => return true,
                    Value::Table(next) => cur = next,
                    _ => return false,
                }
            }
            false
        }
        _ => false,
    }
}

fn record_callback_error(
    rep: &Arc<Mutex<ModLoadReport>>,
    label: &str,
    err: impl std::fmt::Display,
) {
    if let Ok(mut r) = rep.lock() {
        r.total_callback_errors = r.total_callback_errors.saturating_add(1);
        if r.callback_errors.len() < 32 {
            r.callback_errors.push(format!("{label}: {err}"));
        } else {
            r.errors_truncated = true;
        }
    }
}

fn deep_clone_lua_value(lua: &Lua, val: Value, depth: usize, seen: &mut HashMap<usize, Table>) -> Value {
    if depth == 0 {
        return val;
    }
    match val {
        Value::Table(tbl) => {
            let ptr = tbl.to_pointer() as usize;
            if let Some(existing) = seen.get(&ptr) {
                return Value::Table(existing.clone());
            }
            let Ok(copy) = lua.create_table() else {
                return Value::Table(tbl);
            };
            seen.insert(ptr, copy.clone());
            for pair in tbl.pairs::<Value, Value>() {
                if let Ok((k, v)) = pair {
                    let ck = deep_clone_lua_value(lua, k, depth - 1, seen);
                    let cv = deep_clone_lua_value(lua, v, depth - 1, seen);
                    let _ = copy.raw_set(ck, cv);
                }
            }
            if let Some(mt) = tbl.metatable() {
                copy.set_metatable(Some(mt));
            }
            Value::Table(copy)
        }
        other => other,
    }
}

fn snapshot_table_shallow_deep(lua: &Lua, tbl: &Table) -> Option<Table> {
    let mut seen = HashMap::new();
    match deep_clone_lua_value(lua, Value::Table(tbl.clone()), 8, &mut seen) {
        Value::Table(t) => Some(t),
        _ => None,
    }
}

fn restore_table_from_snapshot(dst: &Table, snap: &Table) {
    let mut keys_to_clear = Vec::new();
    for pair in dst.pairs::<Value, Value>() {
        if let Ok((k, _)) = pair {
            if !matches!(snap.raw_get::<Value>(k.clone()), Ok(v) if !matches!(v, Value::Nil)) {
                keys_to_clear.push(k);
            }
        }
    }
    for k in keys_to_clear {
        let _ = dst.raw_set(k, Value::Nil);
    }
    for pair in snap.pairs::<Value, Value>() {
        if let Ok((k, v)) = pair {
            let _ = dst.raw_set(k, v);
        }
    }
    dst.set_metatable(snap.metatable());
}

fn deep_snapshot_mod_table_entry(lua: &Lua, global_name: &str, mod_name: &str) -> Value {
    if let Ok(Value::Table(tbl)) = lua.globals().raw_get::<Value>(global_name) {
        let v = tbl.raw_get::<Value>(mod_name).unwrap_or(Value::Nil);
        let mut seen = HashMap::new();
        deep_clone_lua_value(lua, v, 8, &mut seen)
    } else {
        Value::Nil
    }
}

fn restore_mod_table_entry(lua: &Lua, global_name: &str, mod_name: &str, prior: Value) {
    if let Ok(Value::Table(tbl)) = lua.globals().raw_get::<Value>(global_name) {
        let _ = tbl.raw_set(mod_name, prior);
    }
}

struct ActionsRegistrySnapshot {
    // P2-06: iterative memoized graph snapshot with explicit node cap (no silent depth truncation)
    // plus root `_G.ACTIONS` and `STRINGS.ACTIONS` bindings themselves.
    graph: Option<Table>,
    root_actions: Value,
    strings_tbl: Option<Table>,
    root_str_actions: Value,
}

fn snapshot_actions_registry(lua: &Lua) -> Result<ActionsRegistrySnapshot, LuaError> {
    let root_actions = lua.globals().raw_get::<Value>("ACTIONS").unwrap_or(Value::Nil);
    let strings_tbl = match lua.globals().raw_get::<Value>("STRINGS").unwrap_or(Value::Nil) {
        Value::Table(t) => Some(t),
        _ => None,
    };
    let root_str_actions = strings_tbl
        .as_ref()
        .and_then(|s| s.raw_get::<Value>("ACTIONS").ok())
        .unwrap_or(Value::Nil);
    let graph: Table = lua
        .load(
            r#"
            local MAX_NODES = 100000
            local seen = { [_G] = true }
            local pkg = rawget(_G, "package")
            if type(pkg) == "table" then
                seen[pkg] = true
                if type(pkg.loaded) == "table" then seen[pkg.loaded] = true end
            end
            local snaps = {}
            local work = {}
            local wlen = 0
            local function push(tbl)
                if type(tbl) == "table" and not seen[tbl] then
                    seen[tbl] = true
                    wlen = wlen + 1
                    work[wlen] = tbl
                end
            end
            push(rawget(_G, "ACTIONS"))
            local strings = rawget(_G, "STRINGS")
            if type(strings) == "table" then
                push(rawget(strings, "ACTIONS"))
            end
            local nodes = 0
            while wlen > 0 do
                local tbl = work[wlen]
                work[wlen] = nil
                wlen = wlen - 1
                nodes = nodes + 1
                if nodes > MAX_NODES then
                    error("ACTIONS snapshot exceeded MAX_NODES=" .. tostring(MAX_NODES))
                end
                local entries = {}
                local n = 0
                for k, v in next, tbl do
                    n = n + 1
                    entries[n] = { k, v }
                    if type(k) == "table" then push(k) end
                    if type(v) == "table" then push(v) end
                end
                snaps[#snaps + 1] = { orig = tbl, entries = entries, mt = getmetatable(tbl) }
            end
            return snaps
            "#,
        )
        .eval()?;
    Ok(ActionsRegistrySnapshot {
        graph: Some(graph),
        root_actions,
        strings_tbl,
        root_str_actions,
    })
}

fn restore_actions_registry(lua: &Lua, snap: ActionsRegistrySnapshot) {
    let _ = lua.globals().raw_set("ACTIONS", snap.root_actions);
    if let Some(st) = snap.strings_tbl {
        let _ = st.raw_set("ACTIONS", snap.root_str_actions);
    }
    let Some(graph) = snap.graph else {
        return;
    };
    let _ = lua
        .load(
            r#"
            local snaps = ...
            for i = #snaps, 1, -1 do
                local rec = snaps[i]
                local orig = rec.orig
                local to_clear = {}
                for k in next, orig do
                    to_clear[#to_clear + 1] = k
                end
                for j = 1, #to_clear do
                    rawset(orig, to_clear[j], nil)
                end
                local entries = rec.entries
                for j = 1, #entries do
                    local pair = entries[j]
                    rawset(orig, pair[1], pair[2])
                end
                pcall(setmetatable, orig, rec.mt)
            end
            "#,
        )
        .call::<()>(graph);
}

fn rollback_brain_patch_records(mut list: Vec<BrainPatchRecord>) {
    for patch in list.drain(..).rev() {
        if let Ok(Value::Table(fns)) = patch.brain_tbl.raw_get::<Value>("modpostinitfns") {
            let n = fns.raw_len();
            for i in (1..=n).rev() {
                if let Ok(Value::Function(cur)) = fns.raw_get::<Value>(i as i64) {
                    if cur == patch.added_fn {
                        let _ = fns.raw_set(i as i64, Value::Nil);
                        if i < n {
                            for j in i..n {
                                let next = fns.raw_get::<Value>((j + 1) as i64).unwrap_or(Value::Nil);
                                let _ = fns.raw_set(j as i64, next);
                            }
                            let _ = fns.raw_set(n as i64, Value::Nil);
                        }
                        break;
                    }
                }
            }
        }
    }
}

fn rollback_brain_patches(patches: &Arc<Mutex<Vec<BrainPatchRecord>>>) {
    let list: Vec<BrainPatchRecord> = match patches.lock() {
        Ok(mut g) => g.drain(..).collect(),
        Err(_) => return,
    };
    rollback_brain_patch_records(list);
}

fn rollback_ctor_patches(patches: &Arc<Mutex<Vec<CtorPatchRecord>>>) {
    let Ok(mut list) = patches.lock() else {
        return;
    };
    for patch in list.drain(..).rev() {
        if let Ok(Value::Function(cur)) = patch.classdef.raw_get::<Value>("_ctor") {
            if cur == patch.wrapped_ctor {
                let _ = patch.classdef.raw_set("_ctor", patch.prior_ctor);
            }
        }
    }
}

/// P1-01: inspect official `scripts/componentactions.lua` upvalues (`MOD_COMPONENT_ACTIONS`,
/// `MOD_ACTION_COMPONENT_NAMES`, `MOD_ACTION_COMPONENT_IDS`) — falling back to globals on
/// synthetic hosts — so partial flush failures roll back actual module-local registries!
fn snapshot_component_action_registries(
    lua: &Lua,
    add_ca: &Function,
    mod_name: &str,
) -> Vec<(Table, Value)> {
    let names = [
        "MOD_COMPONENT_ACTIONS",
        "MOD_ACTION_COMPONENT_NAMES",
        "MOD_ACTION_COMPONENT_IDS",
    ];
    let mut found: HashMap<String, Table> = HashMap::new();
    if let Ok(Value::Table(dbg)) = lua.globals().raw_get::<Value>("debug") {
        if let Ok(Value::Function(getup)) = dbg.get::<Value>("getupvalue") {
            for idx in 1i64..=16 {
                let Ok((name_v, val_v)) =
                    getup.call::<(Value, Value)>((add_ca.clone(), idx))
                else {
                    break;
                };
                if matches!(name_v, Value::Nil) {
                    break;
                }
                if let (Value::String(ns), Value::Table(tbl)) = (name_v, val_v) {
                    if let Ok(n) = ns.to_str() {
                        if names.contains(&&*n) {
                            found.insert(n.to_string(), tbl);
                        }
                    }
                }
            }
        }
    }
    for n in names {
        if !found.contains_key(n) {
            if let Ok(Value::Table(tbl)) = lua.globals().raw_get::<Value>(n) {
                found.insert(n.to_string(), tbl);
            }
        }
    }
    let mut snaps = Vec::with_capacity(found.len());
    for tbl in found.into_values() {
        let cur = tbl.raw_get::<Value>(mod_name).unwrap_or(Value::Nil);
        let mut seen = HashMap::new();
        let cloned = deep_clone_lua_value(lua, cur, 8, &mut seen);
        snaps.push((tbl, cloned));
    }
    snaps
}

fn restore_component_action_registries(snaps: Vec<(Table, Value)>, mod_name: &str) {
    for (tbl, prior) in snaps {
        let _ = tbl.raw_set(mod_name, prior);
    }
}

fn flush_staged_component_actions(
    lua: &Lua,
    mod_name: &str,
    staged: &Arc<Mutex<Vec<StagedComponentAction>>>,
) -> Result<Vec<(Table, Value)>, String> {
    let items: Vec<StagedComponentAction> = {
        let Ok(mut list) = staged.lock() else {
            return Err("staged component actions mutex poisoned".to_string());
        };
        list.drain(..).collect()
    };
    if items.is_empty() {
        return Ok(Vec::new());
    }
    // P1-01: validate ALL staged entries upfront before mutating any registry.
    for (i, item) in items.iter().enumerate() {
        if matches!(item.actiontype, Value::Nil) {
            return Err(format!("staged AddComponentAction[{i}] has nil actiontype"));
        }
        match &item.component {
            Value::String(s) if !s.to_str().map(|x| x.is_empty()).unwrap_or(true) => {}
            _ => {
                return Err(format!(
                    "staged AddComponentAction[{i}] requires a non-empty string component"
                ));
            }
        }
        if !matches!(item.fn_val, Value::Function(_)) {
            return Err(format!(
                "staged AddComponentAction[{i}] requires a function callback"
            ));
        }
    }
    let global_add_ca = lua
        .globals()
        .raw_get::<Value>("AddComponentAction")
        .map_err(|e| e.to_string())?;
    let Value::Function(add_ca) = global_add_ca else {
        return Err("global AddComponentAction is missing or not a function".to_string());
    };

    let reg_snaps = snapshot_component_action_registries(lua, &add_ca, mod_name);

    for item in items {
        let mut args = MultiValue::new();
        args.push_back(item.actiontype);
        args.push_back(item.component);
        args.push_back(item.fn_val);
        let mn_str = lua
            .create_string(item.mod_name.as_str())
            .map_err(|e| e.to_string())?;
        args.push_back(Value::String(mn_str));
        if let Err(err) = add_ca.call::<()>(args) {
            restore_component_action_registries(reg_snaps, mod_name);
            return Err(err.to_string());
        }
    }
    Ok(reg_snaps)
}

/// P1-01 / P1-03 / P2-02 / P2-03: executes ownership-aware transactional rollback for a mod that
/// failed during `RegisterPrefabs()`, never clobbering healthy later mods' actions, shared
/// `package.loaded` modules, RPC mappings, or RPC rate-limit deltas!
#[allow(clippy::too_many_arguments)]
fn execute_mod_rollback_bundle(
    lua: &Lua,
    mm: &Table,
    committed_mods: &Arc<Mutex<HashSet<String>>>,
    action_delta_ledger: &Arc<Mutex<ActionKeyDeltaLedger>>,
    rpc_delta_ledger: &Arc<Mutex<RpcDeltaLedger>>,
    provenance_ledger: &Arc<Mutex<ModuleProvenanceLedger>>,
    actives: &HashMap<String, Arc<AtomicBool>>,
    extra_loaded_keys: Vec<(String, Value)>,
    bundle: ModRollbackBundle,
) {
    bundle.mod_active.store(false, Ordering::SeqCst);
    bundle.mod_committed.store(false, Ordering::SeqCst);
    if let Ok(mut cm) = committed_mods.lock() {
        cm.remove(&bundle.mod_name);
    }
    // Remove from ModManager arrays (`mods`, `modnames`, `enabledmods`).
    if let (Ok(Value::Table(mods)), Ok(Value::Table(modnames)), Ok(Value::Table(enabled))) = (
        mm.get::<Value>("mods"),
        mm.get::<Value>("modnames"),
        mm.get::<Value>("enabledmods"),
    ) {
        let mut keep_mods = Vec::new();
        let mut keep_names = Vec::new();
        let mut keep_enabled = Vec::new();
        for pair in enabled.sequence_values::<String>() {
            if let Ok(n) = pair {
                if n != bundle.mod_name {
                    keep_enabled.push(n);
                }
            }
        }
        for pair in modnames.sequence_values::<String>() {
            if let Ok(n) = pair {
                if n != bundle.mod_name {
                    keep_names.push(n);
                }
            }
        }
        for item in mods.sequence_values::<Value>() {
            if let Ok(v) = item {
                let is_bad = match &v {
                    Value::Table(t) => t
                        .raw_get::<String>("modname")
                        .map(|n| n == bundle.mod_name)
                        .unwrap_or(false),
                    _ => false,
                };
                if !is_bad {
                    keep_mods.push(v);
                }
            }
        }
        for tbl in [&mods, &modnames, &enabled] {
            let n = tbl.raw_len();
            for i in 1..=n {
                let _ = tbl.raw_set(i as i64, Value::Nil);
            }
        }
        for (i, v) in keep_mods.into_iter().enumerate() {
            let _ = mods.raw_set((i + 1) as i64, v);
        }
        for (i, n) in keep_names.into_iter().enumerate() {
            let _ = modnames.raw_set((i + 1) as i64, n);
        }
        for (i, n) in keep_enabled.into_iter().enumerate() {
            let _ = enabled.raw_set((i + 1) as i64, n);
        }
    }
    // Update KnownModIndex entry & enabled list.
    if let Ok(Value::Table(kmi)) = lua.globals().get::<Value>("KnownModIndex") {
        if let Ok(Value::Table(sd)) = kmi.get::<Value>("savedata") {
            if let Ok(Value::Table(km)) = sd.get::<Value>("known_mods") {
                if let Ok(bad) = lua.create_table() {
                    let _ = bad.raw_set("enabled", false);
                    let _ = bad.raw_set("disabled_bad", true);
                    let _ = bad.raw_set("modinfo", bundle.modinfo_tbl.clone());
                    let _ = km.raw_set(bundle.mod_name.as_str(), bad);
                }
            }
        }
    }
    let mut all_owned_loaded = bundle.owned_loaded_keys;
    all_owned_loaded.extend(extra_loaded_keys);
    invalidate_owned_package_loaded_keys(
        lua,
        &bundle.mod_name,
        &all_owned_loaded,
        provenance_ledger,
        actives,
    );
    evict_orphaned_mod_private_modules(lua, provenance_ledger, actives);
    rollback_brain_patch_records(bundle.brain_patches);
    if let Ok(mut rledger) = rpc_delta_ledger.lock() {
        rledger.rollback_owner(lua, &bundle.mod_name);
    }
    for patch in bundle.ctor_patches.into_iter().rev() {
        if let Ok(Value::Function(cur)) = patch.classdef.raw_get::<Value>("_ctor") {
            if cur == patch.wrapped_ctor {
                let _ = patch.classdef.raw_set("_ctor", patch.prior_ctor);
            }
        }
    }
    if let Ok(mut ledger) = action_delta_ledger.lock() {
        ledger.rollback_owner(lua, &bundle.mod_name);
    }
    restore_mod_table_entry(lua, "ACTION_MOD_IDS", &bundle.mod_name, bundle.action_mod_ids_before);
    restore_mod_table_entry(
        lua,
        "MOD_ACTIONS_BY_ACTION_CODE",
        &bundle.mod_name,
        bundle.mod_actions_by_code_before,
    );
    restore_component_action_registries(bundle.comp_action_snaps, &bundle.mod_name);
    rollback_input_handlers(&bundle.input_handles);
    let _ = bundle.env.raw_set("postinitfns", lua.create_table().ok());
    let _ = bundle.env.raw_set("postinitdata", lua.create_table().ok());
    let _ = bundle.env.raw_set("Assets", lua.create_table().ok());
    let _ = bundle.env.raw_set("PrefabFiles", lua.create_table().ok());
    if let Ok(mut r) = bundle.rep.lock() {
        r.key_handlers_added = 0;
        r.actions_added = 0;
        r.prefab_files_registered = 0;
    }
    // Keep client_only_mod field acknowledged for rebuild below.
    let _ = bundle.client_only_mod;
}

fn rollback_input_handlers(handles: &Arc<Mutex<Vec<Table>>>) {
    let Ok(mut list) = handles.lock() else {
        return;
    };
    for h in list.drain(..) {
        // P2-02: use normal `.get("Remove")` to honor metatables / EventHandler inheritance.
        if let Ok(Value::Function(rm)) = h.get::<Value>("Remove") {
            let _ = rm.call::<()>(h);
        }
    }
}

/// P1-01 & P2-07: wrap global `LoadPrefabFile`, official `ModManager:RegisterPrefabs()`,
/// and ALL LuaJIT-incompatible `runmodfn` post-init dispatchers (`GetPostInitFns`,
/// `SimPostInit`, `SetPostEnv`) so mod hooks forward exact `MultiValue` arguments (no Lua 5.0
/// implicit `arg` / `unpack(arg)` crash!), enforce `mod_active`, attribute errors live, and
/// count `prefab_files_registered` only after validated prefab registration.
#[allow(clippy::too_many_arguments)]
fn install_load_prefab_file_mod_guard(
    lua: &Lua,
    active_mod_slot: Arc<Mutex<Option<String>>>,
    active_ctx_slot: Arc<Mutex<Option<ActiveModCtx>>>,
    mod_reports: HashMap<String, Arc<Mutex<ModLoadReport>>>,
    mod_actives: HashMap<String, Arc<AtomicBool>>,
    rollback_bundles: Arc<Mutex<HashMap<String, ModRollbackBundle>>>,
    action_delta_ledger: Arc<Mutex<ActionKeyDeltaLedger>>,
    rpc_delta_ledger: Arc<Mutex<RpcDeltaLedger>>,
    provenance_ledger: Arc<Mutex<ModuleProvenanceLedger>>,
    committed_mods: Arc<Mutex<HashSet<String>>>,
    budget: Arc<VmBudget>,
    prefab_max_ops: u32,
    callback_max_ops: u32,
) -> Result<(), LuaError> {
    let globals = lua.globals();
    if let Value::Function(orig_lpf) = globals.raw_get::<Value>("LoadPrefabFile")? {
        let active_lpf = Arc::clone(&active_mod_slot);
        let guarded = lua.create_function(
            move |_, args: MultiValue| -> mlua::Result<MultiValue> {
                let mod_name_opt = args.get(2).and_then(|v| match v {
                    Value::String(s) => s.to_str().ok().and_then(|txt| parse_search_first_mod(&txt)),
                    _ => None,
                });
                let _guard = mod_name_opt.map(|mn| ModNameGuard::enter(&active_lpf, mn));
                orig_lpf.call::<MultiValue>(args)
            },
        )?;
        globals.raw_set("LoadPrefabFile", guarded)?;
    }

    let reports_arc = Arc::new(mod_reports);
    let actives_arc = Arc::new(mod_actives);

    if let Ok(Value::Table(mm)) = globals.raw_get::<Value>("ModManager") {
        // P1-01: replace `ModManager:GetPostInitFns` with vararg-safe `MultiValue` dispatch.
        {
            let reps = Arc::clone(&reports_arc);
            let acts = Arc::clone(&actives_arc);
            mm.raw_set(
                "GetPostInitFns",
                lua.create_function(
                    move |lua, (self_mm, ftype, id): (Table, String, Option<Value>)| -> mlua::Result<Table> {
                        let out = lua.create_table()?;
                        let Value::Table(enabled) = self_mm.get::<Value>("enabledmods")? else {
                            return Ok(out);
                        };
                        let Value::Function(get_mod) = self_mm.get::<Value>("GetMod")? else {
                            return Ok(out);
                        };
                        let mut out_idx = 1i64;
                        let mut modnames = Vec::new();
                        for v in enabled.sequence_values::<String>() {
                            modnames.push(v?);
                        }
                        for mn in modnames {
                            let active_flag = acts.get(&mn).cloned();
                            if active_flag
                                .as_ref()
                                .is_some_and(|f| !f.load(Ordering::SeqCst))
                            {
                                continue;
                            }
                            let mod_val: Value = get_mod.call((self_mm.clone(), mn.clone()))?;
                            let Value::Table(mod_tbl) = mod_val else {
                                continue;
                            };
                            let Ok(Value::Table(pif)) = mod_tbl.raw_get::<Value>("postinitfns") else {
                                continue;
                            };
                            let Ok(Value::Table(bucket)) = pif.raw_get::<Value>(ftype.as_str()) else {
                                continue;
                            };
                            let list_val = match &id {
                                Some(key) if !matches!(key, Value::Nil) => {
                                    bucket.raw_get::<Value>(key.clone())?
                                }
                                _ => Value::Table(bucket),
                            };
                            let Value::Table(fns_tbl) = list_val else {
                                continue;
                            };
                            let rep_opt = reps.get(&mn).cloned();
                            let id_label = match &id {
                                Some(Value::String(s)) => {
                                    s.to_str().ok().map(|x| format!("{ftype}:{x}")).unwrap_or_else(|| ftype.clone())
                                }
                                _ => ftype.clone(),
                            };
                            for fn_item in fns_tbl.sequence_values::<Value>() {
                                if let Value::Function(modfn) = fn_item? {
                                    let flag_c = active_flag.clone();
                                    let rep_c = rep_opt.clone();
                                    let lbl = format!("{mn}:{id_label}");
                                    let wrapped = lua.create_function(
                                        move |_, args: MultiValue| -> mlua::Result<MultiValue> {
                                            if flag_c
                                                .as_ref()
                                                .is_some_and(|f| !f.load(Ordering::SeqCst))
                                            {
                                                return Ok(MultiValue::new());
                                            }
                                            match modfn.call::<MultiValue>(args) {
                                                Ok(vals) => Ok(vals),
                                                Err(e) => {
                                                    if let Some(ref r) = rep_c {
                                                        record_callback_error(r, &lbl, e);
                                                    }
                                                    Ok(MultiValue::new())
                                                }
                                            }
                                        },
                                    )?;
                                    out.raw_set(out_idx, wrapped)?;
                                    out_idx += 1;
                                }
                            }
                        }
                        Ok(out)
                    },
                )?,
            )?;
        }

        // P1-01: replace `ModManager:SimPostInit` with LuaJIT-safe dispatch & attribution.
        {
            let reps = Arc::clone(&reports_arc);
            let acts = Arc::clone(&actives_arc);
            mm.raw_set(
                "SimPostInit",
                lua.create_function(
                    move |_, (self_mm, wilson): (Table, Value)| -> mlua::Result<()> {
                        let Value::Table(enabled) = self_mm.get::<Value>("enabledmods")? else {
                            return Ok(());
                        };
                        let Value::Function(get_mod) = self_mm.get::<Value>("GetMod")? else {
                            return Ok(());
                        };
                        let mut modnames = Vec::new();
                        for v in enabled.sequence_values::<String>() {
                            modnames.push(v?);
                        }
                        for mn in modnames {
                            let active_flag = acts.get(&mn).cloned();
                            if active_flag
                                .as_ref()
                                .is_some_and(|f| !f.load(Ordering::SeqCst))
                            {
                                continue;
                            }
                            let Value::Table(mod_tbl) =
                                get_mod.call::<Value>((self_mm.clone(), mn.clone()))?
                            else {
                                continue;
                            };
                            let Ok(Value::Table(pif)) = mod_tbl.raw_get::<Value>("postinitfns") else {
                                continue;
                            };
                            let Ok(Value::Table(fns_tbl)) = pif.raw_get::<Value>("SimPostInit") else {
                                continue;
                            };
                            let rep_opt = reps.get(&mn).cloned();
                            for fn_item in fns_tbl.sequence_values::<Value>() {
                                if let Value::Function(modfn) = fn_item? {
                                    if active_flag
                                        .as_ref()
                                        .is_some_and(|f| !f.load(Ordering::SeqCst))
                                    {
                                        break;
                                    }
                                    if let Err(e) = modfn.call::<()>(wilson.clone()) {
                                        if let Some(ref r) = rep_opt {
                                            record_callback_error(r, &format!("{mn}:SimPostInit"), e);
                                        }
                                    }
                                }
                            }
                        }
                        Ok(())
                    },
                )?,
            )?;
        }

        // P1-01: replace `ModManager:SetPostEnv` with LuaJIT-safe dispatch & attribution.
        {
            let reps = Arc::clone(&reports_arc);
            let acts = Arc::clone(&actives_arc);
            mm.raw_set(
                "SetPostEnv",
                lua.create_function(move |lua, self_mm: Table| -> mlua::Result<()> {
                    let g = lua.globals();
                    let the_fe = g.raw_get::<Value>("TheFrontEnd").unwrap_or(Value::Nil);
                    let the_sim = g.raw_get::<Value>("TheSim").unwrap_or(Value::Nil);
                    let point = g.raw_get::<Value>("Point").unwrap_or(Value::Nil);
                    let the_gi = g.raw_get::<Value>("TheGlobalInstance").unwrap_or(Value::Nil);
                    let Value::Table(enabled) = self_mm.get::<Value>("enabledmods")? else {
                        return Ok(());
                    };
                    let Value::Function(get_mod) = self_mm.get::<Value>("GetMod")? else {
                        return Ok(());
                    };
                    let mut modnames = Vec::new();
                    for v in enabled.sequence_values::<String>() {
                        modnames.push(v?);
                    }
                    for mn in modnames {
                        let active_flag = acts.get(&mn).cloned();
                        if active_flag
                            .as_ref()
                            .is_some_and(|f| !f.load(Ordering::SeqCst))
                        {
                            continue;
                        }
                        let Value::Table(mod_tbl) =
                            get_mod.call::<Value>((self_mm.clone(), mn.clone()))?
                        else {
                            continue;
                        };
                        let _ = mod_tbl.raw_set("TheFrontEnd", the_fe.clone());
                        let _ = mod_tbl.raw_set("TheSim", the_sim.clone());
                        let _ = mod_tbl.raw_set("Point", point.clone());
                        let _ = mod_tbl.raw_set("TheGlobalInstance", the_gi.clone());
                        let Ok(Value::Table(pif)) = mod_tbl.raw_get::<Value>("postinitfns") else {
                            continue;
                        };
                        let Ok(Value::Table(fns_tbl)) = pif.raw_get::<Value>("GamePostInit") else {
                            continue;
                        };
                        let rep_opt = reps.get(&mn).cloned();
                        for fn_item in fns_tbl.sequence_values::<Value>() {
                            if let Value::Function(modfn) = fn_item? {
                                if active_flag
                                    .as_ref()
                                    .is_some_and(|f| !f.load(Ordering::SeqCst))
                                {
                                    break;
                                }
                                if let Err(e) = modfn.call::<()>(()) {
                                    if let Some(ref r) = rep_opt {
                                        record_callback_error(r, &format!("{mn}:GamePostInit"), e);
                                    }
                                }
                            }
                        }
                    }
                    Ok(())
                })?,
            )?;
        }
    }

    // Wrap `ModManager:RegisterPrefabs()` when official `LoadPrefabFile` is present so each
    // mod's `PrefabFiles` load directly with explicit `active_mod_slot` ownership (avoiding
    // `runmodfn`'s Lua 5.1/LuaJIT `unpack(arg)` nil-hole trap at `scripts/mods.lua:657` where
    // `arg[2]` is `nil`). Minimal synthetic hosts without `LoadPrefabFile` keep their stub.
    if matches!(globals.get::<Value>("LoadPrefabFile")?, Value::Function(_)) {
        if let Ok(Value::Table(mm)) = globals.raw_get::<Value>("ModManager") {
            let active_rp = active_mod_slot;
            let ctx_rp = active_ctx_slot;
            let reps_rp = reports_arc;
            let acts_rp = actives_arc;
            let bundles_rp = rollback_bundles;
            let ledger_rp = action_delta_ledger;
            let rledger_rp = rpc_delta_ledger;
            let prov_rp = provenance_ledger;
            let committed_rp = committed_mods;
            let budget_rp = budget;
            let published_rp: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
            let orig_rp = mm.get::<Value>("RegisterPrefabs")?;
            if matches!(orig_rp, Value::Function(_)) {
                let wrapped_rp = lua.create_function(move |lua, self_mm: Table| -> mlua::Result<()> {
                    let mods_enabled: bool = lua
                        .globals()
                        .raw_get::<Value>("MODS_ENABLED")
                        .ok()
                        .and_then(|v| v.as_boolean())
                        .unwrap_or(false);
                    if !mods_enabled {
                        return Ok(());
                    }
                    let Value::Table(enabled) = self_mm.get::<Value>("enabledmods")? else {
                        return Err(mlua::Error::RuntimeError(
                            "ModManager:RegisterPrefabs missing enabledmods table".to_string(),
                        ));
                    };
                    let Value::Function(get_mod) = self_mm.get::<Value>("GetMod")? else {
                        return Err(mlua::Error::RuntimeError(
                            "ModManager:RegisterPrefabs missing GetMod function".to_string(),
                        ));
                    };
                    let Value::Function(lpf) = lua.globals().get::<Value>("LoadPrefabFile")? else {
                        return Err(mlua::Error::RuntimeError(
                            "ModManager:RegisterPrefabs missing LoadPrefabFile function".to_string(),
                        ));
                    };
                    let Value::Function(loadfile_fn) = lua.globals().get::<Value>("loadfile")? else {
                        return Err(mlua::Error::RuntimeError(
                            "ModManager:RegisterPrefabs missing loadfile function".to_string(),
                        ));
                    };
                    // Official `Prefab` is a DST `Class(...)` table with `__call`, not a plain function.
                    let prefab_ctor: Value = lua.globals().get::<Value>("Prefab")?;
                    if !matches!(prefab_ctor, Value::Function(_) | Value::Table(_)) {
                        return Err(mlua::Error::RuntimeError(format!(
                            "ModManager:RegisterPrefabs invalid Prefab constructor type: {}",
                            prefab_ctor.type_name()
                        )));
                    }
                    // P1-02: prefer constructor-owned `Prefab.is_instance` (official `class.lua:200-201`).
                    let prefab_is_instance: Option<Function> = match &prefab_ctor {
                        Value::Table(t) => match t.raw_get::<Value>("is_instance")? {
                            Value::Function(f) => Some(f),
                            _ => None,
                        },
                        _ => None,
                    };
                    let Value::Function(reg_single) =
                        lua.globals().get::<Value>("RegisterSinglePrefab")?
                    else {
                        return Err(mlua::Error::RuntimeError(
                            "ModManager:RegisterPrefabs missing RegisterSinglePrefab function"
                                .to_string(),
                        ));
                    };
                    let Value::Table(global_prefabs) = lua.globals().get::<Value>("Prefabs")? else {
                        return Err(mlua::Error::RuntimeError(
                            "ModManager:RegisterPrefabs missing global Prefabs table".to_string(),
                        ));
                    };
                    let loaded_prefabs: Option<Table> = match self_mm.get::<Value>("loadedprefabs")? {
                        Value::Table(t) => Some(t),
                        _ => None,
                    };
                    let the_sim: Option<Table> = match lua.globals().raw_get::<Value>("TheSim")? {
                        Value::Table(t) => Some(t),
                        _ => None,
                    };
                    let prefab_defs: Option<Table> =
                        match lua.globals().raw_get::<Value>("PREFABDEFINITIONS")? {
                            Value::Table(t) => Some(t),
                            _ => None,
                        };

                    let mut modnames = Vec::new();
                    for v in enabled.sequence_values::<String>() {
                        modnames.push(v?);
                    }
                    let native_state = lua
                        .app_data_ref::<crate::server_env::NativeSimStateHandle>()
                        .map(|h| Arc::clone(&h.0));
                    let mut any_failed = false;
                    for mn in modnames {
                        // P2-04: idempotent per already-published mod on repeated RegisterPrefabs().
                        if published_rp
                            .lock()
                            .ok()
                            .is_some_and(|set| set.contains(&mn))
                        {
                            continue;
                        }
                        let active_flag = acts_rp.get(&mn).cloned();
                        if active_flag
                            .as_ref()
                            .is_some_and(|f| !f.load(Ordering::SeqCst))
                        {
                            continue;
                        }
                        let mod_val: Value = match get_mod.call((self_mm.clone(), mn.clone())) {
                            Ok(v) => v,
                            Err(e) => {
                                any_failed = true;
                                if let Some(bundle) =
                                    bundles_rp.lock().ok().and_then(|mut m| m.remove(&mn))
                                {
                                    execute_mod_rollback_bundle(
                                        lua,
                                        &self_mm,
                                        &committed_rp,
                                        &ledger_rp,
                                        &rledger_rp,
                                        &prov_rp,
                                        &acts_rp,
                                        Vec::new(),
                                        bundle,
                                    );
                                } else if let Some(f) = active_flag {
                                    f.store(false, Ordering::SeqCst);
                                }
                                if let Some(r) = reps_rp.get(&mn) {
                                    if let Ok(mut rep) = r.lock() {
                                        rep.error = Some(format!("RegisterPrefabs GetMod error: {e}"));
                                    }
                                }
                                continue;
                            }
                        };
                        let Value::Table(mod_tbl) = mod_val else {
                            continue;
                        };
                        let mod_root = format!("mods/{mn}/");
                        // P1-01: reuse the single VM-wide `budget_rp` across prefab staging,
                        // publication, AND nested callbacks so inner guards never reset the
                        // outer instruction counter, hook, or sticky cancellation flag!
                        let mod_budget = Arc::clone(&budget_rp);
                        let prefab_loaded_before = snapshot_package_loaded_keys(lua);
                        let mod_loading_phase = Arc::new(AtomicBool::new(true));
                        let mod_ih = bundles_rp
                            .lock()
                            .ok()
                            .and_then(|m| m.get(&mn).map(|b| Arc::clone(&b.input_handles)))
                            .unwrap_or_else(|| Arc::new(Mutex::new(Vec::new())));
                        let mod_rep = reps_rp
                            .get(&mn)
                            .cloned()
                            .unwrap_or_else(|| Arc::new(Mutex::new(ModLoadReport::default())));
                        let mod_active_arc = active_flag
                            .clone()
                            .unwrap_or_else(|| Arc::new(AtomicBool::new(true)));

                        // P1-02 & P2-03: keep `VmBudget::enter`, `ModNameGuard`, AND `ActiveCtxSlot`
                        // (with live `loading_phase = true` and live `bundle.input_handles`) active
                        // across BOTH staging AND publication, then drop before rollback runs.
                        let mut prev_global_prefabs: Vec<(String, Value)> = Vec::new();
                        let mut prev_prefab_defs: Vec<(String, Value)> = Vec::new();
                        let mut seen_global_keys: HashSet<String> = HashSet::new();
                        let mut seen_def_keys: HashSet<String> = HashSet::new();
                        let prev_native_reg_len = native_state
                            .as_ref()
                            .and_then(|s| s.lock().ok().map(|g| g.registered_prefabs.len()));
                        let prev_native_load_len = native_state
                            .as_ref()
                            .and_then(|s| s.lock().ok().map(|g| g.loaded_prefabs.len()));
                        let prev_lua_loaded_len = loaded_prefabs.as_ref().map(|lp| lp.raw_len());
                        let mut touched_mod_prefabs = false;

                        let tx_res: mlua::Result<usize> = {
                            let _active_guard = ActiveModGuard::enter(
                                &active_rp,
                                &ctx_rp,
                                mn.clone(),
                                ActiveModCtx {
                                    mod_name: mn.clone(),
                                    report: Arc::clone(&mod_rep),
                                    mod_active: Arc::clone(&mod_active_arc),
                                    loading_phase: Arc::clone(&mod_loading_phase),
                                    budget: Arc::clone(&mod_budget),
                                    callback_max_ops,
                                    input_handles: Some(Arc::clone(&mod_ih)),
                                },
                            );
                            let _budget_guard = mod_budget.enter(lua, prefab_max_ops)?;

                            // Stage and validate all prefabs before mutating `Prefabs` / native state.
                            let mut staged: Vec<(String, Table)> = Vec::new();
                            let mut registered_files = 0usize;
                            let res = (|| -> mlua::Result<usize> {
                                if let Ok(Value::Table(pf_tbl)) =
                                    mod_tbl.raw_get::<Value>("PrefabFiles")
                                {
                                    let mut paths = Vec::new();
                                    for p in pf_tbl.sequence_values::<String>() {
                                        paths.push(p?);
                                    }
                                    for p in paths {
                                        let target = format!("prefabs/{p}");
                                        let (chunk_val, load_err): (Value, Value) =
                                            loadfile_fn.call(target.as_str())?;
                                        let Value::Function(chunk_fn) = chunk_val else {
                                            return Err(mlua::Error::RuntimeError(format!(
                                                "Could not load prefab file '{target}': {load_err:?}"
                                            )));
                                        };
                                        let ret_vals: MultiValue = chunk_fn.call(())?;
                                        let mut valid_in_file = 0usize;
                                        for item in ret_vals {
                                            let Value::Table(pf) = item else {
                                                continue;
                                            };
                                            // Reject spoofed tables via constructor-owned `Prefab.is_instance`.
                                            let is_prefab: bool = match &prefab_is_instance {
                                                Some(is_inst) => is_inst
                                                    .call::<bool>(pf.clone())
                                                    .unwrap_or(false),
                                                None => false,
                                            };
                                            if !is_prefab {
                                                return Err(mlua::Error::RuntimeError(format!(
                                                    "prefab file '{p}' returned non-Prefab table"
                                                )));
                                            }
                                            // P2-06: require `fn` to be nil, function, or callable table (`__call`).
                                            if !is_lua_callable_or_nil(&pf.raw_get::<Value>("fn")?)
                                            {
                                                return Err(mlua::Error::RuntimeError(format!(
                                                    "prefab file '{p}' returned Prefab with non-callable fn"
                                                )));
                                            }
                                            let Ok(name) = pf.raw_get::<String>("name") else {
                                                return Err(mlua::Error::RuntimeError(format!(
                                                    "prefab file '{p}' returned Prefab without string name"
                                                )));
                                            };
                                            if name.is_empty() {
                                                return Err(mlua::Error::RuntimeError(format!(
                                                    "prefab file '{p}' returned Prefab with empty name"
                                                )));
                                            }
                                            staged.push((name, pf));
                                            valid_in_file += 1;
                                        }
                                        if valid_in_file > 0 {
                                            registered_files += 1;
                                        } else {
                                            return Err(mlua::Error::RuntimeError(format!(
                                                "prefab file '{p}' returned zero valid Prefab objects"
                                            )));
                                        }
                                    }
                                }
                                // P1-02: check sticky cancellation BEFORE committing staged prefabs!
                                if mod_budget.is_cancelled() {
                                    return Err(mlua::Error::RuntimeError(
                                        "mod instruction budget exceeded".to_string(),
                                    ));
                                }

                                // Atomically publish validated staged prefabs with full journal.
                                touched_mod_prefabs = true;
                                let mod_prefabs = lua.create_table()?;
                                mod_tbl.raw_set("Prefabs", mod_prefabs.clone())?;
                                mod_tbl.raw_set("LoadPrefabFile", lpf.clone())?;
                                let prefabnames = lua.create_table()?;
                                let mut idx = 1i64;
                                for (name, pf) in staged {
                                    pf.raw_set("search_asset_first_path", mod_root.as_str())?;
                                    if seen_global_keys.insert(name.clone()) {
                                        let prev = global_prefabs
                                            .raw_get::<Value>(name.as_str())
                                            .unwrap_or(Value::Nil);
                                        prev_global_prefabs.push((name.clone(), prev));
                                    }
                                    // P1-03: journal `PREFABDEFINITIONS[name]` from `PREFABDEFINITIONS` itself.
                                    if let Some(ref pdefs) = prefab_defs {
                                        if seen_def_keys.insert(name.clone()) {
                                            let prev_d = pdefs
                                                .raw_get::<Value>(name.as_str())
                                                .unwrap_or(Value::Nil);
                                            prev_prefab_defs.push((name.clone(), prev_d));
                                        }
                                    }
                                    reg_single.call::<()>(pf.clone())?;
                                    if let Some(ref pdefs) = prefab_defs {
                                        pdefs.raw_set(name.as_str(), pf.clone())?;
                                    }
                                    mod_prefabs.raw_set(name.as_str(), pf.clone())?;
                                    global_prefabs.raw_set(name.as_str(), pf)?;
                                    prefabnames.raw_set(idx, name)?;
                                    idx += 1;
                                }
                                let assets = mod_tbl.raw_get::<Value>("Assets")?;
                                let default_name = format!("MOD_{mn}");
                                let ctor_args =
                                    (default_name.as_str(), Value::Nil, assets, prefabnames, true);
                                let default_pref: Value = match &prefab_ctor {
                                    Value::Function(f) => f.call(ctor_args)?,
                                    Value::Table(t) => t.call(ctor_args)?,
                                    _ => unreachable!(),
                                };
                                if let Value::Table(ref dp) = default_pref {
                                    dp.raw_set("search_asset_first_path", mod_root.as_str())?;
                                }
                                if seen_global_keys.insert(default_name.clone()) {
                                    let prev = global_prefabs
                                        .raw_get::<Value>(default_name.as_str())
                                        .unwrap_or(Value::Nil);
                                    prev_global_prefabs.push((default_name.clone(), prev));
                                }
                                if let Some(ref pdefs) = prefab_defs {
                                    if seen_def_keys.insert(default_name.clone()) {
                                        let prev_d = pdefs
                                            .raw_get::<Value>(default_name.as_str())
                                            .unwrap_or(Value::Nil);
                                        prev_prefab_defs.push((default_name.clone(), prev_d));
                                    }
                                }
                                reg_single.call::<()>(default_pref)?;
                                if let Some(ref sim) = the_sim {
                                    if let Ok(Value::Function(load_pf)) =
                                        sim.get::<Value>("LoadPrefabs")
                                    {
                                        let list = lua.create_table()?;
                                        list.raw_set(1, default_name.as_str())?;
                                        load_pf.call::<()>((sim.clone(), list))?;
                                    }
                                }
                                if let Some(ref lp) = loaded_prefabs {
                                    let next_i = (lp.raw_len() + 1) as i64;
                                    lp.raw_set(next_i, default_name)?;
                                }
                                if mod_budget.is_cancelled() {
                                    return Err(mlua::Error::RuntimeError(
                                        "mod instruction budget exceeded".to_string(),
                                    ));
                                }
                                Ok(registered_files)
                            })();
                            mod_loading_phase.store(false, Ordering::SeqCst);
                            res
                        };

                        match tx_res {
                            Ok(registered_files) => {
                                if let Ok(mut pub_set) = published_rp.lock() {
                                    pub_set.insert(mn.clone());
                                }
                                if let Some(rep) = reps_rp.get(&mn) {
                                    if let Ok(mut r) = rep.lock() {
                                        r.prefab_files_registered = registered_files;
                                    }
                                }
                                if let Ok(mut map) = bundles_rp.lock() {
                                    map.remove(&mn);
                                }
                            }
                            Err(err) => {
                                any_failed = true;
                                for (k, prev) in prev_global_prefabs.into_iter().rev() {
                                    let _ = global_prefabs.raw_set(k.as_str(), prev);
                                }
                                if let Some(ref pdefs) = prefab_defs {
                                    for (k, prev_d) in prev_prefab_defs.into_iter().rev() {
                                        let _ = pdefs.raw_set(k.as_str(), prev_d);
                                    }
                                }
                                if let (Some(ref lp), Some(prev_len)) =
                                    (&loaded_prefabs, prev_lua_loaded_len)
                                {
                                    let cur_len = lp.raw_len();
                                    for i in (prev_len + 1)..=cur_len {
                                        let _ = lp.raw_set(i as i64, Value::Nil);
                                    }
                                }
                                if let Some(ref st) = native_state {
                                    if let Ok(mut g) = st.lock() {
                                        if let Some(n) = prev_native_reg_len {
                                            g.registered_prefabs.truncate(n);
                                        }
                                        if let Some(n) = prev_native_load_len {
                                            g.loaded_prefabs.truncate(n);
                                        }
                                    }
                                }
                                if touched_mod_prefabs {
                                    let _ = mod_tbl.raw_set("Prefabs", lua.create_table()?);
                                }
                                let extra_loaded_keys =
                                    collect_owned_package_loaded_entries(lua, &prefab_loaded_before);
                                if let Some(bundle) =
                                    bundles_rp.lock().ok().and_then(|mut m| m.remove(&mn))
                                {
                                    execute_mod_rollback_bundle(
                                        lua,
                                        &self_mm,
                                        &committed_rp,
                                        &ledger_rp,
                                        &rledger_rp,
                                        &prov_rp,
                                        &acts_rp,
                                        extra_loaded_keys,
                                        bundle,
                                    );
                                } else {
                                    invalidate_owned_package_loaded_keys(
                                        lua,
                                        &mn,
                                        &extra_loaded_keys,
                                        &prov_rp,
                                        &acts_rp,
                                    );
                                    if let Some(f) = active_flag {
                                        f.store(false, Ordering::SeqCst);
                                    }
                                    let _ = rollback_input_handlers(&mod_ih);
                                }
                                if let Some(rep) = reps_rp.get(&mn) {
                                    if let Ok(mut r) = rep.lock() {
                                        r.prefab_files_registered = 0;
                                        r.error = Some(format!("RegisterPrefabs error: {err}"));
                                    }
                                }
                            }
                        }
                    }

                    // P2-04: rebuild enabled-mod & server-mod queries on EVERY failure path.
                    if any_failed {
                        let mut live_all = Vec::new();
                        let mut live_srv = Vec::new();
                        if let Ok(Value::Table(en)) = self_mm.get::<Value>("enabledmods") {
                            let kmi_opt = lua.globals().get::<Table>("KnownModIndex").ok();
                            for v in en.sequence_values::<String>() {
                                if let Ok(mn) = v {
                                    let is_cli = kmi_opt
                                        .as_ref()
                                        .and_then(|kmi| {
                                            kmi.get::<Function>("GetModInfo")
                                                .ok()
                                                .and_then(|f| f.call::<Table>((kmi.clone(), mn.as_str())).ok())
                                        })
                                        .and_then(|info| info.raw_get::<bool>("client_only_mod").ok())
                                        .unwrap_or(false);
                                    live_all.push(mn.clone());
                                    if !is_cli {
                                        live_srv.push(mn);
                                    }
                                }
                            }
                        }
                        if let Ok(Value::Table(kmi)) = lua.globals().get::<Value>("KnownModIndex") {
                            let all_copy = live_all.clone();
                            let _ = kmi.raw_set(
                                "GetModsToLoad",
                                lua.create_function(move |lua, _args: MultiValue| {
                                    let out = lua.create_table()?;
                                    for (i, n) in all_copy.iter().enumerate() {
                                        out.raw_set((i + 1) as i64, n.as_str())?;
                                    }
                                    Ok(out)
                                })?,
                            );
                            let all_copy2 = live_all.clone();
                            let _ = kmi.raw_set(
                                "GetEnabledMods",
                                lua.create_function(move |lua, _args: MultiValue| {
                                    let out = lua.create_table()?;
                                    for (i, n) in all_copy2.iter().enumerate() {
                                        out.raw_set((i + 1) as i64, n.as_str())?;
                                    }
                                    Ok(out)
                                })?,
                            );
                        }
                        let _ = install_mod_name_queries(lua, &live_all, &live_srv);
                    }
                    Ok(())
                })?;
                mm.raw_set("RegisterPrefabs", wrapped_rp)?;
            }
        }
    }
    Ok(())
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
        mut mod_runtime: WorkshopModRuntime,
    ) -> Result<Self, LuaError> {
        let base_vfs = Arc::new(
            VirtualFs::open(vfs.install().clone())
                .map_err(|e| LuaError::Provider(e.to_string()))?,
        );
        // P2-07: evaluate modinfos, mount enabled Workshop mods, and execute any
        // `modworldgenmain.lua` inside the worldgen VM BEFORE generating the world!
        mod_runtime.evaluate_and_sort_modinfos();
        let mut wg_vfs = VirtualFs::open(vfs.install().clone())
            .map_err(|e| LuaError::Provider(e.to_string()))?;
        mod_runtime.mount_into_vfs(&mut wg_vfs)?;
        let wg_vfs = Arc::new(wg_vfs);
        let provider: Arc<dyn ScriptProvider> = Arc::clone(&base_vfs) as Arc<dyn ScriptProvider>;
        let wg_rt = LuaRuntime::new(provider)?;
        let output = wg_rt.generate_world_with_hook(worldgen_cfg, |lua| {
            mod_runtime.run_worldgen_mods(lua, &wg_vfs)
        })?;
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

        // P1-02: sync live callback errors recorded during Start().
        mod_runtime.sync_report();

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
    pub fn mod_report(&self) -> ModRuntimeReport {
        self.mod_runtime.report_live()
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

        // P1-03: snapshot native live GUIDs independently of Lua `Ents` before `SpawnPrefab`.
        let prev_native_guids: HashSet<u32> = lock_entities(&self.bridge.entities)?
            .iter_live()
            .map(|rec| rec.guid)
            .collect();

        // P2-04: record every GUID for which Lua `OnRemoveEntity` ran (while `Ents[guid]` was
        // present) so even if `ent:Remove()` throws after decrementing `NumEnts` and clearing
        // `Ents[guid]`, native retirement never decrements `NumEnts` a second time.
        let lua_removed_guids: Arc<Mutex<HashSet<u32>>> = Arc::new(Mutex::new(HashSet::new()));
        struct ScopedOnRemoveSpy<'a> {
            lua: &'a Lua,
            orig: Value,
        }
        impl Drop for ScopedOnRemoveSpy<'_> {
            fn drop(&mut self) {
                let _ = self.lua.globals().raw_set("OnRemoveEntity", self.orig.clone());
            }
        }
        let orig_on_remove = self
            .runtime
            .lua()
            .globals()
            .raw_get::<Value>("OnRemoveEntity")
            .unwrap_or(Value::Nil);
        let _on_remove_spy = if let Value::Function(ref orig_fn) = orig_on_remove {
            let orig_c = orig_fn.clone();
            let rec_c = Arc::clone(&lua_removed_guids);
            if let Ok(spy) = self.runtime.lua().create_function(
                move |lua, args: MultiValue| -> mlua::Result<MultiValue> {
                    if let Some(g_val) = args.front() {
                        let guid_opt = match g_val {
                            Value::Integer(i) if *i > 0 => Some(*i as u32),
                            Value::Number(f) if *f > 0.0 && f.is_finite() => Some(*f as u32),
                            _ => None,
                        };
                        if let Some(g) = guid_opt {
                            let had_entry = lua
                                .globals()
                                .raw_get::<Value>("Ents")
                                .ok()
                                .and_then(|v| match v {
                                    Value::Table(t) => t.raw_get::<Value>(g as i64).ok(),
                                    _ => None,
                                })
                                .is_some_and(|v| !matches!(v, Value::Nil));
                            if had_entry {
                                if let Ok(mut set) = rec_c.lock() {
                                    set.insert(g);
                                }
                            }
                        }
                    }
                    orig_c.call::<MultiValue>(args)
                },
            ) {
                let _ = self.runtime.lua().globals().raw_set("OnRemoveEntity", spy);
                Some(ScopedOnRemoveSpy {
                    lua: self.runtime.lua(),
                    orig: orig_on_remove,
                })
            } else {
                None
            }
        } else {
            None
        };

        // P1-05 & P2-03: snapshot `AllPlayers` + `Ents` GUIDs before `SpawnPrefab`,
        // detect whether `player_common` already fired `ms_playerspawn` (avoid double emit),
        // and tear down ALL newly created entities / `AllPlayers` entries on any failure.
        let spawn_res: Result<u32, LuaError> = (|| {
            let guid_val: Value = self
                .runtime
                .lua()
                .load(
                    r#"
                    local prefab, userid, display_name = ...
                    local prev_all = {}
                    if type(rawget(_G, "AllPlayers")) == "table" then
                        for _, p in ipairs(AllPlayers) do prev_all[p] = true end
                    end
                    local prev_ents = {}
                    if type(rawget(_G, "Ents")) == "table" then
                        for guid, _ in pairs(Ents) do prev_ents[guid] = true end
                    end
                    local player = nil
                    local saw_playerspawn = false
                    local spawn_listener = nil
                    local w = rawget(_G, "TheWorld")
                    if w ~= nil and w.ListenForEvent ~= nil then
                        spawn_listener = function(_src, data)
                            if type(data) == "table" and (
                                (player ~= nil and data == player)
                                or (player == nil and data.GUID ~= nil and not prev_ents[data.GUID])
                                or (userid ~= "" and data.userid == userid)
                            ) then
                                saw_playerspawn = true
                            end
                        end
                        w:ListenForEvent("ms_playerspawn", spawn_listener)
                    end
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
                        elseif w ~= nil and w.components ~= nil and w.components.playerspawner ~= nil then
                            w.components.playerspawner:SpawnAtNextLocation(w, player)
                        elseif player.Transform ~= nil then
                            player.Transform:SetPosition(0, 0, 0)
                        end
                        if not saw_playerspawn and w ~= nil and w.PushEvent ~= nil then
                            w:PushEvent("ms_playerspawn", player)
                        end
                        if type(rawget(_G, "AllPlayers")) == "table" then
                            local found = false
                            for _, p in ipairs(AllPlayers) do
                                if p == player then found = true break end
                            end
                            if not found then
                                table.insert(AllPlayers, player)
                            end
                        end
                    end, function(e) return tostring(e) end)
                    if spawn_listener ~= nil and w ~= nil and w.RemoveEventCallback ~= nil then
                        pcall(function() w:RemoveEventCallback("ms_playerspawn", spawn_listener) end)
                    end
                    if not ok then
                        if type(rawget(_G, "AllPlayers")) == "table" then
                            for i = #AllPlayers, 1, -1 do
                                local p = AllPlayers[i]
                                if not prev_all[p] then
                                    table.remove(AllPlayers, i)
                                end
                            end
                        end
                        if type(rawget(_G, "Ents")) == "table" then
                            local to_remove = {}
                            for guid, ent in pairs(Ents) do
                                if not prev_ents[guid] then
                                    table.insert(to_remove, { guid = guid, ent = ent })
                                end
                            end
                            for _, item in ipairs(to_remove) do
                                if item.ent ~= nil and item.ent.Remove ~= nil then
                                    pcall(function() item.ent:Remove() end)
                                end
                                -- P2-03: keep `Ents[guid]` intact while `OnRemoveEntity` runs so
                                -- `NumEnts` and update tables clean up properly before nil-ing.
                                if Ents[item.guid] ~= nil then
                                    if type(rawget(_G, "OnRemoveEntity")) == "function" then
                                        pcall(OnRemoveEntity, item.guid)
                                    end
                                    Ents[item.guid] = nil
                                end
                                for _, tname in ipairs({
                                    "UpdatingEnts",
                                    "NewUpdatingEnts",
                                    "WallUpdatingEnts",
                                    "NewWallUpdatingEnts",
                                    "StaticUpdatingEnts",
                                    "NewStaticUpdatingEnts",
                                }) do
                                    local t = rawget(_G, tname)
                                    if type(t) == "table" then t[item.guid] = nil end
                                end
                            end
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
            // P1-03: retire EVERY newly allocated native entity + purge its netvars even if
            // Lua `ent:Remove()` threw or bypassed `Ents`.
            let new_native_guids: Vec<u32> = lock_entities(&self.bridge.entities)
                .map(|store| {
                    store
                        .iter_live()
                        .map(|rec| rec.guid)
                        .filter(|g| !prev_native_guids.contains(g))
                        .collect()
                })
                .unwrap_or_default();
            for guid in new_native_guids {
                let already_dec = lua_removed_guids
                    .lock()
                    .map(|set| set.contains(&guid))
                    .unwrap_or(false);
                crate::entity_bridge::force_retire_entity_and_netvars_with_flag(
                    self.runtime.lua(),
                    &self.bridge,
                    guid,
                    already_dec,
                );
            }
            drop(_on_remove_spy);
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
        // P1-02: sync callback errors triggered during player spawn.
        self.mod_runtime.sync_report();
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
        let res: Result<SimTickTelemetry, LuaError> = (|| {
            let lua = self.runtime.lua();

            let update_fn: Option<Function> = match lua.globals().get::<Value>("Update")? {
                Value::Function(f) => Some(f),
                _ => None,
            };
            let static_update_fn: Option<Function> =
                match lua.globals().get::<Value>("StaticUpdate")? {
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
        })();

        // P2-04: sync live callback errors on EVERY exit path (including error exits via `?`)
        // and record attributable tick dispatch failures before returning `Err`.
        if let Err(ref e) = res {
            self.mod_runtime
                .report
                .postinit_errors
                .push(format!("step_ticks: {e}"));
        }
        self.mod_runtime.sync_report();
        res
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

fn parse_search_first_mod_and_prefix(raw: &str) -> Option<(String, String)> {
    let mut clean = raw.trim().replace('\\', "/");
    while let Some(r) = clean.strip_prefix("../").or_else(|| clean.strip_prefix("./")) {
        clean = r.to_string();
    }
    while let Some(r) = clean.strip_prefix('/') {
        clean = r.to_string();
    }
    if clean.len() >= 5 && clean.as_bytes()[..5].eq_ignore_ascii_case(b"mods/") {
        let rest = &clean[5..];
        let (mn, sub) = rest.split_once('/').unwrap_or((rest, ""));
        if !mn.is_empty() && !sub.split('/').any(|seg| seg == "..") && !sub.contains('\0') {
            return Some((mn.to_string(), sub.trim_matches('/').to_string()));
        }
    }
    None
}

fn parse_search_first_mod(raw: &str) -> Option<String> {
    parse_search_first_mod_and_prefix(raw).map(|(mn, _)| mn)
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
    // P2-07: evaluated Lua `modinfo.lua` values + official DST defaults are authoritative.
    let _ = meta;
    info.raw_set("name", eval.name.as_deref().unwrap_or(""))?;
    info.raw_set("version", eval.version.as_deref().unwrap_or(""))?;
    info.raw_set("author", eval.author.as_deref().unwrap_or(""))?;
    if let Some(ref desc) = eval.description {
        info.raw_set("description", desc.as_str())?;
    }
    info.raw_set("priority", eval.priority.filter(|p| p.is_finite()).unwrap_or(0.0))?;
    info.raw_set("api_version", eval.api_version.unwrap_or(0))?;
    info.raw_set("api_version_dst", eval.api_version_dst.unwrap_or(0))?;
    info.raw_set("dst_compatible", eval.dst_compatible.unwrap_or(false))?;
    info.raw_set("client_only_mod", eval.client_only_mod.unwrap_or(false))?;
    info.raw_set(
        "all_clients_require_mod",
        eval.all_clients_require_mod.unwrap_or(false),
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

fn build_mod_file_index(
    mods: &[WorkshopModInfo],
) -> Result<HashMap<String, HashMap<String, String>>, LuaError> {
    let mut index = HashMap::with_capacity(mods.len());
    for m in mods {
        let mod_name = canonical_mod_name(&m.workshop_id);
        let mut files = HashMap::new();
        let canon_root = std::fs::canonicalize(&m.root_path).map_err(|e| {
            LuaError::Provider(format!(
                "canonicalize mod root '{}': {e}",
                m.root_path.display()
            ))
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
    provenance_ledger: Arc<Mutex<ModuleProvenanceLedger>>,
) -> Result<(), LuaError> {
    let globals = lua.globals();

    let is_committed = {
        let cm_arc = Arc::clone(&committed_mods);
        move |mn: &str| -> bool {
            let cname = canonical_mod_name(mn);
            cm_arc
                .lock()
                .map(|set| set.contains(&cname))
                .unwrap_or(false)
        }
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

    // P2-04: honor DST's `resolvefilepath(filepath, force_path_search, search_first_path)`
    // and never fabricate fake nonexistent paths when an asset is missing.
    {
        let idx = Arc::clone(&mod_index);
        let bv = Arc::clone(&base_vfs);
        let mod_list = mod_names.clone();
        let cm = is_committed.clone();
        let active = Arc::clone(&active_mod_slot);

        let resolve_opt = {
            let idx = Arc::clone(&idx);
            let bv = Arc::clone(&bv);
            let mod_list = mod_list.clone();
            let cm = cm.clone();
            let active = Arc::clone(&active);
            move |raw: &str, search_first: Option<&str>| -> Option<String> {
                if raw.is_empty() || raw.contains('\0') {
                    return None;
                }
                if let Some(sfp) = search_first {
                    if let Some((mn, prefix)) = parse_search_first_mod_and_prefix(sfp) {
                        if cm(&mn) {
                            if !prefix.is_empty() {
                                let trimmed = raw.trim_start_matches(['/', '\\']).replace('\\', "/");
                                let prefixed = format!("{prefix}/{trimmed}");
                                if let Some(exact) = lookup_indexed_mod_file(&idx, &mn, &prefixed) {
                                    return Some(format!("mods/{mn}/{exact}"));
                                }
                            }
                            if let Some(exact) = lookup_indexed_mod_file(&idx, &mn, raw) {
                                return Some(format!("mods/{mn}/{exact}"));
                            }
                        }
                    }
                }
                if let Some((mn, inner)) = parse_mod_vfs_path(raw) {
                    if cm(&mn) {
                        if let Some(exact) = lookup_indexed_mod_file(&idx, &mn, &inner) {
                            return Some(format!("mods/{mn}/{exact}"));
                        }
                    }
                    return None;
                }
                if let Ok(guard) = active.lock() {
                    if let Some(ref cur) = *guard {
                        if cm(cur) {
                            if let Some(exact) = lookup_indexed_mod_file(&idx, cur, raw) {
                                return Some(format!("mods/{cur}/{exact}"));
                            }
                        }
                    }
                }
                let clean = raw.replace('\\', "/");
                // P2-05: exact normalized path existence check (NO script/suffix alias fallback!).
                if bv.exists_exact(&clean) {
                    return Some(clean);
                }
                for mn in &mod_list {
                    if !cm(mn) {
                        continue;
                    }
                    if let Some(exact) = lookup_indexed_mod_file(&idx, mn, &clean) {
                        return Some(format!("mods/{mn}/{exact}"));
                    }
                }
                None
            }
        };

        let ro1 = resolve_opt.clone();
        globals.set(
            "resolvefilepath",
            lua.create_function(
                move |_, (raw, _force, search_first): (String, Option<bool>, Option<String>)| {
                    if let Some(found) = ro1(&raw, search_first.as_deref()) {
                        Ok(found)
                    } else {
                        Err(mlua::Error::RuntimeError(format!(
                            "Could not find an asset matching {raw} in any of the search paths."
                        )))
                    }
                },
            )?,
        )?;
        let ro2 = resolve_opt.clone();
        globals.set(
            "resolvefilepath_soft",
            lua.create_function(
                move |lua, (raw, _force, search_first): (String, Option<bool>, Option<String>)| {
                    match ro2(&raw, search_first.as_deref()) {
                        Some(found) => Ok(Value::String(lua.create_string(&found)?)),
                        None => Ok(Value::Nil),
                    }
                },
            )?,
        )?;
        globals.set(
            "softresolvefilepath",
            lua.create_function(
                move |lua, (raw, _force, search_first): (String, Option<bool>, Option<String>)| {
                    match resolve_opt(&raw, search_first.as_deref()) {
                        Some(found) => Ok(Value::String(lua.create_string(&found)?)),
                        None => Ok(Value::Nil),
                    }
                },
            )?,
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

    install_mod_vfs_package_loader(
        lua,
        vfs,
        base_vfs,
        mod_index,
        committed_mods,
        mod_names,
        active_mod_slot,
        Some(provenance_ledger),
    )
}

#[allow(clippy::too_many_arguments)]
fn install_mod_vfs_package_loader(
    lua: &Lua,
    vfs: Arc<VirtualFs>,
    base_vfs: Arc<VirtualFs>,
    mod_index: Arc<HashMap<String, HashMap<String, String>>>,
    committed_mods: Arc<Mutex<HashSet<String>>>,
    mod_names: Vec<String>,
    active_mod_slot: Arc<Mutex<Option<String>>>,
    provenance_ledger: Option<Arc<Mutex<ModuleProvenanceLedger>>>,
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
        let v = vfs;
        let bv = base_vfs;
        let idx = mod_index;
        let mods_order = mod_names;
        let active = active_mod_slot;
        let cm = is_committed;
        let prov = provenance_ledger;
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
                                    if let Some(ref p) = prov {
                                        if let Ok(mut pl) = p.lock() {
                                            pl.record_load(
                                                &module,
                                                Some(cur.clone()),
                                                ModuleSource::ModPrivate,
                                            );
                                        }
                                    }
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
                    if let Some(ref p) = prov {
                        if let Ok(mut pl) = p.lock() {
                            pl.record_load(&module, None, ModuleSource::BaseVfs);
                        }
                    }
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
                                if let Some(ref p) = prov {
                                    if let Ok(mut pl) = p.lock() {
                                        pl.record_load(
                                            &module,
                                            Some(mn.clone()),
                                            ModuleSource::ModPrivate,
                                        );
                                    }
                                }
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

#[allow(clippy::too_many_arguments)]
fn install_safe_mod_globals(
    lua: &Lua,
    vfs: Arc<VirtualFs>,
    base_vfs: Arc<VirtualFs>,
    mod_index: Arc<HashMap<String, HashMap<String, String>>>,
    committed_mods: Arc<Mutex<HashSet<String>>>,
    ordered_mod_names: Vec<String>,
    active_mod_slot: Arc<Mutex<Option<String>>>,
    allow_client_only_in_headless: bool,
    active_ctx: Arc<Mutex<Option<ActiveModCtx>>>,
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

    // P1-01: mod-aware read-only VFS `loadfile` (enforces traversal/`\0`/`\x1b` checks
    // while enabling official `LoadPrefabFile("prefabs/...", nil, MODS_ROOT..modname.."/")`).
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
                    if raw.contains('\0') {
                        return Ok((
                            Value::Nil,
                            Value::String(lua.create_string("loadfile path denied")?),
                        ));
                    }
                    let try_mod_file = |mn: &str, rel: &str| -> Result<Option<(String, Vec<u8>)>, String> {
                        let is_ok = committed_mods
                            .lock()
                            .map(|s| s.contains(&canonical_mod_name(mn)))
                            .unwrap_or(false);
                        if !is_ok {
                            return Ok(None);
                        }
                        let mut cands = Vec::with_capacity(4);
                        let mut clean = rel.trim().replace('\\', "/");
                        while let Some(r) = clean.strip_prefix("./").or_else(|| clean.strip_prefix('/')) {
                            clean = r.to_string();
                        }
                        let with_lua = if clean.to_ascii_lowercase().ends_with(".lua") {
                            clean.clone()
                        } else {
                            format!("{clean}.lua")
                        };
                        cands.push(format!("scripts/{with_lua}"));
                        cands.push(with_lua);
                        cands.push(clean);
                        for cand in cands {
                            if let Some(exact) = lookup_indexed_mod_file(&mod_index, mn, &cand) {
                                match read_mod_script_bytes(&vfs, mn, &exact, MAX_MOD_SCRIPT_BYTES) {
                                    Ok(b) => return Ok(Some((format!("@mods/{mn}/{exact}"), b))),
                                    Err(LuaError::NotFound(_)) => continue,
                                    Err(e) => return Err(e.to_string()),
                                }
                            }
                        }
                        Ok(None)
                    };

                    // 1. Explicit `mods/<mn>/...` path.
                    if let Some((mn, inner)) = parse_mod_vfs_path(&raw) {
                        match try_mod_file(&mn, &inner) {
                            Ok(Some((chunk, bytes))) => {
                                let clean = strip_utf8_bom_bytes(&bytes);
                                return match load_mod_lua_with_compat(lua, clean, &chunk) {
                                    Ok(f) => Ok((Value::Function(f), Value::Nil)),
                                    Err(e) => Ok((Value::Nil, Value::String(lua.create_string(e.to_string())?))),
                                };
                            }
                            Ok(None) => {
                                return Ok((
                                    Value::Nil,
                                    Value::String(lua.create_string(format!("mod file not found: {raw}"))?),
                                ));
                            }
                            Err(msg) => {
                                return Ok((Value::Nil, Value::String(lua.create_string(&msg)?)));
                            }
                        }
                    }

                    // Reject traversal outside explicit `mods/` prefixes.
                    if raw.split(['/', '\\']).any(|seg| seg == "..") {
                        return Ok((
                            Value::Nil,
                            Value::String(lua.create_string("loadfile path denied")?),
                        ));
                    }

                    // 2. Active owning mod (set by `LoadPrefabFile` guard or `modmain`/`modimport`).
                    let active_opt = active_mod_slot.lock().ok().and_then(|g| g.clone());
                    if let Some(ref cur) = active_opt {
                        match try_mod_file(cur, &raw) {
                            Ok(Some((chunk, bytes))) => {
                                let clean = strip_utf8_bom_bytes(&bytes);
                                return match load_mod_lua_with_compat(lua, clean, &chunk) {
                                    Ok(f) => Ok((Value::Function(f), Value::Nil)),
                                    Err(e) => Ok((Value::Nil, Value::String(lua.create_string(e.to_string())?))),
                                };
                            }
                            Ok(None) => {}
                            Err(msg) => {
                                return Ok((Value::Nil, Value::String(lua.create_string(&msg)?)));
                            }
                        }
                    }

                    // 3. Official base `scripts.zip`.
                    let canonical = crate::normalize_script_path(&raw);
                    match bv.read_script_bytes(&canonical) {
                        Ok(bytes) => {
                            let clean = strip_utf8_bom_bytes(&bytes);
                            return match load_lua_bytes_with_upval_compat(lua, clean, &format!("@{canonical}")) {
                                Ok(func) => Ok((Value::Function(func), Value::Nil)),
                                Err(e) => Ok((Value::Nil, Value::String(lua.create_string(e.to_string())?))),
                            };
                        }
                        Err(opendst_vfs::VfsError::NotFound(_)) => {}
                        Err(e) => {
                            return Ok((
                                Value::Nil,
                                Value::String(lua.create_string(e.to_string())?),
                            ));
                        }
                    }

                    // 4. Fallback: committed Workshop mods in priority order.
                    for mn in &ordered_mod_names {
                        if active_opt.as_deref() == Some(mn.as_str()) {
                            continue;
                        }
                        match try_mod_file(mn, &raw) {
                            Ok(Some((chunk, bytes))) => {
                                let clean = strip_utf8_bom_bytes(&bytes);
                                return match load_mod_lua_with_compat(lua, clean, &chunk) {
                                    Ok(f) => Ok((Value::Function(f), Value::Nil)),
                                    Err(e) => Ok((Value::Nil, Value::String(lua.create_string(e.to_string())?))),
                                };
                            }
                            Ok(None) => {}
                            Err(msg) => {
                                return Ok((Value::Nil, Value::String(lua.create_string(&msg)?)));
                            }
                        }
                    }

                    Ok((
                        Value::Nil,
                        Value::String(lua.create_string(format!("script not found: {raw}"))?),
                    ))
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
        if let Value::Function(orig_sps) = the_sim.get::<Value>("SetPersistentString")? {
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
    // P1-03: intercept ALL 10 official `scripts/input.lua:115-153` registration methods
    // (honoring metatables via `.get(...)`), gate/budget/attribute callbacks via `ActiveModCtx`,
    // and track rollback handles only during the active mod-loading transaction.
    for method in [
        "AddTextInputHandler",
        "AddKeyUpHandler",
        "AddKeyDownHandler",
        "AddKeyHandler",
        "AddMouseButtonHandler",
        "AddMoveHandler",
        "AddControlHandler",
        "AddGeneralControlHandler",
        "AddControlMappingHandler",
        "AddGestureHandler",
    ] {
        let orig = the_input.get::<Value>(method)?;
        let ac = Arc::clone(&active_ctx);
        let ih = Arc::clone(&active_input_handles);
        let method_name = method.to_string();
        the_input.raw_set(
            method,
            lua.create_function(move |lua, mut args: MultiValue| -> mlua::Result<Value> {
                let ctx_opt = ac.lock().ok().and_then(|g| g.clone());
                let track_rollback = ctx_opt
                    .as_ref()
                    .is_some_and(|c| c.loading_phase.load(Ordering::SeqCst));
                if let Some(ref ctx) = ctx_opt {
                    if let Ok(mut r) = ctx.report.lock() {
                        r.key_handlers_added += 1;
                    }
                    let mut items: Vec<Value> = args.into_iter().collect();
                    if let Some(pos) = items.iter().rposition(|v| matches!(v, Value::Function(_))) {
                        if let Value::Function(cb) = items[pos].clone() {
                            let gated = wrap_gated_callback(
                                lua,
                                cb,
                                Arc::clone(&ctx.mod_active),
                                Arc::clone(&ctx.report),
                                Arc::clone(&ctx.budget),
                                ctx.callback_max_ops,
                                format!("{}:TheInput.{method_name}", ctx.mod_name),
                            )?;
                            items[pos] = Value::Function(gated);
                        }
                    }
                    args = items.into_iter().collect();
                }
                let res = if let Value::Function(ref f) = orig {
                    f.call::<Value>(args)?
                } else {
                    let h = lua.create_table()?;
                    h.raw_set("Remove", lua.create_function(|_, _s: Value| Ok(()))?)?;
                    Value::Table(h)
                };
                if track_rollback {
                    if let Value::Table(ref handle_tbl) = res {
                        let target_ih = ctx_opt
                            .as_ref()
                            .and_then(|c| c.input_handles.as_ref())
                            .unwrap_or(&ih);
                        if let Ok(mut list) = target_ih.lock() {
                            list.push(handle_tbl.clone());
                        }
                    }
                }
                Ok(res)
            })?,
        )?;
    }

    Ok(())
}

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
            function mm:GetServerModsNames()
                return self:GetEnabledServerModNames()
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
            -- P2-05: ensure server-mod queries always exclude client_only_mod entries.
            function ModManager:GetEnabledServerModNames()
                local out = {}
                for _, mn in ipairs(self.enabledmods) do
                    local info = KnownModIndex:GetModInfo(mn)
                    if not info.client_only_mod then table.insert(out, mn) end
                end
                return out
            end
            function ModManager:GetServerModsNames()
                return self:GetEnabledServerModNames()
            end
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
    entries: &[(
        WorkshopModInfo,
        Table,
        Table,
        Arc<Mutex<ModLoadReport>>,
        Arc<AtomicBool>,
        bool,
    )],
    config_overrides: &HashMap<String, ModConfigOverride>,
) -> Result<(), LuaError> {
    let kmi: Table = lua.globals().get("KnownModIndex")?;
    let savedata: Table = kmi.get("savedata")?;
    let known_mods: Table = savedata.get("known_mods")?;

    let order_tbl = lua.create_table()?;
    let mut order_idx = 1i64;
    for (m, modinfo_tbl, _env, _rep, _active, succeeded) in entries {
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

fn install_mod_name_queries(
    lua: &Lua,
    all_enabled_names: &[String],
    server_enabled_names: &[String],
) -> Result<(), LuaError> {
    let globals = lua.globals();
    let all_vec = all_enabled_names.to_vec();
    let srv_vec = server_enabled_names.to_vec();
    if let Value::Table(the_sim) = globals.raw_get::<Value>("TheSim")? {
        the_sim.raw_set(
            "GetModDirectoryNames",
            lua.create_function(move |lua, _self: Value| {
                let tbl = lua.create_table()?;
                for (i, n) in all_vec.iter().enumerate() {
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
        // P2-05: exclude `client_only_mod` entries from server-mod queries.
        the_net.raw_set(
            "GetServerModNames",
            lua.create_function(move |lua, _self: Value| {
                let tbl = lua.create_table()?;
                for (i, n) in srv_vec.iter().enumerate() {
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
    mod_active: Arc<AtomicBool>,
    mod_committed: Arc<AtomicBool>,
    active_mod_slot: Arc<Mutex<Option<String>>>,
    action_delta_ledger: Arc<Mutex<ActionKeyDeltaLedger>>,
    active_ctor_patches: Arc<Mutex<Vec<CtorPatchRecord>>>,
    active_brain_patches: Arc<Mutex<Vec<BrainPatchRecord>>>,
    rpc_delta_ledger: Arc<Mutex<RpcDeltaLedger>>,
    active_comp_actions: Arc<Mutex<Vec<StagedComponentAction>>>,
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

    // P1-02 & P2-01: Wrap `AddAction` to gate action `fn`s, deep-snapshot `ACTIONS[id]` +
    // `STRINGS.ACTIONS[id]` + in-place `Action` tables, and record undo entries BEFORE calling
    // official `AddAction`.
    if let Value::Function(orig_add_action) = env.raw_get::<Value>("AddAction")? {
        let rep_c = Arc::clone(&rep);
        let ledger_c = Arc::clone(&action_delta_ledger);
        let active_c = Arc::clone(&mod_active);
        let b_c = Arc::clone(&budget);
        let mn = mod_name.to_string();
        env.raw_set(
            "AddAction",
            lua.create_function(move |lua, args: MultiValue| -> mlua::Result<Value> {
                if let Ok(mut r) = rep_c.lock() {
                    r.actions_added += 1;
                }
                let mut items: Vec<Value> = args.into_iter().collect();
                let (action_id, target_tbl_opt) = match items.first() {
                    Some(Value::String(s)) => (Some(s.to_str()?.to_string()), None),
                    Some(Value::Table(t)) => (
                        t.raw_get::<Option<String>>("id").ok().flatten(),
                        Some(t.clone()),
                    ),
                    _ => (None, None),
                };
                // Snapshot BEFORE calling `orig_add_action` (both raw identity and deep clone).
                let prior_snap = match (&action_id, lua.globals().raw_get::<Value>("ACTIONS")?) {
                    (Some(id), Value::Table(actions)) => {
                        let raw_pa = actions.raw_get::<Value>(id.as_str())?;
                        let mut seen = HashMap::new();
                        let pa_clone = deep_clone_lua_value(lua, raw_pa.clone(), 8, &mut seen);
                        let (raw_ps, ps_clone) = match lua.globals().raw_get::<Value>("STRINGS")? {
                            Value::Table(s) => match s.raw_get::<Value>("ACTIONS")? {
                                Value::Table(sa) => {
                                    let raw = sa.raw_get::<Value>(id.as_str())?;
                                    let mut seen2 = HashMap::new();
                                    let cl = deep_clone_lua_value(lua, raw.clone(), 8, &mut seen2);
                                    (Some(raw), Some(cl))
                                }
                                _ => (None, None),
                            },
                            _ => (None, None),
                        };
                        let target_snap = target_tbl_opt
                            .as_ref()
                            .and_then(|t| snapshot_table_shallow_deep(lua, t));
                        Some((
                            id.clone(),
                            raw_pa,
                            pa_clone,
                            raw_ps,
                            ps_clone,
                            target_tbl_opt.clone(),
                            target_snap,
                        ))
                    }
                    _ => None,
                };
                // Gate action `fn` callback (supports 3-arg `AddAction(id, str, fn)` and table `action.fn`).
                if let Some(Value::Table(ref t)) = target_tbl_opt.as_ref().map(|t| Value::Table(t.clone())) {
                    if let Ok(Value::Function(cb)) = t.raw_get::<Value>("fn") {
                        let gated = wrap_gated_callback(
                            lua,
                            cb,
                            Arc::clone(&active_c),
                            Arc::clone(&rep_c),
                            Arc::clone(&b_c),
                            callback_max_ops,
                            format!("{mn}:AddAction({})", action_id.as_deref().unwrap_or("?")),
                        )?;
                        t.raw_set("fn", gated)?;
                    }
                } else if items.len() >= 3 {
                    if let Value::Function(cb) = items[2].clone() {
                        let gated = wrap_gated_callback(
                            lua,
                            cb,
                            Arc::clone(&active_c),
                            Arc::clone(&rep_c),
                            Arc::clone(&b_c),
                            callback_max_ops,
                            format!("{mn}:AddAction({})", action_id.as_deref().unwrap_or("?")),
                        )?;
                        items[2] = Value::Function(gated);
                    }
                }
                let ret = match orig_add_action.call::<Value>(items.into_iter().collect::<MultiValue>()) {
                    Ok(v) => v,
                    Err(err) => {
                        if let Some((id, raw_pa, _, raw_ps, _, target_tbl, target_snap)) = prior_snap {
                            if let (Some(ref target), Some(ref snap)) = (&target_tbl, &target_snap) {
                                restore_table_from_snapshot(target, snap);
                            }
                            if let Ok(Value::Table(actions)) = lua.globals().raw_get::<Value>("ACTIONS") {
                                let _ = actions.raw_set(id.as_str(), raw_pa);
                            }
                            if let (Ok(Value::Table(s)), Some(ps)) = (lua.globals().raw_get::<Value>("STRINGS"), raw_ps) {
                                if let Ok(Value::Table(sa)) = s.raw_get::<Value>("ACTIONS") {
                                    let _ = sa.raw_set(id.as_str(), ps);
                                }
                            }
                        }
                        return Err(err);
                    }
                };
                if let Some((id, prev_action, prev_action_clone, prev_str, prev_str_clone, target_tbl, target_tbl_snapshot)) = prior_snap {
                    let written_action = lua
                        .globals()
                        .raw_get::<Value>("ACTIONS")
                        .ok()
                        .and_then(|v| match v {
                            Value::Table(t) => t.raw_get::<Value>(id.as_str()).ok(),
                            _ => None,
                        })
                        .unwrap_or(Value::Nil);
                    let written_str = lua
                        .globals()
                        .raw_get::<Value>("STRINGS")
                        .ok()
                        .and_then(|v| match v {
                            Value::Table(s) => s.raw_get::<Value>("ACTIONS").ok(),
                            _ => None,
                        })
                        .and_then(|v| match v {
                            Value::Table(sa) => sa.raw_get::<Value>(id.as_str()).ok(),
                            _ => None,
                        });
                    if let Ok(mut ledger) = ledger_c.lock() {
                        ledger.push(ActionDeltaEntry {
                            id,
                            owner: mn.clone(),
                            prev_action,
                            prev_action_clone,
                            written_action,
                            prev_str,
                            prev_str_clone,
                            written_str,
                            target_tbl,
                            target_tbl_snapshot,
                        });
                    }
                }
                Ok(ret)
            })?,
        )?;
    }

    // P1-04 & P2-02: Stage `AddComponentAction` calls before commit (flushed atomically on commit),
    // and register IMMEDIATELY once `mod_committed` is true. Always wrap `fn` with `mod_active` + budget!
    {
        let ca_list = Arc::clone(&active_comp_actions);
        let active_flag = Arc::clone(&mod_active);
        let committed_flag = Arc::clone(&mod_committed);
        let rep_c = Arc::clone(&rep);
        let b_c = Arc::clone(&budget);
        let mn = mod_name.to_string();
        env.raw_set(
            "AddComponentAction",
            lua.create_function(
                move |lua, (actiontype, component, fn_val): (Value, Value, Value)| -> mlua::Result<()> {
                    let wrapped_fn = match fn_val {
                        Value::Function(cb) => {
                            let flag = Arc::clone(&active_flag);
                            let rep_cb = Arc::clone(&rep_c);
                            let b_cb = Arc::clone(&b_c);
                            let label = format!("{mn}:AddComponentAction");
                            Value::Function(wrap_gated_callback(
                                lua,
                                cb,
                                flag,
                                rep_cb,
                                b_cb,
                                callback_max_ops,
                                label,
                            )?)
                        }
                        other => other,
                    };
                    if committed_flag.load(Ordering::SeqCst) {
                        if !active_flag.load(Ordering::SeqCst) {
                            return Ok(());
                        }
                        let global_add_ca = lua.globals().raw_get::<Value>("AddComponentAction")?;
                        if let Value::Function(add_ca) = global_add_ca {
                            add_ca.call::<()>((actiontype, component, wrapped_fn, mn.as_str()))?;
                        }
                        return Ok(());
                    }
                    if let Ok(mut list) = ca_list.lock() {
                        list.push(StagedComponentAction {
                            actiontype,
                            component,
                            fn_val: wrapped_fn,
                            mod_name: mn.clone(),
                        });
                    }
                    Ok(())
                },
            )?,
        )?;
    }

    // P1-02: Gate & track `AddBrainPostInit` (including on preloaded brain classes).
    if let Value::Function(orig_brain_pi) = env.raw_get::<Value>("AddBrainPostInit")? {
        let bp_list = Arc::clone(&active_brain_patches);
        let active_flag = Arc::clone(&mod_active);
        let rep_c = Arc::clone(&rep);
        let b_c = Arc::clone(&budget);
        let mn = mod_name.to_string();
        env.raw_set(
            "AddBrainPostInit",
            lua.create_function(
                move |lua, (brain, fn_val): (String, Function)| -> mlua::Result<Value> {
                    let gated = wrap_gated_callback(
                        lua,
                        fn_val,
                        Arc::clone(&active_flag),
                        Arc::clone(&rep_c),
                        Arc::clone(&b_c),
                        callback_max_ops,
                        format!("{mn}:AddBrainPostInit({brain})"),
                    )?;
                    let ret = orig_brain_pi.call::<Value>((brain.clone(), gated.clone()))?;
                    let loaded_key = format!("brains/{brain}");
                    if let Ok(Value::Table(pkg)) = lua.globals().raw_get::<Value>("package") {
                        if let Ok(Value::Table(loaded)) = pkg.raw_get::<Value>("loaded") {
                            if let Ok(Value::Table(brain_tbl)) =
                                loaded.raw_get::<Value>(loaded_key.as_str())
                            {
                                if let Ok(mut list) = bp_list.lock() {
                                    list.push(BrainPatchRecord {
                                        brain_tbl,
                                        added_fn: gated,
                                    });
                                }
                            }
                        }
                    }
                    Ok(ret)
                },
            )?,
        )?;
    }

    // P1-02: Gate & rollback `AddModRPCHandler`, `AddClientModRPCHandler`, `AddShardModRPCHandler`.
    for (fn_name, rpc_global, handlers_global) in [
        ("AddModRPCHandler", "MOD_RPC", "MOD_RPC_HANDLERS"),
        (
            "AddClientModRPCHandler",
            "CLIENT_MOD_RPC",
            "CLIENT_MOD_RPC_HANDLERS",
        ),
        (
            "AddShardModRPCHandler",
            "SHARD_MOD_RPC",
            "SHARD_MOD_RPC_HANDLERS",
        ),
    ] {
        let orig_rpc = env.raw_get::<Value>(fn_name)?;
        if !matches!(orig_rpc, Value::Function(_)) {
            continue;
        }
        let rh_list = Arc::clone(&rpc_delta_ledger);
        let active_flag = Arc::clone(&mod_active);
        let rep_c = Arc::clone(&rep);
        let b_c = Arc::clone(&budget);
        let mn = mod_name.to_string();
        let hook_name = fn_name.to_string();
        let rpc_tbl_name = rpc_global.to_string();
        let handlers_tbl_name = handlers_global.to_string();
        env.raw_set(
            fn_name,
            lua.create_function(move |lua, args: MultiValue| -> mlua::Result<Value> {
                let mut items: Vec<Value> = args.into_iter().collect();
                // P2-01: strictly validate exact 3-arg `(namespace, name, fn)` across ALL 3 RPC
                // families BEFORE calling any official registrar (zero permissive fallback!).
                if items.len() != 3 {
                    return Err(mlua::Error::RuntimeError(format!(
                        "{hook_name}: expected exactly 3 arguments (namespace, name, fn), got {}",
                        items.len()
                    )));
                }
                let ns_str = match &items[0] {
                    Value::String(s) => {
                        let st = s.to_str()?;
                        if st.is_empty() {
                            return Err(mlua::Error::RuntimeError(format!(
                                "{hook_name}: namespace must be a non-empty string"
                            )));
                        }
                        st.to_string()
                    }
                    _ => {
                        return Err(mlua::Error::RuntimeError(format!(
                            "{hook_name}: namespace must be a string"
                        )));
                    }
                };
                let name_str = match &items[1] {
                    Value::String(s) => {
                        let st = s.to_str()?;
                        if st.is_empty() {
                            return Err(mlua::Error::RuntimeError(format!(
                                "{hook_name}: rpc name must be a non-empty string"
                            )));
                        }
                        st.to_string()
                    }
                    _ => {
                        return Err(mlua::Error::RuntimeError(format!(
                            "{hook_name}: rpc name must be a string"
                        )));
                    }
                };
                if !matches!(items[2], Value::Function(_)) {
                    return Err(mlua::Error::RuntimeError(format!(
                        "{hook_name}: handler must be a function"
                    )));
                }
                let (ns_opt, name_opt, fn_pos) = (Some(ns_str), Some(name_str), Some(2usize));
                let mut added_fn_opt: Option<Function> = None;
                if let Some(pos) = fn_pos {
                    if let Value::Function(cb) = items[pos].clone() {
                        let gated = wrap_gated_callback(
                            lua,
                            cb,
                            Arc::clone(&active_flag),
                            Arc::clone(&rep_c),
                            Arc::clone(&b_c),
                            callback_max_ops,
                            format!("{mn}:{hook_name}"),
                        )?;
                        items[pos] = Value::Function(gated.clone());
                        added_fn_opt = Some(gated);
                    }
                }
                let Value::Function(ref orig_f) = orig_rpc else {
                    unreachable!()
                };
                // P1-01: snapshot actual local upvalue `RPC_QUEUE_RATE_LIMIT` via trusted
                // host-side `RawDebugUpvalues` (never exposing `debug.setupvalue` to Lua!).
                let raw_dbg = lua.app_data_ref::<crate::RawDebugUpvalues>().map(|r| r.clone());
                let upval_rate_limit: Option<(Function, i64, Value)> = if rpc_tbl_name == "MOD_RPC" {
                    let find_upval = |target_fn: &Function| -> Option<(Function, i64, Value)> {
                        let rd = raw_dbg.as_ref()?;
                        for idx in 1i64..=32 {
                            let Ok((nv, val)) =
                                rd.getup.call::<(Value, Value)>((target_fn.clone(), idx))
                            else {
                                break;
                            };
                            if matches!(nv, Value::Nil) {
                                break;
                            }
                            if let Value::String(s) = nv {
                                if s.to_str().ok().as_deref() == Some("RPC_QUEUE_RATE_LIMIT") {
                                    return Some((target_fn.clone(), idx, val));
                                }
                            }
                        }
                        None
                    };
                    find_upval(orig_f).or_else(|| {
                        lua.globals()
                            .raw_get::<Value>(hook_name.as_str())
                            .ok()
                            .and_then(|v| match v {
                                Value::Function(gf) => find_upval(&gf),
                                _ => None,
                            })
                    })
                } else {
                    None
                };
                // P1-02: use metatable-aware `.get()`/`.set()` and lowercase canonical keys to
                // match official `scripts/networkclientrpc.lua:1839-1884` (`__index_lower` /
                // `__newindex_lower`), and snapshot global `RPC_QUEUE_RATE_LIMIT` as fallback.
                let ns_key_opt = ns_opt.as_ref().map(|s| s.to_ascii_lowercase());
                let rpc_key_opt = name_opt.as_ref().map(|s| s.to_ascii_lowercase());
                let prev_rate_limit: Option<f64> = if rpc_tbl_name == "MOD_RPC" {
                    lua.globals()
                        .get::<Value>("RPC_QUEUE_RATE_LIMIT")
                        .ok()
                        .and_then(|v| match v {
                            Value::Number(f) => Some(f),
                            Value::Integer(i) => Some(i as f64),
                            _ => None,
                        })
                } else {
                    None
                };
                let (prev_ns_existed, prev_rpc_entry, prev_handlers_len) =
                    match (&ns_key_opt, &rpc_key_opt) {
                        (Some(ns_k), Some(rpc_k)) => {
                            let root_opt = lua
                                .globals()
                                .raw_get::<Value>(rpc_tbl_name.as_str())
                                .ok()
                                .and_then(|v| match v {
                                    Value::Table(root) => Some(root),
                                    _ => None,
                                });
                            let ns_tbl_opt = root_opt
                                .as_ref()
                                .and_then(|r| r.get::<Value>(ns_k.as_str()).ok())
                                .and_then(|v| match v {
                                    Value::Table(t) => Some(t),
                                    _ => None,
                                });
                            let h_len = lua
                                .globals()
                                .raw_get::<Value>(handlers_tbl_name.as_str())
                                .ok()
                                .and_then(|v| match v {
                                    Value::Table(root) => root.get::<Value>(ns_k.as_str()).ok(),
                                    _ => None,
                                })
                                .and_then(|v| match v {
                                    Value::Table(t) => Some(t.raw_len()),
                                    _ => None,
                                })
                                .unwrap_or(0);
                            let existed = ns_tbl_opt.is_some();
                            let prev = ns_tbl_opt
                                .and_then(|t| t.get::<Value>(rpc_k.as_str()).ok())
                                .unwrap_or(Value::Nil);
                            (existed, prev, h_len)
                        }
                        _ => (false, Value::Nil, 0),
                    };
                let call_res = orig_f.call::<Value>(items.into_iter().collect::<MultiValue>());
                if let Err(err) = call_res {
                    // P2-01: undo any partial handler/namespace/rate-limiter mutations on error.
                    if let (Some(ns_k), Some(rpc_k)) = (ns_key_opt, rpc_key_opt) {
                        if let (Ok(Value::Table(rpc_root)), Ok(Value::Table(h_root))) = (
                            lua.globals().raw_get::<Value>(rpc_tbl_name.as_str()),
                            lua.globals().raw_get::<Value>(handlers_tbl_name.as_str()),
                        ) {
                            if !prev_ns_existed {
                                let _ = rpc_root.set(ns_k.as_str(), Value::Nil);
                                let _ = h_root.set(ns_k.as_str(), Value::Nil);
                            } else {
                                if let Ok(Value::Table(ns_t)) = rpc_root.get::<Value>(ns_k.as_str()) {
                                    let _ = ns_t.set(rpc_k.as_str(), prev_rpc_entry);
                                }
                                if let Ok(Value::Table(ht)) = h_root.get::<Value>(ns_k.as_str()) {
                                    let cur_len = ht.raw_len();
                                    for idx in (prev_handlers_len + 1)..=cur_len {
                                        let _ = ht.raw_set(idx as i64, Value::Nil);
                                    }
                                }
                            }
                        }
                    }
                    if let (Some(ref rd), Some((ref uf, idx, ref val))) =
                        (&raw_dbg, &upval_rate_limit)
                    {
                        let _ = rd.setup.call::<()>((uf.clone(), *idx, val.clone()));
                    } else if let Some(prev_limit) = prev_rate_limit {
                        let _ = lua.globals().set("RPC_QUEUE_RATE_LIMIT", prev_limit);
                    }
                    return Err(err);
                }
                let ret = call_res?;
                if let (Some(ns_k), Some(rpc_k), Some(added_fn)) =
                    (ns_key_opt, rpc_key_opt, added_fn_opt)
                {
                    let rpc_root_opt = lua
                        .globals()
                        .raw_get::<Value>(rpc_tbl_name.as_str())
                        .ok()
                        .and_then(|v| match v {
                            Value::Table(t) => Some(t),
                            _ => None,
                        });
                    let handlers_root_opt = lua
                        .globals()
                        .raw_get::<Value>(handlers_tbl_name.as_str())
                        .ok()
                        .and_then(|v| match v {
                            Value::Table(t) => Some(t),
                            _ => None,
                        });
                    if let (Some(rpc_root_tbl), Some(handlers_root_tbl)) =
                        (rpc_root_opt, handlers_root_opt)
                    {
                        let rpc_ns_opt = rpc_root_tbl
                            .get::<Value>(ns_k.as_str())
                            .ok()
                            .and_then(|v| match v {
                                Value::Table(t) => Some(t),
                                _ => None,
                            });
                        let handlers_ns_opt = handlers_root_tbl
                            .get::<Value>(ns_k.as_str())
                            .ok()
                            .and_then(|v| match v {
                                Value::Table(t) => Some(t),
                                _ => None,
                            });
                        if let (Some(rpc_ns_tbl), Some(handlers_ns_tbl)) =
                            (rpc_ns_opt, handlers_ns_opt)
                        {
                            if let Ok(Value::Table(entry)) = rpc_ns_tbl.get::<Value>(rpc_k.as_str())
                            {
                                if let Ok(added_index) = entry.get::<i64>("id") {
                                    let upval_rate_limit_delta = match (&raw_dbg, &upval_rate_limit)
                                    {
                                        (Some(rd), Some((uf, idx, before_v))) => {
                                            let before_n = lua_num_to_f64(before_v);
                                            let after_n = rd
                                                .getup
                                                .call::<(Value, Value)>((uf.clone(), *idx))
                                                .ok()
                                                .and_then(|(_, av)| lua_num_to_f64(&av));
                                            match (before_n, after_n) {
                                                (Some(b), Some(a)) => {
                                                    Some((uf.clone(), *idx, a - b))
                                                }
                                                _ => None,
                                            }
                                        }
                                        _ => None,
                                    };
                                    let global_rate_limit_delta = if rpc_tbl_name == "MOD_RPC" {
                                        let after_n = lua
                                            .globals()
                                            .get::<Value>("RPC_QUEUE_RATE_LIMIT")
                                            .ok()
                                            .and_then(|v| lua_num_to_f64(&v));
                                        match (prev_rate_limit, after_n) {
                                            (Some(b), Some(a)) => Some(a - b),
                                            _ => None,
                                        }
                                    } else {
                                        None
                                    };
                                    if let Ok(mut list) = rh_list.lock() {
                                        list.push(RpcDeltaEntry {
                                            key: RpcLedgerKey {
                                                family: rpc_tbl_name.clone(),
                                                ns_key: ns_k,
                                                rpc_key: rpc_k,
                                            },
                                            owner: mn.clone(),
                                            rpc_root_tbl,
                                            handlers_root_tbl,
                                            prev_ns_existed,
                                            rpc_ns_tbl,
                                            prev_rpc_entry,
                                            written_rpc_entry: Value::Table(entry),
                                            handlers_ns_tbl,
                                            added_index,
                                            added_fn,
                                            global_rate_limit_delta,
                                            upval_rate_limit_delta,
                                        });
                                    }
                                }
                            }
                        }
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

    // P1-03: Replace `AddClassPostConstruct` and `AddGlobalClassPostConstruct` with
    // transactional `_ctor` patch tracking + `mod_active` gate + budgeted callback isolation.
    install_class_post_construct_hook(
        lua,
        &env,
        mod_name,
        Arc::clone(&rep),
        Arc::clone(&mod_active),
        Arc::clone(&active_ctor_patches),
        Arc::clone(&budget),
        callback_max_ops,
    )?;

    // Remaining postinit hooks with `mod_active` gate + `pcall` + op budget + attribution.
    wrap_hook_with_budgeted_callback(lua, &env, "AddPrefabPostInit", mod_name, &rep, &mod_active, &budget, callback_max_ops, |r| r.prefab_postinits += 1)?;
    wrap_hook_with_budgeted_callback(lua, &env, "AddPrefabPostInitAny", mod_name, &rep, &mod_active, &budget, callback_max_ops, |r| r.prefab_postinits += 1)?;
    wrap_hook_with_budgeted_callback(lua, &env, "AddPlayerPostInit", mod_name, &rep, &mod_active, &budget, callback_max_ops, |r| r.player_postinits += 1)?;
    wrap_hook_with_budgeted_callback(lua, &env, "AddComponentPostInit", mod_name, &rep, &mod_active, &budget, callback_max_ops, |r| r.component_postinits += 1)?;
    wrap_hook_with_budgeted_callback(lua, &env, "AddSimPostInit", mod_name, &rep, &mod_active, &budget, callback_max_ops, |r| r.sim_postinits += 1)?;
    wrap_hook_with_budgeted_callback(lua, &env, "AddGamePostInit", mod_name, &rep, &mod_active, &budget, callback_max_ops, |r| r.game_postinits += 1)?;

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

fn wrap_gated_callback(
    lua: &Lua,
    cb: Function,
    mod_active: Arc<AtomicBool>,
    rep: Arc<Mutex<ModLoadReport>>,
    budget: Arc<VmBudget>,
    callback_max_ops: u32,
    label: String,
) -> mlua::Result<Function> {
    let mod_name = label.split(':').next().unwrap_or("").to_string();
    lua.create_function(move |lua, cb_args: MultiValue| -> mlua::Result<MultiValue> {
        if !mod_active.load(Ordering::SeqCst) {
            return Ok(MultiValue::new());
        }
        // P2-02 & P2-03: unified scoped guard restoring BOTH `ActiveCtxSlot` (with the shared
        // transaction `loading_phase` Arc!) AND `active_mod_slot` so deferred callbacks resolve
        // identically named scripts/assets from their own mod's VFS first!
        let slots = lua
            .app_data_ref::<ActiveCtxSlot>()
            .map(|s| (Arc::clone(&s.0), Arc::clone(&s.1), Arc::clone(&s.2)));
        struct CtxAndModGuard {
            ctx_slot: Option<Arc<Mutex<Option<ActiveModCtx>>>>,
            prev_ctx: Option<ActiveModCtx>,
            mod_slot: Option<Arc<Mutex<Option<String>>>>,
            prev_mod: Option<String>,
        }
        impl Drop for CtxAndModGuard {
            fn drop(&mut self) {
                if let Some(ref s) = self.ctx_slot {
                    if let Ok(mut g) = s.lock() {
                        *g = self.prev_ctx.take();
                    }
                }
                if let Some(ref s) = self.mod_slot {
                    if let Ok(mut g) = s.lock() {
                        *g = self.prev_mod.take();
                    }
                }
            }
        }
        let _ctx_guard = match slots {
            Some((ctx_s, mod_s, shared_loading_phase)) => {
                let prev_ctx = ctx_s.lock().ok().and_then(|mut g| {
                    let inherited_ih = g.as_ref().and_then(|p| p.input_handles.clone());
                    g.replace(ActiveModCtx {
                        mod_name: mod_name.clone(),
                        report: Arc::clone(&rep),
                        mod_active: Arc::clone(&mod_active),
                        loading_phase: shared_loading_phase,
                        budget: Arc::clone(&budget),
                        callback_max_ops,
                        input_handles: inherited_ih,
                    })
                });
                let prev_mod = mod_s.lock().ok().and_then(|mut g| g.replace(mod_name.clone()));
                CtxAndModGuard {
                    ctx_slot: Some(ctx_s),
                    prev_ctx,
                    mod_slot: Some(mod_s),
                    prev_mod,
                }
            }
            None => CtxAndModGuard {
                ctx_slot: None,
                prev_ctx: None,
                mod_slot: None,
                prev_mod: None,
            },
        };
        let _guard = match budget.enter(lua, callback_max_ops) {
            Ok(g) => g,
            Err(e) => {
                record_callback_error(&rep, &label, e);
                return Ok(MultiValue::new());
            }
        };
        match cb.call::<MultiValue>(cb_args) {
            Ok(vals) => Ok(vals),
            Err(e) => {
                record_callback_error(&rep, &label, e);
                Ok(MultiValue::new())
            }
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn install_class_post_construct_hook(
    lua: &Lua,
    env: &Table,
    mod_name: &str,
    rep: Arc<Mutex<ModLoadReport>>,
    mod_active: Arc<AtomicBool>,
    ctor_patches: Arc<Mutex<Vec<CtorPatchRecord>>>,
    budget: Arc<VmBudget>,
    callback_max_ops: u32,
) -> Result<(), LuaError> {
    let apply_patch = move |lua: &Lua,
                       classdef: Table,
                       postfn: Function,
                       label: String,
                       rep: &Arc<Mutex<ModLoadReport>>,
                       mod_active: &Arc<AtomicBool>,
                       patches: &Arc<Mutex<Vec<CtorPatchRecord>>>,
                       budget: &Arc<VmBudget>|
     -> mlua::Result<()> {
        let prior_ctor = classdef.raw_get::<Value>("_ctor")?;
        let gated_post = wrap_gated_callback(
            lua,
            postfn,
            Arc::clone(mod_active),
            Arc::clone(rep),
            Arc::clone(budget),
            callback_max_ops,
            label,
        )?;
        let prior_clone = prior_ctor.clone();
        let active_clone = Arc::clone(mod_active);
        let wrapped_ctor = lua.create_function(
            move |_, args: MultiValue| -> mlua::Result<MultiValue> {
                if let Value::Function(ref orig_ctor) = prior_clone {
                    let _ = orig_ctor.call::<MultiValue>(args.clone())?;
                }
                if active_clone.load(Ordering::SeqCst) {
                    let _ = gated_post.call::<MultiValue>(args)?;
                }
                Ok(MultiValue::new())
            },
        )?;
        classdef.raw_set("_ctor", wrapped_ctor.clone())?;
        if let Ok(mut list) = patches.lock() {
            list.push(CtorPatchRecord {
                classdef,
                wrapped_ctor,
                prior_ctor,
            });
        }
        Ok(())
    };

    // AddClassPostConstruct(package, postfn)
    {
        let orig = env.raw_get::<Value>("AddClassPostConstruct")?;
        let rep_c = Arc::clone(&rep);
        let active_c = Arc::clone(&mod_active);
        let patches_c = Arc::clone(&ctor_patches);
        let b_c = Arc::clone(&budget);
        let mn = mod_name.to_string();
        let has_official = matches!(orig, Value::Function(_))
            && lua
                .globals()
                .raw_get::<Value>("package")
                .ok()
                .and_then(|v| match v {
                    Value::Table(p) => p.raw_get::<Value>("loaded").ok(),
                    _ => None,
                })
                .and_then(|v| match v {
                    Value::Table(l) => l.raw_get::<Value>("modutil").ok(),
                    _ => None,
                })
                .is_some_and(|v| matches!(v, Value::Table(_)));

        env.raw_set(
            "AddClassPostConstruct",
            lua.create_function(move |lua, (pkg, postfn): (String, Function)| -> mlua::Result<Value> {
                if let Ok(mut r) = rep_c.lock() {
                    r.class_postconstructs += 1;
                }
                if has_official {
                    let req_fn: Function = lua.globals().get("require")?;
                    let classdef_val: Value = req_fn.call(pkg.clone())?;
                    let Value::Table(classdef) = classdef_val else {
                        return Err(mlua::Error::RuntimeError(format!(
                            "Class file path '{pkg}' doesn't seem to return a valid class."
                        )));
                    };
                    apply_patch(
                        lua,
                        classdef,
                        postfn,
                        format!("{mn}:AddClassPostConstruct({pkg})"),
                        &rep_c,
                        &active_c,
                        &patches_c,
                        &b_c,
                    )?;
                    return Ok(Value::Nil);
                }
                // Fallback synthetic VM: still gate & wrap the callback in `postinitfns.ClassPostConstruct`.
                let gated = wrap_gated_callback(
                    lua,
                    postfn,
                    Arc::clone(&active_c),
                    Arc::clone(&rep_c),
                    Arc::clone(&b_c),
                    callback_max_ops,
                    format!("{mn}:AddClassPostConstruct({pkg})"),
                )?;
                if let Value::Function(ref f) = orig {
                    f.call::<Value>((pkg, gated))
                } else {
                    Ok(Value::Nil)
                }
            })?,
        )?;
    }

    // AddGlobalClassPostConstruct(package, classname, postfn)
    {
        let orig = env.raw_get::<Value>("AddGlobalClassPostConstruct")?;
        let rep_c = Arc::clone(&rep);
        let active_c = Arc::clone(&mod_active);
        let patches_c = Arc::clone(&ctor_patches);
        let b_c = Arc::clone(&budget);
        let mn = mod_name.to_string();
        let has_official = matches!(orig, Value::Function(_))
            && lua
                .globals()
                .raw_get::<Value>("package")
                .ok()
                .and_then(|v| match v {
                    Value::Table(p) => p.raw_get::<Value>("loaded").ok(),
                    _ => None,
                })
                .and_then(|v| match v {
                    Value::Table(l) => l.raw_get::<Value>("modutil").ok(),
                    _ => None,
                })
                .is_some_and(|v| matches!(v, Value::Table(_)));

        env.raw_set(
            "AddGlobalClassPostConstruct",
            lua.create_function(
                move |lua, (pkg, cls, postfn): (String, String, Function)| -> mlua::Result<Value> {
                    if let Ok(mut r) = rep_c.lock() {
                        r.class_postconstructs += 1;
                    }
                    if has_official {
                        let req_fn: Function = lua.globals().get("require")?;
                        let fallback: Value = req_fn.call(pkg.clone())?;
                        let classdef_val = match lua.globals().raw_get::<Value>(cls.as_str())? {
                            Value::Nil => fallback,
                            other => other,
                        };
                        let Value::Table(classdef) = classdef_val else {
                            return Err(mlua::Error::RuntimeError(format!(
                                "Class '{cls}' wasn't loaded to global from '{pkg}'."
                            )));
                        };
                        apply_patch(
                            lua,
                            classdef,
                            postfn,
                            format!("{mn}:AddGlobalClassPostConstruct({pkg},{cls})"),
                            &rep_c,
                            &active_c,
                            &patches_c,
                            &b_c,
                        )?;
                        return Ok(Value::Nil);
                    }
                    let gated = wrap_gated_callback(
                        lua,
                        postfn,
                        Arc::clone(&active_c),
                        Arc::clone(&rep_c),
                        Arc::clone(&b_c),
                        callback_max_ops,
                        format!("{mn}:AddGlobalClassPostConstruct({pkg},{cls})"),
                    )?;
                    if let Value::Function(ref f) = orig {
                        f.call::<Value>((pkg, cls, gated))
                    } else {
                        Ok(Value::Nil)
                    }
                },
            )?,
        )?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn wrap_hook_with_budgeted_callback<F>(
    lua: &Lua,
    env: &Table,
    fn_name: &str,
    mod_name: &str,
    rep: &Arc<Mutex<ModLoadReport>>,
    mod_active: &Arc<AtomicBool>,
    budget: &Arc<VmBudget>,
    callback_max_ops: u32,
    inc: F,
) -> Result<(), LuaError>
where
    F: Fn(&mut ModLoadReport) + Send + Sync + 'static,
{
    let orig: Value = env.raw_get(fn_name)?;
    let rep_c = Arc::clone(rep);
    let active_c = Arc::clone(mod_active);
    let budget_c = Arc::clone(budget);
    let mod_label = mod_name.to_string();
    let hook_label = fn_name.to_string();

    let wrapped = lua.create_function(move |lua, mut args: MultiValue| -> mlua::Result<Value> {
        if let Ok(mut r) = rep_c.lock() {
            inc(&mut r);
        }
        if let Some(last) = args.pop_back() {
            if let Value::Function(cb) = last {
                let guarded_cb = wrap_gated_callback(
                    lua,
                    cb,
                    Arc::clone(&active_c),
                    Arc::clone(&rep_c),
                    Arc::clone(&budget_c),
                    callback_max_ops,
                    format!("{mod_label}:{hook_label}"),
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
        pif.TaskSetPreInit = {}
        pif.TaskSetPreInitAny = {}
        pif.LevelPreInit = {}
        pif.LevelPreInitAny = {}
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
        env.AddTaskSetPreInit = function(name, fn) table.insert(ensure_list(pif.TaskSetPreInit, name), fn) end
        env.AddTaskSetPreInitAny = function(fn) table.insert(pif.TaskSetPreInitAny, fn) end
        env.AddLevelPreInit = function(name, fn) table.insert(ensure_list(pif.LevelPreInit, name), fn) end
        env.AddLevelPreInitAny = function(fn) table.insert(pif.LevelPreInitAny, fn) end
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
    let vararg_buf;
    let effective = if let Some(patched) = inject_lua51_compat_vararg(src) {
        vararg_buf = patched;
        vararg_buf.as_slice()
    } else {
        src
    };
    match load_lua_bytes_with_upval_compat(lua, effective, chunk_name) {
        Ok(f) => Ok(f),
        Err(err) if err.to_string().contains("invalid escape sequence") => {
            let sanitized = sanitize_lua51_escapes_in_strings(src);
            let sanitized_vararg = inject_lua51_compat_vararg(&sanitized).unwrap_or(sanitized);
            load_lua_bytes_with_upval_compat(lua, &sanitized_vararg, chunk_name).or(Err(err))
        }
        Err(err) => Err(err),
    }
}

/// LuaJIT 2.1 omits Lua 5.1's `LUA_COMPAT_VARARG` implicit `arg` table inside `function(...)`.
/// Inject `local arg = { ... }; arg.n = select("#", ...);` on the exact header line (preserving
/// stack-trace line numbers) ONLY for vararg functions that reference bare identifier `arg`.
fn inject_lua51_compat_vararg(src: &[u8]) -> Option<Vec<u8>> {
    if !src.windows(3).any(|w| w == b"...") || !src.windows(3).any(|w| w == b"arg") {
        return None;
    }

    #[derive(Clone, Copy)]
    struct FnScope {
        is_vararg: bool,
        has_arg_param: bool,
        local_arg_active: bool,
        needs_arg: bool,
        insert_at: usize,
    }
    #[derive(Clone, Copy)]
    enum BlockKind {
        Fn(FnScope),
        Block { local_arg_active: bool },
        Repeat { local_arg_active: bool },
    }

    let is_ident_start = |b: u8| b.is_ascii_alphabetic() || b == b'_';
    let is_ident_cont = |b: u8| b.is_ascii_alphanumeric() || b == b'_';

    // Advance past whitespace and comments without altering `src`.
    let skip_ws_comments = |mut pos: usize| -> usize {
        while pos < src.len() {
            let b = src[pos];
            if b.is_ascii_whitespace() {
                pos += 1;
            } else if b == b'-' && src.get(pos + 1) == Some(&b'-') {
                pos += 2;
                if let Some(eqs) = match_mod_long_bracket(src, pos) {
                    pos = skip_mod_long_bracket(src, pos, eqs);
                } else {
                    while pos < src.len() && src[pos] != b'\n' {
                        pos += 1;
                    }
                }
            } else {
                break;
            }
        }
        pos
    };

    let activate_local_arg = |stack: &mut Vec<BlockKind>, root_local_arg: &mut bool| {
        if let Some(top) = stack.last_mut() {
            match top {
                BlockKind::Fn(s) => s.local_arg_active = true,
                BlockKind::Block { local_arg_active } => *local_arg_active = true,
                BlockKind::Repeat { local_arg_active } => *local_arg_active = true,
            }
        } else {
            *root_local_arg = true;
        }
    };

    let mut stack: Vec<BlockKind> = Vec::new();
    let mut root_local_arg = false;
    let mut injections: Vec<usize> = Vec::new();
    let mut i = 0usize;
    let mut prev_sig_byte: u8 = 0;
    let mut in_local_names = false;
    let mut saw_pending_local_arg = false;
    let mut in_local_init = false;
    let mut pending_decl_depth: usize = 0;

    while i < src.len() {
        let b = src[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'-' && src.get(i + 1) == Some(&b'-') {
            i += 2;
            if let Some(eqs) = match_mod_long_bracket(src, i) {
                i = skip_mod_long_bracket(src, i, eqs);
            } else {
                while i < src.len() && src[i] != b'\n' {
                    i += 1;
                }
            }
            continue;
        }
        if let Some(eqs) = match_mod_long_bracket(src, i) {
            i = skip_mod_long_bracket(src, i, eqs);
            prev_sig_byte = b']';
            continue;
        }
        if b == b'\'' || b == b'"' {
            let q = b;
            i += 1;
            while i < src.len() {
                let c = src[i];
                if c == b'\\' {
                    i = (i + 2).min(src.len());
                } else if c == q {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            prev_sig_byte = q;
            continue;
        }
        // P2-02: distinguish `...`, `..`, and `.` so `"x" .. arg[1]` is NOT treated as `.arg`.
        if b == b'.' {
            if src.get(i..i + 3) == Some(b"...") {
                i += 3;
                prev_sig_byte = b'~';
                continue;
            }
            if src.get(i..i + 2) == Some(b"..") {
                i += 2;
                prev_sig_byte = b'~';
                continue;
            }
            i += 1;
            prev_sig_byte = b'.';
            continue;
        }
        if b == b';' {
            if (in_local_names || in_local_init) && stack.len() == pending_decl_depth {
                if saw_pending_local_arg {
                    activate_local_arg(&mut stack, &mut root_local_arg);
                }
                in_local_names = false;
                in_local_init = false;
                saw_pending_local_arg = false;
            }
            prev_sig_byte = b';';
            i += 1;
            continue;
        }
        if b == b'=' && src.get(i + 1) != Some(&b'=') && in_local_names && stack.len() == pending_decl_depth {
            in_local_names = false;
            in_local_init = true;
            prev_sig_byte = b'=';
            i += 1;
            continue;
        }
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < src.len() && is_ident_cont(src[i]) {
                i += 1;
            }
            let word = &src[start..i];
            let is_member = prev_sig_byte == b'.' || prev_sig_byte == b':';
            if !is_member {
                // Any statement-starting keyword at the declaration's own stack depth
                // terminates a pending `local arg [= expr]` decl (never inside nested functions!).
                if (in_local_names || in_local_init)
                    && stack.len() == pending_decl_depth
                    && matches!(
                        word,
                        b"local"
                            | b"return"
                            | b"if"
                            | b"for"
                            | b"while"
                            | b"repeat"
                            | b"do"
                            | b"end"
                            | b"until"
                            | b"elseif"
                            | b"else"
                            | b"break"
                            | b"goto"
                    )
                {
                    if saw_pending_local_arg {
                        activate_local_arg(&mut stack, &mut root_local_arg);
                    }
                    in_local_names = false;
                    in_local_init = false;
                    saw_pending_local_arg = false;
                } else if in_local_names
                    && stack.len() == pending_decl_depth
                    && word != b"arg"
                    && word != b"function"
                    && prev_sig_byte != b','
                {
                    if saw_pending_local_arg {
                        activate_local_arg(&mut stack, &mut root_local_arg);
                    }
                    in_local_names = false;
                    saw_pending_local_arg = false;
                }

                match word {
                    b"local" => {
                        in_local_names = true;
                        saw_pending_local_arg = false;
                        in_local_init = false;
                        pending_decl_depth = stack.len();
                    }
                    b"function" => {
                        if in_local_names && stack.len() == pending_decl_depth {
                            in_local_names = false;
                            saw_pending_local_arg = false;
                        }
                        let mut p = skip_ws_comments(i);
                        while p < src.len() && is_ident_start(src[p]) {
                            p += 1;
                            while p < src.len() && is_ident_cont(src[p]) {
                                p += 1;
                            }
                            let next = skip_ws_comments(p);
                            if src.get(next) == Some(&b'.') || src.get(next) == Some(&b':') {
                                p = skip_ws_comments(next + 1);
                            } else {
                                p = next;
                                break;
                            }
                        }
                        if src.get(p) == Some(&b'(') {
                            let param_start = p + 1;
                            let mut depth = 1usize;
                            let mut q = param_start;
                            let mut is_vararg = false;
                            let mut has_arg_param = false;
                            while q < src.len() && depth > 0 {
                                let ch = src[q];
                                if ch == b'-' && src.get(q + 1) == Some(&b'-') {
                                    q += 2;
                                    if let Some(eqs) = match_mod_long_bracket(src, q) {
                                        q = skip_mod_long_bracket(src, q, eqs);
                                    } else {
                                        while q < src.len() && src[q] != b'\n' {
                                            q += 1;
                                        }
                                    }
                                } else if ch == b'(' {
                                    depth += 1;
                                    q += 1;
                                } else if ch == b')' {
                                    depth -= 1;
                                    if depth == 0 {
                                        break;
                                    }
                                    q += 1;
                                } else if depth == 1 && ch == b'.' && src.get(q..q + 3) == Some(b"...") {
                                    is_vararg = true;
                                    q += 3;
                                } else if depth == 1 && is_ident_start(ch) {
                                    let ps = q;
                                    q += 1;
                                    while q < src.len() && is_ident_cont(src[q]) {
                                        q += 1;
                                    }
                                    if &src[ps..q] == b"arg" {
                                        has_arg_param = true;
                                    }
                                } else {
                                    q += 1;
                                }
                            }
                            if depth == 0 {
                                stack.push(BlockKind::Fn(FnScope {
                                    is_vararg,
                                    has_arg_param,
                                    local_arg_active: false,
                                    needs_arg: false,
                                    insert_at: q + 1,
                                }));
                                i = q + 1;
                                prev_sig_byte = b')';
                                continue;
                            }
                        }
                    }
                    b"if" | b"do" => {
                        stack.push(BlockKind::Block {
                            local_arg_active: false,
                        });
                    }
                    b"elseif" | b"else" => {
                        // P2-04: reset branch-local `arg` scope when transitioning branches!
                        if let Some(BlockKind::Block { local_arg_active }) = stack.last_mut() {
                            *local_arg_active = false;
                        }
                    }
                    b"repeat" => {
                        stack.push(BlockKind::Repeat {
                            local_arg_active: false,
                        });
                    }
                    b"until" => {
                        if let Some(pos) = stack.iter().rposition(|k| matches!(k, BlockKind::Repeat { .. })) {
                            stack.truncate(pos);
                        }
                    }
                    b"end" => {
                        if let Some(frame) = stack.pop() {
                            if let BlockKind::Fn(scope) = frame {
                                if scope.is_vararg && !scope.has_arg_param && scope.needs_arg {
                                    injections.push(scope.insert_at);
                                }
                            }
                        }
                    }
                    b"arg" => {
                        if in_local_names && stack.len() == pending_decl_depth {
                            // Do NOT activate yet: RHS initializer in `local arg = arg` still sees vararg `arg`!
                            saw_pending_local_arg = true;
                        } else {
                            let mut shadowed = false;
                            for frame in stack.iter_mut().rev() {
                                match frame {
                                    BlockKind::Block { local_arg_active }
                                    | BlockKind::Repeat { local_arg_active } => {
                                        if *local_arg_active {
                                            shadowed = true;
                                            break;
                                        }
                                    }
                                    BlockKind::Fn(scope) => {
                                        if scope.has_arg_param || scope.local_arg_active {
                                            shadowed = true;
                                            break;
                                        }
                                        if scope.is_vararg {
                                            scope.needs_arg = true;
                                            shadowed = true;
                                            break;
                                        }
                                    }
                                }
                            }
                            let _ = shadowed;
                        }
                    }
                    _ => {}
                }
            }
            prev_sig_byte = src[i - 1];
            continue;
        }
        prev_sig_byte = b;
        i += 1;
    }

    if injections.is_empty() {
        return None;
    }
    injections.sort_unstable();
    injections.dedup();
    const PROLOGUE: &[u8] = b" local arg = { ... }; arg.n = select('#', ...);";
    let mut out = Vec::with_capacity(src.len() + injections.len() * PROLOGUE.len());
    let mut cursor = 0usize;
    for pos in injections {
        out.extend_from_slice(&src[cursor..pos]);
        out.extend_from_slice(PROLOGUE);
        cursor = pos;
    }
    out.extend_from_slice(&src[cursor..]);
    Some(out)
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
    // P2-09: install unconditionally after `main.lua` loads `util.lua` so official `util.lua`'s
    // `debug.sethook`-calling version never shadows our `VmBudget`-aware compatible sandbox!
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
            let budget = lua
                .app_data_ref::<ActiveCtxSlot>()
                .and_then(|s| s.0.lock().ok().and_then(|g| g.as_ref().map(|c| Arc::clone(&c.budget))))
                .unwrap_or_else(VmBudget::new);
            let res = {
                let _guard = match budget.enter(lua, limit) {
                    Ok(g) => g,
                    Err(err) => {
                        let es = Value::String(lua.create_string(err.to_string())?);
                        let handled = if let Some(eh) = error_handler {
                            eh.call::<Value>(es)?
                        } else {
                            es
                        };
                        return Ok((false, handled));
                    }
                };
                chunk.call::<Value>(())
            };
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
    Ok(())
}

#[cfg(test)]
mod r5_unit_tests {
    use super::*;

    #[test]
    fn compat_vararg_handles_concat_block_scope_and_self_init() {
        let cases = [
            "local function f(...) return \"x\" .. arg[1] end",
            "local function f(...) do local arg = {} end return arg[1] end",
            "local function f(...) local arg = arg return arg.n end",
            "local function f(...) if false then local arg = {} else return arg[1] end end",
        ];
        for src in cases {
            let patched = inject_lua51_compat_vararg(src.as_bytes())
                .unwrap_or_else(|| panic!("expected vararg injection for: {src}"));
            let text = String::from_utf8(patched).unwrap();
            assert!(
                text.contains("local arg = { ... }; arg.n = select('#', ...);"),
                "missing prologue in: {text}"
            );
            assert_eq!(
                text.matches('\n').count(),
                src.matches('\n').count(),
                "must preserve line count for: {src}"
            );
        }

        // Member access `.arg` and explicit `arg` param must NOT be rewritten.
        assert!(inject_lua51_compat_vararg(b"local function f(...) return self.arg end").is_none());
        assert!(inject_lua51_compat_vararg(b"local function f(arg, ...) return arg end").is_none());
    }

    #[test]
    fn empty_live_reports_still_recomputes_total_errors() {
        let mut empty_rt = WorkshopModRuntime::from_mods(Vec::new());
        empty_rt.report.postinit_errors.push("orphan_err".to_string());
        assert_eq!(empty_rt.report_live().total_errors, 1);
        assert_eq!(empty_rt.sync_report().total_errors, 1);
    }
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
