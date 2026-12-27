// SPDX-License-Identifier: LicenseRef-Freeware-Non-Commercial
// OpenDST M4.2 Phase B — Live 30Hz LuaJIT OfficialSimHost -> 240Hz+ Vulkan Hybrid Client Runner

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use opendst_lua::{
    DedicatedServerConfig, HybridSimFrame, HybridSoundEvent, HybridWorldTerrain, OfficialSimHost,
    WorldGenConfig,
};
use opendst_vfs::{DstInstallation, VirtualFs};
use opendst_world::world::ShardKind;
use serde::{Deserialize, Serialize};

use crate::audio::AudioEngine;
use crate::camera::DstCamera;
use crate::colour_cube::ColourCubeManager;
use crate::fev_audio::{FevAudioRouter, FevAudioStats};
use crate::interp::{
    HybridAnimMeta, InterpolatedFrame, RenderSnapshot, RenderSnapshotChannel, SnapshotConsumer,
    SnapshotEntity, SnapshotProducer,
};
use crate::lighting::{pack_dynamic_lights, DayNightLightingCurve, DynamicLightSpec};
use crate::renderer::WgpuRenderer;
use crate::scene::WorldScene;
use crate::timing::{percentile_summary, WORLD_SIM_HZ};
use crate::types::{CameraMode, HudStats, TimeOfDay};

pub const DEFAULT_HYBRID_CULL_RADIUS: f32 = 96.0;
pub const DEFAULT_HYBRID_SEED: u32 = 20261226;
const SOUND_CHANNEL_CAPACITY: usize = 512;
const COMMAND_CHANNEL_CAPACITY: usize = 64;
const SIM_STEP_DURATION: Duration = Duration::from_nanos(33_333_333);

#[inline]
fn pack_cam_xz(xz: [f32; 2]) -> u64 {
    (xz[0].to_bits() as u64) | ((xz[1].to_bits() as u64) << 32)
}

#[inline]
fn unpack_cam_xz(packed: u64) -> [f32; 2] {
    [
        f32::from_bits(packed as u32),
        f32::from_bits((packed >> 32) as u32),
    ]
}

/// Unconsumed gameplay/camera action emitted by the ordered sim-thread UI dispatcher (P1-03).
/// Ensures camera zoom, rotation, movement keys, and time-of-day toggles NEVER leak during
/// UI hover, scroll capture, or text input focus.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HybridGameplayAction {
    ScrollZoom { delta_y: f32 },
    MoveKey { slot: usize, down: bool },
    RotateCamera { deg: f32 },
    CycleTimeOfDay,
    ClearMoveKeys,
}

/// Control commands sent from the render thread to the 30Hz [`OfficialSimHost`] thread.
#[derive(Debug, Clone)]
pub enum HybridSimCommand {
    SetPhase(String),
    MoveCameraTarget([f32; 2]),
    MovePlayerBy([f32; 2]),
    SetPlayerAnim { anim: String, looping: bool },
    TriggerActionSound { event_path: String, volume: f32 },
    UiInput {
        vp_w: f32,
        vp_h: f32,
        event: opendst_lua::UiInputEvent,
        fallback: Option<HybridGameplayAction>,
    },
    SetUiViewport {
        vp_w: f32,
        vp_h: f32,
    },
    Shutdown,
}

/// Authoritative startup bundle exported once after official Forest worldgen + spawn.
#[derive(Debug, Clone)]
pub struct HybridSimInit {
    pub world_label: String,
    pub terrain: HybridWorldTerrain,
    pub player_guid: u32,
    pub campfire_guid: u32,
    pub spawn_xz: [f32; 2],
    pub player_xz: [f32; 2],
    pub campfire_xz: [f32; 2],
    pub initial_frame: HybridSimFrame,
}

/// Exit summary reported when [`HybridSimHandle::shutdown`] joins the sim thread.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HybridSimExitSummary {
    pub ticks_executed: u64,
    pub sound_events_forwarded: u64,
    pub sound_events_dropped: u64,
    pub final_phase: String,
}

/// Ordered result of polling the sim thread's latest UI draw-list snapshot (P1-04).
/// Distinguishes a valid empty draw list (`Updated` with 0 commands, clearing stale UI)
/// from transient lock contention (`Contended`, keeping the previous frame's snapshot).
#[derive(Debug, Clone)]
pub enum UiSnapshotPoll {
    Updated(opendst_lua::UiDrawList),
    Contended,
}

/// Ordered input queue coalescing only consecutive `MouseMove` entries at the tail
/// so `Move -> Click` order is strictly preserved and discrete events never drop (P1-03).
#[derive(Debug, Default)]
pub struct OrderedUiCommandQueue {
    items: std::collections::VecDeque<HybridSimCommand>,
}

impl OrderedUiCommandQueue {
    pub fn push(&mut self, cmd: HybridSimCommand) {
        if let HybridSimCommand::UiInput {
            vp_w,
            vp_h,
            event: opendst_lua::UiInputEvent::MouseMove { x, y },
            fallback: None,
        } = &cmd
        {
            if let Some(HybridSimCommand::UiInput {
                vp_w: last_w,
                vp_h: last_h,
                event: opendst_lua::UiInputEvent::MouseMove { x: lx, y: ly },
                fallback: None,
            }) = self.items.back_mut()
            {
                *last_w = *vp_w;
                *last_h = *vp_h;
                *lx = *x;
                *ly = *y;
                return;
            }
        }
        self.items.push_back(cmd);
    }

    pub fn pop_front(&mut self) -> Option<HybridSimCommand> {
        self.items.pop_front()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// Boot source for the background official DST LuaJIT simulation thread.
#[derive(Debug, Clone)]
pub enum HybridBootSource {
    WorldGen { seed: u32 },
    SteamCluster { cluster_dir: PathBuf, shard: String },
}

const VANILLA_PLAYER_PREFABS: &[&str] = &[
    "wilson",
    "willow",
    "wolfgang",
    "wendy",
    "wx78",
    "wickerbottom",
    "woodie",
    "wes",
    "waxwell",
    "wathgrithr",
    "webber",
    "winona",
    "warly",
    "wortox",
    "wormwood",
    "wurt",
    "walter",
    "wanda",
];

fn is_vanilla_player_prefab(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    VANILLA_PLAYER_PREFABS.contains(&lower.as_str())
}

fn set_boot_status(status: Option<&std::sync::Mutex<String>>, msg: impl Into<String>) {
    if let Some(lock) = status {
        if let Ok(mut guard) = lock.lock() {
            *guard = msg.into();
        }
    }
}

/// Non-blocking handle returned while the background `OfficialSimHost` is booting.
pub struct HybridSimPending {
    stop: Arc<AtomicBool>,
    cam_dirty: Arc<AtomicBool>,
    cam_packed: Arc<AtomicU64>,
    ui_draw_list: Arc<std::sync::Mutex<opendst_lua::UiDrawList>>,
    ui_draw_list_gen: Arc<AtomicU64>,
    world_pointer: Arc<std::sync::Mutex<([f32; 2], Option<u32>)>>,
    ui_capture_bits: Arc<std::sync::atomic::AtomicU32>,
    ui_vp_w_bits: Arc<std::sync::atomic::AtomicU32>,
    ui_vp_h_bits: Arc<std::sync::atomic::AtomicU32>,
    ordered_cmd_queue: Arc<std::sync::Mutex<OrderedUiCommandQueue>>,
    gameplay_actions: Arc<std::sync::Mutex<std::collections::VecDeque<HybridGameplayAction>>>,
    cmd_tx: mpsc::SyncSender<HybridSimCommand>,
    sound_rx: mpsc::Receiver<HybridSoundEvent>,
    init_rx: mpsc::Receiver<Result<HybridSimInit, String>>,
    status: Arc<std::sync::Mutex<String>>,
    join: Option<JoinHandle<Result<HybridSimExitSummary, String>>>,
}

impl HybridSimPending {
    /// Spawns the background `OfficialSimHost` thread immediately and returns without blocking.
    pub fn spawn_async(
        vfs: Arc<VirtualFs>,
        source: HybridBootSource,
        mut producer: SnapshotProducer,
    ) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let cam_dirty = Arc::new(AtomicBool::new(false));
        let cam_dirty_thread = Arc::clone(&cam_dirty);
        let cam_packed = Arc::new(AtomicU64::new(0));
        let cam_packed_thread = Arc::clone(&cam_packed);
        let ui_capture_bits = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let ui_capture_thread = Arc::clone(&ui_capture_bits);
        let ui_vp_w_bits = Arc::new(std::sync::atomic::AtomicU32::new(
            opendst_lua::DST_UI_WIDTH.to_bits(),
        ));
        let ui_vp_h_bits = Arc::new(std::sync::atomic::AtomicU32::new(
            opendst_lua::DST_UI_HEIGHT.to_bits(),
        ));
        let ui_vp_w_thread = Arc::clone(&ui_vp_w_bits);
        let ui_vp_h_thread = Arc::clone(&ui_vp_h_bits);
        let ui_draw_list = Arc::new(std::sync::Mutex::new(opendst_lua::UiDrawList {
            viewport: [opendst_lua::DST_UI_WIDTH, opendst_lua::DST_UI_HEIGHT],
            commands: Vec::new(),
        }));
        let ui_draw_list_thread = Arc::clone(&ui_draw_list);
        let ui_draw_list_gen = Arc::new(AtomicU64::new(0));
        let ui_draw_list_gen_thread = Arc::clone(&ui_draw_list_gen);
        let world_pointer = Arc::new(std::sync::Mutex::new(([0.0_f32, 0.0_f32], None)));
        let world_pointer_thread = Arc::clone(&world_pointer);
        let ordered_cmd_queue = Arc::new(std::sync::Mutex::new(OrderedUiCommandQueue::default()));
        let ordered_cmd_thread = Arc::clone(&ordered_cmd_queue);
        let gameplay_actions = Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
        let gameplay_actions_thread = Arc::clone(&gameplay_actions);
        let initial_status = match &source {
            HybridBootSource::WorldGen { seed } => format!("generating world (seed={seed})..."),
            HybridBootSource::SteamCluster { cluster_dir, shard } => {
                let name = cluster_dir
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("cluster");
                format!("staging {name}/{shard}...")
            }
        };
        let status = Arc::new(std::sync::Mutex::new(initial_status));
        let status_thread = Arc::clone(&status);
        let (cmd_tx, cmd_rx) = mpsc::sync_channel::<HybridSimCommand>(COMMAND_CHANNEL_CAPACITY);
        let (sound_tx, sound_rx) = mpsc::sync_channel::<HybridSoundEvent>(SOUND_CHANNEL_CAPACITY);
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<HybridSimInit, String>>(1);

        let join = thread::Builder::new()
            .name("opendst-hybrid-sim".to_string())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                sim_thread_main(
                    vfs,
                    source,
                    status_thread,
                    stop_thread,
                    cam_dirty_thread,
                    cam_packed_thread,
                    ui_capture_thread,
                    ui_vp_w_thread,
                    ui_vp_h_thread,
                    ui_draw_list_thread,
                    ui_draw_list_gen_thread,
                    world_pointer_thread,
                    ordered_cmd_thread,
                    gameplay_actions_thread,
                    cmd_rx,
                    sound_tx,
                    init_tx,
                    &mut producer,
                )
            })
            .map_err(|e| format!("failed to spawn opendst-hybrid-sim thread: {e}"))?;

        Ok(Self {
            stop,
            cam_dirty,
            cam_packed,
            ui_draw_list,
            ui_draw_list_gen,
            world_pointer,
            ui_capture_bits,
            ui_vp_w_bits,
            ui_vp_h_bits,
            ordered_cmd_queue,
            gameplay_actions,
            cmd_tx,
            sound_rx,
            init_rx,
            status,
            join: Some(join),
        })
    }

    pub fn status_text(&self) -> String {
        self.status
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "booting...".to_string())
    }

    fn into_handle(&mut self, init: HybridSimInit) -> HybridSimHandle {
        let (_dummy_tx, dummy_rx) = mpsc::sync_channel(1);
        HybridSimHandle {
            stop: Arc::clone(&self.stop),
            cam_dirty: Arc::clone(&self.cam_dirty),
            cam_packed: Arc::clone(&self.cam_packed),
            ui_draw_list: Arc::clone(&self.ui_draw_list),
            ui_draw_list_gen: Arc::clone(&self.ui_draw_list_gen),
            world_pointer: Arc::clone(&self.world_pointer),
            ui_capture_bits: Arc::clone(&self.ui_capture_bits),
            ui_vp_w_bits: Arc::clone(&self.ui_vp_w_bits),
            ui_vp_h_bits: Arc::clone(&self.ui_vp_h_bits),
            ordered_cmd_queue: Arc::clone(&self.ordered_cmd_queue),
            gameplay_actions: Arc::clone(&self.gameplay_actions),
            cmd_tx: self.cmd_tx.clone(),
            sound_rx: std::mem::replace(&mut self.sound_rx, dummy_rx),
            join: self.join.take(),
            init,
        }
    }

    fn join_disconnected_error(&mut self) -> String {
        match self.join.take().map(JoinHandle::join) {
            Some(Ok(Err(e))) => e,
            Some(Ok(Ok(_))) => "sim thread exited before sending HybridSimInit".to_string(),
            Some(Err(_)) => "sim thread panicked during startup".to_string(),
            None => "sim thread already joined".to_string(),
        }
    }

    /// Non-blocking poll for completion of `OfficialSimHost` startup.
    pub fn try_finish(&mut self) -> Option<Result<HybridSimHandle, String>> {
        match self.init_rx.try_recv() {
            Ok(Ok(init)) => Some(Ok(self.into_handle(init))),
            Ok(Err(err)) => {
                if let Some(join) = self.join.take() {
                    let _ = join.join();
                }
                Some(Err(err))
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(self.join_disconnected_error())),
        }
    }

    fn wait_finish(mut self) -> Result<HybridSimHandle, String> {
        match self.init_rx.recv() {
            Ok(Ok(init)) => Ok(self.into_handle(init)),
            Ok(Err(err)) => {
                if let Some(join) = self.join.take() {
                    let _ = join.join();
                }
                Err(err)
            }
            Err(_) => Err(self.join_disconnected_error()),
        }
    }
}

impl Drop for HybridSimPending {
    fn drop(&mut self) {
        if self.join.is_some() {
            self.stop.store(true, Ordering::Release);
            let _ = self.cmd_tx.try_send(HybridSimCommand::Shutdown);
        }
    }
}

/// Handle owning the background 30Hz LuaJIT [`OfficialSimHost`] thread.
pub struct HybridSimHandle {
    stop: Arc<AtomicBool>,
    cam_dirty: Arc<AtomicBool>,
    cam_packed: Arc<AtomicU64>,
    ui_draw_list: Arc<std::sync::Mutex<opendst_lua::UiDrawList>>,
    ui_draw_list_gen: Arc<AtomicU64>,
    world_pointer: Arc<std::sync::Mutex<([f32; 2], Option<u32>)>>,
    ui_capture_bits: Arc<std::sync::atomic::AtomicU32>,
    ui_vp_w_bits: Arc<std::sync::atomic::AtomicU32>,
    ui_vp_h_bits: Arc<std::sync::atomic::AtomicU32>,
    ordered_cmd_queue: Arc<std::sync::Mutex<OrderedUiCommandQueue>>,
    gameplay_actions: Arc<std::sync::Mutex<std::collections::VecDeque<HybridGameplayAction>>>,
    cmd_tx: mpsc::SyncSender<HybridSimCommand>,
    sound_rx: mpsc::Receiver<HybridSoundEvent>,
    join: Option<JoinHandle<Result<HybridSimExitSummary, String>>>,
    init: HybridSimInit,
}

pub type HybridSimThread = HybridSimHandle;

impl HybridSimHandle {
    /// Boots an unmodified official DST Forest world via `OfficialSimHost` on a dedicated
    /// OS thread, spawns Wilson with a crafted/equipped axe and a lit campfire beside him,
    /// publishes tick 0, and begins stepping at 30 Hz.
    pub fn spawn(
        vfs: Arc<VirtualFs>,
        seed: u32,
        producer: SnapshotProducer,
    ) -> Result<Self, String> {
        HybridSimPending::spawn_async(vfs, HybridBootSource::WorldGen { seed }, producer)?
            .wait_finish()
    }

    pub fn init(&self) -> &HybridSimInit {
        &self.init
    }

    pub fn send_command(&self, cmd: HybridSimCommand) -> Result<(), String> {
        self.cmd_tx
            .try_send(cmd)
            .map_err(|e| format!("hybrid sim command channel error: {e}"))
    }

    pub fn set_phase(&self, phase: &str) -> Result<(), String> {
        if !matches!(phase, "day" | "dusk" | "night") {
            return Err(format!("invalid phase '{phase}'; expected day|dusk|night"));
        }
        self.send_command(HybridSimCommand::SetPhase(phase.to_string()))
    }

    pub fn move_camera_target(&self, xz: [f32; 2]) -> Result<(), String> {
        if !xz[0].is_finite() || !xz[1].is_finite() {
            return Err("camera target must be finite".to_string());
        }
        if self.join.is_none()
            || self.join.as_ref().is_some_and(|h| h.is_finished())
            || self.stop.load(Ordering::Acquire)
        {
            return Err("hybrid sim thread is not running".to_string());
        }
        self.cam_packed.store(pack_cam_xz(xz), Ordering::Release);
        self.cam_dirty.store(true, Ordering::Release);
        Ok(())
    }

    pub fn move_player_by(&self, dx: f32, dz: f32) -> Result<(), String> {
        if !dx.is_finite() || !dz.is_finite() {
            return Err("player delta must be finite".to_string());
        }
        self.send_command(HybridSimCommand::MovePlayerBy([dx, dz]))
    }

    pub fn set_player_anim(&self, anim: &str, looping: bool) -> Result<(), String> {
        self.send_command(HybridSimCommand::SetPlayerAnim {
            anim: anim.to_string(),
            looping,
        })
    }

    pub fn trigger_sound(&self, event_path: &str, volume: f32) -> Result<(), String> {
        self.send_command(HybridSimCommand::TriggerActionSound {
            event_path: event_path.to_string(),
            volume,
        })
    }

    pub fn send_ui_input(
        &self,
        vp_w: f32,
        vp_h: f32,
        event: opendst_lua::UiInputEvent,
    ) -> Result<(), String> {
        self.send_ui_input_with_action(vp_w, vp_h, event, None)
    }

    /// Enqueues an ordered UI event with an optional gameplay fallback action that
    /// is emitted ONLY if the sim thread's ordered UI dispatch does not capture it (P1-03).
    pub fn send_ui_input_with_action(
        &self,
        vp_w: f32,
        vp_h: f32,
        event: opendst_lua::UiInputEvent,
        fallback: Option<HybridGameplayAction>,
    ) -> Result<(), String> {
        if vp_w.is_finite() && vp_h.is_finite() && vp_w > 0.0 && vp_h > 0.0 {
            self.ui_vp_w_bits.store(vp_w.to_bits(), Ordering::Release);
            self.ui_vp_h_bits.store(vp_h.to_bits(), Ordering::Release);
        }
        // Strictly ordered queue: consecutive MouseMove events coalesce at tail,
        // NEVER reordering past or dropping discrete button/key/text/scroll events (P1-03).
        let mut q = self
            .ordered_cmd_queue
            .lock()
            .map_err(|_| "ordered UI command queue mutex poisoned".to_string())?;
        q.push(HybridSimCommand::UiInput {
            vp_w,
            vp_h,
            event,
            fallback,
        });
        Ok(())
    }

    /// Drains unconsumed gameplay/camera actions approved by the sim thread's ordered UI dispatcher.
    pub fn drain_gameplay_actions(&self) -> Vec<HybridGameplayAction> {
        match self.gameplay_actions.lock() {
            Ok(mut q) => q.drain(..).collect(),
            Err(_) => Vec::new(),
        }
    }

    pub fn set_ui_viewport(&self, vp_w: f32, vp_h: f32) -> Result<(), String> {
        if vp_w.is_finite() && vp_h.is_finite() && vp_w > 0.0 && vp_h > 0.0 {
            self.ui_vp_w_bits.store(vp_w.to_bits(), Ordering::Release);
            self.ui_vp_h_bits.store(vp_h.to_bits(), Ordering::Release);
        }
        let mut q = self
            .ordered_cmd_queue
            .lock()
            .map_err(|_| "ordered UI command queue mutex poisoned".to_string())?;
        q.push(HybridSimCommand::SetUiViewport { vp_w, vp_h });
        Ok(())
    }

    pub fn ui_capture_state(&self) -> opendst_lua::UiCaptureState {
        let bits = self.ui_capture_bits.load(Ordering::Acquire);
        opendst_lua::UiCaptureState {
            captures_keyboard: (bits & 1) != 0,
            captures_pointer: (bits & 2) != 0,
            captures_scroll: (bits & 4) != 0,
        }
    }

    pub fn is_ui_text_edit_active(&self) -> bool {
        self.ui_capture_state().captures_keyboard
    }

    /// Updates the client-computed world ray ground hit `(wx, wz)` and hovered world entity GUID
    /// for vanilla Lua `TheInput:GetWorldPosition()` / `GetWorldEntityUnderMouse()`.
    pub fn update_world_pointer(&self, wx: f32, wz: f32, hover_guid: Option<u32>) {
        if !(wx.is_finite() && wz.is_finite()) {
            return;
        }
        if let Ok(mut guard) = self.world_pointer.lock() {
            *guard = ([wx, wz], hover_guid);
        }
    }

    /// Non-blocking poll distinguishing a valid empty draw list from lock contention (P1-04).
    pub fn poll_ui_draw_list(&self) -> UiSnapshotPoll {
        match self.ui_draw_list.try_lock() {
            Ok(guard) => UiSnapshotPoll::Updated(guard.clone()),
            Err(_) => UiSnapshotPoll::Contended,
        }
    }

    /// Polls `UiDrawList` ONLY when the sim thread has published a newer generation than `last_gen`,
    /// avoiding redundant 240Hz+ draw-list cloning & UI recompilation.
    pub fn poll_ui_draw_list_if_newer(&self, last_gen: &mut u64) -> Option<UiSnapshotPoll> {
        let cur = self.ui_draw_list_gen.load(Ordering::Acquire);
        if cur == *last_gen {
            return None;
        }
        match self.ui_draw_list.try_lock() {
            Ok(guard) => {
                *last_gen = cur;
                Some(UiSnapshotPoll::Updated(guard.clone()))
            }
            Err(_) => Some(UiSnapshotPoll::Contended),
        }
    }

    /// Non-blocking drain of forwarded [`HybridSoundEvent`]s through [`FevAudioRouter`]
    /// into [`AudioEngine`].
    pub fn drain_sounds(&self, router: &mut FevAudioRouter, audio: &mut AudioEngine) -> usize {
        let mut drained = 0usize;
        while let Ok(ev) = self.sound_rx.try_recv() {
            router.ingest_sound_event(
                audio,
                ev.guid,
                &ev.event_path,
                ev.name.as_deref(),
                ev.volume,
                (ev.pos[0], ev.pos[2]),
                ev.is_kill,
            );
            drained += 1;
        }
        if drained > 0 {
            audio.set_fev_audio_stats(router.stats().clone());
        }
        drained
    }

    /// Stops and joins the background sim thread cleanly, surfacing any Lua/sim error.
    pub fn shutdown(&mut self) -> Result<HybridSimExitSummary, String> {
        self.stop.store(true, Ordering::Release);
        let _ = self.cmd_tx.try_send(HybridSimCommand::Shutdown);
        let Some(handle) = self.join.take() else {
            return Ok(HybridSimExitSummary::default());
        };
        match handle.join() {
            Ok(res) => res,
            Err(_) => Err("hybrid sim thread panicked".to_string()),
        }
    }
}

impl Drop for HybridSimHandle {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

#[allow(clippy::too_many_arguments)]
fn sim_thread_main(
    vfs: Arc<VirtualFs>,
    source: HybridBootSource,
    status: Arc<std::sync::Mutex<String>>,
    stop: Arc<AtomicBool>,
    cam_dirty: Arc<AtomicBool>,
    cam_packed: Arc<AtomicU64>,
    ui_capture_bits: Arc<std::sync::atomic::AtomicU32>,
    ui_vp_w_bits: Arc<std::sync::atomic::AtomicU32>,
    ui_vp_h_bits: Arc<std::sync::atomic::AtomicU32>,
    ui_draw_list: Arc<std::sync::Mutex<opendst_lua::UiDrawList>>,
    ui_draw_list_gen: Arc<AtomicU64>,
    world_pointer: Arc<std::sync::Mutex<([f32; 2], Option<u32>)>>,
    ordered_cmd_queue: Arc<std::sync::Mutex<OrderedUiCommandQueue>>,
    gameplay_actions: Arc<std::sync::Mutex<std::collections::VecDeque<HybridGameplayAction>>>,
    cmd_rx: mpsc::Receiver<HybridSimCommand>,
    sound_tx: mpsc::SyncSender<HybridSoundEvent>,
    init_tx: mpsc::SyncSender<Result<HybridSimInit, String>>,
    producer: &mut SnapshotProducer,
) -> Result<HybridSimExitSummary, String> {
    let init_res = boot_official_hybrid_host_from_source(Arc::clone(&vfs), source, Some(&status));
    let (mut host, mut init, world_label) = match init_res {
        Ok(tuple) => tuple,
        Err(err) => {
            let _ = init_tx.send(Err(err.clone()));
            return Err(err);
        }
    };
    let _ = world_label;
    // Meta-only cache parses only anim.bin headers without decoding KTEX RGBA textures.
    let anim_meta_cache = Arc::new(std::sync::Mutex::new(
        crate::skeleton::SkeletonCache::new_meta_only(Arc::clone(&vfs)).with_tex_id_start(90_000),
    ));

    let mut cam_xz = init.player_xz;
    let mut cam_heading_deg = 45.0_f32;
    let mut cam_distance = 30.0_f32;
    if let Some((cpos, chead, cdist)) = opendst_lua::query_lua_camera_state(host.runtime().lua()) {
        cam_xz = [cpos[0], cpos[2]];
        cam_heading_deg = chead;
        cam_distance = cdist;
    }
    let mut sound_events_forwarded = 0u64;
    let mut sound_events_dropped = 0u64;
    for ev in init.initial_frame.sound_events.drain(..) {
        match sound_tx.try_send(ev) {
            Ok(()) => sound_events_forwarded += 1,
            Err(_) => sound_events_dropped += 1,
        }
    }

    producer.publish_with(|slot| {
        write_hybrid_frame_to_snapshot_with_cam(
            &init.initial_frame,
            cam_xz,
            cam_heading_deg,
            cam_distance,
            slot,
        );
    });
    let player_guid = init.player_guid;
    let mut ui_vp = [
        f32::from_bits(ui_vp_w_bits.load(Ordering::Acquire)),
        f32::from_bits(ui_vp_h_bits.load(Ordering::Acquire)),
    ];
    if !ui_vp[0].is_finite() || ui_vp[0] <= 0.0 || !ui_vp[1].is_finite() || ui_vp[1] <= 0.0 {
        ui_vp = [opendst_lua::DST_UI_WIDTH, opendst_lua::DST_UI_HEIGHT];
    }
    let mut ticks_executed = init.initial_frame.sim_tick;
    let mut final_phase = init.initial_frame.phase_name.clone();

    if init_tx.send(Ok(init)).is_err() {
        return Ok(HybridSimExitSummary {
            ticks_executed,
            sound_events_forwarded,
            sound_events_dropped,
            final_phase,
        });
    }

    let mut next_deadline = Instant::now() + SIM_STEP_DURATION;
    while !stop.load(Ordering::Acquire) {
        let mut quit = false;
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                HybridSimCommand::SetPhase(phase) => {
                    host.push_world_phase(&phase)
                        .map_err(|e| format!("push_world_phase('{phase}') failed: {e}"))?;
                    final_phase = phase;
                }
                HybridSimCommand::MoveCameraTarget(xz) => {
                    if xz[0].is_finite() && xz[1].is_finite() {
                        cam_xz = xz;
                    }
                }
                HybridSimCommand::MovePlayerBy([dx, dz]) => {
                    move_lua_player_by(&host, player_guid, dx, dz)?;
                }
                HybridSimCommand::SetPlayerAnim { anim, looping } => {
                    set_lua_player_anim(&host, player_guid, &anim, looping)?;
                }
                HybridSimCommand::TriggerActionSound { event_path, volume } => {
                    trigger_lua_sound(&host, player_guid, &event_path, volume)?;
                }
                HybridSimCommand::UiInput {
                    vp_w,
                    vp_h,
                    event,
                    fallback,
                } => {
                    if vp_w.is_finite() && vp_h.is_finite() && vp_w > 0.0 && vp_h > 0.0 {
                        ui_vp = [vp_w, vp_h];
                    }
                    dispatch_ordered_ui_event(
                        &host,
                        ui_vp,
                        event,
                        fallback,
                        &ui_capture_bits,
                        &gameplay_actions,
                    );
                }
                HybridSimCommand::SetUiViewport { vp_w, vp_h } => {
                    if vp_w.is_finite() && vp_h.is_finite() && vp_w > 0.0 && vp_h > 0.0 {
                        ui_vp = [vp_w, vp_h];
                    }
                }
                HybridSimCommand::Shutdown => {
                    quit = true;
                    break;
                }
            }
        }
        if quit || stop.load(Ordering::Acquire) {
            break;
        }
        if cam_dirty.swap(false, Ordering::AcqRel) {
            let xz = unpack_cam_xz(cam_packed.load(Ordering::Acquire));
            if xz[0].is_finite() && xz[1].is_finite() {
                cam_xz = xz;
            }
        }
        // Sync latest world ray pointer hit before dispatching UI/gameplay inputs.
        if let Ok(wp) = world_pointer.lock() {
            let ([wx, wz], hover_guid) = *wp;
            let _ = opendst_lua::set_world_pointer_hit(host.runtime().lua(), wx, wz, hover_guid);
        }
        // Drain ordered UI input queue in exact arrival order (P1-03).
        let pending_ui_cmds: Vec<HybridSimCommand> = {
            if let Ok(mut q) = ordered_cmd_queue.lock() {
                let mut out = Vec::with_capacity(q.len());
                while let Some(c) = q.pop_front() {
                    out.push(c);
                }
                out
            } else {
                Vec::new()
            }
        };
        for ucmd in pending_ui_cmds {
            match ucmd {
                HybridSimCommand::UiInput {
                    vp_w,
                    vp_h,
                    event,
                    fallback,
                } => {
                    if vp_w.is_finite() && vp_h.is_finite() && vp_w > 0.0 && vp_h > 0.0 {
                        ui_vp = [vp_w, vp_h];
                    }
                    dispatch_ordered_ui_event(
                        &host,
                        ui_vp,
                        event,
                        fallback,
                        &ui_capture_bits,
                        &gameplay_actions,
                    );
                }
                HybridSimCommand::SetUiViewport { vp_w, vp_h } => {
                    if vp_w.is_finite() && vp_h.is_finite() && vp_w > 0.0 && vp_h > 0.0 {
                        ui_vp = [vp_w, vp_h];
                    }
                }
                _ => {}
            }
        }
        // P1-05: Advance retained standalone UIAnim timelines using real Steam .zip clip metadata.
        if let Some(handles) = opendst_lua::get_ui_bridge_handles(host.runtime().lua()) {
            if let Ok(mut g) = handles.graph.lock() {
                let meta_ref = &anim_meta_cache;
                g.advance_ui_anims(SIM_STEP_DURATION.as_secs_f32(), &|bank, build, anim| {
                    let mut cache = meta_ref.lock().ok()?;
                    cache.clip_duration_sec(bank, build, anim)
                });
            }
        }

        let tick = host
            .step_one_tick()
            .map_err(|e| format!("OfficialSimHost::step_one_tick failed: {e}"))?;
        ticks_executed = tick;

        // Read authoritative FollowCamera state (updated inside WallUpdate -> TheCamera:Update).
        if let Some((cpos, chead, cdist)) = opendst_lua::query_lua_camera_state(host.runtime().lua()) {
            cam_xz = [cpos[0], cpos[2]];
            cam_heading_deg = chead;
            cam_distance = cdist;
        }

        let mut frame = host
            .export_hybrid_frame(cam_xz, DEFAULT_HYBRID_CULL_RADIUS, player_guid)
            .map_err(|e| format!("export_hybrid_frame failed at tick {tick}: {e}"))?;
        final_phase = frame.phase_name.clone();

        for ev in frame.sound_events.drain(..) {
            match sound_tx.try_send(ev) {
                Ok(()) => sound_events_forwarded += 1,
                Err(_) => {
                    sound_events_dropped += 1;
                    if sound_events_dropped == 1 || sound_events_dropped % 256 == 0 {
                        eprintln!(
                            "[M42] sim: sound queue full/closed, dropped {sound_events_dropped} event(s)"
                        );
                    }
                }
            }
        }

        producer.publish_with(|slot| {
            write_hybrid_frame_to_snapshot_with_cam(
                &frame,
                cam_xz,
                cam_heading_deg,
                cam_distance,
                slot,
            );
        });

        let cap = opendst_lua::query_ui_capture_state(host.runtime().lua());
        let cap_bits = u32::from(cap.captures_keyboard)
            | (u32::from(cap.captures_pointer) << 1)
            | (u32::from(cap.captures_scroll) << 2);
        ui_capture_bits.store(cap_bits, Ordering::Release);
        match opendst_lua::export_ui_draw_list(host.runtime().lua(), ui_vp[0], ui_vp[1]) {
            Ok(dl) => {
                let cmd_count = dl.commands.len();
                if let Ok(mut guard) = ui_draw_list.try_lock() {
                    *guard = dl;
                    ui_draw_list_gen.fetch_add(1, Ordering::Release);
                }
                if tick % 90 == 0 && std::env::var_os("OPENDST_MEM_DIAG").is_some() {
                    let lua_mb = host.runtime().lua().used_memory() as f64 / (1024.0 * 1024.0);
                    let (ui_nodes, ent_live) = opendst_lua::get_ui_bridge_handles(host.runtime().lua())
                        .map(|h| {
                            let n = h.graph.lock().map(|g| g.len()).unwrap_or(0);
                            let e = h.entities.lock().map(|s| s.live_count()).unwrap_or(0);
                            (n, e)
                        })
                        .unwrap_or((0, 0));
                    eprintln!(
                        "[SIM_MEM] tick={tick} lua_mb={lua_mb:.1} ui_nodes={ui_nodes} ui_cmds={cmd_count} ent_live={ent_live} snd_fwd={sound_events_forwarded} snd_drop={sound_events_dropped}"
                    );
                }
            }
            Err(e) => {
                eprintln!("[M43] sim: export_ui_draw_list error: {e}");
            }
        }

        let now = Instant::now();
        if next_deadline > now {
            thread::sleep(next_deadline - now);
            next_deadline += SIM_STEP_DURATION;
        } else if now.duration_since(next_deadline) > SIM_STEP_DURATION * 4 {
            next_deadline = now + SIM_STEP_DURATION;
        } else {
            next_deadline += SIM_STEP_DURATION;
        }
    }

    Ok(HybridSimExitSummary {
        ticks_executed,
        sound_events_forwarded,
        sound_events_dropped,
        final_phase,
    })
}

fn gate_ordered_ui_outcome(
    is_scroll: bool,
    outcome: opendst_lua::UiDispatchOutcome,
    fallback: Option<HybridGameplayAction>,
    ui_capture_bits: &std::sync::atomic::AtomicU32,
    gameplay_actions: &std::sync::Mutex<std::collections::VecDeque<HybridGameplayAction>>,
) {
    let cap = outcome.capture_after;
    let cap_bits = u32::from(cap.captures_keyboard)
        | (u32::from(cap.captures_pointer) << 1)
        | (u32::from(cap.captures_scroll) << 2);
    ui_capture_bits.store(cap_bits, Ordering::Release);
    let kb_captured =
        outcome.capture_before.captures_keyboard || outcome.capture_after.captures_keyboard;
    let scroll_captured = outcome.consumed
        || outcome.capture_before.captures_scroll
        || outcome.capture_after.captures_scroll;
    if let Ok(mut q) = gameplay_actions.lock() {
        if kb_captured {
            q.push_back(HybridGameplayAction::ClearMoveKeys);
        }
        if let Some(act) = fallback {
            let blocked = if is_scroll {
                scroll_captured
            } else {
                kb_captured || outcome.consumed
            };
            if !blocked {
                q.push_back(act);
            }
        }
    }
}

fn dispatch_ordered_ui_event(
    host: &OfficialSimHost,
    ui_vp: [f32; 2],
    event: opendst_lua::UiInputEvent,
    fallback: Option<HybridGameplayAction>,
    ui_capture_bits: &std::sync::atomic::AtomicU32,
    gameplay_actions: &std::sync::Mutex<std::collections::VecDeque<HybridGameplayAction>>,
) {
    let is_scroll = matches!(event, opendst_lua::UiInputEvent::Scroll { .. });
    match opendst_lua::dispatch_ui_input_with_outcome(host.runtime().lua(), ui_vp[0], ui_vp[1], event) {
        Ok(outcome) => {
            gate_ordered_ui_outcome(is_scroll, outcome, fallback, ui_capture_bits, gameplay_actions);
        }
        Err(e) => {
            eprintln!("[M43] sim: dispatch_ui_input_with_outcome error: {e}");
        }
    }
}

pub(crate) fn boot_official_hybrid_host(
    vfs: Arc<VirtualFs>,
    seed: u32,
) -> Result<(OfficialSimHost, HybridSimInit, String), String> {
    boot_official_hybrid_host_from_source(vfs, HybridBootSource::WorldGen { seed }, None)
}

fn attach_anim_meta_resolver(host: &OfficialSimHost, vfs: &Arc<VirtualFs>) -> Result<(), String> {
    let meta_cache = Arc::new(std::sync::Mutex::new(
        crate::skeleton::SkeletonCache::new_meta_only(Arc::clone(vfs)).with_tex_id_start(90_000),
    ));
    let resolver: opendst_lua::entity_store::AnimClipMetaResolver =
        Arc::new(move |bank, build, anim| {
            let mut cache = meta_cache.lock().ok()?;
            let (frames, fps) = cache.clip_frame_info(bank, build, anim)?;
            Some((frames as f32 / fps, frames))
        });
    opendst_lua::set_anim_clip_meta_resolver(host.runtime().lua(), resolver)
        .map_err(|e| format!("set_anim_clip_meta_resolver failed: {e}"))
}

fn boot_official_hybrid_host_from_source(
    vfs: Arc<VirtualFs>,
    source: HybridBootSource,
    status: Option<&std::sync::Mutex<String>>,
) -> Result<(OfficialSimHost, HybridSimInit, String), String> {
    match source {
        HybridBootSource::WorldGen { seed } => {
            set_boot_status(status, format!("generating world (seed={seed})..."));
            let wg_cfg = WorldGenConfig::forest(seed);
            let srv_cfg = DedicatedServerConfig {
                shard_kind: ShardKind::Master,
                shard_id: "1".to_string(),
                session_id: format!("M42_HYBRID_{seed}"),
                world_save_lua: "m42_hybrid_forest.lua".to_string(),
                world_name: format!("M42_HYBRID_{seed}"),
                seed,
            };
            let world_label = srv_cfg.world_name.clone();
            eprintln!("[M42] sim: boot_from_worldgen(seed={seed})...");
            let t_wg = Instant::now();
            let mut host = OfficialSimHost::boot_from_worldgen(Arc::clone(&vfs), &wg_cfg, &srv_cfg)
                .map_err(|e| format!("OfficialSimHost::boot_from_worldgen failed: {e}"))?;
            eprintln!("[M42] sim: booted in {:.1}s", t_wg.elapsed().as_secs_f32());

            set_boot_status(status, "spawning wilson & starting gear...");
            let player_guid = host
                .spawn_player("wilson", "KU_HYBRID_WILSON", "Wilson")
                .map_err(|e| format!("spawn_player('wilson') failed: {e}"))?;
            eprintln!("[M42] sim: spawned wilson guid={player_guid}");

            // Craft and equip a real vanilla axe via unmodified official recipes.
            let (crafted_axe, px0, pz0): (bool, f64, f64) = host
                .runtime()
                .lua()
                .load(
                    r#"
            local guid = ...
            local p = Ents[guid]
            assert(p ~= nil and p.Transform ~= nil, "Wilson missing Transform")
            local twigs = SpawnPrefab("twigs")
            local flint = SpawnPrefab("flint")
            if p.components ~= nil and p.components.inventory ~= nil and p.components.builder ~= nil
               and twigs ~= nil and flint ~= nil then
                p.components.inventory:GiveItem(twigs)
                p.components.inventory:GiveItem(flint)
                if p.components.builder:CanBuild("axe") then
                    p.components.builder:DoBuild("axe")
                end
                local eq = p.components.inventory:GetEquippedItem(EQUIPSLOTS.HANDS)
                if eq == nil then
                    local axe = p.components.inventory:FindItem(function(it) return it.prefab == "axe" end)
                    if axe ~= nil then
                        p.components.inventory:Equip(axe)
                    end
                end
            end
            local has_axe = (p.components ~= nil and p.components.inventory ~= nil)
                and (p.components.inventory:Has("axe", 1)
                    or (p.components.inventory:GetEquippedItem(EQUIPSLOTS.HANDS) ~= nil
                        and p.components.inventory:GetEquippedItem(EQUIPSLOTS.HANDS).prefab == "axe"))
            local x, _, z = p.Transform:GetWorldPosition()
            return has_axe == true, x or 0, z or 0
            "#,
                )
                .call(player_guid as i64)
                .map_err(|e| format!("equip official axe failed: {e}"))?;
            host.set_crafted_axe(crafted_axe);

            let campfire_xz = [px0 as f32 + 2.8, pz0 as f32 + 0.6];
            let campfire_guid = host
                .spawn_campfire_near(campfire_xz[0], campfire_xz[1])
                .map_err(|e| format!("spawn_campfire_near failed: {e}"))?;

            // Settle jointask, official portal spawn-in fade (~6s), and initial fire/flora state naturally.
            set_boot_status(status, "warming up simulation (180 ticks)...");
            let _ = host
                .step_n_ticks_fast(180)
                .map_err(|e| format!("warmup 180 ticks failed: {e}"))?;

            // P1-2: Install authoritative Steam .zip AnimClipMetaResolver BEFORE PlayerHud construction
            // so startup HUD animations (leaves_canopy/idle1, clouds_ol/idle, etc.) get real durations immediately.
            set_boot_status(status, "attaching anim resolver & HUD...");
            attach_anim_meta_resolver(&host, &vfs)?;

            // P1-01: Install shared client frontend/input router AND activate official PlayerHud bound to Wilson.
            opendst_lua::activate_local_player_hud(host.runtime().lua(), player_guid)
                .map_err(|e| format!("activate_local_player_hud failed: {e}"))?;

            // Query authoritative final positions after warmup.
            let (px, pz, fx, fz): (f64, f64, f64, f64) = host
                .runtime()
                .lua()
                .load(
                    r#"
            local pguid, fguid = ...
            local p = Ents[pguid]
            local f = Ents[fguid]
            local px, _, pz = 0, 0, 0
            local fx, _, fz = 0, 0, 0
            if p ~= nil and p.Transform ~= nil then px, _, pz = p.Transform:GetWorldPosition() end
            if f ~= nil and f.Transform ~= nil then fx, _, fz = f.Transform:GetWorldPosition() end
            return px or 0, pz or 0, fx or 0, fz or 0
            "#,
                )
                .call((player_guid as i64, campfire_guid as i64))
                .map_err(|e| format!("query Wilson/campfire positions failed: {e}"))?;

            set_boot_status(status, "exporting terrain & initial frame...");
            let terrain = host
                .export_world_terrain()
                .map_err(|e| format!("export_world_terrain failed: {e}"))?;
            let focus_xz = [(px as f32 + fx as f32) * 0.5, (pz as f32 + fz as f32) * 0.5];
            let initial_frame = host
                .export_hybrid_frame(focus_xz, DEFAULT_HYBRID_CULL_RADIUS, player_guid)
                .map_err(|e| format!("initial export_hybrid_frame failed: {e}"))?;

            let init = HybridSimInit {
                world_label: world_label.clone(),
                spawn_xz: terrain.spawn_xz,
                terrain,
                player_guid,
                campfire_guid,
                player_xz: [px as f32, pz as f32],
                campfire_xz: [fx as f32, fz as f32],
                initial_frame,
            };
            Ok((host, init, world_label))
        }
        HybridBootSource::SteamCluster { cluster_dir, shard } => {
            let dir_name = cluster_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("cluster");
            set_boot_status(status, format!("booting Steam save {dir_name}/{shard}..."));
            eprintln!(
                "[M42] sim: boot_from_steam_cluster({}, shard={shard})...",
                cluster_dir.display()
            );
            let t_boot = Instant::now();
            let (mut host, info) =
                OfficialSimHost::boot_from_steam_cluster(Arc::clone(&vfs), &cluster_dir, &shard)
                    .map_err(|e| {
                        format!(
                            "OfficialSimHost::boot_from_steam_cluster({}, '{shard}') failed: {e}",
                            cluster_dir.display()
                        )
                    })?;
            eprintln!(
                "[M42] sim: Steam save '{}' booted in {:.1}s (detected_player={:?})",
                info.cluster_name,
                t_boot.elapsed().as_secs_f32(),
                info.detected_player_prefab
            );

            let candidate_prefab = info
                .detected_player_prefab
                .as_deref()
                .map(str::trim)
                .filter(|p| is_vanilla_player_prefab(p))
                .map(|p| p.to_ascii_lowercase())
                .unwrap_or_else(|| "wilson".to_string());
            set_boot_status(status, format!("spawning player ({candidate_prefab})..."));
            let (player_guid, spawned_prefab) = match host.spawn_player(
                &candidate_prefab,
                "KU_HYBRID_WILSON",
                &candidate_prefab,
            ) {
                Ok(guid) => (guid, candidate_prefab.clone()),
                Err(err) if candidate_prefab != "wilson" => {
                    eprintln!(
                        "[M42] sim: spawn_player('{candidate_prefab}') failed ({err}); falling back to 'wilson'"
                    );
                    let guid = host
                        .spawn_player("wilson", "KU_HYBRID_WILSON", "Wilson")
                        .map_err(|e| format!("spawn_player('wilson') fallback failed: {e}"))?;
                    (guid, "wilson".to_string())
                }
                Err(err) => {
                    return Err(format!("spawn_player('{candidate_prefab}') failed: {err}"));
                }
            };
            eprintln!("[M42] sim: spawned {spawned_prefab} guid={player_guid}");

            // Do NOT inject synthetic campfire/twigs/flint/axe into a real user save.
            set_boot_status(status, "warming up simulation (30 ticks)...");
            let _ = host
                .step_n_ticks_fast(30)
                .map_err(|e| format!("warmup 30 ticks failed: {e}"))?;

            set_boot_status(status, "attaching anim resolver & HUD...");
            attach_anim_meta_resolver(&host, &vfs)?;
            opendst_lua::activate_local_player_hud(host.runtime().lua(), player_guid)
                .map_err(|e| format!("activate_local_player_hud failed: {e}"))?;

            let (px, pz): (f64, f64) = host
                .runtime()
                .lua()
                .load(
                    r#"
            local p = Ents[...]
            local px, _, pz = 0, 0, 0
            if p ~= nil and p.Transform ~= nil then px, _, pz = p.Transform:GetWorldPosition() end
            return px or 0, pz or 0
            "#,
                )
                .call(player_guid as i64)
                .map_err(|e| format!("query player position failed: {e}"))?;

            set_boot_status(status, "exporting terrain & initial frame...");
            let terrain = host
                .export_world_terrain()
                .map_err(|e| format!("export_world_terrain failed: {e}"))?;
            let player_xz = [px as f32, pz as f32];
            let initial_frame = host
                .export_hybrid_frame(player_xz, DEFAULT_HYBRID_CULL_RADIUS, player_guid)
                .map_err(|e| format!("initial export_hybrid_frame failed: {e}"))?;

            let world_label = if info.cluster_name.trim().is_empty() {
                format!("{dir_name}_{shard}")
            } else {
                format!("{}_{shard}", info.cluster_name.trim())
            };
            let init = HybridSimInit {
                world_label: world_label.clone(),
                spawn_xz: terrain.spawn_xz,
                terrain,
                player_guid,
                campfire_guid: 0,
                player_xz,
                campfire_xz: player_xz,
                initial_frame,
            };
            Ok((host, init, world_label))
        }
    }
}

fn move_lua_player_by(host: &OfficialSimHost, player_guid: u32, dx: f32, dz: f32) -> Result<(), String> {
    host.runtime()
        .lua()
        .load(
            r#"
            local guid, dx, dz = ...
            local p = Ents[guid]
            if p ~= nil and p.Transform ~= nil then
                local x, y, z = p.Transform:GetWorldPosition()
                local nx, nz = (x or 0) + dx, (z or 0) + dz
                p.Transform:SetPosition(nx, y or 0, nz)
                local deg = math.deg(math.atan2(-dz, dx))
                p.Transform:SetRotation(deg)
            end
            "#,
        )
        .call::<()>((player_guid as i64, dx as f64, dz as f64))
        .map_err(|e| format!("move_lua_player_by failed: {e}"))
}

fn set_lua_player_anim(
    host: &OfficialSimHost,
    player_guid: u32,
    anim: &str,
    looping: bool,
) -> Result<(), String> {
    host.runtime()
        .lua()
        .load(
            r#"
            local guid, anim, looping = ...
            local p = Ents[guid]
            if p ~= nil and p.AnimState ~= nil then
                p.AnimState:PlayAnimation(anim, looping)
            end
            "#,
        )
        .call::<()>((player_guid as i64, anim, looping))
        .map_err(|e| format!("set_lua_player_anim failed: {e}"))
}

fn trigger_lua_sound(
    host: &OfficialSimHost,
    player_guid: u32,
    event_path: &str,
    volume: f32,
) -> Result<(), String> {
    let safe_vol = if volume.is_finite() { volume.clamp(0.0, 2.0) } else { 1.0 };
    host.runtime()
        .lua()
        .load(
            r#"
            local guid, path, vol = ...
            local p = Ents[guid]
            assert(p ~= nil, "player entity missing for TriggerActionSound")
            if p.SoundEmitter == nil and p.entity ~= nil then
                p.entity:AddSoundEmitter()
            end
            assert(p.SoundEmitter ~= nil, "SoundEmitter missing on player entity")
            p.SoundEmitter:PlaySound(path, nil, vol)
            "#,
        )
        .call::<()>((player_guid as i64, event_path, safe_vol as f64))
        .map_err(|e| format!("trigger_lua_sound('{event_path}') failed: {e}"))
}

pub fn phase_name_to_time_of_day(phase: &str) -> TimeOfDay {
    if phase.eq_ignore_ascii_case("night") {
        TimeOfDay::Night
    } else if phase.eq_ignore_ascii_case("dusk") {
        TimeOfDay::Dusk
    } else {
        TimeOfDay::Day
    }
}

pub fn season_name_to_u8(season: &str) -> u8 {
    if season.eq_ignore_ascii_case("winter") {
        1
    } else if season.eq_ignore_ascii_case("spring") {
        2
    } else if season.eq_ignore_ascii_case("summer") {
        3
    } else {
        0
    }
}

/// Maps official Lua phase names + raw day phase progress into the renderer's
/// [`DayNightLightingCurve`] domain so entering `"dusk"`/`"night"` immediately
/// produces visually authentic Dusk/Night ambient darkness even at `timeinphase = 0`.
pub fn resolve_visual_day_phase_01(phase_name: &str, raw_day_phase_01: f32) -> f32 {
    let raw = if raw_day_phase_01.is_finite() {
        raw_day_phase_01.clamp(0.0, 0.999_999)
    } else {
        0.25
    };
    if phase_name.eq_ignore_ascii_case("night") {
        raw.max(0.96)
    } else if phase_name.eq_ignore_ascii_case("dusk") {
        0.72_f32.max(raw.min(0.74))
    } else {
        raw.min(0.49)
    }
}

/// Converts a live [`HybridSimFrame`] in place into a triple-buffered [`RenderSnapshot`].
pub fn write_hybrid_frame_to_snapshot(
    frame: &HybridSimFrame,
    camera_target_xz: [f32; 2],
    camera_zoom: f32,
    out: &mut RenderSnapshot,
) {
    write_hybrid_frame_to_snapshot_with_cam(frame, camera_target_xz, 45.0, camera_zoom, out);
}

/// Converts a live [`HybridSimFrame`] + `FollowCamera` state in place into a [`RenderSnapshot`].
pub fn write_hybrid_frame_to_snapshot_with_cam(
    frame: &HybridSimFrame,
    camera_target_xz: [f32; 2],
    camera_heading_deg: f32,
    camera_zoom: f32,
    out: &mut RenderSnapshot,
) {
    out.sim_tick = frame.sim_tick;
    out.sim_time_sec = frame.sim_time_sec;
    out.day_phase_01 = resolve_visual_day_phase_01(&frame.phase_name, frame.day_phase_01);
    out.camera_target = [
        if camera_target_xz[0].is_finite() { camera_target_xz[0] } else { 0.0 },
        0.0,
        if camera_target_xz[1].is_finite() { camera_target_xz[1] } else { 0.0 },
    ];
    out.camera_yaw = if camera_heading_deg.is_finite() {
        camera_heading_deg.rem_euclid(360.0)
    } else {
        45.0
    };
    out.camera_zoom = if camera_zoom.is_finite() && camera_zoom > 1.0 {
        camera_zoom
    } else {
        30.0
    };
    out.season = Arc::from(if frame.season.is_empty() {
        "autumn"
    } else {
        frame.season.as_str()
    });

    // Dedicated server Lua does not run client-side `ambientlighting.lua`, so `store.ambient_light`
    // often remains at the uninitialized default `[1.0, 1.0, 1.0]`. Only pass an override when
    // Lua actually customized ambient colour; otherwise let `DayNightLightingCurve` drive it.
    let amb = frame.ambient_light;
    let is_default_white = (amb[0] - 1.0).abs() < 0.01
        && (amb[1] - 1.0).abs() < 0.01
        && (amb[2] - 1.0).abs() < 0.01;
    let is_dark_phase = frame.phase_name.eq_ignore_ascii_case("dusk")
        || frame.phase_name.eq_ignore_ascii_case("night");
    out.ambient_light = if is_dark_phase && is_default_white {
        None
    } else if amb.iter().all(|v| v.is_finite()) {
        Some(amb)
    } else {
        None
    };

    out.entities.clear();
    out.hybrid_meta.clear();
    out.entities.reserve(frame.entities.len());
    out.hybrid_meta.reserve(frame.entities.len());

    for ent in &frame.entities {
        let prefab_id = if ent.guid == frame.player_guid || ent.prefab == "wilson" {
            1u16
        } else {
            0u16
        };
        let scale = if ent.scale[0].is_finite() && ent.scale[0] > 0.0 {
            ent.scale[0]
        } else {
            1.0
        };
        out.entities.push(SnapshotEntity {
            entity_id: ent.guid as u64,
            prefab_id,
            pos: ent.pos,
            facing_rad: ent.facing_rad,
            scale,
            anim_speed: ent.anim_speed,
            tint: ent.mult_colour,
        });
        out.hybrid_meta.push(HybridAnimMeta {
            entity_id: ent.guid as u64,
            prefab: Arc::from(ent.prefab.as_str()),
            bank: Arc::from(ent.bank.as_str()),
            build: Arc::from(ent.build.as_str()),
            skin_build: ent.skin_build.as_deref().map(Arc::from),
            anim: Arc::from(ent.anim.as_str()),
            anim_time_sec: ent.anim_time_sec,
            looping: ent.looping,
            scale_xyz: ent.scale,
            add_colour: ent.add_colour,
            override_symbols: ent
                .override_symbols
                .iter()
                .map(|(sym, bld, osym)| (Arc::from(sym.as_str()), Arc::from(bld.as_str()), Arc::from(osym.as_str())))
                .collect(),
            hidden_symbols: ent.hidden_symbols.iter().map(|s| Arc::from(s.as_str())).collect(),
            hidden_layers: ent.hidden_layers.iter().map(|s| Arc::from(s.as_str())).collect(),
            layer: ent.layer,
            sort_order: ent.sort_order,
        });
    }

    out.lights.clear();
    out.lights.reserve(frame.lights.len());
    for l in &frame.lights {
        if !l.enabled || !l.radius.is_finite() || l.radius <= 0.0 || !l.intensity.is_finite() {
            continue;
        }
        // Official DST Light:SetRadius values are compact world radii; scale slightly upward
        // so the 2D campfire firelight pool reads cleanly across the night clearing.
        let radius = (l.radius * 2.4).clamp(4.0, 28.0);
        let intensity = (l.intensity * 1.35).clamp(0.25, 2.2);
        let color = if l.colour[0] + l.colour[1] + l.colour[2] > 0.05 {
            [
                l.colour[0].clamp(0.0, 2.0),
                l.colour[1].clamp(0.0, 2.0),
                l.colour[2].clamp(0.0, 2.0),
            ]
        } else {
            [1.0, 0.62, 0.24]
        };
        out.lights.push(DynamicLightSpec {
            id: l.guid as u64,
            pos: [l.pos[0], 1.5, l.pos[2]],
            radius,
            intensity,
            color,
            flicker_amp: 0.09,
            flicker_hz: 2.35,
        });
    }
}

/// Configuration for [`run_verify_hybrid_240hz`].
#[derive(Debug, Clone)]
pub struct VerifyHybridConfig {
    pub data_root: Option<PathBuf>,
    pub output_png: PathBuf,
    pub json_out: PathBuf,
    pub panel_width: u32,
    pub panel_height: u32,
    pub min_frames: usize,
    pub seed: u32,
}

impl VerifyHybridConfig {
    pub fn new(output_png: PathBuf, json_out: PathBuf, data_root: Option<PathBuf>) -> Self {
        Self {
            data_root,
            output_png,
            json_out,
            panel_width: 800,
            panel_height: 450,
            min_frames: 260,
            seed: DEFAULT_HYBRID_SEED,
        }
    }
}

/// Honest per-panel image and scene sanity metrics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PanelMetrics {
    pub index: usize,
    pub label: String,
    pub phase_name: String,
    pub sim_tick: u64,
    pub day_phase_01: f32,
    pub zoom: f32,
    pub non_black_ratio: f64,
    pub mean_luma: f64,
    pub hybrid_entities_active: u32,
    pub skeleton_rendered_entities: u32,
    pub skeleton_quads: u32,
    pub fallback_sprites: u32,
    pub dynamic_lights: usize,
    pub unique_builds_loaded: u32,
    pub unique_banks_loaded: u32,
    pub override_swaps_applied: u32,
}

/// Complete JSON report written by `--verify-hybrid-240hz`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hybrid240HzReport {
    pub adapter: String,
    pub world_label: String,
    pub seed: u32,
    pub panel_resolution: String,
    pub atlas_resolution: String,
    pub output_png: String,
    pub json_out: String,
    pub frames_rendered: usize,
    pub elapsed_ms: f64,
    pub avg_fps: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub low_1pct_fps: f64,
    pub distinct_sim_ticks_consumed: usize,
    pub distinct_subframe_alphas: usize,
    pub distinct_wilson_positions: usize,
    pub avg_interp_subframes_per_tick: f64,
    pub player_guid: u32,
    pub campfire_guid: u32,
    pub terrain_size: [u32; 2],
    pub total_world_entities_initial: usize,
    pub initial_lights_exported: usize,
    pub fev_audio_stats: FevAudioStats,
    pub audio_samples_mixed: usize,
    pub audio_rms: f64,
    pub audio_voices_started: u64,
    pub day_mean_luma: f64,
    pub dusk_mean_luma: f64,
    pub night_mean_luma: f64,
    pub phase_luma_ordered: bool,
    pub all_panels_non_black: bool,
    pub panels: Vec<PanelMetrics>,
    pub sim_exit: HybridSimExitSummary,
}

/// Computes real pixel luminance and non-black ratio for an RGBA8 buffer.
pub fn compute_panel_metrics(
    index: usize,
    label: &str,
    phase_name: &str,
    zoom: f32,
    rgba: &[u8],
    scene: &WorldScene,
    frame: &InterpolatedFrame,
    active_lights: usize,
) -> PanelMetrics {
    let pixel_count = rgba.len() / 4;
    let mut luma_sum = 0.0f64;
    let mut non_black = 0usize;
    for px in rgba.chunks_exact(4) {
        let r = px[0] as f64 / 255.0;
        let g = px[1] as f64 / 255.0;
        let b = px[2] as f64 / 255.0;
        let luma = 0.299 * r + 0.587 * g + 0.114 * b;
        luma_sum += luma;
        if px[0] > 8 || px[1] > 8 || px[2] > 8 {
            non_black += 1;
        }
    }
    let mean_luma = if pixel_count > 0 { luma_sum / pixel_count as f64 } else { 0.0 };
    let non_black_ratio = if pixel_count > 0 {
        non_black as f64 / pixel_count as f64
    } else {
        0.0
    };
    let st = scene.hybrid_stats();
    PanelMetrics {
        index,
        label: label.to_string(),
        phase_name: phase_name.to_string(),
        sim_tick: frame.curr_tick,
        day_phase_01: frame.day_phase_01,
        zoom,
        non_black_ratio,
        mean_luma,
        hybrid_entities_active: st.total_frame_entities,
        skeleton_rendered_entities: st.skeleton_rendered_entities,
        skeleton_quads: scene.skeleton_layers_rendered(),
        fallback_sprites: st.sprite_fallback_entities,
        dynamic_lights: active_lights,
        unique_builds_loaded: st.unique_builds_loaded,
        unique_banks_loaded: st.unique_banks_loaded,
        override_swaps_applied: st.override_swaps_applied,
    }
}

/// Stitches 6 equal-size RGBA8 panels into a 3x2 grid image.
pub fn stitch_3x2_panels(panels: &[Vec<u8>; 6], panel_w: u32, panel_h: u32) -> Result<Vec<u8>, String> {
    let expected = (panel_w as usize)
        .checked_mul(panel_h as usize)
        .and_then(|p| p.checked_mul(4))
        .ok_or_else(|| "panel byte size overflow".to_string())?;
    for (i, buf) in panels.iter().enumerate() {
        if buf.len() != expected {
            return Err(format!("panel {i} size mismatch: {} != {expected}", buf.len()));
        }
    }
    let out_w = panel_w as usize * 3;
    let out_h = panel_h as usize * 2;
    let mut out = vec![0u8; out_w * out_h * 4];
    let row_bytes = panel_w as usize * 4;
    for (i, buf) in panels.iter().enumerate() {
        let col = i % 3;
        let row = i / 3;
        let dst_x = col * row_bytes;
        let dst_y = row * panel_h as usize;
        for y in 0..panel_h as usize {
            let src_off = y * row_bytes;
            let dst_off = (dst_y + y) * out_w * 4 + dst_x;
            out[dst_off..dst_off + row_bytes].copy_from_slice(&buf[src_off..src_off + row_bytes]);
        }
    }
    Ok(out)
}

pub(crate) fn save_rgba_png(rgba: Vec<u8>, w: u32, h: u32, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create PNG output dir: {e}"))?;
        }
    }
    image::RgbaImage::from_raw(w, h, rgba)
        .ok_or_else(|| "RGBA buffer dimensions mismatch".to_string())?
        .save(path)
        .map_err(|e| format!("failed to save PNG '{}': {e}", path.display()))
}

fn save_json_report(report: &Hybrid240HzReport, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create JSON output dir: {e}"))?;
        }
    }
    let json = serde_json::to_string_pretty(report)
        .map_err(|e| format!("failed to serialize Hybrid240HzReport: {e}"))?;
    std::fs::write(path, json)
        .map_err(|e| format!("failed to write JSON '{}': {e}", path.display()))
}

fn wait_for_phase_snapshot(
    sim: &HybridSimHandle,
    consumer: &mut SnapshotConsumer,
    router: &mut FevAudioRouter,
    audio: &mut AudioEngine,
    target_phase: &str,
    timeout: Duration,
) -> Result<(InterpolatedFrame, Instant), String> {
    let start = Instant::now();
    let target_tod = phase_name_to_time_of_day(target_phase);
    while start.elapsed() < timeout {
        sim.drain_sounds(router, audio);
        if consumer.poll_latest() {
            let last_tick_at = Instant::now();
            let probe = consumer.sample(1.0, 1.0 / 240.0);
            let tod = match target_tod {
                TimeOfDay::Day => probe.day_phase_01 < 0.50,
                TimeOfDay::Dusk => probe.day_phase_01 >= 0.50 && probe.day_phase_01 < 0.75,
                TimeOfDay::Night => probe.day_phase_01 >= 0.75,
            };
            if tod {
                return Ok((probe, last_tick_at));
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    Err(format!("timed out waiting for '{target_phase}' snapshot from OfficialSimHost"))
}

#[allow(clippy::too_many_arguments)]
fn render_hybrid_capture_panel(
    index: usize,
    label: &str,
    phase_name: &str,
    zoom: f32,
    focus_xz: [f32; 2],
    interp: &InterpolatedFrame,
    scene: &mut WorldScene,
    camera: &mut DstCamera,
    aspect: f32,
    colour_cubes: &mut ColourCubeManager,
    renderer: &mut WgpuRenderer,
    panel_w: u32,
    panel_h: u32,
    hud_label: &str,
    hud_perf: (f32, f32, f32),
) -> Result<(Vec<u8>, PanelMetrics), String> {
    let tod = phase_name_to_time_of_day(phase_name);
    let light_state = DayNightLightingCurve::evaluate(interp.day_phase_01, false);
    let packed = pack_dynamic_lights(&interp.lights, focus_xz, interp.anim_phase_sec as f32);
    let active_lights = packed.active_count;
    scene.apply_hybrid_interpolated_frame(interp, light_state, packed);

    camera.target_x = focus_xz[0];
    camera.target_z = focus_xz[1];
    camera.distance = zoom;
    camera.pitch_deg = 38.0;
    camera.heading_deg = 0.0;

    let season_u8 = season_name_to_u8(&interp.season);
    let lut = colour_cubes.snap_to(tod, season_u8, false, 1.0).clone();
    renderer.upload_colour_cube(&lut, 1.0);

    let pkt = scene.build_frame_packet(
        camera,
        aspect,
        tod,
        interp.anim_phase_sec as f32,
        CameraMode::Base,
    );
    let evicted = scene.drain_evicted_sprite_textures();
    if !evicted.is_empty() {
        renderer.remove_sprite_textures(&evicted);
    }
    let uploads = scene.drain_pending_sprite_textures();
    if !uploads.is_empty() {
        renderer.upload_sprite_textures(&uploads);
    }

    let hud = HudStats {
        fps: hud_perf.0,
        p1_low_fps: hud_perf.1,
        frame_ms: hud_perf.2,
        visible_entities: pkt.visible_entities,
        total_entities: pkt.total_entities,
        draw_calls: 0,
        triangles: 0,
        heading_deg: camera.heading_deg,
        zoom: camera.distance,
        time_of_day: tod,
        world_label: hud_label.to_string(),
        gameplay: None,
    };

    // Render once before readback if newly loaded skeleton textures arrived so the panel is crisp.
    let (rgba, _dc, _tris) = renderer.render_headless_rgba(&pkt, &hud)?;
    let metrics = compute_panel_metrics(index, label, phase_name, zoom, &rgba, scene, interp, active_lights);
    let _ = (panel_w, panel_h);
    Ok((rgba, metrics))
}

/// Runs the real M4.2 Phase B end-to-end live 30Hz LuaJIT -> 240Hz+ Vulkan + FEV audio verifier.
pub fn run_verify_hybrid_240hz(config: &VerifyHybridConfig) -> Result<Hybrid240HzReport, String> {
    let install = match config.data_root {
        Some(ref root) => DstInstallation::from_root(root),
        None => DstInstallation::discover(),
    }
    .map_err(|e| format!("failed to locate Steam DST install: {e}"))?;
    let vfs = Arc::new(VirtualFs::open(install).map_err(|e| format!("failed to open VFS: {e}"))?);

    eprintln!("[M42] verify: mounting FevAudioRouter...");
    let mut fev_router = FevAudioRouter::new();
    let fev_loaded = fev_router.mount_vfs(&vfs);
    eprintln!("[M42] verify: mounted {fev_loaded} .fev files");
    if fev_loaded == 0 {
        return Err("FevAudioRouter loaded 0 .fev projects from Steam data/sound".to_string());
    }
    let mut audio = AudioEngine::new_headless(false);

    let (producer, mut consumer) = RenderSnapshotChannel::split();
    let mut sim = HybridSimHandle::spawn(Arc::clone(&vfs), config.seed, producer)?;
    eprintln!("[M42] verify: sim ready! terrain={}x{} entities={} lights={}",
        sim.init().terrain.width, sim.init().terrain.height,
        sim.init().initial_frame.total_world_entities,
        sim.init().initial_frame.lights.len());
    let init = sim.init().clone();
    let initial_lights_exported = init.initial_frame.lights.len();
    let total_world_entities_initial = init.initial_frame.total_world_entities;
    let focus_xz = [
        (init.player_xz[0] + init.campfire_xz[0]) * 0.5,
        (init.player_xz[1] + init.campfire_xz[1]) * 0.5,
    ];
    audio.set_listener((init.player_xz[0], init.player_xz[1]));
    sim.move_camera_target(focus_xz)?;

    let mut scene = WorldScene::from_hybrid_terrain(
        Arc::clone(&vfs),
        init.terrain.width,
        init.terrain.height,
        init.terrain.tile_scale,
        init.terrain.tiles.clone(),
        focus_xz,
        init.world_label.clone(),
    );
    scene.enable_skeleton_rendering();

    let panel_w = config.panel_width.max(320);
    let panel_h = config.panel_height.max(180);
    let aspect = panel_w as f32 / panel_h as f32;
    let mut renderer = WgpuRenderer::new_headless(panel_w, panel_h)?;
    let ground = scene.take_ground_textures();
    renderer.upload_ground_textures(&ground);
    renderer.upload_terrain_mesh(scene.terrain_vertices());

    let mut colour_cubes = ColourCubeManager::new(Some(&vfs));
    let init_lut = colour_cubes.snap_to(TimeOfDay::Day, 0, false, 1.0).clone();
    renderer.upload_colour_cube(&init_lut, 1.0);

    let mut camera = DstCamera::new(focus_xz[0], focus_xz[1]);
    camera.set_mode_immediate(CameraMode::Base, (focus_xz[0], focus_xz[1]), scene.world_span);
    camera.distance = 17.5;
    camera.pitch_deg = 38.0;
    camera.heading_deg = 0.0;

    // Wait for initial published snapshot and warm up GPU pipelines/skeleton caches.
    consumer.poll_latest();
    let warm_frame = consumer.sample(1.0, 1.0 / 240.0);
    let warm_light = DayNightLightingCurve::evaluate(warm_frame.day_phase_01, false);
    let warm_packed = pack_dynamic_lights(&warm_frame.lights, focus_xz, 0.05);
    scene.apply_hybrid_interpolated_frame(&warm_frame, warm_light, warm_packed);
    let warm_pkt = scene.build_frame_packet(&camera, aspect, TimeOfDay::Day, 0.05, CameraMode::Base);
    let warm_evicted = scene.drain_evicted_sprite_textures();
    if !warm_evicted.is_empty() {
        renderer.remove_sprite_textures(&warm_evicted);
    }
    let warm_uploads = scene.drain_pending_sprite_textures();
    if !warm_uploads.is_empty() {
        renderer.upload_sprite_textures(&warm_uploads);
    }
    let warm_hud = HudStats {
        fps: 0.0,
        p1_low_fps: 0.0,
        frame_ms: 0.0,
        visible_entities: warm_pkt.visible_entities,
        total_entities: warm_pkt.total_entities,
        draw_calls: 0,
        triangles: 0,
        heading_deg: 0.0,
        zoom: camera.distance,
        time_of_day: TimeOfDay::Day,
        world_label: format!("M42_WARM_T{}", warm_frame.curr_tick),
        gameplay: None,
    };
    for _ in 0..8 {
        let _ = renderer.render_headless_no_readback(&warm_pkt, &warm_hud)?;
    }

    // Capture initial pre-burst snapshot frame before starting live motion so Panel 0 shows
    // the exact spawn-settled scene, while running the burst first so all 6 panels display real FPS.
    let panel0_frame = warm_frame.clone();

    // Kick off real locomotion animation + official DST SoundEmitter events for the live burst.
    sim.set_player_anim("run_loop", true)?;
    sim.trigger_sound("dontstarve/wilson/attack_whoosh", 1.0)?;
    sim.trigger_sound("dontstarve/common/fireAddFuel", 1.0)?;

    // Genuine unconstrained high-FPS burst consuming live 30Hz LuaJIT snapshots.
    let mut frame_durations_ms = Vec::with_capacity(config.min_frames + 512);
    let mut apply_sum_ms = 0.0f64;
    let mut build_sum_ms = 0.0f64;
    let mut upload_sum_ms = 0.0f64;
    let mut render_sum_ms = 0.0f64;
    let mut distinct_sim_ticks = BTreeSet::new();
    let mut distinct_alphas = BTreeSet::new();
    let mut distinct_wilson_positions = BTreeSet::new();
    let mut last_tick_at = Instant::now();
    let mut prev_frame_start = Instant::now();
    let mut last_interp = warm_frame;
    let mut step_counter = 0usize;
    let burst_start = Instant::now();

    while (frame_durations_ms.len() < config.min_frames || distinct_sim_ticks.len() < 10)
        && burst_start.elapsed() < Duration::from_secs(15)
    {
        sim.drain_sounds(&mut fev_router, &mut audio);
        if consumer.poll_latest() {
            last_tick_at = Instant::now();
            step_counter += 1;
            // Gentle authentic walk across the campfire clearing driven inside official Lua.
            let angle = step_counter as f32 * 0.35;
            sim.move_player_by(angle.cos() * 0.14, angle.sin() * 0.10)?;
            if step_counter == 4 {
                sim.trigger_sound("dontstarve/forest/treeCrumble", 0.9)?;
            }
        }

        let frame_start = Instant::now();
        let wall_dt = frame_start.duration_since(prev_frame_start).as_secs_f32();
        prev_frame_start = frame_start;

        let alpha = (last_tick_at.elapsed().as_secs_f32() * WORLD_SIM_HZ as f32).clamp(0.0, 1.0);
        let interp = consumer.sample(alpha, wall_dt.max(1.0 / 2400.0));
        distinct_sim_ticks.insert(interp.curr_tick);
        distinct_alphas.insert((alpha * 1000.0).round() as u32);
        if let Some(w) = interp.entities.iter().find(|e| e.entity_id == init.player_guid as u64) {
            distinct_wilson_positions.insert((
                (w.pos[0] * 1000.0).round() as i64,
                (w.pos[2] * 1000.0).round() as i64,
            ));
        }

        let t_apply = Instant::now();
        let light_state = DayNightLightingCurve::evaluate(interp.day_phase_01, false);
        let packed = pack_dynamic_lights(&interp.lights, focus_xz, interp.anim_phase_sec as f32);
        scene.apply_hybrid_interpolated_frame(&interp, light_state, packed);
        apply_sum_ms += t_apply.elapsed().as_secs_f64() * 1000.0;

        let t_build = Instant::now();
        let pkt = scene.build_frame_packet(
            &camera,
            aspect,
            TimeOfDay::Day,
            interp.anim_phase_sec as f32,
            CameraMode::Base,
        );
        build_sum_ms += t_build.elapsed().as_secs_f64() * 1000.0;

        let t_up = Instant::now();
        let evicted = scene.drain_evicted_sprite_textures();
        if !evicted.is_empty() {
            renderer.remove_sprite_textures(&evicted);
        }
        let uploads = scene.drain_pending_sprite_textures();
        if !uploads.is_empty() {
            renderer.upload_sprite_textures(&uploads);
        }
        upload_sum_ms += t_up.elapsed().as_secs_f64() * 1000.0;

        let hud = HudStats {
            fps: 0.0,
            p1_low_fps: 0.0,
            frame_ms: wall_dt * 1000.0,
            visible_entities: pkt.visible_entities,
            total_entities: pkt.total_entities,
            draw_calls: 0,
            triangles: 0,
            heading_deg: 0.0,
            zoom: camera.distance,
            time_of_day: TimeOfDay::Day,
            world_label: format!("M42_BURST_T{}", interp.curr_tick),
            gameplay: None,
        };
        let t_ren = Instant::now();
        let _ = renderer.render_headless_no_readback(&pkt, &hud)?;
        render_sum_ms += t_ren.elapsed().as_secs_f64() * 1000.0;
        let elapsed_frame_ms = frame_start.elapsed().as_secs_f64() * 1000.0;
        frame_durations_ms.push(elapsed_frame_ms);
        last_interp = interp;
    }
    let burst_elapsed_ms = burst_start.elapsed().as_secs_f64() * 1000.0;
    let frames_rendered = frame_durations_ms.len();
    let pct = percentile_summary(&frame_durations_ms);
    let avg_fps = if burst_elapsed_ms > 0.0 {
        frames_rendered as f64 / (burst_elapsed_ms / 1000.0)
    } else {
        0.0
    };
    let low_1pct_fps = if pct.p99.is_finite() && pct.p99 > 0.0 {
        1000.0 / pct.p99
    } else {
        0.0
    };
    let inv_n = 1.0 / frames_rendered.max(1) as f64;
    let hud_perf = (avg_fps as f32, low_1pct_fps as f32, pct.p50 as f32);

    eprintln!(
        "[M42] verify: burst done frames={} ticks={} alphas={} fps={:.1} (apply={:.2}ms build={:.2}ms upload={:.2}ms render={:.2}ms)",
        frames_rendered,
        distinct_sim_ticks.len(),
        distinct_alphas.len(),
        avg_fps,
        apply_sum_ms * inv_n,
        build_sum_ms * inv_n,
        upload_sum_ms * inv_n,
        render_sum_ms * inv_n,
    );
    // Panel 0: Official Forest Day spawn + Wilson (full colour after 180-tick spawn fade) + Axe + Campfire + Flora.
    let (panel0_rgba, panel0_metrics) = render_hybrid_capture_panel(
        0,
        "Day Spawn (Official Forest)",
        "day",
        17.5,
        [focus_xz[0], focus_xz[1] + 0.8],
        &panel0_frame,
        &mut scene,
        &mut camera,
        aspect,
        &mut colour_cubes,
        &mut renderer,
        panel_w,
        panel_h,
        "M42_P0_DAY",
        hud_perf,
    )?;

    // Panel 1: Day post-motion / anim progression.
    let (panel1_rgba, panel1_metrics) = render_hybrid_capture_panel(
        1,
        "Day Motion & Anim Progression",
        "day",
        17.5,
        [focus_xz[0], focus_xz[1] + 0.8],
        &last_interp,
        &mut scene,
        &mut camera,
        aspect,
        &mut colour_cubes,
        &mut renderer,
        panel_w,
        panel_h,
        "M42_P1_DAY",
        hud_perf,
    )?;

    // Panel 2: Official Dusk via push_world_phase("dusk").
    sim.set_player_anim("idle_loop", true)?;
    sim.set_phase("dusk")?;
    let (dusk_frame, _) = wait_for_phase_snapshot(
        &sim,
        &mut consumer,
        &mut fev_router,
        &mut audio,
        "dusk",
        Duration::from_secs(5),
    )?;
    let (panel2_rgba, panel2_metrics) = render_hybrid_capture_panel(
        2,
        "Dusk Phase & Colour Cube",
        "dusk",
        17.5,
        [focus_xz[0], focus_xz[1] + 0.8],
        &dusk_frame,
        &mut scene,
        &mut camera,
        aspect,
        &mut colour_cubes,
        &mut renderer,
        panel_w,
        panel_h,
        "M42_P2_DUSK",
        hud_perf,
    )?;

    // Panel 3: Official Night via push_world_phase("night") + dynamic campfire light pool.
    sim.set_phase("night")?;
    sim.trigger_sound("dontstarve/common/fireAddFuel", 1.0)?;
    let (night_frame, _) = wait_for_phase_snapshot(
        &sim,
        &mut consumer,
        &mut fev_router,
        &mut audio,
        "night",
        Duration::from_secs(5),
    )?;
    let (panel3_rgba, panel3_metrics) = render_hybrid_capture_panel(
        3,
        "Night Phase & Campfire Light",
        "night",
        17.5,
        [focus_xz[0], focus_xz[1] + 0.8],
        &night_frame,
        &mut scene,
        &mut camera,
        aspect,
        &mut colour_cubes,
        &mut renderer,
        panel_w,
        panel_h,
        "M42_P3_NIGHT",
        hud_perf,
    )?;

    // Panel 4: Closer Night zoom highlighting live SkeletonCache::eval_live_anim + fire falloff.
    let (panel4_rgba, panel4_metrics) = render_hybrid_capture_panel(
        4,
        "Night Close-Up (Wilson + Fire)",
        "night",
        12.5,
        [focus_xz[0], focus_xz[1] + 0.2],
        &night_frame,
        &mut scene,
        &mut camera,
        aspect,
        &mut colour_cubes,
        &mut renderer,
        panel_w,
        panel_h,
        "M42_P4_CLOSE",
        hud_perf,
    )?;

    // Panel 5: Return to Official Day.
    sim.set_phase("day")?;
    let (day_return_frame, _) = wait_for_phase_snapshot(
        &sim,
        &mut consumer,
        &mut fev_router,
        &mut audio,
        "day",
        Duration::from_secs(5),
    )?;
    let (panel5_rgba, panel5_metrics) = render_hybrid_capture_panel(
        5,
        "Day Return (Full Scene)",
        "day",
        18.0,
        [focus_xz[0], focus_xz[1] + 0.8],
        &day_return_frame,
        &mut scene,
        &mut camera,
        aspect,
        &mut colour_cubes,
        &mut renderer,
        panel_w,
        panel_h,
        "M42_P5_DAY",
        hud_perf,
    )?;

    // Final audio drain + deterministic synchronous PCM mix to verify real audio RMS > 0.0.
    sim.drain_sounds(&mut fev_router, &mut audio);
    let pcm = audio.mix_block_for_test(22_050); // 0.5 s @ 44.1 kHz stereo
    let sum_sq: f64 = pcm
        .iter()
        .map(|&s| {
            let v = s as f64 / 32768.0;
            v * v
        })
        .sum();
    let audio_rms = if !pcm.is_empty() {
        (sum_sq / pcm.len() as f64).sqrt()
    } else {
        0.0
    };
    let fev_audio_stats = fev_router.stats().clone();
    audio.set_fev_audio_stats(fev_audio_stats.clone());

    let sim_exit = sim.shutdown()?;

    let stitched = stitch_3x2_panels(
        &[panel0_rgba, panel1_rgba, panel2_rgba, panel3_rgba, panel4_rgba, panel5_rgba],
        panel_w,
        panel_h,
    )?;
    save_rgba_png(stitched, panel_w * 3, panel_h * 2, &config.output_png)?;

    let panels = vec![
        panel0_metrics,
        panel1_metrics,
        panel2_metrics,
        panel3_metrics,
        panel4_metrics,
        panel5_metrics,
    ];
    let day_mean_luma = (panels[0].mean_luma + panels[1].mean_luma + panels[5].mean_luma) / 3.0;
    let dusk_mean_luma = panels[2].mean_luma;
    let night_mean_luma = panels[3].mean_luma;
    let phase_luma_ordered = day_mean_luma > dusk_mean_luma && dusk_mean_luma > night_mean_luma;
    let all_panels_non_black = panels
        .iter()
        .all(|p| p.non_black_ratio > 0.05 && p.mean_luma > 0.01);
    let distinct_sim_ticks_consumed = distinct_sim_ticks.len();
    let avg_interp_subframes_per_tick = if distinct_sim_ticks_consumed > 0 {
        frames_rendered as f64 / distinct_sim_ticks_consumed as f64
    } else {
        0.0
    };

    let report = Hybrid240HzReport {
        adapter: renderer.adapter_name().to_string(),
        world_label: init.world_label,
        seed: config.seed,
        panel_resolution: format!("{panel_w}x{panel_h}"),
        atlas_resolution: format!("{}x{}", panel_w * 3, panel_h * 2),
        output_png: config.output_png.display().to_string(),
        json_out: config.json_out.display().to_string(),
        frames_rendered,
        elapsed_ms: burst_elapsed_ms,
        avg_fps,
        p50_ms: pct.p50,
        p95_ms: pct.p95,
        p99_ms: pct.p99,
        low_1pct_fps,
        distinct_sim_ticks_consumed,
        distinct_subframe_alphas: distinct_alphas.len(),
        distinct_wilson_positions: distinct_wilson_positions.len(),
        avg_interp_subframes_per_tick,
        player_guid: init.player_guid,
        campfire_guid: init.campfire_guid,
        terrain_size: [init.terrain.width, init.terrain.height],
        total_world_entities_initial,
        initial_lights_exported,
        audio_samples_mixed: pcm.len(),
        audio_rms,
        audio_voices_started: fev_audio_stats.voices_started,
        fev_audio_stats,
        day_mean_luma,
        dusk_mean_luma,
        night_mean_luma,
        phase_luma_ordered,
        all_panels_non_black,
        panels,
        sim_exit,
    };

    save_json_report(&report, &config.json_out)?;

    if frames_rendered < 240 {
        return Err(format!("expected >= 240 rendered frames, got {frames_rendered}"));
    }
    if distinct_sim_ticks_consumed < 3 {
        return Err(format!(
            "expected >= 3 distinct sim ticks consumed, got {distinct_sim_ticks_consumed}"
        ));
    }
    if report.distinct_subframe_alphas < 4 {
        return Err(format!(
            "expected >= 4 distinct subframe alphas, got {}",
            report.distinct_subframe_alphas
        ));
    }
    if report.panels.iter().all(|p| p.skeleton_quads == 0) {
        return Err("expected skeleton_quads > 0 across live hybrid panels".to_string());
    }
    if report.fev_audio_stats.events_resolved_fev == 0 {
        return Err("expected fev_audio_stats.events_resolved_fev > 0".to_string());
    }
    if report.fev_audio_stats.decode_errors != 0 {
        return Err(format!(
            "expected decode_errors == 0, got {}",
            report.fev_audio_stats.decode_errors
        ));
    }
    if report.audio_rms <= 0.0 {
        return Err("expected audio_rms > 0.0 from real decoded FEV/FSB5 audio".to_string());
    }
    if !report.phase_luma_ordered {
        return Err(format!(
            "expected Day > Dusk > Night mean_luma, got day={day_mean_luma:.4} dusk={dusk_mean_luma:.4} night={night_mean_luma:.4}"
        ));
    }
    if !report.all_panels_non_black {
        return Err("one or more captured panels failed non-black sanity check".to_string());
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opendst_lua::{HybridEntitySnapshot, HybridLightSnapshot};

    #[test]
    fn write_hybrid_frame_converts_entities_lights_and_default_dark_ambient() {
        let frame = HybridSimFrame {
            sim_tick: 12,
            sim_time_sec: 0.4,
            day_phase_01: 0.875,
            phase_name: "night".to_string(),
            season: "winter".to_string(),
            ambient_light: [1.0, 1.0, 1.0],
            player_guid: 7,
            player_pos: [3.0, 0.0, 4.0],
            total_world_entities: 2,
            entities: vec![
                HybridEntitySnapshot {
                    guid: 7,
                    prefab: "wilson".to_string(),
                    pos: [3.0, 0.0, 4.0],
                    facing_rad: 1.5,
                    scale: [1.0, 1.0, 1.0],
                    bank: "wilson".to_string(),
                    build: "wilson".to_string(),
                    skin_build: None,
                    anim: "run_loop".to_string(),
                    anim_time_sec: 0.25,
                    anim_speed: 1.0,
                    looping: true,
                    mult_colour: [1.0; 4],
                    add_colour: [0.0; 4],
                    override_symbols: vec![(
                        "swap_object".to_string(),
                        "swap_axe".to_string(),
                        "swap_axe".to_string(),
                    )],
                    hidden_symbols: Vec::new(),
                    hidden_layers: Vec::new(),
                    layer: 0,
                    sort_order: 0,
                    has_light: false,
                },
                HybridEntitySnapshot {
                    guid: 42,
                    prefab: "campfire".to_string(),
                    pos: [5.5, 0.0, 4.5],
                    facing_rad: 0.0,
                    scale: [1.0, 1.0, 1.0],
                    bank: "campfire".to_string(),
                    build: "campfire".to_string(),
                    skin_build: None,
                    anim: "level2".to_string(),
                    anim_time_sec: 0.1,
                    anim_speed: 1.0,
                    looping: true,
                    mult_colour: [1.0; 4],
                    add_colour: [0.0; 4],
                    override_symbols: Vec::new(),
                    hidden_symbols: Vec::new(),
                    hidden_layers: Vec::new(),
                    layer: 0,
                    sort_order: 0,
                    has_light: true,
                },
            ],
            lights: vec![HybridLightSnapshot {
                guid: 42,
                pos: [5.5, 0.0, 4.5],
                radius: 4.5,
                intensity: 0.8,
                falloff: 0.5,
                colour: [1.0, 0.6, 0.2],
                enabled: true,
            }],
            sound_events: Vec::new(),
        };

        let mut snap = RenderSnapshot::default();
        write_hybrid_frame_to_snapshot(&frame, [4.25, 4.25], 17.5, &mut snap);
        assert_eq!(snap.sim_tick, 12);
        assert_eq!(snap.season.as_ref(), "winter");
        assert!(snap.day_phase_01 >= 0.96, "night visual phase should be deep night");
        assert!(
            snap.ambient_light.is_none(),
            "default white ambient during night must fall back to DayNightLightingCurve"
        );
        assert_eq!(snap.entities.len(), 2);
        assert_eq!(snap.entities[0].prefab_id, 1);
        assert_eq!(snap.hybrid_meta.len(), 2);
        assert_eq!(snap.hybrid_meta[0].override_symbols.len(), 1);
        assert_eq!(snap.lights.len(), 1);
        assert!(snap.lights[0].radius >= 4.0);
    }

    #[test]
    fn stitch_3x2_panels_places_each_panel_correctly() {
        let w = 2u32;
        let h = 2u32;
        let panels: [Vec<u8>; 6] = std::array::from_fn(|idx| {
            let v = (idx as u8 + 1) * 30;
            vec![v, v, v, 255].repeat((w * h) as usize)
        });
        let out = stitch_3x2_panels(&panels, w, h).expect("stitch 3x2");
        assert_eq!(out.len(), (w * 3 * h * 2 * 4) as usize);
        let row_stride = (w * 3 * 4) as usize;
        // Top row cols 0, 1, 2
        assert_eq!(out[0], 30);
        assert_eq!(out[(w * 4) as usize], 60);
        assert_eq!(out[(w * 2 * 4) as usize], 90);
        // Bottom row cols 0, 1, 2
        assert_eq!(out[row_stride * h as usize], 120);
        assert_eq!(out[row_stride * h as usize + (w * 4) as usize], 150);
        assert_eq!(out[row_stride * h as usize + (w * 2 * 4) as usize], 180);
    }

    #[test]
    fn phase_and_season_helpers_map_cleanly() {
        assert_eq!(phase_name_to_time_of_day("day"), TimeOfDay::Day);
        assert_eq!(phase_name_to_time_of_day("dusk"), TimeOfDay::Dusk);
        assert_eq!(phase_name_to_time_of_day("night"), TimeOfDay::Night);
        assert_eq!(season_name_to_u8("autumn"), 0);
        assert_eq!(season_name_to_u8("winter"), 1);
        assert_eq!(season_name_to_u8("spring"), 2);
        assert_eq!(season_name_to_u8("summer"), 3);
        assert!(resolve_visual_day_phase_01("day", 0.25) < 0.50);
        assert!(resolve_visual_day_phase_01("dusk", 0.50) >= 0.72);
        assert!(resolve_visual_day_phase_01("night", 0.80) >= 0.96);
    }

    #[test]
    fn ordered_ui_command_queue_coalesces_consecutive_moves_without_reordering() {
        let mut q = OrderedUiCommandQueue::default();
        q.push(HybridSimCommand::UiInput {
            vp_w: 800.0,
            vp_h: 450.0,
            event: opendst_lua::UiInputEvent::MouseMove { x: 1.0, y: 2.0 },
            fallback: None,
        });
        q.push(HybridSimCommand::UiInput {
            vp_w: 800.0,
            vp_h: 450.0,
            event: opendst_lua::UiInputEvent::MouseMove { x: 10.0, y: 20.0 },
            fallback: None,
        });
        q.push(HybridSimCommand::UiInput {
            vp_w: 800.0,
            vp_h: 450.0,
            event: opendst_lua::UiInputEvent::MouseButton {
                button: 1000,
                down: true,
                x: 10.0,
                y: 20.0,
            },
            fallback: None,
        });
        q.push(HybridSimCommand::UiInput {
            vp_w: 800.0,
            vp_h: 450.0,
            event: opendst_lua::UiInputEvent::MouseMove { x: 30.0, y: 40.0 },
            fallback: None,
        });
        assert_eq!(q.len(), 3, "only consecutive tail MouseMoves should coalesce");
        assert!(matches!(
            q.pop_front(),
            Some(HybridSimCommand::UiInput {
                event: opendst_lua::UiInputEvent::MouseMove { x, y },
                ..
            }) if x == 10.0 && y == 20.0
        ));
        assert!(matches!(
            q.pop_front(),
            Some(HybridSimCommand::UiInput {
                event: opendst_lua::UiInputEvent::MouseButton { down: true, .. },
                ..
            })
        ));
        assert!(matches!(
            q.pop_front(),
            Some(HybridSimCommand::UiInput {
                event: opendst_lua::UiInputEvent::MouseMove { x, y },
                ..
            }) if x == 30.0 && y == 40.0
        ));
    }

    #[test]
    fn ordered_dispatch_blocks_scroll_and_keys_when_ui_captures() {
        let cap_bits = std::sync::atomic::AtomicU32::new(0);
        let actions = std::sync::Mutex::new(std::collections::VecDeque::new());

        // Scroll while hovering UI -> MUST be blocked (no ScrollZoom emitted).
        let scroll_cap = opendst_lua::UiCaptureState {
            captures_keyboard: false,
            captures_pointer: true,
            captures_scroll: true,
        };
        gate_ordered_ui_outcome(
            true,
            opendst_lua::UiDispatchOutcome {
                hit: Some(1),
                consumed: false,
                capture_before: scroll_cap,
                capture_after: scroll_cap,
            },
            Some(HybridGameplayAction::ScrollZoom { delta_y: 1.0 }),
            &cap_bits,
            &actions,
        );
        assert!(actions.lock().unwrap().is_empty(), "scroll over UI must not leak camera zoom");

        // Uncaptured scroll outside UI -> ScrollZoom passes through cleanly.
        gate_ordered_ui_outcome(
            true,
            opendst_lua::UiDispatchOutcome::default(),
            Some(HybridGameplayAction::ScrollZoom { delta_y: -1.0 }),
            &cap_bits,
            &actions,
        );
        assert_eq!(
            actions.lock().unwrap().drain(..).collect::<Vec<_>>(),
            vec![HybridGameplayAction::ScrollZoom { delta_y: -1.0 }]
        );

        // Text edit capture -> key emits ClearMoveKeys and blocks RotateCamera.
        let kb_cap = opendst_lua::UiCaptureState {
            captures_keyboard: true,
            captures_pointer: false,
            captures_scroll: false,
        };
        gate_ordered_ui_outcome(
            false,
            opendst_lua::UiDispatchOutcome {
                hit: None,
                consumed: false,
                capture_before: kb_cap,
                capture_after: kb_cap,
            },
            Some(HybridGameplayAction::RotateCamera { deg: -45.0 }),
            &cap_bits,
            &actions,
        );
        assert_eq!(
            actions.lock().unwrap().drain(..).collect::<Vec<_>>(),
            vec![HybridGameplayAction::ClearMoveKeys]
        );
    }
}
