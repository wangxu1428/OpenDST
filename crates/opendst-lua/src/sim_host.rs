// License: LicenseRef-Freeware-Non-Commercial
//! Headless official DST simulation host (`OfficialSimHost`).
//!
//! Boots unmodified official Steam DST `scripts/main.lua` + `Start()` against
//! an in-memory [`PersistentStore`] world save produced by `worldgen_main.lua`
//! (or a previous `SaveGame()` round-trip), spawns players through official
//! `SpawnPrefab` / `playerspawner`, ticks Lua + native physics/anim/netvars at
//! 30 Hz, and collects real component telemetry with zero process-global statics.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use mlua::{Function, Lua, Table, Value};
use opendst_vfs::VirtualFs;
use opendst_world::map_grid::{Pathfinder, ServerMap};
use opendst_world::netvars::NetVarStore;
use opendst_world::world::ShardKind;
use serde::{Deserialize, Serialize};

use crate::anim_sound_net::{install_anim_sound_net, tick_animations_and_dispatch};
use crate::entity_bridge::install_entity_bridge;
use crate::entity_store::{extract_guid, lock_entities, EntityStore, SimWorldBridge};
use crate::netvar_bindings::flush_dirty_netvars;
use crate::save_loader::{
    detect_latest_player_prefab, read_cluster_name, PersistentStore, StagedWorldSave,
};
use crate::server_env::{
    install_server_env_with_bridge, ConnectedClient, DedicatedServerConfig, ServerRuntimeState,
};
use crate::snapshot::{
    compute_day_phase_01, export_hybrid_frame_from_store, find_spawn_xz, HybridSimFrame,
    HybridWorldTerrain, MAX_SNAPSHOT_ENTITIES,
};
use crate::worldgen_env::WorldGenConfig;
use crate::{LuaError, LuaRuntime, ScriptProvider};

/// Fixed official DST simulation timestep (30 Hz).
pub const OFFICIAL_SIM_DT: f64 = 1.0 / 30.0;

/// Minimum entity count expected after loading a real DST Forest/Caves save.
pub const MIN_BOOT_NUM_ENTS: i64 = 500;

/// Telemetry snapshot returned by [`OfficialSimHost::step_ticks`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SimTickTelemetry {
    pub ticks_executed: u64,
    pub sim_time_sec: f64,
    pub wall_time_ms: f64,
    pub world_cycles: i64,
    pub world_phase: String,
    pub phases_observed: Vec<String>,
    pub world_season: String,
    pub num_ents_lua: i64,
    pub live_entities_rust: usize,
    pub player_guid: u32,
    pub player_prefab: String,
    pub player_health: f64,
    pub player_hunger: f64,
    pub player_sanity: f64,
    pub player_temperature: f64,
    pub find_entities_near_player: usize,
    pub crafted_axe: bool,
    pub cooked_food_prefab: Option<String>,
    pub sound_events_emitted: usize,
    pub anim_events_dispatched: usize,
    pub netvar_flushes: usize,
}

/// Metadata returned alongside a live [`OfficialSimHost`] booted directly from
/// a local Steam DST cluster shard (strictly read-only).
#[derive(Debug, Clone)]
pub struct SteamClusterBootInfo {
    pub staged: StagedWorldSave,
    pub cluster_name: String,
    pub detected_player_prefab: Option<String>,
}

/// Strictly per-world isolated host executing unmodified official DST Lua scripts.
pub struct OfficialSimHost {
    runtime: LuaRuntime,
    bridge: SimWorldBridge,
    server_cfg: DedicatedServerConfig,
    phases_observed: Vec<String>,
    crafted_axe: bool,
    cooked_food_prefab: Option<String>,
}

impl OfficialSimHost {
    /// Generates a fresh world via unmodified `scripts/worldgen_main.lua` in a
    /// disposable clean [`LuaRuntime`] using the exact deterministic seed in
    /// `worldgen_cfg`, then boots a fresh simulation VM from the serialized Lua
    /// save string.
    pub fn boot_from_worldgen(
        vfs: Arc<VirtualFs>,
        worldgen_cfg: &WorldGenConfig,
        server_cfg: &DedicatedServerConfig,
    ) -> Result<Self, LuaError> {
        let t0 = Instant::now();
        let provider: Arc<dyn ScriptProvider> = Arc::clone(&vfs) as Arc<dyn ScriptProvider>;
        let wg_rt = LuaRuntime::new(provider)?;
        let t_wg_rt = t0.elapsed().as_secs_f64();
        eprintln!("[BOOT_TIMING] wg_rt={t_wg_rt:.3}s");

        let t1 = Instant::now();
        let output = wg_rt.generate_world(worldgen_cfg)?;
        let t_gen = t1.elapsed().as_secs_f64();
        eprintln!("[BOOT_TIMING] generate_world={t_gen:.3}s");

        let t2 = Instant::now();
        let world_save_lua = assemble_worldgen_save_lua(&output)?;
        let t_asm = t2.elapsed().as_secs_f64();
        eprintln!(
            "[BOOT_TIMING] assemble_save={t_asm:.3}s bytes={}",
            world_save_lua.len()
        );

        let t3 = Instant::now();
        let host = Self::boot_from_save_lua(vfs, &world_save_lua, server_cfg)?;
        let t_boot = t3.elapsed().as_secs_f64();
        eprintln!("[BOOT_TIMING] boot_from_save_lua={t_boot:.3}s");
        Ok(host)
    }

    /// Stages a local Steam DST cluster shard strictly read-only into an isolated
    /// [`PersistentStore`] (preserving cluster metadata alongside the snapshot)
    /// and boots unmodified official `scripts/main.lua` + `Start()`.
    pub fn boot_from_steam_cluster(
        vfs: Arc<VirtualFs>,
        cluster_dir: &Path,
        shard_dir_name: &str,
    ) -> Result<(Self, SteamClusterBootInfo), LuaError> {
        let t_stage0 = Instant::now();
        let persistent_store = PersistentStore::new();
        let staged = persistent_store.stage_steam_cluster_shard(cluster_dir, 1, shard_dir_name)?;
        let cluster_name = read_cluster_name(cluster_dir);
        let detected_player_prefab =
            detect_latest_player_prefab(cluster_dir, shard_dir_name, &staged.session_id);
        let t_stage = t_stage0.elapsed().as_secs_f64();
        let shard_kind = if shard_dir_name.eq_ignore_ascii_case("caves") {
            ShardKind::Caves
        } else {
            ShardKind::Master
        };
        let server_cfg = DedicatedServerConfig {
            shard_kind,
            shard_id: if shard_kind == ShardKind::Caves {
                "2".to_string()
            } else {
                "1".to_string()
            },
            session_id: staged.session_id.clone(),
            world_save_lua: staged.save_key.clone(),
            world_name: cluster_name.clone(),
            seed: 0,
        };
        if let Some(raw_save) = persistent_store.get(&staged.save_key) {
            persistent_store.set(&server_cfg.world_save_lua, raw_save, false);
        }
        let t_boot0 = Instant::now();
        let host = Self::boot_from_save_lua_with_store(vfs, persistent_store, &server_cfg)?;
        let t_boot = t_boot0.elapsed().as_secs_f64();
        eprintln!(
            "[BOOT_TIMING] steam_cluster stage={t_stage:.3}s boot_from_save_lua={t_boot:.3}s bytes={}",
            staged.byte_len
        );
        Ok((
            host,
            SteamClusterBootInfo {
                staged,
                cluster_name,
                detected_player_prefab,
            },
        ))
    }

    /// Boots unmodified official `scripts/main.lua` and calls global `Start()`
    /// against `world_save_lua` staged inside an isolated in-memory [`PersistentStore`].
    pub fn boot_from_save_lua(
        vfs: Arc<VirtualFs>,
        world_save_lua: &str,
        server_cfg: &DedicatedServerConfig,
    ) -> Result<Self, LuaError> {
        let persistent_store = PersistentStore::new();
        persistent_store.set(&server_cfg.world_save_lua, world_save_lua.to_string(), false);
        Self::boot_from_save_lua_with_store(vfs, persistent_store, server_cfg)
    }

    fn boot_from_save_lua_with_store(
        vfs: Arc<VirtualFs>,
        persistent_store: PersistentStore,
        server_cfg: &DedicatedServerConfig,
    ) -> Result<Self, LuaError> {
        let provider: Arc<dyn ScriptProvider> = vfs;
        let runtime = LuaRuntime::new(provider)?;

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
        // Install entity/component/anim/sound/net/map/pathfinder prototypes before
        // server singletons and unmodified `scripts/main.lua`.
        install_entity_bridge(lua, &bridge)?;
        install_anim_sound_net(lua, &bridge)?;
        install_server_env_with_bridge(lua, server_cfg, &bridge)?;

        runtime.exec_script("scripts/main.lua")?;

        // `util.lua:834` calls `debug.sethook`, which OpenDST's sandbox intentionally
        // keeps `nil`. Install a Rust host implementation with real instruction-count
        // `maxops` termination AND temporary clearing/restoration of global `string`
        // (matching `util.lua:826-841`) while keeping `debug.sethook` strictly `nil`.
        install_sandbox_safe_catch_infinite_loops(lua)?;

        let start_fn: Function = lua.globals().get("Start").map_err(|e| {
            LuaError::Runtime(format!("missing global Start() after main.lua: {e}"))
        })?;
        start_fn.call::<()>(())?;

        // `gamelogic.lua:993` calls `SetPause(true, "InitGame")` after loading the map;
        // dedicated server simulation unpauses once the map finishes loading.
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
        let mut st = bridge
            .state
            .lock()
            .map_err(|_| LuaError::Runtime("ServerRuntimeState mutex poisoned".to_string()))?;
        st.paused = false;
        st.debug_paused = false;
        drop(st);

        // Verify world boot contract via real Lua globals.
        let (has_world, is_master, has_map, has_clock, num_ents): (bool, bool, bool, bool, i64) = lua
            .load(
                r#"
                local w = rawget(_G, "TheWorld")
                if w == nil then
                    return false, false, false, false, 0
                end
                local is_m = (w.ismastersim == true)
                local has_m = (w.Map ~= nil)
                local has_c = (w.components ~= nil and w.components.clock ~= nil)
                    or (w.net ~= nil and w.net.components ~= nil and w.net.components.clock ~= nil)
                local n = 0
                if type(rawget(_G, "Ents")) == "table" then
                    if type(rawget(_G, "GetTableSize")) == "function" then
                        n = GetTableSize(Ents)
                    else
                        for _ in pairs(Ents) do n = n + 1 end
                    end
                end
                return true, is_m, has_m, has_c, n
                "#,
            )
            .eval()?;

        if !has_world {
            return Err(LuaError::Runtime(
                "official boot failed: TheWorld is nil after Start()".to_string(),
            ));
        }
        if !is_master {
            return Err(LuaError::Runtime(
                "official boot failed: TheWorld.ismastersim is not true".to_string(),
            ));
        }
        if !has_map {
            return Err(LuaError::Runtime(
                "official boot failed: TheWorld.Map is nil".to_string(),
            ));
        }
        if !has_clock {
            return Err(LuaError::Runtime(
                "official boot failed: TheWorld.components.clock is nil".to_string(),
            ));
        }
        if num_ents <= MIN_BOOT_NUM_ENTS {
            return Err(LuaError::Runtime(format!(
                "official boot failed: NumEnts={num_ents} <= {MIN_BOOT_NUM_ENTS}"
            )));
        }

        let mut host = Self {
            runtime,
            bridge,
            server_cfg: server_cfg.clone(),
            phases_observed: Vec::new(),
            crafted_axe: false,
            cooked_food_prefab: None,
        };
        host.record_current_phase()?;
        Ok(host)
    }

    /// Exposes the underlying per-world [`LuaRuntime`].
    pub fn runtime(&self) -> &LuaRuntime {
        &self.runtime
    }

    /// Exposes the shared per-world [`SimWorldBridge`].
    pub fn bridge(&self) -> &SimWorldBridge {
        &self.bridge
    }

    /// Exposes the active [`DedicatedServerConfig`].
    pub fn server_cfg(&self) -> &DedicatedServerConfig {
        &self.server_cfg
    }

    /// Records that a real axe craft succeeded (or lets inspection override).
    pub fn set_crafted_axe(&mut self, crafted: bool) {
        self.crafted_axe = crafted;
    }

    /// Records the prefab name produced by a real cookpot dish completion.
    pub fn set_cooked_food_prefab(&mut self, prefab: Option<String>) {
        self.cooked_food_prefab = prefab;
    }

    /// Registers a client on [`ServerRuntimeState`], spawns `prefab` via official
    /// `SpawnPrefab`, places it using `playerspawner:SpawnAtNextLocation` (or a
    /// valid land fallback), and dispatches `ms_playerjoined` + `ms_playerspawn`.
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
            if let Some(existing) = st
                .connected_clients
                .iter_mut()
                .find(|c| c.userid == userid)
            {
                existing.name = display_name.to_string();
                existing.prefab = prefab.to_string();
            } else {
                st.connected_clients.push(ConnectedClient {
                    userid: userid.to_string(),
                    name: display_name.to_string(),
                    prefab: prefab.to_string(),
                    admin: true,
                    performance: 0,
                    colour: [1.0, 1.0, 1.0, 1.0],
                });
            }
            st.client_in_world = true;
        }

        let lua = self.runtime.lua();
        let guid_val: Value = lua
            .load(
                r#"
                local prefab, userid, display_name = ...
                assert(TheWorld ~= nil, "TheWorld missing in spawn_player")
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
                -- `player_common.lua:853` automatically schedules `ms_playerjoined`
                -- via `jointask` on tick 0; firing it manually here double-notifies
                -- `worldoverseer` and triggers nil arithmetic on `playerstats.endtime`.
                TheWorld:PushEvent("ms_playerspawn", player)
                if type(AllPlayers) == "table" then
                    local found = false
                    for _, p in ipairs(AllPlayers) do
                        if p == player then found = true break end
                    end
                    if not found then
                        table.insert(AllPlayers, player)
                    end
                end
                return player.GUID
                "#,
            )
            .call((prefab, userid, display_name))?;

        let guid = extract_guid(&guid_val)
            .map_err(|e| LuaError::Runtime(format!("invalid spawned player GUID: {e}")))?;
        Ok(guid)
    }

    /// Advances the simulation by `ticks` fixed 30 Hz steps (`dt = 1/30 s`)
    /// with zero suppressed Lua errors, then returns a real telemetry snapshot.
    pub fn step_ticks(
        &mut self,
        ticks: u64,
        player_guid: Option<u32>,
    ) -> Result<SimTickTelemetry, LuaError> {
        let start = Instant::now();
        let (_, anim_events_dispatched, netvar_flushes) = self.step_n_ticks_inner(ticks)?;
        let wall_time_ms = start.elapsed().as_secs_f64() * 1000.0;
        self.snapshot_telemetry(
            ticks,
            wall_time_ms,
            player_guid,
            anim_events_dispatched,
            netvar_flushes,
        )
    }

    /// Lightweight single-tick stepper for the 30 Hz live simulation loop.
    /// Skips full Lua telemetry inspection and returns the updated sim tick.
    pub fn step_one_tick(&mut self) -> Result<u64, LuaError> {
        self.step_n_ticks_fast(1)
    }

    /// Lightweight multi-tick stepper for the 30 Hz live simulation loop.
    /// Skips full Lua telemetry inspection and returns the updated sim tick.
    pub fn step_n_ticks_fast(&mut self, ticks: u64) -> Result<u64, LuaError> {
        let (latest_tick, _, _) = self.step_n_ticks_inner(ticks)?;
        Ok(latest_tick)
    }

    fn step_n_ticks_inner(&mut self, ticks: u64) -> Result<(u64, usize, usize), LuaError> {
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
        let get_phase_fn: Function = match lua.globals().raw_get::<Value>("_opendst_get_phase_fn")? {
            Value::Function(f) => f,
            _ => {
                let f: Function = lua
                    .load(
                        r#"
                        return function()
                            local w = rawget(_G, "TheWorld")
                            if w ~= nil and w.state ~= nil and w.state.phase ~= nil then
                                return tostring(w.state.phase)
                            end
                            return ""
                        end
                        "#,
                    )
                    .eval()?;
                lua.globals().raw_set("_opendst_get_phase_fn", f.clone())?;
                f
            }
        };

        let mut latest_tick = self
            .bridge
            .state
            .lock()
            .map_err(|_| LuaError::Runtime("ServerRuntimeState mutex poisoned".to_string()))?
            .tick;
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
                latest_tick = st.tick;
                st.paused || st.debug_paused
            };

            // Step pure-Rust physics without holding locks across Lua callbacks.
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

            let phase: String = get_phase_fn.call(())?;
            if !phase.is_empty() && !self.phases_observed.iter().any(|p| p == &phase) {
                self.phases_observed.push(phase);
            }
            if latest_tick % 5 == 0 {
                if let Ok(cg) = lua.globals().get::<Function>("collectgarbage") {
                    let _ = cg.call::<Value>(("step", 400));
                }
            }
        }

        Ok((latest_tick, anim_events_dispatched, netvar_flushes))
    }

    /// Exports terrain dimensions, tile scale, raw tile grid, and spawn XZ
    /// without holding any Rust mutex across Lua calls.
    pub fn export_world_terrain(&self) -> Result<HybridWorldTerrain, LuaError> {
        let (width, height, tile_scale, tiles) = {
            let map = self
                .bridge
                .map
                .lock()
                .map_err(|_| LuaError::Runtime("ServerMap mutex poisoned".to_string()))?;
            let (w, h) = map.get_size();
            let scale = if map.tile_scale().is_finite() && map.tile_scale() > 0.0 {
                map.tile_scale()
            } else {
                4.0
            };
            (w, h, scale, map.tiles().to_vec())
        };
        let spawn_xz = {
            let store = lock_entities(&self.bridge.entities)?;
            find_spawn_xz(&store)
        };
        Ok(HybridWorldTerrain {
            width,
            height,
            tile_scale,
            tiles,
            spawn_xz,
        })
    }

    /// Exports a pure-data 30 Hz render, lighting, and drained-audio snapshot
    /// from live Lua clock/season state and Rust [`EntityStore`].
    ///
    /// Strictly releases all Rust mutexes before invoking Lua.
    pub fn export_hybrid_frame(
        &mut self,
        focus_xz: [f32; 2],
        cull_radius: f32,
        player_guid: u32,
    ) -> Result<HybridSimFrame, LuaError> {
        let (sim_tick, sim_time_sec, fallback_season) = {
            let st = self
                .bridge
                .state
                .lock()
                .map_err(|_| LuaError::Runtime("ServerRuntimeState mutex poisoned".to_string()))?;
            (st.tick, st.time_sec, st.season.clone())
        };

        let lua = self.runtime.lua();
        let export_clock_fn: Function = match lua.globals().raw_get::<Value>("_opendst_export_clock_fn")? {
            Value::Function(f) => f,
            _ => {
                let f: Function = lua
                    .load(
                        r#"
                        return function()
                            local w = rawget(_G, "TheWorld")
                            local clock = (w ~= nil and w.net ~= nil and w.net.components ~= nil and w.net.components.clock)
                                or (w ~= nil and w.components ~= nil and w.components.clock)
                                or nil
                            local state = (w ~= nil and w.state) or nil
                            local phase = ""
                            if clock ~= nil and clock.phase ~= nil and tostring(clock.phase) ~= "" then
                                phase = tostring(clock.phase)
                            elseif state ~= nil and state.phase ~= nil then
                                phase = tostring(state.phase)
                            end
                            local season = ""
                            if state ~= nil and state.season ~= nil then
                                season = tostring(state.season)
                            end
                            local timeinphase = nil
                            if state ~= nil and type(state.timeinphase) == "number" then
                                timeinphase = state.timeinphase
                            elseif clock ~= nil then
                                if type(clock.GetTimeInPhase) == "function" then
                                    local v = clock:GetTimeInPhase()
                                    if type(v) == "number" then timeinphase = v end
                                end
                                if timeinphase == nil and type(clock.timeinphase) == "number" then
                                    timeinphase = clock.timeinphase
                                end
                            end
                            local segs_tbl = (state ~= nil and type(state.segs) == "table") and state.segs or nil
                            local day_segs, dusk_segs, night_segs = nil, nil, nil
                            if clock ~= nil then
                                if type(clock.GetDaySegs) == "function" then
                                    local v = clock:GetDaySegs()
                                    if type(v) == "number" then day_segs = v end
                                end
                                if type(clock.GetDuskSegs) == "function" then
                                    local v = clock:GetDuskSegs()
                                    if type(v) == "number" then dusk_segs = v end
                                end
                                if type(clock.GetNightSegs) == "function" then
                                    local v = clock:GetNightSegs()
                                    if type(v) == "number" then night_segs = v end
                                end
                            end
                            if day_segs == nil and segs_tbl ~= nil and type(segs_tbl.day) == "number" then
                                day_segs = segs_tbl.day
                            end
                            if dusk_segs == nil and segs_tbl ~= nil and type(segs_tbl.dusk) == "number" then
                                dusk_segs = segs_tbl.dusk
                            end
                            if night_segs == nil and segs_tbl ~= nil and type(segs_tbl.night) == "number" then
                                night_segs = segs_tbl.night
                            end
                            return {
                                phase = phase,
                                season = season,
                                timeinphase = timeinphase or 0.0,
                                day_segs = day_segs or 8,
                                dusk_segs = dusk_segs or 6,
                                night_segs = night_segs or 2,
                            }
                        end
                        "#,
                    )
                    .eval()?;
                lua.globals().raw_set("_opendst_export_clock_fn", f.clone())?;
                f
            }
        };
        let tbl: Table = export_clock_fn.call(())?;

        let phase_name: String = tbl.get("phase")?;
        let lua_season: String = tbl.get("season")?;
        let season = if lua_season.is_empty() {
            fallback_season
        } else {
            lua_season
        };
        let time_in_phase: f64 = tbl.get("timeinphase")?;
        let day_segs: f64 = tbl.get("day_segs")?;
        let dusk_segs: f64 = tbl.get("dusk_segs")?;
        let night_segs: f64 = tbl.get("night_segs")?;
        let day_phase_01 =
            compute_day_phase_01(&phase_name, time_in_phase, day_segs, dusk_segs, night_segs);

        self.record_phase_string(phase_name.clone());

        let mut store = lock_entities(&self.bridge.entities)?;
        Ok(export_hybrid_frame_from_store(
            &mut store,
            sim_tick,
            sim_time_sec,
            day_phase_01,
            phase_name,
            season,
            focus_xz,
            cull_radius,
            player_guid,
            MAX_SNAPSHOT_ENTITIES,
        ))
    }

    /// Spawns a lit official `campfire` at `(x, 0, z)` with 100% fuel and
    /// returns its entity GUID.
    pub fn spawn_campfire_near(&mut self, x: f32, z: f32) -> Result<u32, LuaError> {
        if !x.is_finite() || !z.is_finite() {
            return Err(LuaError::Runtime(format!(
                "spawn_campfire_near requires finite coordinates, got ({x}, {z})"
            )));
        }
        let guid_val: Value = self
            .runtime
            .lua()
            .load(
                r#"
                local x, z = ...
                assert(TheWorld ~= nil, "TheWorld missing in spawn_campfire_near")
                local fire = SpawnPrefab("campfire")
                assert(fire ~= nil, "SpawnPrefab('campfire') returned nil")
                if fire.Transform ~= nil then
                    fire.Transform:SetPosition(x, 0, z)
                end
                if fire.components ~= nil and fire.components.fueled ~= nil and fire.components.fueled.SetPercent ~= nil then
                    fire.components.fueled:SetPercent(1.0)
                end
                return fire.GUID
                "#,
            )
            .call((x as f64, z as f64))?;
        extract_guid(&guid_val)
            .map_err(|e| LuaError::Runtime(format!("invalid spawned campfire GUID: {e}")))
    }

    /// Dispatches official `TheWorld:PushEvent("ms_setphase", phase)` for
    /// `"day"`, `"dusk"`, or `"night"`.
    pub fn push_world_phase(&mut self, phase: &str) -> Result<(), LuaError> {
        if !matches!(phase, "day" | "dusk" | "night") {
            return Err(LuaError::Runtime(format!(
                "invalid world phase '{phase}'; expected 'day', 'dusk', or 'night'"
            )));
        }
        self.runtime
            .lua()
            .load(
                r#"
                local phase = ...
                assert(TheWorld ~= nil, "TheWorld missing in push_world_phase")
                TheWorld:PushEvent("ms_setphase", phase)
                "#,
            )
            .call::<()>(phase)?;
        self.record_current_phase()
    }

    /// Invokes official DST `SaveGame(false)` and extracts the serialized world
    /// Lua save string from the isolated [`PersistentStore`].
    pub fn save_world_to_string(&mut self) -> Result<String, LuaError> {
        let lua = self.runtime.lua();
        let save_fn: Function = lua
            .globals()
            .get("SaveGame")
            .map_err(|e| LuaError::Runtime(format!("missing global SaveGame(): {e}")))?;
        save_fn.call::<()>(false)?;

        if let Some(saved) = self.bridge.persistent_store.get(&self.server_cfg.world_save_lua) {
            return Ok(saved);
        }
        Err(LuaError::Runtime(format!(
            "SaveGame() completed but no payload was written to PersistentStore key '{}'",
            self.server_cfg.world_save_lua
        )))
    }

    /// Reads honest live telemetry directly from Lua `TheWorld`, player entity,
    /// `TheSim:FindEntities`, and Rust [`EntityStore`].
    pub fn snapshot_telemetry(
        &self,
        ticks_executed: u64,
        wall_time_ms: f64,
        player_guid: Option<u32>,
        anim_events_dispatched: usize,
        netvar_flushes: usize,
    ) -> Result<SimTickTelemetry, LuaError> {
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

        let pguid_arg: i64 = player_guid.map(|g| g as i64).unwrap_or(0);
        let tbl: Table = self
            .runtime
            .lua()
            .load(
                r#"
                local pguid = ...
                local w = rawget(_G, "TheWorld")
                local cycles = 0
                local phase = ""
                local season = ""
                if w ~= nil and w.state ~= nil then
                    cycles = tonumber(w.state.cycles) or 0
                    phase = tostring(w.state.phase or "")
                    season = tostring(w.state.season or "")
                end
                local num_ents = 0
                if type(rawget(_G, "Ents")) == "table" then
                    if type(rawget(_G, "GetTableSize")) == "function" then
                        num_ents = GetTableSize(Ents)
                    else
                        for _ in pairs(Ents) do num_ents = num_ents + 1 end
                    end
                end
                local p_prefab = ""
                local p_health, p_hunger, p_sanity, p_temp = 0, 0, 0, 0
                local near_count = 0
                local has_axe = false
                if pguid > 0 and type(rawget(_G, "Ents")) == "table" then
                    local p = Ents[pguid]
                    if p ~= nil and p:IsValid() then
                        p_prefab = tostring(p.prefab or "")
                        if p.components ~= nil then
                            if p.components.health ~= nil then
                                p_health = tonumber(p.components.health.currenthealth) or 0
                            end
                            if p.components.hunger ~= nil then
                                p_hunger = tonumber(p.components.hunger.current) or 0
                            end
                            if p.components.sanity ~= nil then
                                p_sanity = tonumber(p.components.sanity.current) or 0
                            end
                            if p.components.temperature ~= nil then
                                p_temp = tonumber(p.components.temperature.current) or 0
                            end
                            if p.components.inventory ~= nil then
                                local eq = (EQUIPSLOTS ~= nil and p.components.inventory.GetEquippedItem ~= nil)
                                    and p.components.inventory:GetEquippedItem(EQUIPSLOTS.HANDS) or nil
                                has_axe = (p.components.inventory.Has ~= nil and p.components.inventory:Has("axe", 1) == true)
                                    or (eq ~= nil and eq.prefab == "axe")
                            end
                        end
                        if p.Transform ~= nil and TheSim ~= nil and TheSim.FindEntities ~= nil then
                            local x, y, z = p.Transform:GetWorldPosition()
                            local found = TheSim:FindEntities(x, y, z, 25)
                            if type(found) == "table" then
                                near_count = #found
                            end
                        end
                    end
                end
                return {
                    cycles = cycles,
                    phase = phase,
                    season = season,
                    num_ents = num_ents,
                    p_prefab = p_prefab,
                    p_health = p_health,
                    p_hunger = p_hunger,
                    p_sanity = p_sanity,
                    p_temp = p_temp,
                    near_count = near_count,
                    has_axe = has_axe,
                }
                "#,
            )
            .call(pguid_arg)?;

        let lua_has_axe: bool = tbl.get("has_axe")?;
        Ok(SimTickTelemetry {
            ticks_executed,
            sim_time_sec,
            wall_time_ms,
            world_cycles: tbl.get("cycles")?,
            world_phase: tbl.get("phase")?,
            phases_observed: self.phases_observed.clone(),
            world_season: tbl.get("season")?,
            num_ents_lua: tbl.get("num_ents")?,
            live_entities_rust,
            player_guid: player_guid.unwrap_or(0),
            player_prefab: tbl.get("p_prefab")?,
            player_health: tbl.get("p_health")?,
            player_hunger: tbl.get("p_hunger")?,
            player_sanity: tbl.get("p_sanity")?,
            player_temperature: tbl.get("p_temp")?,
            find_entities_near_player: tbl.get::<i64>("near_count")?.max(0) as usize,
            crafted_axe: self.crafted_axe || lua_has_axe,
            cooked_food_prefab: self.cooked_food_prefab.clone(),
            sound_events_emitted,
            anim_events_dispatched,
            netvar_flushes,
        })
    }

    fn record_phase_string(&mut self, phase: String) {
        if !phase.is_empty() && !self.phases_observed.iter().any(|p| p == &phase) {
            self.phases_observed.push(phase);
        }
    }

    fn record_current_phase(&mut self) -> Result<(), LuaError> {
        let phase: String = self
            .runtime
            .lua()
            .load(
                r#"
                local w = rawget(_G, "TheWorld")
                if w ~= nil and w.state ~= nil and w.state.phase ~= nil then
                    return tostring(w.state.phase)
                end
                return ""
                "#,
            )
            .eval()?;
        self.record_phase_string(phase);
        Ok(())
    }
}

/// Installs a hardened Rust implementation of `RunInSandboxSafeCatchInfiniteLoops`
/// that keeps `debug.sethook` strictly `nil` in Lua while enforcing instruction-count
/// termination (`maxops`) and unconditionally clearing/restoring `_G.string` via a
/// `Drop` guard.
fn install_sandbox_safe_catch_infinite_loops(lua: &Lua) -> mlua::Result<()> {
    let f = lua.create_function(
        |lua,
         (code, error_handler, maxops): (
            mlua::String,
            Option<Function>,
            Option<i64>,
        )|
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
            let string_tbl: Option<Table> = match lua.globals().raw_get::<Value>("string")? {
                Value::Table(t) => Some(t),
                _ => None,
            };
            let mut string_backup: Vec<(Value, Value)> = Vec::new();
            if let Some(ref tbl) = string_tbl {
                for pair in tbl.pairs::<Value, Value>() {
                    let (k, v) = pair?;
                    string_backup.push((k, v));
                }
            }

            let jit_tbl: Option<Table> = match lua.globals().raw_get::<Value>("jit")? {
                Value::Table(t) => Some(t),
                _ => None,
            };

            struct SandboxGuard<'a> {
                lua: &'a Lua,
                string_tbl: Option<Table>,
                string_backup: Vec<(Value, Value)>,
                jit_tbl: Option<Table>,
                jit_was_on: bool,
            }
            impl Drop for SandboxGuard<'_> {
                fn drop(&mut self) {
                    self.lua.remove_hook();
                    if self.jit_was_on {
                        if let Some(ref jt) = self.jit_tbl {
                            if let Ok(Value::Function(on_fn)) = jt.raw_get::<Value>("on") {
                                let _ = on_fn.call::<()>(());
                            }
                        }
                    }
                    if let Some(ref tbl) = self.string_tbl {
                        for (k, v) in self.string_backup.drain(..) {
                            let _ = tbl.raw_set(k, v);
                        }
                    }
                }
            }

            // Construct the guard immediately after collecting `string_backup` so any `?`
            // error during clearing `_G.string` or toggling LuaJIT still restores cleanly.
            let mut guard = SandboxGuard {
                lua,
                string_tbl,
                string_backup,
                jit_tbl,
                jit_was_on: false,
            };

            if let Some(ref tbl) = guard.string_tbl {
                for (k, _) in &guard.string_backup {
                    tbl.raw_set(k.clone(), Value::Nil)?;
                }
            }

            // Disable LuaJIT trace compilation during the untrusted sandboxed call
            // so `LUA_MASKCOUNT` (`every_nth_instruction`) is guaranteed to fire even
            // on tight empty loops (`while true do end`).
            let jit_status_on = if let Some(ref jt) = guard.jit_tbl {
                match jt.raw_get::<Value>("status")? {
                    Value::Function(status_fn) => status_fn.call::<bool>(()).unwrap_or(false),
                    _ => false,
                }
            } else {
                false
            };
            if jit_status_on {
                guard.jit_was_on = true;
                if let Some(ref jt) = guard.jit_tbl {
                    if let Value::Function(off_fn) = jt.raw_get::<Value>("off")? {
                        let _ = off_fn.call::<()>(());
                    }
                }
            }

            lua.set_hook(
                mlua::HookTriggers::new().every_nth_instruction(limit),
                |_, _| Err(mlua::Error::RuntimeError("infinite loop detected".to_string())),
            );

            let res = chunk.call::<Value>(());
            // Restore `_G.string`, JIT state, and remove the hook BEFORE invoking
            // `error_handler` so it can safely use `string.*` without hook limits.
            drop(guard);

            match res {
                Ok(val) => Ok((true, val)),
                Err(err) => {
                    let err_str = Value::String(lua.create_string(err.to_string())?);
                    let handled = if let Some(eh) = error_handler {
                        eh.call::<Value>(err_str)?
                    } else {
                        err_str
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

/// Reassembles the complete official DST `savedata` Lua chunk from
/// `worldgen_main.lua`'s raw serialized sections so `map.prefab`, `topology`,
/// `roads`, `generated`, `meta`, `world_network`, and per-prefab entity records
/// survive intact into `DoInitGame`.
fn assemble_worldgen_save_lua(output: &crate::WorldGenOutput) -> Result<String, LuaError> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ScriptProvider;
    use opendst_world::world::ShardKind;
    use std::collections::HashMap;

    struct MapProvider(HashMap<String, String>);

    impl ScriptProvider for MapProvider {
        fn read_script(&self, path: &str) -> Result<String, LuaError> {
            let norm = path.replace('\\', "/").to_ascii_lowercase();
            self.0
                .get(&norm)
                .cloned()
                .ok_or_else(|| LuaError::Provider(format!("missing script: {path}")))
        }

        fn file_exists(&self, path: &str) -> bool {
            let norm = path.replace('\\', "/").to_ascii_lowercase();
            self.0.contains_key(&norm)
        }
    }

    #[test]
    fn telemetry_serde_round_trip() {
        let t = SimTickTelemetry {
            ticks_executed: 14_400,
            sim_time_sec: 480.0,
            wall_time_ms: 123.4,
            world_cycles: 1,
            world_phase: "day".to_string(),
            phases_observed: vec!["day".to_string(), "dusk".to_string(), "night".to_string()],
            world_season: "autumn".to_string(),
            num_ents_lua: 8_192,
            live_entities_rust: 8_192,
            player_guid: 42,
            player_prefab: "wilson".to_string(),
            player_health: 150.0,
            player_hunger: 112.5,
            player_sanity: 198.0,
            player_temperature: 22.0,
            find_entities_near_player: 17,
            crafted_axe: true,
            cooked_food_prefab: Some("meatballs".to_string()),
            sound_events_emitted: 12,
            anim_events_dispatched: 4,
            netvar_flushes: 9,
        };
        let encoded = serde_json::to_string(&t).expect("serialize telemetry");
        let decoded: SimTickTelemetry = serde_json::from_str(&encoded).expect("deserialize");
        assert_eq!(t, decoded);
    }

    #[test]
    fn official_sim_host_steps_synthetic_world_without_steam() {
        let mut scripts = HashMap::new();
        scripts.insert(
            "scripts/main.lua".to_string(),
            r#"
            Ents = {}
            AllPlayers = {}
            function Start()
                TheWorld = {
                    ismastersim = true,
                    Map = {},
                    state = { cycles = 0, phase = "day", season = "autumn" },
                    components = { clock = {} },
                    PushEvent = function() end,
                }
                for i = 1, 505 do
                    local e = TheSim:CreateEntity()
                    local g = e:GetGUID()
                    local inst = {
                        GUID = g,
                        entity = e,
                        prefab = "stub",
                        IsValid = function() return true end,
                    }
                    Ents[g] = inst
                end
            end
            function Update(dt)
                local t = TheSim:GetTick()
                if t == 2 then
                    TheWorld.state.phase = "dusk"
                elseif t == 4 then
                    TheWorld.state.phase = "night"
                elseif t == 6 then
                    TheWorld.state.phase = "day"
                    TheWorld.state.cycles = 1
                end
            end
            function SaveGame(isshutdown)
                local save_lua = "return { meta = { cycles = " .. tostring(TheWorld.state.cycles) .. " } }"
                TheSim:SetPersistentString(json_settings and "synthetic.lua" or "synthetic.lua", save_lua, false)
            end
            "#
            .to_string(),
        );
        let provider: Arc<dyn ScriptProvider> = Arc::new(MapProvider(scripts));
        let runtime = LuaRuntime::new(provider).expect("create runtime");
        let cfg = DedicatedServerConfig {
            shard_kind: ShardKind::Master,
            shard_id: "1".to_string(),
            session_id: "SYNTH_SESS".to_string(),
            world_save_lua: "synthetic.lua".to_string(),
            world_name: "Synth".to_string(),
            seed: 42,
        };
        let persistent_store = PersistentStore::new();
        persistent_store.set(&cfg.world_save_lua, "return {}", false);
        let bridge = SimWorldBridge::new(
            Arc::new(Mutex::new(EntityStore::new())),
            Arc::new(Mutex::new(ServerMap::from_raw(16, 16, vec![0; 256]))),
            Arc::new(Mutex::new(Pathfinder::new())),
            Arc::new(Mutex::new(NetVarStore::new())),
            Arc::new(Mutex::new(ServerRuntimeState::from_config(&cfg))),
            persistent_store,
        );
        install_entity_bridge(runtime.lua(), &bridge).expect("install entity bridge");
        install_anim_sound_net(runtime.lua(), &bridge).expect("install anim/sound/net");
        install_server_env_with_bridge(runtime.lua(), &cfg, &bridge).expect("install server env");
        runtime.exec_script("scripts/main.lua").expect("exec main");
        runtime
            .lua()
            .globals()
            .get::<Function>("Start")
            .expect("Start")
            .call::<()>(())
            .expect("call Start");

        let mut host = OfficialSimHost {
            runtime,
            bridge,
            server_cfg: cfg,
            phases_observed: Vec::new(),
            crafted_axe: false,
            cooked_food_prefab: None,
        };
        host.record_current_phase().expect("initial phase");
        let tel = host.step_ticks(6, None).expect("step 6 ticks");
        assert_eq!(tel.ticks_executed, 6);
        assert_eq!(tel.world_cycles, 1);
        assert_eq!(
            tel.phases_observed,
            vec!["day".to_string(), "dusk".to_string(), "night".to_string()]
        );
        assert!(tel.num_ents_lua >= 505);
        assert!(tel.live_entities_rust >= 505);
        let saved = host.save_world_to_string().expect("save");
        assert!(saved.contains("cycles = 1"));
    }

    #[test]
    fn official_sim_host_exports_terrain_frame_campfire_and_phase() {
        let mut scripts = HashMap::new();
        scripts.insert(
            "scripts/main.lua".to_string(),
            r#"
            Ents = {}
            function Start()
                TheWorld = {
                    ismastersim = true,
                    state = { cycles = 0, phase = "day", timeinphase = 0.5, season = "winter" },
                    net = {
                        components = {
                            clock = {
                                phase = "day",
                                GetDaySegs = function() return 8 end,
                                GetDuskSegs = function() return 4 end,
                                GetNightSegs = function() return 4 end,
                                GetTimeInPhase = function() return 0.5 end,
                            },
                        },
                    },
                    PushEvent = function(_, ev, data)
                        if ev == "ms_setphase" then
                            TheWorld.state.phase = data
                            TheWorld.net.components.clock.phase = data
                            TheWorld.state.timeinphase = 0.25
                        end
                    end,
                }
                local portal_e = TheSim:CreateEntity()
                local portal_tx = portal_e:AddTransform()
                portal_tx:SetPosition(12, 0, -8)
                local portal_g = portal_e:GetGUID()
                Ents[portal_g] = { GUID = portal_g, entity = portal_e, prefab = "multiplayer_portal", IsValid = function() return true end }
            end
            function SpawnPrefab(prefab)
                local e = TheSim:CreateEntity()
                local tx = e:AddTransform()
                local lt = e:AddLight()
                lt:SetRadius(4.0)
                lt:SetIntensity(0.8)
                lt:SetFalloff(0.5)
                lt:Enable(true)
                local g = e:GetGUID()
                local fuel = 0.0
                local inst = {
                    GUID = g,
                    entity = e,
                    prefab = prefab,
                    Transform = tx,
                    Light = lt,
                    components = {
                        fueled = {
                            SetPercent = function(_, p) fuel = p end,
                            GetPercent = function() return fuel end,
                        },
                    },
                    IsValid = function() return true end,
                }
                inst._fuel = function() return fuel end
                Ents[g] = inst
                return inst
            end
            "#
            .to_string(),
        );
        let provider: Arc<dyn ScriptProvider> = Arc::new(MapProvider(scripts));
        let runtime = LuaRuntime::new(provider).expect("create runtime");
        let cfg = DedicatedServerConfig {
            shard_kind: ShardKind::Master,
            shard_id: "1".to_string(),
            session_id: "M42_SNAP".to_string(),
            world_save_lua: "snap.lua".to_string(),
            world_name: "Snap".to_string(),
            seed: 9,
        };
        let bridge = SimWorldBridge::new(
            Arc::new(Mutex::new(EntityStore::new())),
            Arc::new(Mutex::new(ServerMap::from_raw(8, 8, vec![6; 64]))),
            Arc::new(Mutex::new(Pathfinder::new())),
            Arc::new(Mutex::new(NetVarStore::new())),
            Arc::new(Mutex::new(ServerRuntimeState::from_config(&cfg))),
            PersistentStore::new(),
        );
        install_entity_bridge(runtime.lua(), &bridge).expect("install entity bridge");
        install_anim_sound_net(runtime.lua(), &bridge).expect("install anim/sound/net");
        install_server_env_with_bridge(runtime.lua(), &cfg, &bridge).expect("install server env");
        runtime.exec_script("scripts/main.lua").expect("exec main");
        runtime
            .lua()
            .globals()
            .get::<Function>("Start")
            .expect("Start")
            .call::<()>(())
            .expect("call Start");

        let mut host = OfficialSimHost {
            runtime,
            bridge,
            server_cfg: cfg,
            phases_observed: Vec::new(),
            crafted_axe: false,
            cooked_food_prefab: None,
        };

        // Mark spawned entity prefab_name in Rust EntityStore for portal lookup test.
        {
            let mut store = lock_entities(&host.bridge.entities).expect("lock store");
            if let Some(rec) = store.get_mut(1) {
                rec.prefab_name = "multiplayer_portal".to_string();
            }
        }
        let terrain = host.export_world_terrain().expect("export terrain");
        assert_eq!(terrain.width, 8);
        assert_eq!(terrain.height, 8);
        assert_eq!(terrain.tiles.len(), 64);
        assert_eq!(terrain.spawn_xz, [12.0, -8.0]);

        assert_eq!(host.step_one_tick().expect("step 1"), 1);
        assert_eq!(host.step_n_ticks_fast(4).expect("step 4"), 5);

        let fire_guid = host.spawn_campfire_near(14.0, -6.0).expect("spawn campfire");
        let fuel: f64 = host
            .runtime()
            .lua()
            .load("local g = ...; return Ents[g]._fuel()")
            .call(fire_guid as i64)
            .expect("read fuel");
        assert!((fuel - 1.0).abs() < 1e-6);

        host.push_world_phase("night").expect("push night");
        assert!(host.push_world_phase("eclipse").is_err());
        assert!(host.spawn_campfire_near(f32::NAN, 0.0).is_err());

        let frame = host
            .export_hybrid_frame([12.0, -8.0], 30.0, fire_guid)
            .expect("export hybrid frame");
        assert_eq!(frame.sim_tick, 5);
        assert_eq!(frame.phase_name, "night");
        assert_eq!(frame.season, "winter");
        // day=8, dusk=4, night=4 (total=16); night start=12, 0.25 into night => 13/16 = 0.8125
        assert!((frame.day_phase_01 - 0.8125).abs() < 1e-5);
        assert_eq!(frame.lights.len(), 1);
        assert_eq!(frame.lights[0].guid, fire_guid);

        // Verify throwing clock.GetTimeInPhase propagates cleanly instead of being swallowed.
        host.runtime()
            .lua()
            .load(
                r#"
                TheWorld.state.timeinphase = nil
                TheWorld.net.components.clock.GetTimeInPhase = function()
                    error("clock_timeinphase_boom")
                end
                "#,
            )
            .exec()
            .expect("inject throwing GetTimeInPhase");
        let err = host
            .export_hybrid_frame([12.0, -8.0], 30.0, fire_guid)
            .expect_err("throwing GetTimeInPhase must propagate as Err");
        assert!(
            err.to_string().contains("clock_timeinphase_boom"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn sandbox_catch_infinite_loops_aborts_and_blocks_string_then_restores() {
        let provider: Arc<dyn ScriptProvider> = Arc::new(MapProvider(HashMap::new()));
        let runtime = LuaRuntime::new(provider).expect("create runtime");
        let lua = runtime.lua();
        install_sandbox_safe_catch_infinite_loops(lua).expect("install sandbox fn");

        let (ok_loop, err_loop, ok_str, err_str, ok_eh, formatted_eh, eh_propagated, after_ok, debug_hook_nil): (
            bool,
            String,
            bool,
            String,
            bool,
            String,
            bool,
            String,
            bool,
        ) = lua
            .load(
                r#"
                local ok1, e1 = RunInSandboxSafeCatchInfiniteLoops("while true do end", nil, 500)
                local ok2, e2 = RunInSandboxSafeCatchInfiniteLoops("return ('a'):rep(5)", nil, 500)
                local ok3, v3 = RunInSandboxSafeCatchInfiniteLoops("return { a = 42 }", nil, 500)
                assert(ok3 == true and v3.a == 42)
                -- error_handler must run AFTER `_G.string` is restored (string.format works).
                local ok4, e4 = RunInSandboxSafeCatchInfiniteLoops("return (nil).boom", function(msg)
                    return string.format("HANDLED:%s", msg)
                end, 500)
                -- Errors raised by error_handler must propagate instead of being swallowed.
                local eh_ok, eh_err = pcall(function()
                    return RunInSandboxSafeCatchInfiniteLoops("return (nil).boom", function()
                        error("eh_exploded")
                    end, 500)
                end)
                local propagated = (eh_ok == false) and (string.find(tostring(eh_err), "eh_exploded", 1, true) ~= nil)
                return ok1, tostring(e1), ok2, tostring(e2), ok4, tostring(e4), propagated, string.rep("x", 3), debug.sethook == nil
                "#,
            )
            .eval()
            .expect("verify sandbox");
        assert!(!ok_loop);
        assert!(err_loop.contains("infinite loop detected"), "got: {err_loop}");
        assert!(!ok_str);
        assert!(err_str.contains("rep") || err_str.contains("nil"), "got: {err_str}");
        assert!(!ok_eh);
        assert!(formatted_eh.starts_with("HANDLED:") && formatted_eh.contains("index"), "got: {formatted_eh}");
        assert!(eh_propagated, "expected error_handler error to propagate");
        assert_eq!(after_ok, "xxx");
        assert!(debug_hook_nil);
    }

    #[test]
    fn steam_cluster_7_master_boots_read_only_if_present() {
        let cluster_buf = std::env::var_os("OPENDST_TEST_CLUSTER_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::PathBuf::from(
                    r"C:\Users\Administrator\Documents\Klei\DoNotStarveTogether\1333988256\Cluster_7",
                )
            });
        let cluster_dir = cluster_buf.as_path();
        if !cluster_dir.join("Master").is_dir() {
            eprintln!("SKIP: Master not found at {}", cluster_dir.display());
            return;
        }
        let Ok(install) = opendst_vfs::DstInstallation::discover() else {
            eprintln!("SKIP: Steam Don't Starve Together installation not found");
            return;
        };
        let vfs = Arc::new(VirtualFs::open(install).expect("open read-only Steam VFS"));
        let t0 = Instant::now();
        let (mut host, info) =
            OfficialSimHost::boot_from_steam_cluster(vfs, cluster_dir, "Master")
                .expect("boot_from_steam_cluster Cluster_7 Master");
        let boot_sec = t0.elapsed().as_secs_f64();

        let (has_world, has_map, num_ents): (bool, bool, i64) = host
            .runtime()
            .lua()
            .load(
                r#"
                local w = rawget(_G, "TheWorld")
                local n = 0
                if type(rawget(_G, "Ents")) == "table" then
                    for _ in pairs(Ents) do n = n + 1 end
                end
                return w ~= nil, w ~= nil and w.Map ~= nil, n
                "#,
            )
            .eval()
            .expect("query TheWorld and Ents");
        assert!(has_world, "TheWorld must be non-nil");
        assert!(has_map, "TheWorld.Map must be non-nil");
        assert!(num_ents > 1000, "expected NumEnts > 1000, got {num_ents}");

        let prefab = info
            .detected_player_prefab
            .as_deref()
            .unwrap_or("wilson");
        let player_guid = host
            .spawn_player(prefab, "KU_TEST_READONLY", "ReadOnlyTest")
            .or_else(|_| host.spawn_player("wilson", "KU_TEST_READONLY", "ReadOnlyTest"))
            .expect("spawn player");
        assert!(player_guid > 0);
        let telemetry = host
            .step_ticks(10, Some(player_guid))
            .expect("step 10 ticks");
        eprintln!(
            "[CLUSTER_7_BOOT] boot={boot_sec:.3}s cluster_name={:?} detected_prefab={:?} num_ents={num_ents} ticks={} session={} save_bytes={}",
            info.cluster_name,
            info.detected_player_prefab,
            telemetry.ticks_executed,
            info.staged.session_id,
            info.staged.byte_len
        );
    }
}
