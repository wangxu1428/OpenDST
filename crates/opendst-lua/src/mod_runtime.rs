// License: LicenseRef-Freeware-Non-Commercial
//! Community Steam Workshop mod runtime (`ModIndex` / `ModManager` / sandboxed mod `env`).
//!
//! Runs strictly per-world with zero process-global statics on top of
//! `opendst_vfs::workshop::WorkshopModRegistry` and `VirtualFs::mount_workshop_mods`.
//! Mod metadata (`modinfo.lua`) always executes in a restricted Lua sandbox with
//! instruction-count termination (`maxops`) and LuaJIT trace compilation temporarily
//! disabled via a `Drop` guard. Mod runtime scripts (`modworldgenmain.lua`, `modmain.lua`,
//! and `modimport` targets) load strictly through `VirtualFs::resolve_mod_file` with
//! UTF-8 BOM stripping and `\x1b` bytecode rejection, isolating errors per mod.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use mlua::{Function, Lua, MultiValue, Table, Value};
use opendst_vfs::workshop::WorkshopModRegistry;
use opendst_vfs::{VirtualFs, WorkshopModInfo};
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

/// Alias matching the Stage M4.4 contract name for scanned Workshop metadata.
pub type WorkshopModMetadata = WorkshopModInfo;

/// Default instruction budget for executing a single untrusted `modinfo.lua`.
pub const DEFAULT_MODINFO_MAX_OPS: u32 = 250_000;

/// Typed value allowed in per-mod `configuration_options` overrides.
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

/// Per-mod configuration override map applied on top of `modinfo.lua` defaults.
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
        self.values
            .insert(key.into(), ModConfigValue::Str(value.into()));
        self
    }

    pub fn get(&self, key: &str) -> Option<&ModConfigValue> {
        self.values.get(key)
    }

    pub fn entries(&self) -> &HashMap<String, ModConfigValue> {
        &self.values
    }
}

/// Per-mod load telemetry and hook registration report.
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
    pub error: Option<String>,
}

/// Aggregated report produced after loading all enabled Workshop mods.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModRuntimeReport {
    pub enabled_mod_names: Vec<String>,
    pub mods: Vec<ModLoadReport>,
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
        self.enabled_mod_names = self.mods.iter().map(|m| m.mod_name.clone()).collect();
        self.total_errors = self.mods.iter().filter(|m| m.error.is_some()).count();
        self.total_prefab_postinits = self.mods.iter().map(|m| m.prefab_postinits).sum();
        self.total_component_postinits = self.mods.iter().map(|m| m.component_postinits).sum();
        self.total_class_postconstructs = self.mods.iter().map(|m| m.class_postconstructs).sum();
        self.total_sim_postinits = self.mods.iter().map(|m| m.sim_postinits).sum();
        self.total_game_postinits = self.mods.iter().map(|m| m.game_postinits).sum();
        self.total_player_postinits = self.mods.iter().map(|m| m.player_postinits).sum();
    }

    pub fn find(&self, id_or_name: &str) -> Option<&ModLoadReport> {
        let needle = id_or_name.strip_prefix("workshop-").unwrap_or(id_or_name);
        self.mods
            .iter()
            .find(|m| m.workshop_id == needle || m.mod_name == id_or_name)
    }
}

/// Strictly per-world Workshop mod discovery, mounting, sandbox loading, and hook tracking.
pub struct WorkshopModRuntime {
    mods: Vec<WorkshopModInfo>,
    config_overrides: HashMap<String, ModConfigOverride>,
    locale: String,
    allow_client_only_in_headless: bool,
    modinfo_max_ops: u32,
    report: ModRuntimeReport,
}

impl WorkshopModRuntime {
    /// Builds a runtime from an explicit deterministic list of mod descriptors,
    /// sorted by `(priority desc, workshop_id asc)`.
    pub fn from_mods(mut mods: Vec<WorkshopModInfo>) -> Self {
        sort_mods_deterministic(&mut mods);
        Self {
            mods,
            config_overrides: HashMap::new(),
            locale: "en".to_string(),
            allow_client_only_in_headless: true,
            modinfo_max_ops: DEFAULT_MODINFO_MAX_OPS,
            report: ModRuntimeReport::default(),
        }
    }

    /// Scans `workshop_root` via [`WorkshopModRegistry::scan`], selecting all
    /// discovered mods when `enabled_ids` is `None`, or only the requested numeric
    /// / `workshop-<id>` identifiers when `Some`.
    pub fn from_workshop_dir(
        workshop_root: &Path,
        enabled_ids: Option<&[&str]>,
    ) -> Result<Self, LuaError> {
        let registry = WorkshopModRegistry::scan(workshop_root)
            .map_err(|e| LuaError::Provider(e.to_string()))?;
        let selected: Vec<WorkshopModInfo> = match enabled_ids {
            None => registry.mods().to_vec(),
            Some(ids) => ids
                .iter()
                .filter_map(|id| registry.find_by_id(id).cloned())
                .collect(),
        };
        Ok(Self::from_mods(selected))
    }

    /// Sets a per-mod `configuration_options` override map (keyed by `<id>` or `workshop-<id>`).
    pub fn with_config_override(
        mut self,
        workshop_id_or_modname: impl Into<String>,
        cfg: ModConfigOverride,
    ) -> Self {
        let key = workshop_id_or_modname.into();
        let norm = key
            .strip_prefix("workshop-")
            .unwrap_or(&key)
            .to_string();
        self.config_overrides.insert(norm, cfg);
        self
    }

    pub fn with_locale(mut self, locale: impl Into<String>) -> Self {
        self.locale = locale.into();
        self
    }

    /// Controls whether client-only / HUD mods execute in listen-host compatibility mode.
    pub fn with_client_only_mods(mut self, enabled: bool) -> Self {
        self.allow_client_only_in_headless = enabled;
        self
    }

    /// Sets the Lua instruction budget enforced while executing each `modinfo.lua`.
    pub fn with_modinfo_max_ops(mut self, max_ops: u32) -> Self {
        self.modinfo_max_ops = max_ops.max(1);
        self
    }

    pub fn mods(&self) -> &[WorkshopModInfo] {
        &self.mods
    }

    pub fn report(&self) -> &ModRuntimeReport {
        &self.report
    }

    /// Mounts all selected mods onto `vfs` in priority-descending order.
    pub fn mount_into_vfs(&self, vfs: &mut VirtualFs) -> Result<(), LuaError> {
        vfs.mount_workshop_mods(&self.mods)
            .map_err(|e| LuaError::Provider(e.to_string()))
    }

    /// Installs VFS-backed mod file hooks (`kleiloadlua`, `kleifileexists`,
    /// `resolvefilepath`, `package.loaders[1]`, `TheSim:GetModDirectoryNames`,
    /// `TheNet:GetServerModNames`), loads every mod's `modinfo.lua` through the
    /// hardened sandbox, creates per-mod isolated `env` tables matching Klei's
    /// `mods.lua`/`modutil.lua` contract, executes `modworldgenmain.lua` and
    /// `modmain.lua`, and wires `KnownModIndex` + `ModManager`.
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
        let mut ordered_mod_names: Vec<String> = self
            .mods
            .iter()
            .map(|m| canonical_mod_name(&m.workshop_id))
            .collect();
        let active_mod_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let active_report_slot: Arc<Mutex<Option<Arc<Mutex<ModLoadReport>>>>> =
            Arc::new(Mutex::new(None));
        let hook_tracker = Arc::new(Mutex::new(HashMap::<String, Arc<Mutex<ModLoadReport>>>::new()));
        let mod_file_index = Arc::new(build_mod_file_index(&self.mods));

        install_mod_vfs_hooks(
            lua,
            Arc::clone(&vfs),
            base_vfs,
            Arc::clone(&mod_file_index),
            ordered_mod_names.clone(),
            Arc::clone(&active_mod_slot),
        )?;
        install_safe_mod_globals(
            lua,
            self.allow_client_only_in_headless,
            Arc::clone(&active_report_slot),
        )?;
        ensure_mod_index_and_manager(lua)?;

        // Phase 1: execute each mod's `modinfo.lua` inside the hardened sandbox.
        let mut loaded_infos: Vec<(WorkshopModInfo, Table, Arc<Mutex<ModLoadReport>>)> =
            Vec::with_capacity(self.mods.len());
        for m in &self.mods {
            let mod_name = canonical_mod_name(&m.workshop_id);
            let rep = Arc::new(Mutex::new(ModLoadReport {
                workshop_id: m.workshop_id.clone(),
                mod_name: mod_name.clone(),
                title: m.name.clone(),
                priority: m.priority,
                version: m.version.clone(),
                client_only_mod: m.client_only_mod,
                all_clients_require_mod: m.all_clients_require_mod,
                dst_compatible: m.dst_compatible,
                ..ModLoadReport::default()
            }));
            hook_tracker
                .lock()
                .map_err(|_| LuaError::Runtime("hook_tracker mutex poisoned".to_string()))?
                .insert(mod_name.clone(), Arc::clone(&rep));

            let modinfo_tbl = lua.create_table()?;
            match read_mod_script_bytes(&vfs, &mod_name, "modinfo.lua") {
                Ok(bytes) => {
                    match exec_modinfo_sandboxed(
                        lua,
                        &bytes,
                        &format!("@mods/{mod_name}/modinfo.lua"),
                        &mod_name,
                        &self.locale,
                        self.modinfo_max_ops,
                    ) {
                        Ok(tbl) => {
                            let mut r = rep.lock().map_err(|_| {
                                LuaError::Runtime("mod report mutex poisoned".to_string())
                            })?;
                            r.modinfo_loaded = true;
                            if let Ok(name) = tbl.raw_get::<String>("name") {
                                if !name.is_empty() {
                                    r.title = name;
                                }
                            }
                            if let Ok(ver) = tbl.raw_get::<String>("version") {
                                r.version = ver;
                            }
                            if let Ok(p) = tbl.raw_get::<f64>("priority") {
                                if p.is_finite() {
                                    r.priority = p;
                                }
                            }
                            if let Ok(b) = tbl.raw_get::<bool>("dst_compatible") {
                                r.dst_compatible = b;
                            }
                            if let Ok(b) = tbl.raw_get::<bool>("client_only_mod") {
                                r.client_only_mod = b;
                            }
                            if let Ok(b) = tbl.raw_get::<bool>("all_clients_require_mod") {
                                r.all_clients_require_mod = b;
                            }
                            drop(r);
                            // Populate defaults expected by Klei's `KnownModIndex`.
                            ensure_modinfo_defaults(lua, &tbl, m)?;
                            loaded_infos.push((m.clone(), tbl, rep));
                        }
                        Err(err) => {
                            let mut r = rep.lock().map_err(|_| {
                                LuaError::Runtime("mod report mutex poisoned".to_string())
                            })?;
                            r.error = Some(format!("modinfo.lua error: {err}"));
                            drop(r);
                            ensure_modinfo_defaults(lua, &modinfo_tbl, m)?;
                            loaded_infos.push((m.clone(), modinfo_tbl, rep));
                        }
                    }
                }
                Err(err) => {
                    let mut r = rep
                        .lock()
                        .map_err(|_| LuaError::Runtime("mod report mutex poisoned".to_string()))?;
                    r.error = Some(format!("modinfo.lua read error: {err}"));
                    drop(r);
                    ensure_modinfo_defaults(lua, &modinfo_tbl, m)?;
                    loaded_infos.push((m.clone(), modinfo_tbl, rep));
                }
            }
        }

        // Re-sort by sandbox-evaluated `(priority desc, workshop_id asc)` matching Klei's `mods.lua:500`.
        loaded_infos.sort_by(|a, b| {
            let pa = a.2.lock().map(|r| r.priority).unwrap_or(a.0.priority);
            let pb = b.2.lock().map(|r| r.priority).unwrap_or(b.0.priority);
            pb.total_cmp(&pa)
                .then_with(|| a.0.workshop_id.cmp(&b.0.workshop_id))
        });
        ordered_mod_names = loaded_infos
            .iter()
            .map(|(m, _, _)| canonical_mod_name(&m.workshop_id))
            .collect();

        // Populate `KnownModIndex` and `TheSim:GetModDirectoryNames` / `TheNet:GetServerModNames`.
        populate_known_mod_index(lua, &loaded_infos, &self.config_overrides)?;
        install_mod_name_queries(lua, &ordered_mod_names)?;

        // Phase 2: construct isolated mod `env`s, wrap hooks, run `modworldgenmain.lua` + `modmain.lua`.
        let mod_manager: Table = lua.globals().get("ModManager")?;
        let mm_mods: Table = mod_manager.get("mods")?;
        let mm_modnames: Table = mod_manager.get("modnames")?;
        let mm_enabledmods: Table = mod_manager.get("enabledmods")?;

        let mut env_entries: Vec<(String, Table, Arc<Mutex<ModLoadReport>>, bool)> =
            Vec::with_capacity(loaded_infos.len());

        for (idx, (m, modinfo_tbl, rep)) in loaded_infos.iter().enumerate() {
            let mod_name = canonical_mod_name(&m.workshop_id);
            let cfg_override = self.config_overrides.get(&m.workshop_id).cloned();

            let modinfo_ok = rep.lock().map(|r| r.modinfo_loaded).unwrap_or(false);
            let env = create_mod_environment(
                lua,
                Arc::clone(&vfs),
                &mod_name,
                modinfo_tbl,
                cfg_override,
                Arc::clone(rep),
                Arc::clone(&active_mod_slot),
            )?;

            mm_mods.raw_set((idx + 1) as i64, env.clone())?;
            mm_modnames.raw_set((idx + 1) as i64, mod_name.clone())?;
            mm_enabledmods.raw_set((idx + 1) as i64, mod_name.clone())?;
            env_entries.push((mod_name, env, Arc::clone(rep), modinfo_ok));
        }

        // Execute mod entry scripts in strict priority order.
        for (mod_name, env, rep, modinfo_ok) in &env_entries {
            if !*modinfo_ok {
                continue;
            }
            if let Ok(mut slot) = active_mod_slot.lock() {
                *slot = Some(mod_name.clone());
            }
            if let Ok(mut rslot) = active_report_slot.lock() {
                *rslot = Some(Arc::clone(rep));
            }

            // Optional `modworldgenmain.lua`.
            if vfs.exists(&format!("mods/{mod_name}/modworldgenmain.lua")) {
                match read_mod_script_bytes(&vfs, mod_name, "modworldgenmain.lua") {
                    Ok(bytes) => {
                        match run_chunk_in_mod_env(
                            lua,
                            &bytes,
                            &format!("@mods/{mod_name}/modworldgenmain.lua"),
                            env,
                        ) {
                            Ok(()) => {
                                if let Ok(mut r) = rep.lock() {
                                    r.modworldgenmain_loaded = true;
                                }
                            }
                            Err(err) => {
                                if let Ok(mut r) = rep.lock() {
                                    r.error = Some(format!("modworldgenmain.lua error: {err}"));
                                }
                            }
                        }
                    }
                    Err(err) => {
                        if let Ok(mut r) = rep.lock() {
                            r.error = Some(format!("modworldgenmain.lua read error: {err}"));
                        }
                    }
                }
            }

            // Skip `modmain.lua` if `modworldgenmain.lua` already recorded a fatal error.
            let has_err = rep.lock().map(|r| r.error.is_some()).unwrap_or(true);
            if !has_err && vfs.exists(&format!("mods/{mod_name}/modmain.lua")) {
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

                match read_mod_script_bytes(&vfs, mod_name, "modmain.lua") {
                    Ok(bytes) => {
                        match run_chunk_in_mod_env(
                            lua,
                            &bytes,
                            &format!("@mods/{mod_name}/modmain.lua"),
                            env,
                        ) {
                            Ok(()) => {
                                let assets_len = table_len_opt(env.raw_get::<Value>("Assets").ok());
                                let prefabs_len =
                                    table_len_opt(env.raw_get::<Value>("PrefabFiles").ok());
                                if let Ok(mut r) = rep.lock() {
                                    r.modmain_loaded = true;
                                    r.assets_registered = assets_len;
                                    r.prefab_files_registered = prefabs_len;
                                }
                            }
                            Err(err) => {
                                if let Ok(mut r) = rep.lock() {
                                    r.error = Some(format!("modmain.lua error: {err}"));
                                }
                            }
                        }
                    }
                    Err(err) => {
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
        }

        if let Ok(mut slot) = active_mod_slot.lock() {
            *slot = None;
        }
        if let Ok(mut rslot) = active_report_slot.lock() {
            *rslot = None;
        }

        // Mark `MODS_ENABLED = true` so official `ModManager:RegisterPrefabs()` / `SetPostEnv()` run.
        lua.globals().set("MODS_ENABLED", true)?;

        let mut reports = Vec::with_capacity(env_entries.len());
        for (_, _, rep, _) in env_entries {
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

    /// Fires `ModManager:RegisterPrefabs()`, `GamePostInit`, and `SimPostInit`
    /// when running against a standalone/synthetic VM (official `Start()` fires
    /// them automatically when booted via [`ModdedSimHost`]).
    pub fn fire_post_inits(&self, lua: &Lua, wilson: Option<Value>) -> Result<(), LuaError> {
        lua.load(
            r#"
            local wilson = ...
            local mm = rawget(_G, "ModManager")
            if mm == nil then return end
            if type(mm.RegisterPrefabs) == "function" then
                pcall(function() mm:RegisterPrefabs() end)
            end
            if type(mm.SetPostEnv) == "function" then
                pcall(function() mm:SetPostEnv() end)
            elseif type(mm.mods) == "table" then
                for _, mod in ipairs(mm.mods) do
                    if mod.postinitfns and mod.postinitfns.GamePostInit then
                        for _, fn in ipairs(mod.postinitfns.GamePostInit) do
                            fn()
                        end
                    end
                end
            end
            if type(mm.SimPostInit) == "function" then
                mm:SimPostInit(wilson)
            elseif type(mm.mods) == "table" then
                for _, mod in ipairs(mm.mods) do
                    if mod.postinitfns and mod.postinitfns.SimPostInit then
                        for _, fn in ipairs(mod.postinitfns.SimPostInit) do
                            fn(wilson)
                        end
                    end
                end
            end
            "#,
        )
        .call::<()>(wilson.unwrap_or(Value::Nil))?;
        Ok(())
    }
}

/// Headless official DST simulation host booted with real Steam Workshop mods enabled.
pub struct ModdedSimHost {
    runtime: LuaRuntime,
    bridge: SimWorldBridge,
    server_cfg: DedicatedServerConfig,
    mod_runtime: WorkshopModRuntime,
    phases_observed: Vec<String>,
}

impl ModdedSimHost {
    /// Generates a deterministic Forest/Caves world via unmodified `worldgen_main.lua`,
    /// mounts all mods onto `vfs`, loads `scripts/main.lua`, injects the Workshop mod
    /// runtime (`KnownModIndex` + `ModManager` + sandboxed `modinfo`/`modmain`), and
    /// calls official `Start()`.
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

    /// Boots unmodified official `scripts/main.lua`, loads enabled Workshop mods
    /// into `KnownModIndex` + `ModManager`, then calls official `Start()`.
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
        // Keep base official `scripts/*` unshadowed during `main.lua` boot so mod
        // files like `mods/workshop-1185229307/scripts/frontend.lua` only resolve
        // after their `modmain.lua` initializes globals (`Tykvesh`, etc.).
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

        // Load official `scripts/main.lua` first with `MODS_ENABLED = false` so
        // `mods.lua`, `modutil.lua`, and `modindex.lua` initialize cleanly without
        // blocking on async disk `modindex` callbacks.
        runtime.exec_script("scripts/main.lua")?;
        install_sandbox_catch_loops_compat(lua)?;

        // Load all selected Workshop mods BEFORE calling official `Start()`.
        // Temporarily expose listen-host flags so client-only HUD mods pass their
        // top-level `if TheNet:IsDedicated() then return end` guards, then restore
        // headless server flags so `gamelogic.lua` skips GUI `ShowLoading()`.
        let orig_net_fns: Option<(Value, Value)> = if mod_runtime.allow_client_only_in_headless {
            match lua.globals().raw_get::<Value>("TheNet")? {
                Value::Table(tn) => Some((
                    tn.raw_get::<Value>("IsDedicated")?,
                    tn.raw_get::<Value>("GetServerIsDedicated")?,
                )),
                _ => None,
            }
        } else {
            None
        };
        mod_runtime.load_into_lua_with_base(lua, Arc::clone(&vfs), base_vfs)?;
        if let Some((orig_is_ded, orig_srv_ded)) = orig_net_fns {
            if let Value::Table(tn) = lua.globals().raw_get::<Value>("TheNet")? {
                tn.raw_set("IsDedicated", orig_is_ded)?;
                tn.raw_set("GetServerIsDedicated", orig_srv_ded)?;
            }
        }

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

        // Verify world boot contract.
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
        {
            let mut st = self
                .bridge
                .state
                .lock()
                .map_err(|_| LuaError::Runtime("ServerRuntimeState mutex poisoned".to_string()))?;
            st.connected_clients.push(ConnectedClient {
                userid: userid.to_string(),
                name: display_name.to_string(),
                prefab: prefab.to_string(),
                admin: true,
                performance: 0,
                colour: [1.0, 1.0, 1.0, 1.0],
            });
            st.client_in_world = true;
        }
        let guid_val: Value = self
            .runtime
            .lua()
            .load(
                r#"
                local prefab, userid, display_name = ...
                local player = SpawnPrefab(prefab)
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
                    if not found then table.insert(AllPlayers, player) end
                end
                return player.GUID
                "#,
            )
            .call((prefab, userid, display_name))?;
        extract_guid(&guid_val).map_err(|e| LuaError::Runtime(format!("invalid player GUID: {e}")))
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

/// Strips `../`, `./`, leading `/`, and `mods/<modname>/` prefixes to extract
/// `(mod_name, relative_path)` safely without allowing `..` traversal.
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
    let lower = norm.to_ascii_lowercase();
    let rest = if lower.starts_with("mods/") {
        &norm[5..]
    } else {
        return None;
    };
    let (mod_name, inner) = rest.split_once('/')?;
    if mod_name.is_empty() || inner.is_empty() {
        return None;
    }
    if inner.split('/').any(|seg| seg == "..") || inner.contains('\0') {
        return None;
    }
    Some((mod_name.to_string(), inner.to_string()))
}

fn read_mod_script_bytes(
    vfs: &VirtualFs,
    mod_name: &str,
    rel_path: &str,
) -> Result<Vec<u8>, LuaError> {
    let mut clean_rel = rel_path.trim().replace('\\', "/");
    while let Some(rest) = clean_rel.strip_prefix("./").or_else(|| clean_rel.strip_prefix('/')) {
        clean_rel = rest.to_string();
    }
    if clean_rel.is_empty() || clean_rel.split('/').any(|s| s == "..") || clean_rel.contains('\0') {
        return Err(LuaError::NotFound(format!("mods/{mod_name}/{rel_path}")));
    }
    let mut bytes = vfs
        .resolve_mod_file(mod_name, &clean_rel)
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

/// Runs `modinfo.lua` inside a hardened isolated environment with zero `os`/`io`/`debug`/`require`
/// access, LuaJIT trace compilation disabled, and an instruction-count hook (`max_ops`).
fn exec_modinfo_sandboxed(
    lua: &Lua,
    bytes: &[u8],
    chunk_name: &str,
    mod_name: &str,
    locale: &str,
    max_ops: u32,
) -> Result<Table, LuaError> {
    let clean = strip_utf8_bom_bytes(bytes);
    if clean.first() == Some(&0x1b) {
        return Err(LuaError::Provider(format!(
            "compiled Lua bytecode is prohibited: {chunk_name}"
        )));
    }

    let env = lua.create_table()?;
    let g = lua.globals();
    // Safe pure standard library surface (zero os/io/debug/package/load*/dofile).
    for name in [
        "pairs",
        "ipairs",
        "next",
        "tonumber",
        "tostring",
        "type",
        "select",
        "unpack",
        "pcall",
        "xpcall",
        "error",
        "assert",
        "setmetatable",
        "getmetatable",
        "rawget",
        "rawset",
        "rawlen",
        "rawequal",
    ] {
        let v: Value = g.raw_get(name)?;
        if !matches!(v, Value::Nil) {
            env.raw_set(name, v)?;
        }
    }
    for tbl_name in ["table", "string", "math"] {
        if let Value::Table(src) = g.raw_get::<Value>(tbl_name)? {
            let copy = lua.create_table()?;
            for pair in src.pairs::<Value, Value>() {
                let (k, v) = pair?;
                copy.raw_set(k, v)?;
            }
            env.raw_set(tbl_name, copy)?;
        }
    }
    env.raw_set("locale", locale)?;
    env.raw_set("folder_name", mod_name)?;
    env.raw_set("language", locale)?;
    env.raw_set("BRANCH", "release")?;
    env.raw_set("PLATFORM", "WIN32_STEAM")?;
    env.raw_set("CONFIGURATION", "PRODUCTION")?;
    env.raw_set(
        "ChooseTranslationTable",
        lua.create_function({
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

    let func = load_lua_bytes_with_upval_compat(lua, clean, chunk_name)?;
    func.set_environment(env.clone())?;

    let jit_tbl: Option<Table> = match g.raw_get::<Value>("jit")? {
        Value::Table(t) => Some(t),
        _ => None,
    };
    struct HookGuard<'a> {
        lua: &'a Lua,
        jit_tbl: Option<Table>,
        jit_was_on: bool,
    }
    impl Drop for HookGuard<'_> {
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
    let mut guard = HookGuard {
        lua,
        jit_tbl,
        jit_was_on: false,
    };
    let jit_on = guard
        .jit_tbl
        .as_ref()
        .and_then(|jt| jt.raw_get::<Value>("status").ok())
        .and_then(|v| match v {
            Value::Function(f) => f.call::<bool>(()).ok(),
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
    lua.set_hook(
        mlua::HookTriggers::new().every_nth_instruction(max_ops),
        |_, _| Err(mlua::Error::RuntimeError("modinfo infinite loop detected".to_string())),
    );
    let exec_res = func.call::<()>(());
    drop(guard);
    exec_res?;
    Ok(env)
}

fn ensure_modinfo_defaults(
    lua: &Lua,
    info: &Table,
    meta: &WorkshopModInfo,
) -> mlua::Result<()> {
    if matches!(info.raw_get::<Value>("name")?, Value::Nil) {
        info.raw_set("name", meta.name.as_str())?;
    }
    if matches!(info.raw_get::<Value>("version")?, Value::Nil) {
        info.raw_set("version", meta.version.as_str())?;
    }
    if matches!(info.raw_get::<Value>("author")?, Value::Nil) {
        info.raw_set("author", meta.author.as_str())?;
    }
    if matches!(info.raw_get::<Value>("priority")?, Value::Nil) {
        info.raw_set("priority", meta.priority)?;
    }
    if matches!(info.raw_get::<Value>("api_version")?, Value::Nil) {
        info.raw_set("api_version", meta.api_version.unwrap_or(10) as i64)?;
    }
    if matches!(info.raw_get::<Value>("api_version_dst")?, Value::Nil) {
        info.raw_set("api_version_dst", meta.api_version.unwrap_or(10) as i64)?;
    }
    if matches!(info.raw_get::<Value>("dst_compatible")?, Value::Nil) {
        info.raw_set("dst_compatible", meta.dst_compatible)?;
    }
    if matches!(info.raw_get::<Value>("client_only_mod")?, Value::Nil) {
        info.raw_set("client_only_mod", meta.client_only_mod)?;
    }
    if matches!(info.raw_get::<Value>("all_clients_require_mod")?, Value::Nil) {
        info.raw_set("all_clients_require_mod", meta.all_clients_require_mod)?;
    }
    if matches!(info.raw_get::<Value>("server_filter_tags")?, Value::Nil) {
        info.raw_set("server_filter_tags", lua.create_table()?)?;
    }
    if matches!(info.raw_get::<Value>("modinfo_message")?, Value::Nil) {
        info.raw_set("modinfo_message", "")?;
    }
    if matches!(info.raw_get::<Value>("forumthread")?, Value::Nil) {
        info.raw_set("forumthread", "")?;
    }
    Ok(())
}

fn build_mod_file_index(mods: &[WorkshopModInfo]) -> HashMap<String, HashMap<String, String>> {
    let mut index = HashMap::with_capacity(mods.len());
    for m in mods {
        let mod_name = canonical_mod_name(&m.workshop_id);
        let mut files = HashMap::new();
        let Ok(canon_root) = std::fs::canonicalize(&m.root_path) else {
            index.insert(mod_name, files);
            continue;
        };
        let mut stack = vec![canon_root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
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
    index
}

fn lookup_indexed_mod_file(
    index: &HashMap<String, HashMap<String, String>>,
    mod_name: &str,
    rel_path: &str,
) -> Option<String> {
    let key = if mod_name.starts_with("workshop-") {
        mod_name.to_string()
    } else {
        format!("workshop-{mod_name}")
    };
    let mut clean = rel_path.trim().replace('\\', "/");
    while let Some(rest) = clean.strip_prefix("./").or_else(|| clean.strip_prefix('/')) {
        clean = rest.to_string();
    }
    let lower = clean.to_ascii_lowercase();
    index
        .get(&key)
        .and_then(|files| files.get(&lower))
        .cloned()
}

fn install_mod_vfs_hooks(
    lua: &Lua,
    vfs: Arc<VirtualFs>,
    base_vfs: Arc<VirtualFs>,
    mod_index: Arc<HashMap<String, HashMap<String, String>>>,
    mod_names: Vec<String>,
    active_mod_slot: Arc<Mutex<Option<String>>>,
) -> Result<(), LuaError> {
    let globals = lua.globals();

    // `kleifileexists` checks the O(1) mod file index before hitting base VFS.
    {
        let idx = Arc::clone(&mod_index);
        let bv = Arc::clone(&base_vfs);
        globals.set(
            "kleifileexists",
            lua.create_function(move |_, args: MultiValue| {
                let raw = match args.front() {
                    Some(Value::String(s)) => s.to_str()?.to_string(),
                    _ => return Ok(false),
                };
                if let Some((mn, inner)) = parse_mod_vfs_path(&raw) {
                    return Ok(lookup_indexed_mod_file(&idx, &mn, &inner).is_some());
                }
                Ok(bv.file_exists(&raw))
            })?,
        )?;
    }

    // `resolvefilepath` preserves valid mod paths using the O(1) mod file index.
    {
        let idx = Arc::clone(&mod_index);
        let bv = Arc::clone(&base_vfs);
        let mod_list = mod_names.clone();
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
                    if let Some(exact) = lookup_indexed_mod_file(&idx, &mn, &inner) {
                        return Ok(format!("mods/{mn}/{exact}"));
                    }
                }
                for mn in &mod_list {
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

    // `kleiloadlua` loads mod scripts via `VirtualFs::resolve_mod_file` and base scripts via `base_vfs`.
    {
        let v = Arc::clone(&vfs);
        let idx = Arc::clone(&mod_index);
        let bv = Arc::clone(&base_vfs);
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
                    let Some(exact) = lookup_indexed_mod_file(&idx, &mn, &inner) else {
                        return Ok(Value::Nil);
                    };
                    match read_mod_script_bytes(&v, &mn, &exact) {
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
                match load_lua_bytes_with_upval_compat(lua, clean, &chunk_name) {
                    Ok(func) => Ok(Value::Function(func)),
                    Err(err) => Ok(Value::String(lua.create_string(err.to_string())?)),
                }
            })?,
        )?;
    }

    // Replace `package.loaders[1]` with O(1) indexed lookup:
    //   - During active mod loading: active mod -> base `scripts.zip` -> other mods.
    //   - Outside mod loading (`Start()` / runtime): base `scripts.zip` -> mods (never shadowing core scripts!).
    {
        let v = Arc::clone(&vfs);
        let idx = mod_index;
        let bv = base_vfs;
        let mods_order = mod_names;
        let active = active_mod_slot;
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
            // 1. If a mod is currently loading, prefer its own scripts first.
            if let Some(ref cur) = active_mod {
                for candidate in [&cand_scripts, &rel_script] {
                    if let Some(exact) = lookup_indexed_mod_file(&idx, cur, candidate) {
                        if let Ok(bytes) = read_mod_script_bytes(&v, cur, &exact) {
                            let clean = strip_utf8_bom_bytes(&bytes);
                            let chunk = format!("@mods/{cur}/{exact}");
                            let func = load_lua_bytes_with_upval_compat(lua, clean, &chunk)?;
                            return Ok(Value::Function(func));
                        }
                    }
                }
            }

            // 2. Check unmodified base `scripts.zip`.
            let canonical = crate::normalize_module_name(&module);
            if let Ok(bytes) = bv.read_script_bytes(&canonical) {
                let clean = strip_utf8_bom_bytes(&bytes);
                let chunk = format!("@{canonical}");
                let func = load_lua_bytes_with_upval_compat(lua, clean, &chunk)?;
                return Ok(Value::Function(func));
            }

            // 3. Fall back to enabled mods' custom modules (O(1) HashMap lookup per mod).
            for mn in &mods_order {
                if active_mod.as_deref() == Some(mn.as_str()) {
                    continue;
                }
                for candidate in [&cand_scripts, &rel_script] {
                    if let Some(exact) = lookup_indexed_mod_file(&idx, mn, candidate) {
                        if let Ok(bytes) = read_mod_script_bytes(&v, mn, &exact) {
                            let clean = strip_utf8_bom_bytes(&bytes);
                            let chunk = format!("@mods/{mn}/{exact}");
                            let func = load_lua_bytes_with_upval_compat(lua, clean, &chunk)?;
                            return Ok(Value::Function(func));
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
    allow_client_only_in_headless: bool,
    active_report: Arc<Mutex<Option<Arc<Mutex<ModLoadReport>>>>>,
) -> Result<(), LuaError> {
    let globals = lua.globals();

    // Safe read-only `os` subset (zero execute/remove/rename/exit/getenv/tmpname).
    if matches!(globals.raw_get::<Value>("os")?, Value::Nil) {
        let start = Instant::now();
        let os_tbl = lua.create_table()?;
        os_tbl.raw_set(
            "clock",
            lua.create_function(move |_, ()| Ok(start.elapsed().as_secs_f64()))?,
        )?;
        os_tbl.raw_set(
            "time",
            lua.create_function(|_, ()| {
                let secs = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as f64)
                    .unwrap_or(0.0);
                Ok(secs)
            })?,
        )?;
        os_tbl.raw_set(
            "difftime",
            lua.create_function(|_, (t2, t1): (f64, f64)| Ok(t2 - t1))?,
        )?;
        globals.raw_set("os", os_tbl)?;
    }

    // Ensure `TheSim:GetGameID()` returns `"DST"` (required by Combined Status / Geometric Placement).
    if let Value::Table(the_sim) = globals.raw_get::<Value>("TheSim")? {
        the_sim.raw_set(
            "GetGameID",
            lua.create_function(|_, _self: Value| Ok("DST"))?,
        )?;
    }

    // Listen-host compatibility flags when client-only HUD mods are enabled in headless mode.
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

    // Minimal headless `TheFrontEnd` stub for client HUD mods (Combined Status / TMIP).
    if matches!(globals.raw_get::<Value>("TheFrontEnd")?, Value::Nil) {
        let fe = lua.create_table()?;
        fe.raw_set("GetHUDScale", lua.create_function(|_, _self: Value| Ok(1.0_f64))?)?;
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

    // Ensure `TheInput` exists and wrap key/control handler registration to count per-mod handlers.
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
                if let Value::Function(ref f) = orig {
                    f.call::<Value>(args)
                } else {
                    let h = lua.create_table()?;
                    h.raw_set("Remove", lua.create_function(|_, _s: Value| Ok(()))?)?;
                    Ok(Value::Table(h))
                }
            })?,
        )?;
    }

    Ok(())
}

fn ensure_mod_index_and_manager(lua: &Lua) -> Result<(), LuaError> {
    lua.load(
        r#"
        if rawget(_G, "KnownModIndex") == nil then
            local kmi = { savedata = { known_mods = {} } }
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
            function kmi:GetEnabledMods()
                return self:GetModsToLoad()
            end
            function kmi:GetModConfigurationOption(modname, optname)
                local info = self:GetModInfo(modname)
                if type(info.configuration_options) == "table" then
                    for _, opt in ipairs(info.configuration_options) do
                        if opt.name == optname then
                            if opt.saved ~= nil then return opt.saved end
                            return opt.default
                        end
                    end
                end
                return nil
            end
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
            if KnownModIndex.GetModConfigurationOption == nil then
                function KnownModIndex:GetModConfigurationOption(modname, optname)
                    local info = self:GetModInfo(modname)
                    if type(info.configuration_options) == "table" then
                        for _, opt in ipairs(info.configuration_options) do
                            if opt.name == optname then
                                if opt.saved ~= nil then return opt.saved end
                                return opt.default
                            end
                        end
                    end
                    return nil
                end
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
            function mm:GetEnabledModNames()
                return self.enabledmods
            end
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
    loaded_infos: &[(WorkshopModInfo, Table, Arc<Mutex<ModLoadReport>>)],
    config_overrides: &HashMap<String, ModConfigOverride>,
) -> Result<(), LuaError> {
    let kmi: Table = lua.globals().get("KnownModIndex")?;
    let savedata: Table = kmi.get("savedata")?;
    let known_mods: Table = savedata.get("known_mods")?;

    for (m, modinfo_tbl, _rep) in loaded_infos {
        let mod_name = canonical_mod_name(&m.workshop_id);
        // Apply per-mod overrides directly into `modinfo.configuration_options[i].saved`.
        if let Some(ov) = config_overrides.get(&m.workshop_id) {
            if let Ok(Value::Table(opts)) = modinfo_tbl.raw_get::<Value>("configuration_options") {
                for pair in opts.sequence_values::<Value>() {
                    if let Ok(Value::Table(opt_tbl)) = pair {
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
        entry.raw_set("enabled", true)?;
        entry.raw_set("disabled_bad", false)?;
        entry.raw_set("disabled_incompatible_with_mode", false)?;
        entry.raw_set("temp_enabled", false)?;
        entry.raw_set("temp_disabled", false)?;
        entry.raw_set("modinfo", modinfo_tbl.clone())?;
        known_mods.raw_set(mod_name, entry)?;
    }

    // Override `GetModsToLoad` / `GetEnabledMods` to preserve deterministic priority order.
    let order_tbl = lua.create_table()?;
    for (idx, (m, _, _)) in loaded_infos.iter().enumerate() {
        order_tbl.raw_set((idx + 1) as i64, canonical_mod_name(&m.workshop_id))?;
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

fn create_mod_environment(
    lua: &Lua,
    vfs: Arc<VirtualFs>,
    mod_name: &str,
    modinfo_tbl: &Table,
    cfg_override: Option<ModConfigOverride>,
    rep: Arc<Mutex<ModLoadReport>>,
    active_mod_slot: Arc<Mutex<Option<String>>>,
) -> Result<Table, LuaError> {
    let g = lua.globals();
    let env = lua.create_table()?;
    let modroot = format!("mods/{mod_name}/");

    // Standard Klei `CreateEnvironment` bindings (`scripts/mods.lua:263-299`).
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
        "pcall",
        "xpcall",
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
    env.raw_set("GLOBAL", g.clone())?;
    env.raw_set("modname", mod_name)?;
    env.raw_set("MODROOT", modroot.as_str())?;
    env.raw_set("modinfo", modinfo_tbl.clone())?;
    env.raw_set("env", env.clone())?;
    env.raw_set("Assets", lua.create_table()?)?;
    env.raw_set("PrefabFiles", lua.create_table()?)?;
    env.raw_set("postinitfns", lua.create_table()?)?;
    env.raw_set("postinitdata", lua.create_table()?)?;

    // `modimport(modulename)` strictly via `VirtualFs::resolve_mod_file` inside this mod's `env`.
    {
        let v = Arc::clone(&vfs);
        let mn = mod_name.to_string();
        let env_ref = env.clone();
        let active = Arc::clone(&active_mod_slot);
        env.raw_set(
            "modimport",
            lua.create_function(move |lua, mut modulename: String| -> mlua::Result<()> {
                if !modulename.to_ascii_lowercase().ends_with(".lua") {
                    modulename.push_str(".lua");
                }
                let bytes = match read_mod_script_bytes(&v, &mn, &modulename) {
                    Ok(b) => b,
                    Err(e) => {
                        return Err(mlua::Error::RuntimeError(format!(
                            "Error in modimport({modulename}) for {mn}: {e}"
                        )));
                    }
                };
                let prev = active.lock().ok().and_then(|g| g.clone());
                if let Ok(mut slot) = active.lock() {
                    *slot = Some(mn.clone());
                }
                let clean = strip_utf8_bom_bytes(&bytes);
                let chunk_name = format!("@mods/{mn}/{modulename}");
                let func = load_mod_lua_with_compat(lua, clean, &chunk_name)?;
                func.set_environment(env_ref.clone())?;
                let res = func.call::<()>(());
                if let Ok(mut slot) = active.lock() {
                    *slot = prev;
                }
                res
            })?,
        )?;
    }

    // Bind Klei's official `modutil.InsertPostInitFunctions(env, false, false)` if loaded,
    // otherwise install a faithful pure-Lua equivalent for synthetic VMs.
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

    // Override `GetModConfigData(optionname, get_local_config)` so `ModConfigOverride`
    // always takes precedence over `modinfo.configuration_options` defaults -> `nil`.
    {
        let info = modinfo_tbl.clone();
        let ov = cfg_override;
        env.raw_set(
            "GetModConfigData",
            lua.create_function(
                move |lua, (optname, _get_local): (String, Option<bool>)| -> mlua::Result<Value> {
                    if let Some(ref map) = ov {
                        if let Some(val) = map.get(&optname) {
                            return val.to_lua(lua);
                        }
                    }
                    if let Ok(Value::Table(opts)) = info.raw_get::<Value>("configuration_options") {
                        for pair in opts.sequence_values::<Value>() {
                            if let Ok(Value::Table(opt)) = pair {
                                if let Ok(name) = opt.raw_get::<String>("name") {
                                    if name == optname {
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
                },
            )?,
        )?;
    }

    // Wrap Klei postinit/registration APIs to maintain exact per-mod counters.
    wrap_hook_counter(lua, &env, "AddPrefabPostInit", &rep, |r| r.prefab_postinits += 1)?;
    wrap_hook_counter(lua, &env, "AddPrefabPostInitAny", &rep, |r| r.prefab_postinits += 1)?;
    wrap_hook_counter(lua, &env, "AddPlayerPostInit", &rep, |r| r.player_postinits += 1)?;
    wrap_hook_counter(lua, &env, "AddComponentPostInit", &rep, |r| r.component_postinits += 1)?;
    wrap_hook_counter(lua, &env, "AddClassPostConstruct", &rep, |r| r.class_postconstructs += 1)?;
    wrap_hook_counter(lua, &env, "AddGlobalClassPostConstruct", &rep, |r| r.class_postconstructs += 1)?;
    wrap_hook_counter(lua, &env, "AddSimPostInit", &rep, |r| r.sim_postinits += 1)?;
    wrap_hook_counter(lua, &env, "AddGamePostInit", &rep, |r| r.game_postinits += 1)?;
    wrap_hook_counter(lua, &env, "AddAction", &rep, |r| r.actions_added += 1)?;

    // Ensure `LoadPrefabFile` exists cleanly on `env`.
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

fn wrap_hook_counter<F>(
    lua: &Lua,
    env: &Table,
    fn_name: &str,
    rep: &Arc<Mutex<ModLoadReport>>,
    inc: F,
) -> Result<(), LuaError>
where
    F: Fn(&mut ModLoadReport) + Send + Sync + 'static,
{
    let orig: Value = env.raw_get(fn_name)?;
    let rep_c = Arc::clone(rep);
    let wrapped = lua.create_function(move |_, args: MultiValue| -> mlua::Result<Value> {
        if let Ok(mut r) = rep_c.lock() {
            inc(&mut r);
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

/// Lua 5.1 (stock DST) silently treats unrecognized `\X` escapes inside quoted
/// strings as literal `X`, whereas LuaJIT 2.1 raises `invalid escape sequence`.
/// Preserves all valid Lua 5.1/5.2/LuaJIT escapes and long strings/comments.
fn sanitize_lua51_escapes_in_strings(src: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(src.len());
    let mut i = 0usize;
    while i < src.len() {
        let b = src[i];
        // Skip line & long comments verbatim.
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
        // Skip long bracket strings verbatim.
        if let Some(eqs) = match_mod_long_bracket(src, i) {
            let end = skip_mod_long_bracket(src, i, eqs);
            out.extend_from_slice(&src[i..end]);
            i = end;
            continue;
        }
        // Short quoted strings: strip stray `\` before unknown escape chars.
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

fn run_chunk_in_mod_env(
    lua: &Lua,
    bytes: &[u8],
    chunk_name: &str,
    env: &Table,
) -> Result<(), LuaError> {
    let clean = strip_utf8_bom_bytes(bytes);
    let func = load_mod_lua_with_compat(lua, clean, chunk_name)?;
    func.set_environment(env.clone())?;
    func.call::<()>(())?;
    Ok(())
}

fn install_sandbox_catch_loops_compat(lua: &Lua) -> mlua::Result<()> {
    // Reuse the hardened `sim_host` contract if already missing.
    if !matches!(
        lua.globals().raw_get::<Value>("RunInSandboxSafeCatchInfiniteLoops")?,
        Value::Function(_)
    ) {
        let f = lua.create_function(
            |lua,
             (code, error_handler, maxops): (mlua::String, Option<Function>, Option<i64>)|
             -> mlua::Result<(bool, Value)> {
                let bytes = code.as_bytes();
                if bytes.first() == Some(&0x1b) {
                    return Ok((false, Value::String(lua.create_string("binary bytecode prohibited")?)));
                }
                let empty_env = lua.create_table()?;
                let chunk = match lua
                    .load(&*bytes)
                    .set_name("=sandbox")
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
                lua.set_hook(
                    mlua::HookTriggers::new().every_nth_instruction(limit),
                    |_, _| Err(mlua::Error::RuntimeError("infinite loop detected".to_string())),
                );
                let res = chunk.call::<Value>(());
                drop(guard);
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

/// Reassembles `worldgen_main.lua`'s raw serialized `savedata` sections.
fn assemble_worldgen_save_lua_compat_inner(output: &crate::WorldGenOutput) -> Result<String, LuaError> {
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
