//! Shared per-world entity, component, and `FlatSpatialGrid` store for OpenDST v4.1+.
//!
//! Strictly per-world isolated (zero process-global statics). Every native DST
//! component (`Transform`, `Physics`, `AnimState`, `SoundEmitter`, `Light`,
//! `Network`, `Follower`, `DynamicShadow`, `MiniMapEntity`, `VFXEffect`,
//! `Label`, `GroundCreep`, UI widgets, etc.) stores its Rust state inside
//! [`EntityStore`] while exposing mutable Lua class prototype tables (`_G.Entity`,
//! `_G.Map`, `_G.Transform`, `_G.AnimState`, ...) so unmodified official DST
//! scripts (`scripts/entityscript.lua`, `scripts/components/map.lua`, etc.) can
//! wrap and extend native methods transparently.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use mlua::{Lua, Table, Value};
use opendst_world::components::{NativeComponentKind, NativeComponentMask};
use opendst_world::map_grid::{Pathfinder, ServerMap};
use opendst_world::netvars::NetVarStore;
use opendst_world::spatial::FlatSpatialGrid;

use crate::save_loader::PersistentStore;
use crate::server_env::ServerRuntimeState;

/// Default clip duration (seconds) used when an animation's `.zip` length is
/// not explicitly loaded in headless mode (~20 frames at 30 Hz).
pub const DEFAULT_ANIM_DURATION_SEC: f32 = 20.0 / 30.0;

/// Maximum buffered sound events retained between M4.2 audio drains.
pub const MAX_BUFFERED_SOUND_EVENTS: usize = 4096;

/// Deterministic 64-bit single-bit bloom hash for case-insensitive DST entity tags.
///
/// Used ONLY for `must_tags` prefiltering in [`FlatSpatialGrid`] (zero false
/// negatives). Never used for `cant_tags` exclusion, which is always checked
/// against the exact [`EntityRecord::tags`] set.
#[inline]
pub fn tag_bloom_bit(tag: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in tag.bytes() {
        hash ^= b.to_ascii_lowercase() as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    1u64 << (hash & 63)
}

/// Normalizes a DST entity tag to lowercase ASCII/UTF-8.
#[inline]
pub fn normalize_tag(tag: &str) -> String {
    tag.to_lowercase()
}

/// Registered tag filter set created by `TheSim:RegisterFindTags(...)`.
#[derive(Debug, Clone, Default)]
pub struct RegisteredTagSet {
    pub must_tags: Vec<String>,
    pub cant_tags: Vec<String>,
    pub one_of_tags: Vec<String>,
}

/// Transform component payload synchronized with [`EntityStore`]'s SoA arrays.
#[derive(Debug, Clone)]
pub struct TransformData {
    pub pos: [f32; 3],
    pub rotation_deg: f32,
    pub scale: [f32; 3],
    pub facing_model: u8,
    pub predicted_facing: Option<u8>,
    pub is_on_platform: bool,
    pub interpolate_rotation: bool,
}

impl Default for TransformData {
    fn default() -> Self {
        Self {
            pos: [0.0, 0.0, 0.0],
            rotation_deg: 0.0,
            scale: [1.0, 1.0, 1.0],
            facing_model: 4,
            predicted_facing: None,
            is_on_platform: false,
            interpolate_rotation: false,
        }
    }
}

/// Native 2.5D physics body state.
#[derive(Debug, Clone)]
pub struct PhysicsData {
    pub active: bool,
    pub mass: f32,
    pub temp_mass0: bool,
    pub radius: f32,
    pub height: f32,
    pub damping: f32,
    pub friction: f32,
    pub restitution: f32,
    pub vel: [f32; 3],
    pub motor_vel: [f32; 3],
    pub motor_vel_override: Option<[f32; 3]>,
    pub motor_vel_external: [f32; 3],
    pub collision_group: u32,
    pub collision_mask: u32,
    pub local_collision_mask: u32,
    pub collides: bool,
    pub dont_remove_on_sleep: bool,
    pub constrained_to: Option<u32>,
    pub p2p_constrained_to: Option<u32>,
}

impl Default for PhysicsData {
    fn default() -> Self {
        Self {
            active: true,
            mass: 0.0,
            temp_mass0: false,
            radius: 0.5,
            height: 1.0,
            damping: 0.0,
            friction: 0.1,
            restitution: 0.0,
            vel: [0.0, 0.0, 0.0],
            motor_vel: [0.0, 0.0, 0.0],
            motor_vel_override: None,
            motor_vel_external: [0.0, 0.0, 0.0],
            collision_group: 0,
            collision_mask: 0,
            local_collision_mask: 0,
            collides: true,
            dont_remove_on_sleep: false,
            constrained_to: None,
            p2p_constrained_to: None,
        }
    }
}

impl PhysicsData {
    /// Returns true if this body has any active velocity worth stepping.
    #[inline]
    pub fn is_moving(&self) -> bool {
        if !self.active {
            return false;
        }
        let has_vel = |v: [f32; 3]| v[0].abs() > 1e-5 || v[1].abs() > 1e-5 || v[2].abs() > 1e-5;
        has_vel(self.vel)
            || has_vel(self.motor_vel)
            || has_vel(self.motor_vel_external)
            || self.motor_vel_override.is_some_and(has_vel)
    }
}

/// Native Klei animation state payload (drives `animover`/`animqueueover` and M4.2 rendering).
#[derive(Debug, Clone)]
pub struct AnimStateData {
    pub bank: String,
    pub build: String,
    pub skin_build: Option<String>,
    pub current_anim: String,
    pub looping: bool,
    pub queue: VecDeque<(String, bool)>,
    pub time_sec: f32,
    pub percent: Option<f32>,
    pub duration_sec: f32,
    pub num_frames: u32,
    pub delta_time_mult: f32,
    pub paused: bool,
    pub done: bool,
    pub animate_while_paused: bool,
    pub layer: i32,
    pub sort_order: i32,
    pub final_offset: i32,
    pub sort_world_offset: [f32; 3],
    pub orientation: i32,
    pub scale: [f32; 3],
    pub mult_colour: [f32; 4],
    pub add_colour: [f32; 4],
    pub highlight_colour: [f32; 4],
    pub light_override: f32,
    pub bloom_handle: String,
    pub hidden_layers: HashSet<String>,
    pub hidden_symbols: HashSet<String>,
    pub override_symbols: HashMap<String, (String, String)>,
    pub override_builds: Vec<String>,
    pub symbol_mult_colours: HashMap<String, [f32; 4]>,
    pub symbol_add_colours: HashMap<String, [f32; 4]>,
    pub symbol_light_overrides: HashMap<String, f32>,
    pub symbol_blooms: HashMap<String, String>,
    pub haunted: bool,
    pub saturation: f32,
    pub hue: f32,
    pub brightness: f32,
    pub facing: i32,
    pub ray_test_on_bb: bool,
    pub point_filtering: bool,
    pub inherits_sort_key: bool,
    pub erosion_params: [f32; 3],
    pub float_params: [f32; 3],
}

impl Default for AnimStateData {
    fn default() -> Self {
        Self {
            bank: String::new(),
            build: String::new(),
            skin_build: None,
            current_anim: String::new(),
            looping: false,
            queue: VecDeque::new(),
            time_sec: 0.0,
            percent: None,
            duration_sec: DEFAULT_ANIM_DURATION_SEC,
            num_frames: 20,
            delta_time_mult: 1.0,
            paused: false,
            done: true,
            animate_while_paused: false,
            layer: 3,
            sort_order: 0,
            final_offset: 0,
            sort_world_offset: [0.0, 0.0, 0.0],
            orientation: 0,
            scale: [1.0, 1.0, 1.0],
            mult_colour: [1.0, 1.0, 1.0, 1.0],
            add_colour: [0.0, 0.0, 0.0, 0.0],
            highlight_colour: [0.0, 0.0, 0.0, 0.0],
            light_override: 0.0,
            bloom_handle: String::new(),
            hidden_layers: HashSet::new(),
            hidden_symbols: HashSet::new(),
            override_symbols: HashMap::new(),
            override_builds: Vec::new(),
            symbol_mult_colours: HashMap::new(),
            symbol_add_colours: HashMap::new(),
            symbol_light_overrides: HashMap::new(),
            symbol_blooms: HashMap::new(),
            haunted: false,
            saturation: 1.0,
            hue: 0.0,
            brightness: 1.0,
            facing: 0,
            ray_test_on_bb: false,
            point_filtering: false,
            inherits_sort_key: false,
            erosion_params: [0.0, 0.0, 0.0],
            float_params: [0.0, 0.0, 0.0],
        }
    }
}

/// Active playing sound entry tracked by `SoundEmitter`.
#[derive(Debug, Clone)]
pub struct PlayingSoundInfo {
    pub path: String,
    pub name: String,
    pub volume: f32,
    pub params: HashMap<String, f32>,
}

/// Emitted sound event buffered for the M4.2 `.fev` -> FSB5 audio bridge.
#[derive(Debug, Clone)]
pub struct SoundEventRecord {
    pub guid: u32,
    pub path: String,
    pub name: Option<String>,
    pub volume: f32,
    pub pos: [f32; 3],
    pub is_kill: bool,
}

/// `SoundEmitter` component state.
#[derive(Debug, Clone)]
pub struct SoundEmitterData {
    pub playing: HashMap<String, PlayingSoundInfo>,
    pub volume_mult: f32,
}

impl Default for SoundEmitterData {
    fn default() -> Self {
        Self {
            playing: HashMap::new(),
            volume_mult: 1.0,
        }
    }
}

/// `Network` component state for entity replication metadata.
#[derive(Debug, Clone)]
pub struct NetworkData {
    pub network_id: u32,
    pub classified_target: Option<u32>,
    pub user_id: String,
    pub client_name: String,
    pub is_server_admin: bool,
    pub player_age: u32,
    pub user_flags: u64,
    pub player_colour: [f32; 4],
    pub equip: HashMap<i32, String>,
    pub skin: Vec<String>,
}

impl Default for NetworkData {
    fn default() -> Self {
        Self {
            network_id: 0,
            classified_target: None,
            user_id: String::new(),
            client_name: String::new(),
            is_server_admin: false,
            player_age: 1,
            user_flags: 0,
            player_colour: [1.0, 1.0, 1.0, 1.0],
            equip: HashMap::new(),
            skin: Vec::new(),
        }
    }
}

/// `Light` component state (used by `TheSim:GetLightAtPoint` and M4.2 2D lighting).
#[derive(Debug, Clone)]
pub struct LightData {
    pub enabled: bool,
    pub radius: f32,
    pub intensity: f32,
    pub falloff: f32,
    pub colour: [f32; 3],
    pub client_modulation: bool,
    pub disable_on_scene_removal: bool,
}

impl Default for LightData {
    fn default() -> Self {
        Self {
            enabled: false,
            radius: 1.0,
            intensity: 0.5,
            falloff: 0.5,
            colour: [1.0, 1.0, 1.0],
            client_modulation: false,
            disable_on_scene_removal: true,
        }
    }
}

/// `Follower` native attachment component state.
#[derive(Debug, Clone, Default)]
pub struct FollowerData {
    pub target_guid: Option<u32>,
    pub symbol: String,
    pub offset: [f32; 3],
    pub follow_lidx: Option<i32>,
}

/// `DynamicShadow` component state.
#[derive(Debug, Clone)]
pub struct DynamicShadowData {
    pub enabled: bool,
    pub size: [f32; 2],
}

impl Default for DynamicShadowData {
    fn default() -> Self {
        Self {
            enabled: true,
            size: [1.0, 0.5],
        }
    }
}

/// `MiniMapEntity` component state.
#[derive(Debug, Clone)]
pub struct MiniMapEntityData {
    pub icon: String,
    pub priority: i32,
    pub enabled: bool,
    pub can_use_cache: bool,
    pub draw_over_fog: bool,
    pub restriction: String,
    pub is_proxy: bool,
    pub is_fog_revealer: bool,
    pub always_outside_vrs: bool,
}

impl Default for MiniMapEntityData {
    fn default() -> Self {
        Self {
            icon: String::new(),
            priority: 0,
            enabled: true,
            can_use_cache: true,
            draw_over_fog: false,
            restriction: String::new(),
            is_proxy: false,
            is_fog_revealer: false,
            always_outside_vrs: false,
        }
    }
}

/// `VFXEffect` particle emitter metadata.
#[derive(Debug, Clone, Default)]
pub struct VfxEffectData {
    pub num_emitters: u32,
    pub render_resources: HashMap<u32, (String, String)>,
    pub max_num_particles: HashMap<u32, u32>,
    pub max_lifetime: HashMap<u32, f32>,
    pub enabled: bool,
}

/// `Label` floating world text state.
#[derive(Debug, Clone)]
pub struct LabelData {
    pub text: String,
    pub font: String,
    pub font_size: f32,
    pub colour: [f32; 3],
    pub world_offset: [f32; 3],
    pub ui_offset: [f32; 3],
    pub enabled: bool,
}

impl Default for LabelData {
    fn default() -> Self {
        Self {
            text: String::new(),
            font: String::new(),
            font_size: 20.0,
            colour: [1.0, 1.0, 1.0],
            world_offset: [0.0, 0.0, 0.0],
            ui_offset: [0.0, 0.0, 0.0],
            enabled: true,
        }
    }
}

/// `GroundCreep` / `GroundCreepEntity` state.
#[derive(Debug, Clone, Default)]
pub struct GroundCreepData {
    pub radius: f32,
}

/// `LightWatcher` component state.
#[derive(Debug, Clone)]
pub struct LightWatcherData {
    pub light_thresh: f32,
    pub dark_thresh: f32,
    pub min_light_thresh: f32,
    pub in_light: bool,
    pub time_in_state: f32,
}

impl Default for LightWatcherData {
    fn default() -> Self {
        Self {
            light_thresh: 0.075,
            dark_thresh: 0.05,
            min_light_thresh: 0.0,
            in_light: true,
            time_in_state: 0.0,
        }
    }
}

/// `UITransform` component state (used by `FrontEnd`/`LoadingWidget` in headless boot & M4.3).
#[derive(Debug, Clone)]
pub struct UiTransformData {
    pub pos: [f32; 3],
    pub scale: [f32; 3],
    pub rotation: f32,
    pub h_anchor: i32,
    pub v_anchor: i32,
    pub scale_mode: i32,
    pub facing: i32,
}

impl Default for UiTransformData {
    fn default() -> Self {
        Self {
            pos: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            rotation: 0.0,
            h_anchor: 0,
            v_anchor: 0,
            scale_mode: 0,
            facing: 0,
        }
    }
}

/// `ImageWidget` component state.
#[derive(Debug, Clone)]
pub struct ImageWidgetData {
    pub atlas: String,
    pub texture: String,
    pub tint: [f32; 4],
    pub size: [f32; 2],
    pub h_align: i32,
    pub v_align: i32,
}

impl Default for ImageWidgetData {
    fn default() -> Self {
        Self {
            atlas: String::new(),
            texture: String::new(),
            tint: [1.0, 1.0, 1.0, 1.0],
            size: [0.0, 0.0],
            h_align: 0,
            v_align: 0,
        }
    }
}

/// `TextWidget` component state.
#[derive(Debug, Clone)]
pub struct TextWidgetData {
    pub font: String,
    pub size: f32,
    pub text: String,
    pub colour: [f32; 4],
    pub h_align: i32,
    pub v_align: i32,
    pub region: [f32; 2],
}

impl Default for TextWidgetData {
    fn default() -> Self {
        Self {
            font: String::new(),
            size: 24.0,
            text: String::new(),
            colour: [1.0, 1.0, 1.0, 1.0],
            h_align: 0,
            v_align: 0,
            region: [0.0, 0.0],
        }
    }
}

/// Full native state for a single DST entity GUID.
#[derive(Debug, Clone)]
pub struct EntityRecord {
    pub guid: u32,
    pub slot: usize,
    pub valid: bool,
    pub pristine: bool,
    pub awake: bool,
    pub can_sleep: bool,
    pub in_limbo: bool,
    pub visible: bool,
    pub prefab_name: String,
    pub debug_name: String,
    pub parent: Option<u32>,
    pub platform: Option<u32>,
    pub children: Vec<u32>,
    pub tags: HashSet<String>,
    pub components: NativeComponentMask,
    pub transform: Option<TransformData>,
    pub physics: Option<PhysicsData>,
    pub anim: Option<AnimStateData>,
    pub sound: Option<SoundEmitterData>,
    pub network: Option<NetworkData>,
    pub light: Option<LightData>,
    pub follower: Option<FollowerData>,
    pub dynamic_shadow: Option<DynamicShadowData>,
    pub minimap: Option<MiniMapEntityData>,
    pub vfx: Option<VfxEffectData>,
    pub label: Option<LabelData>,
    pub ground_creep: Option<GroundCreepData>,
    pub light_watcher: Option<LightWatcherData>,
    pub ui_transform: Option<UiTransformData>,
    pub image_widget: Option<ImageWidgetData>,
    pub text_widget: Option<TextWidgetData>,
}

impl EntityRecord {
    fn new(guid: u32, slot: usize) -> Self {
        Self {
            guid,
            slot,
            valid: true,
            pristine: false,
            awake: true,
            can_sleep: true,
            in_limbo: false,
            visible: true,
            prefab_name: String::new(),
            debug_name: String::new(),
            parent: None,
            platform: None,
            children: Vec::new(),
            tags: HashSet::new(),
            components: NativeComponentMask::new(),
            transform: None,
            physics: None,
            anim: None,
            sound: None,
            network: None,
            light: None,
            follower: None,
            dynamic_shadow: None,
            minimap: None,
            vfx: None,
            label: None,
            ground_creep: None,
            light_watcher: None,
            ui_transform: None,
            image_widget: None,
            text_widget: None,
        }
    }
}

/// Per-world entity registry backed natively by [`FlatSpatialGrid`] O(1) spatial hash.
pub struct EntityStore {
    next_guid: u32,
    next_network_id: u32,
    guid_to_slot: HashMap<u32, usize>,
    free_slots: Vec<usize>,
    records: Vec<Option<EntityRecord>>,
    // Dense SoA columns directly indexed by `slot` for FlatSpatialGrid.
    slot_guid: Vec<u32>,
    xs: Vec<f32>,
    ys: Vec<f32>,
    zs: Vec<f32>,
    tag_bloom: Vec<u64>,
    spatial_active: Vec<u8>,
    spatial_grid: FlatSpatialGrid,
    spatial_dirty: bool,
    active_slots_scratch: Vec<u32>,
    query_slots_scratch: Vec<u32>,
    // Fast indexed side-sets for hot per-tick loops.
    active_lights: HashSet<u32>,
    active_anims: HashSet<u32>,
    active_physics: HashSet<u32>,
    // Registered tag filters for TheSim:RegisterFindTags / FindEntities_Registered.
    registered_tag_sets: Vec<RegisteredTagSet>,
    // World lighting ambient colour & buffered sound events.
    pub ambient_light: [f32; 3],
    pub sound_events: Vec<SoundEventRecord>,
    pub settings: HashMap<(String, String), String>,
    pub max_physics_radius: f32,
    pub anim_clip_meta: Option<AnimClipMetaResolver>,
}

/// Optional resolver returning authoritative `(duration_sec, num_frames)` for `(bank, build, anim)`.
pub type AnimClipMetaResolver =
    Arc<dyn Fn(&str, &str, &str) -> Option<(f32, usize)> + Send + Sync>;

impl Default for EntityStore {
    fn default() -> Self {
        Self::new()
    }
}

impl EntityStore {
    pub fn new() -> Self {
        Self {
            next_guid: 1,
            next_network_id: 1,
            guid_to_slot: HashMap::new(),
            free_slots: Vec::new(),
            records: Vec::new(),
            slot_guid: Vec::new(),
            xs: Vec::new(),
            ys: Vec::new(),
            zs: Vec::new(),
            tag_bloom: Vec::new(),
            spatial_active: Vec::new(),
            spatial_grid: FlatSpatialGrid::new(),
            spatial_dirty: true,
            active_slots_scratch: Vec::new(),
            query_slots_scratch: Vec::new(),
            active_lights: HashSet::new(),
            active_anims: HashSet::new(),
            active_physics: HashSet::new(),
            registered_tag_sets: Vec::new(),
            ambient_light: [1.0, 1.0, 1.0],
            sound_events: Vec::new(),
            settings: HashMap::new(),
            max_physics_radius: 4.0,
            anim_clip_meta: None,
        }
    }

    /// Installs an authoritative animation clip metadata resolver `(duration_sec, num_frames)`
    /// and immediately refreshes metadata on all existing live `AnimState` records (P1-2).
    pub fn set_anim_clip_meta_resolver(&mut self, resolver: AnimClipMetaResolver) {
        for rec in self.records.iter_mut().flatten() {
            if !rec.valid {
                continue;
            }
            if let Some(anim) = rec.anim.as_mut() {
                if !anim.current_anim.is_empty() {
                    if let Some((dur, frames)) = resolver(&anim.bank, &anim.build, &anim.current_anim) {
                        if dur.is_finite() && dur > 1e-4 && frames > 0 {
                            anim.duration_sec = dur;
                            anim.num_frames = frames as u32;
                        }
                    }
                }
            }
        }
        self.anim_clip_meta = Some(resolver);
    }

    /// Resolves authoritative `(duration_sec, num_frames)` for `(bank, build, anim)` if available.
    pub fn resolve_clip_meta(&self, bank: &str, build: &str, anim: &str) -> Option<(f32, usize)> {
        let resolver = self.anim_clip_meta.as_ref()?;
        let (dur, frames) = resolver(bank, build, anim)?;
        if dur.is_finite() && dur > 1e-4 && frames > 0 {
            Some((dur, frames))
        } else {
            None
        }
    }

    /// Allocates a new valid entity GUID and its SoA spatial slot.
    pub fn create_entity(&mut self) -> Result<u32, String> {
        let guid = self.next_guid;
        self.next_guid = self
            .next_guid
            .checked_add(1)
            .ok_or_else(|| "EntityStore GUID space exhausted".to_string())?;

        let slot = if let Some(reused) = self.free_slots.pop() {
            self.slot_guid[reused] = guid;
            self.xs[reused] = 0.0;
            self.ys[reused] = 0.0;
            self.zs[reused] = 0.0;
            self.tag_bloom[reused] = 0;
            self.spatial_active[reused] = 0; // Active once Transform is attached.
            self.records[reused] = Some(EntityRecord::new(guid, reused));
            reused
        } else {
            let slot = self.records.len();
            self.slot_guid.push(guid);
            self.xs.push(0.0);
            self.ys.push(0.0);
            self.zs.push(0.0);
            self.tag_bloom.push(0);
            self.spatial_active.push(0);
            self.records.push(Some(EntityRecord::new(guid, slot)));
            slot
        };

        self.guid_to_slot.insert(guid, slot);
        self.spatial_dirty = true;
        Ok(guid)
    }

    /// Allocates a unique per-world network ID for `Entity:AddNetwork()`.
    pub fn alloc_network_id(&mut self) -> u32 {
        let id = self.next_network_id;
        self.next_network_id = self.next_network_id.saturating_add(1);
        id
    }

    /// Returns number of currently valid entities.
    pub fn live_count(&self) -> usize {
        self.guid_to_slot.len()
    }

    /// Checks whether `guid` refers to a live (non-retired) entity.
    pub fn is_valid(&self, guid: u32) -> bool {
        self.get(guid).is_some_and(|r| r.valid)
    }

    /// Returns an immutable reference to an entity record by GUID.
    pub fn get(&self, guid: u32) -> Option<&EntityRecord> {
        let &slot = self.guid_to_slot.get(&guid)?;
        self.records.get(slot)?.as_ref()
    }

    /// Returns a mutable reference to an entity record by GUID.
    pub fn get_mut(&mut self, guid: u32) -> Option<&mut EntityRecord> {
        let &slot = self.guid_to_slot.get(&guid)?;
        self.records.get_mut(slot)?.as_mut()
    }

    /// Iterates over all live entity records.
    pub fn iter_live(&self) -> impl Iterator<Item = &EntityRecord> {
        self.records
            .iter()
            .filter_map(|opt| opt.as_ref().filter(|r| r.valid))
    }

    /// Marks a native component as present on `guid`.
    pub fn mark_component(&mut self, guid: u32, kind: NativeComponentKind) -> bool {
        let Some(&slot) = self.guid_to_slot.get(&guid) else {
            return false;
        };
        if let Some(rec) = self.records[slot].as_mut() {
            if !rec.valid {
                return false;
            }
            rec.components.insert(kind);
            if kind == NativeComponentKind::Transform {
                if rec.transform.is_none() {
                    rec.transform = Some(TransformData::default());
                }
                if rec.valid && !rec.in_limbo {
                    self.spatial_active[slot] = 1;
                    self.spatial_dirty = true;
                }
            }
            true
        } else {
            false
        }
    }

    /// Retires and removes `guid` from the spatial grid and active sets.
    pub fn retire(&mut self, guid: u32) -> bool {
        let Some(slot) = self.guid_to_slot.remove(&guid) else {
            return false;
        };
        if let Some(mut rec) = self.records[slot].take() {
            rec.valid = false;
            if let Some(parent_guid) = rec.parent {
                if let Some(parent) = self.get_mut(parent_guid) {
                    parent.children.retain(|&c| c != guid);
                }
            }
            for child_guid in rec.children {
                if let Some(&child_slot) = self.guid_to_slot.get(&child_guid) {
                    if let Some(child) = self.records[child_slot].as_mut() {
                        if child.parent == Some(guid) {
                            child.parent = None;
                            let local = child.transform.as_ref().map(|t| t.pos).unwrap_or([0.0, 0.0, 0.0]);
                            self.xs[child_slot] = local[0];
                            self.ys[child_slot] = local[1];
                            self.zs[child_slot] = local[2];
                        }
                    }
                }
            }
        }
        self.spatial_active[slot] = 0;
        self.slot_guid[slot] = 0;
        self.tag_bloom[slot] = 0;
        self.active_lights.remove(&guid);
        self.active_anims.remove(&guid);
        self.active_physics.remove(&guid);
        self.free_slots.push(slot);
        self.spatial_dirty = true;
        true
    }

    /// Updates entity parent pointer, keeping parent's `children` list consistent.
    ///
    /// Validates `new_parent` existence and full multi-hop ancestor cycles before
    /// detaching `guid` from its previous parent.
    pub fn set_parent(&mut self, guid: u32, new_parent: Option<u32>) -> bool {
        let old_parent = match self.get(guid) {
            Some(r) if r.valid => r.parent,
            _ => return false,
        };
        if old_parent == new_parent {
            return true;
        }
        if let Some(new_p) = new_parent {
            if new_p == guid || !self.is_valid(new_p) {
                return false;
            }
            let mut visited = HashSet::new();
            let mut cur = Some(new_p);
            while let Some(ancestor) = cur {
                if ancestor == guid || !visited.insert(ancestor) {
                    return false;
                }
                cur = self.get(ancestor).and_then(|r| r.parent);
            }
        }
        if let Some(old_p) = old_parent {
            if let Some(p) = self.get_mut(old_p) {
                p.children.retain(|&c| c != guid);
            }
        }
        if let Some(new_p) = new_parent {
            if let Some(p) = self.get_mut(new_p) {
                if !p.children.contains(&guid) {
                    p.children.push(guid);
                }
            }
        }
        if let Some(&slot) = self.guid_to_slot.get(&guid) {
            if let Some(rec) = self.records[slot].as_mut() {
                rec.parent = new_parent;
                if new_parent.is_none() {
                    let local = rec.transform.as_ref().map(|t| t.pos).unwrap_or([0.0, 0.0, 0.0]);
                    self.xs[slot] = local[0];
                    self.ys[slot] = local[1];
                    self.zs[slot] = local[2];
                }
                self.spatial_dirty = true;
                return true;
            }
        }
        false
    }

    /// Sets entity world/local position and syncs [`FlatSpatialGrid`] SoA columns.
    /// Rejects non-finite coordinates without corrupting spatial state.
    pub fn set_position(&mut self, guid: u32, x: f32, y: f32, z: f32) -> bool {
        if !x.is_finite() || !y.is_finite() || !z.is_finite() {
            return false;
        }
        let Some(&slot) = self.guid_to_slot.get(&guid) else {
            return false;
        };
        let Some(rec) = self.records[slot].as_mut() else {
            return false;
        };
        let t = rec.transform.get_or_insert_with(TransformData::default);
        t.pos = [x, y, z];
        self.xs[slot] = x;
        self.ys[slot] = y;
        self.zs[slot] = z;
        if rec.valid && !rec.in_limbo {
            self.spatial_active[slot] = 1;
        }
        self.spatial_dirty = true;
        true
    }

    /// Resolves world-space position (summing ancestor offsets up to depth 16).
    pub fn get_world_position(&self, guid: u32) -> [f32; 3] {
        let mut x = 0.0_f32;
        let mut y = 0.0_f32;
        let mut z = 0.0_f32;
        let mut cur = Some(guid);
        let mut depth = 0;
        while let Some(g) = cur {
            if depth >= 16 {
                break;
            }
            let Some(rec) = self.get(g) else {
                break;
            };
            if let Some(t) = &rec.transform {
                x += t.pos[0];
                y += t.pos[1];
                z += t.pos[2];
            }
            cur = rec.parent;
            depth += 1;
        }
        [x, y, z]
    }

    /// Toggles `in_limbo` flag, automatically removing/restoring spatial grid visibility.
    pub fn set_in_limbo(&mut self, guid: u32, in_limbo: bool) -> bool {
        let Some(&slot) = self.guid_to_slot.get(&guid) else {
            return false;
        };
        if let Some(rec) = self.records[slot].as_mut() {
            rec.in_limbo = in_limbo;
            let active = rec.valid && !in_limbo && rec.transform.is_some();
            self.spatial_active[slot] = u8::from(active);
            self.spatial_dirty = true;
            true
        } else {
            false
        }
    }

    /// Adds a case-insensitive tag to `guid` and updates its 64-bit bloom mask.
    pub fn add_tag(&mut self, guid: u32, tag: &str) -> bool {
        let Some(&slot) = self.guid_to_slot.get(&guid) else {
            return false;
        };
        let norm = normalize_tag(tag);
        let bit = tag_bloom_bit(&norm);
        if let Some(rec) = self.records[slot].as_mut() {
            if rec.tags.insert(norm) {
                self.tag_bloom[slot] |= bit;
                self.spatial_dirty = true;
            }
            true
        } else {
            false
        }
    }

    /// Removes a case-insensitive tag from `guid` and recomputes its bloom mask.
    pub fn remove_tag(&mut self, guid: u32, tag: &str) -> bool {
        let Some(&slot) = self.guid_to_slot.get(&guid) else {
            return false;
        };
        let norm = normalize_tag(tag);
        if let Some(rec) = self.records[slot].as_mut() {
            if rec.tags.remove(&norm) {
                let mut mask = 0u64;
                for existing in &rec.tags {
                    mask |= tag_bloom_bit(existing);
                }
                self.tag_bloom[slot] = mask;
                self.spatial_dirty = true;
            }
            true
        } else {
            false
        }
    }

    /// Case-insensitive single-tag query.
    pub fn has_tag(&self, guid: u32, tag: &str) -> bool {
        let norm = normalize_tag(tag);
        self.get(guid).is_some_and(|r| r.tags.contains(&norm))
    }

    /// Marks `guid` in/out of the active light index.
    pub fn set_light_active(&mut self, guid: u32, active: bool) {
        if active {
            self.active_lights.insert(guid);
        } else {
            self.active_lights.remove(&guid);
        }
    }

    /// Marks `guid` in/out of the active animation index.
    pub fn set_anim_active(&mut self, guid: u32, active: bool) {
        if active {
            self.active_anims.insert(guid);
        } else {
            self.active_anims.remove(&guid);
        }
    }

    /// Marks `guid` in/out of the active moving-physics index.
    pub fn set_physics_active(&mut self, guid: u32, active: bool) {
        if active {
            self.active_physics.insert(guid);
        } else {
            self.active_physics.remove(&guid);
        }
    }

    /// Appends a sound event to the bounded queue for M4.2 `.fev` audio playback.
    pub fn push_sound_event(&mut self, ev: SoundEventRecord) {
        if self.sound_events.len() >= MAX_BUFFERED_SOUND_EVENTS {
            let drain_n = MAX_BUFFERED_SOUND_EVENTS / 4;
            self.sound_events.drain(..drain_n);
        }
        self.sound_events.push(ev);
    }

    /// Registers a reusable tag filter triple for `TheSim:RegisterFindTags`
    /// and returns its 1-based handle ID.
    pub fn register_find_tags(
        &mut self,
        must_tags: Vec<String>,
        cant_tags: Vec<String>,
        one_of_tags: Vec<String>,
    ) -> usize {
        self.registered_tag_sets.push(RegisteredTagSet {
            must_tags: must_tags.into_iter().map(|t| normalize_tag(&t)).collect(),
            cant_tags: cant_tags.into_iter().map(|t| normalize_tag(&t)).collect(),
            one_of_tags: one_of_tags.into_iter().map(|t| normalize_tag(&t)).collect(),
        });
        self.registered_tag_sets.len()
    }

    /// Looks up a previously registered tag set by 1-based handle ID.
    pub fn get_registered_tags(&self, id: usize) -> Option<&RegisteredTagSet> {
        id.checked_sub(1)
            .and_then(|idx| self.registered_tag_sets.get(idx))
    }

    /// Ensures `FlatSpatialGrid` reflects all current entity positions and bloom tags.
    pub fn sync_spatial_grid(&mut self) {
        if !self.spatial_dirty {
            return;
        }
        // Unconditionally recompute cached spatial coordinates from local transform + parent chain.
        let len = self.records.len();
        self.active_slots_scratch.clear();
        for slot in 0..len {
            if self.spatial_active[slot] != 0 {
                if let Some(rec) = self.records[slot].as_ref() {
                    let [wx, wy, wz] = if rec.parent.is_some() {
                        self.get_world_position(rec.guid)
                    } else {
                        rec.transform.as_ref().map(|t| t.pos).unwrap_or([0.0, 0.0, 0.0])
                    };
                    self.xs[slot] = wx;
                    self.ys[slot] = wy;
                    self.zs[slot] = wz;
                    self.active_slots_scratch.push(slot as u32);
                }
            }
        }
        self.spatial_grid.rebuild(
            &self.active_slots_scratch,
            &self.xs,
            &self.zs,
            &self.tag_bloom,
            &self.spatial_active,
        );
        self.spatial_dirty = false;
    }

    /// O(1) spatial-hash 2D (XZ) radius query backed natively by [`FlatSpatialGrid`].
    ///
    /// Used by tile queries (`Map:GetEntitiesOnTileAtPoint`); excludes `INLIMBO`
    /// entities unless `"inlimbo"` is explicitly requested in `must_tags`.
    pub fn find_entities(
        &mut self,
        cx: f32,
        cz: f32,
        radius: f32,
        must_tags: &[String],
        cant_tags: &[String],
        one_of_tags: &[String],
    ) -> Vec<u32> {
        self.find_entities_inner(cx, None, cz, radius, must_tags, cant_tags, one_of_tags)
    }

    /// O(1) spatial-hash 3D (XYZ) radius query backed natively by [`FlatSpatialGrid`].
    ///
    /// Matches Klei's `TheSim:FindEntities(x, y, z, radius, must, cant, oneof)`
    /// semantics: uses 2D XZ spatial-hash broadphase followed by exact 3D Euclidean
    /// narrowphase, excludes `INLIMBO` entities unless explicitly required, verifies
    /// exact tags (case-insensitive), and returns GUIDs sorted by ascending distance.
    #[allow(clippy::too_many_arguments)]
    pub fn find_entities_3d(
        &mut self,
        cx: f32,
        cy: f32,
        cz: f32,
        radius: f32,
        must_tags: &[String],
        cant_tags: &[String],
        one_of_tags: &[String],
    ) -> Vec<u32> {
        if !cy.is_finite() {
            return Vec::new();
        }
        self.find_entities_inner(cx, Some(cy), cz, radius, must_tags, cant_tags, one_of_tags)
    }

    #[allow(clippy::too_many_arguments)]
    fn find_entities_inner(
        &mut self,
        cx: f32,
        cy: Option<f32>,
        cz: f32,
        radius: f32,
        must_tags: &[String],
        cant_tags: &[String],
        one_of_tags: &[String],
    ) -> Vec<u32> {
        if !cx.is_finite() || !cz.is_finite() || !radius.is_finite() || radius < 0.0 {
            return Vec::new();
        }
        self.sync_spatial_grid();

        let must_norm: Vec<String> = must_tags.iter().map(|t| normalize_tag(t)).collect();
        let cant_norm: Vec<String> = cant_tags.iter().map(|t| normalize_tag(t)).collect();
        let oneof_norm: Vec<String> = one_of_tags.iter().map(|t| normalize_tag(t)).collect();
        let allow_inlimbo_tag = must_norm.iter().any(|t| t == "inlimbo");

        let must_bloom = must_norm
            .iter()
            .fold(0u64, |acc, t| acc | tag_bloom_bit(t));

        // Never pass cant_tags to bloom prefilter (false positives would drop valid hits).
        self.spatial_grid.query_radius(
            cx,
            cz,
            radius,
            must_bloom,
            0,
            &mut self.query_slots_scratch,
        );

        let r_sq = (radius as f64) * (radius as f64);
        let mut hits: Vec<(f64, u32)> = Vec::with_capacity(self.query_slots_scratch.len());
        for &slot_u32 in &self.query_slots_scratch {
            let slot = slot_u32 as usize;
            let Some(rec) = self.records.get(slot).and_then(|o| o.as_ref()) else {
                continue;
            };
            if !rec.valid || rec.in_limbo || (!allow_inlimbo_tag && rec.tags.contains("inlimbo")) {
                continue;
            }
            if !must_norm.iter().all(|t| rec.tags.contains(t)) {
                continue;
            }
            if cant_norm.iter().any(|t| rec.tags.contains(t)) {
                continue;
            }
            if !oneof_norm.is_empty() && !oneof_norm.iter().any(|t| rec.tags.contains(t)) {
                continue;
            }
            let dx = (self.xs[slot] as f64) - (cx as f64);
            let dz = (self.zs[slot] as f64) - (cz as f64);
            let dy = match cy {
                Some(y) => (self.ys[slot] as f64) - (y as f64),
                None => 0.0,
            };
            let d_sq = dx * dx + dy * dy + dz * dz;
            if d_sq <= r_sq {
                hits.push((d_sq, rec.guid));
            }
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        hits.into_iter().map(|(_, guid)| guid).collect()
    }

    /// Finds the first live entity holding `tag` (deterministic lowest GUID).
    pub fn find_first_entity_with_tag(&self, tag: &str) -> Option<u32> {
        let norm = normalize_tag(tag);
        self.iter_live()
            .filter(|r| r.tags.contains(&norm))
            .map(|r| r.guid)
            .min()
    }

    /// Sets ambient light RGB if all channels are finite.
    pub fn set_ambient_colour(&mut self, r: f32, g: f32, b: f32) -> bool {
        if !r.is_finite() || !g.is_finite() || !b.is_finite() {
            return false;
        }
        self.ambient_light = [r, g, b];
        true
    }

    /// Evaluates combined ambient + dynamic `Light` intensity at `(x, z)`.
    pub fn get_light_at_point(&self, x: f32, z: f32) -> f32 {
        if !x.is_finite() || !z.is_finite() {
            return 0.0;
        }
        let raw_ambient = 0.299 * self.ambient_light[0]
            + 0.587 * self.ambient_light[1]
            + 0.114 * self.ambient_light[2];
        let ambient = if raw_ambient.is_finite() {
            raw_ambient.clamp(0.0, 1.5)
        } else {
            0.0
        };
        let mut total = ambient;
        for &guid in &self.active_lights {
            let Some(rec) = self.get(guid) else {
                continue;
            };
            if !rec.valid || rec.in_limbo {
                continue;
            }
            let Some(light) = rec.light.as_ref() else {
                continue;
            };
            if !light.enabled || !light.radius.is_finite() || light.radius <= 0.0 {
                continue;
            }
            if !light.intensity.is_finite() || !light.falloff.is_finite() {
                continue;
            }
            let [lx, _, lz] = self.get_world_position(guid);
            let dist = ((x - lx).hypot(z - lz)).max(0.0);
            if dist < light.radius {
                let norm = (dist / light.radius).clamp(0.0, 1.0);
                let falloff = light.falloff.clamp(0.05, 8.0);
                let contrib = light.intensity.max(0.0) * (1.0 - norm.powf(falloff)).max(0.0);
                if contrib.is_finite() {
                    total += contrib;
                }
            }
        }
        total.clamp(0.0, 2.0)
    }

    /// Integrates active moving physics bodies for `dt` seconds.
    pub fn step_physics(&mut self, dt: f32, map: Option<&ServerMap>) {
        if !dt.is_finite() || dt <= 0.0 || self.active_physics.is_empty() {
            return;
        }
        let guids: Vec<u32> = self.active_physics.iter().copied().collect();
        for guid in guids {
            let Some(&slot) = self.guid_to_slot.get(&guid) else {
                self.active_physics.remove(&guid);
                continue;
            };
            let (local_pos, vx, vy, vz, still_moving, check_land) = {
                let Some(rec) = self.records[slot].as_mut() else {
                    self.active_physics.remove(&guid);
                    continue;
                };
                if !rec.valid || rec.in_limbo {
                    continue;
                }
                let local_pos = rec.transform.as_ref().map(|t| t.pos).unwrap_or([0.0, 0.0, 0.0]);
                let Some(phys) = rec.physics.as_mut() else {
                    self.active_physics.remove(&guid);
                    continue;
                };
                if !phys.active {
                    self.active_physics.remove(&guid);
                    continue;
                }
                let motor = phys.motor_vel_override.unwrap_or(phys.motor_vel);
                let vx = motor[0] + phys.vel[0] + phys.motor_vel_external[0];
                let vy = motor[1] + phys.vel[1] + phys.motor_vel_external[1];
                let vz = motor[2] + phys.vel[2] + phys.motor_vel_external[2];
                // Apply damping to free velocity.
                if phys.damping > 0.0 && phys.damping.is_finite() {
                    let decay = (-phys.damping * dt).exp();
                    phys.vel[0] *= decay;
                    phys.vel[1] *= decay;
                    phys.vel[2] *= decay;
                }
                let moving = phys.is_moving();
                // Simple land/ocean guard only when collision_mask is non-zero and map exists.
                let check_land = phys.collides && phys.collision_mask != 0;
                (local_pos, vx, vy, vz, moving, check_land)
            };

            if !still_moving {
                self.active_physics.remove(&guid);
                continue;
            }
            if !vx.is_finite() || !vy.is_finite() || !vz.is_finite() {
                continue;
            }
            let nx = local_pos[0] + vx * dt;
            let ny = (local_pos[1] + vy * dt).max(0.0);
            let nz = local_pos[2] + vz * dt;
            if check_land {
                if let Some(m) = map {
                    let (w, h) = m.get_size();
                    if w > 0 && h > 0 {
                        let [cur_wx, cur_wy, cur_wz] = self.get_world_position(guid);
                        let wx = cur_wx + (nx - local_pos[0]);
                        let wy = cur_wy + (ny - local_pos[1]);
                        let wz = cur_wz + (nz - local_pos[2]);
                        if !m.is_passable_at_point(wx, wy, wz, true, false) {
                            continue;
                        }
                    }
                }
            }
            self.set_position(guid, nx, ny, nz);
        }
    }

    /// Advances active `AnimState` clip timers by `dt` and returns `(guid, event_name)`
    /// pairs (`"animover"` / `"animqueueover"`) ready for `PushEntityEvent`.
    pub fn advance_animations(&mut self, dt: f32, sim_paused: bool) -> Vec<(u32, &'static str)> {
        if !dt.is_finite() || dt <= 0.0 || self.active_anims.is_empty() {
            return Vec::new();
        }
        let mut events = Vec::new();
        let mut guids: Vec<u32> = self.active_anims.iter().copied().collect();
        guids.sort_unstable();
        for guid in guids {
            let Some(&slot) = self.guid_to_slot.get(&guid) else {
                self.active_anims.remove(&guid);
                continue;
            };
            let Some(rec) = self.records[slot].as_mut() else {
                self.active_anims.remove(&guid);
                continue;
            };
            if !rec.valid {
                self.active_anims.remove(&guid);
                continue;
            }
            let Some(anim) = rec.anim.as_mut() else {
                self.active_anims.remove(&guid);
                continue;
            };
            if anim.paused || anim.done || anim.percent.is_some() || (sim_paused && !anim.animate_while_paused) {
                if anim.done {
                    self.active_anims.remove(&guid);
                }
                continue;
            }
            let mult = if anim.delta_time_mult.is_finite() && anim.delta_time_mult > 0.0 {
                anim.delta_time_mult
            } else {
                1.0
            };
            let dur = if anim.duration_sec.is_finite() && anim.duration_sec > 1e-4 {
                anim.duration_sec
            } else {
                DEFAULT_ANIM_DURATION_SEC
            };
            anim.time_sec += dt * mult;
            if anim.time_sec >= dur {
                if let Some((next_name, next_loop)) = anim.queue.pop_front() {
                    events.push((guid, "animover"));
                    let meta = self.anim_clip_meta.as_ref().and_then(|r| {
                        let (d, f) = r(&anim.bank, &anim.build, &next_name)?;
                        (d.is_finite() && d > 1e-4 && f > 0).then_some((d, f))
                    });
                    anim.current_anim = next_name;
                    anim.looping = next_loop;
                    anim.time_sec = 0.0;
                    anim.percent = None;
                    if let Some((d, f)) = meta {
                        anim.duration_sec = d;
                        anim.num_frames = f as u32;
                    }
                    anim.done = false;
                } else if anim.looping {
                    anim.time_sec %= dur;
                } else {
                    anim.time_sec = dur;
                    anim.done = true;
                    self.active_anims.remove(&guid);
                    events.push((guid, "animover"));
                    events.push((guid, "animqueueover"));
                }
            }
        }
        events
    }
}

/// Shared bundle of per-world Arc handles passed to all Lua bridge installers.
#[derive(Clone)]
pub struct SimWorldBridge {
    pub entities: Arc<Mutex<EntityStore>>,
    pub map: Arc<Mutex<ServerMap>>,
    pub pathfinder: Arc<Mutex<Pathfinder>>,
    pub netvars: Arc<Mutex<NetVarStore>>,
    pub state: Arc<Mutex<ServerRuntimeState>>,
    pub persistent_store: PersistentStore,
}

impl SimWorldBridge {
    pub fn new(
        entities: Arc<Mutex<EntityStore>>,
        map: Arc<Mutex<ServerMap>>,
        pathfinder: Arc<Mutex<Pathfinder>>,
        netvars: Arc<Mutex<NetVarStore>>,
        state: Arc<Mutex<ServerRuntimeState>>,
        persistent_store: PersistentStore,
    ) -> Self {
        Self {
            entities,
            map,
            pathfinder,
            netvars,
            state,
            persistent_store,
        }
    }
}

/// Acquires the [`EntityStore`] mutex, surfacing poisoned locks cleanly to Lua.
pub fn lock_entities(store: &Arc<Mutex<EntityStore>>) -> mlua::Result<MutexGuard<'_, EntityStore>> {
    store
        .lock()
        .map_err(|_| mlua::Error::RuntimeError("EntityStore mutex poisoned".to_string()))
}

/// Registry key for a component class metatable (`__opendst_mt_<ClassName>`).
#[inline]
pub fn class_metatable_key(class_name: &str) -> String {
    format!("__opendst_mt_{class_name}")
}

/// Ensures global mutable prototype table `_G.<class_name>` and its per-state
/// metatable `{ __index = _G.<class_name> }` exist, returning `(proto_table, metatable)`.
pub fn install_class_table(lua: &Lua, class_name: &str) -> mlua::Result<(Table, Table)> {
    let globals = lua.globals();
    let proto = match globals.get::<Value>(class_name)? {
        Value::Table(t) => t,
        _ => {
            let t = lua.create_table()?;
            globals.set(class_name, t.clone())?;
            t
        }
    };
    let mt_key = class_metatable_key(class_name);
    let mt = match lua.named_registry_value::<Value>(&mt_key)? {
        Value::Table(t) => t,
        _ => {
            let t = lua.create_table()?;
            t.set("__index", proto.clone())?;
            lua.set_named_registry_value(&mt_key, t.clone())?;
            t
        }
    };
    Ok((proto, mt))
}

/// Creates a lightweight component instance table `{ _guid = guid }` backed by
/// the global mutable prototype table `_G.<class_name>`.
pub fn make_component_instance(lua: &Lua, class_name: &str, guid: u32) -> mlua::Result<Table> {
    let (_, mt) = install_class_table(lua, class_name)?;
    let inst = lua.create_table_with_capacity(0, 1)?;
    inst.raw_set("_guid", guid as i64)?;
    inst.set_metatable(Some(mt));
    Ok(inst)
}

/// Mirrors Klei's C++ `Entity:Add<Component>()` behavior by binding
/// `Ents[guid][field_name] = comp` whenever `Ents[guid]` exists.
pub fn attach_to_lua_inst(
    lua: &Lua,
    guid: u32,
    field_name: &str,
    comp: &Table,
) -> mlua::Result<()> {
    if let Ok(Value::Table(ents)) = lua.globals().get::<Value>("Ents") {
        if let Ok(Value::Table(inst)) = ents.raw_get::<Value>(guid as i64) {
            inst.set(field_name, comp.clone())?;
        }
    }
    Ok(())
}

/// Extracts the entity `u32` GUID from a component instance table (`self._guid`)
/// or direct integer GUID.
pub fn extract_guid(val: &Value) -> mlua::Result<u32> {
    match val {
        Value::Table(t) => {
            if let Ok(g) = t.raw_get::<i64>("_guid") {
                if g > 0 && g <= u32::MAX as i64 {
                    return Ok(g as u32);
                }
            }
            if let Ok(g) = t.get::<i64>("GUID") {
                if g > 0 && g <= u32::MAX as i64 {
                    return Ok(g as u32);
                }
            }
            Err(mlua::Error::RuntimeError(
                "missing or invalid _guid on native component instance".to_string(),
            ))
        }
        Value::Integer(g) if *g > 0 && *g <= u32::MAX as i64 => Ok(*g as u32),
        Value::Number(n) if n.is_finite() && *n >= 1.0 && *n <= u32::MAX as f64 => Ok(*n as u32),
        _ => Err(mlua::Error::RuntimeError(
            "expected native component handle or GUID".to_string(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spatial_find_entities_filters_tags_limbo_and_sorts_by_distance() {
        let mut store = EntityStore::new();
        let g1 = store.create_entity().unwrap();
        let g2 = store.create_entity().unwrap();
        let g3 = store.create_entity().unwrap();
        let g4 = store.create_entity().unwrap();

        for (g, x, z) in [(g1, 3.0, 0.0), (g2, 1.0, 0.0), (g3, 2.0, 0.0), (g4, 0.5, 0.0)] {
            store.mark_component(g, NativeComponentKind::Transform);
            store.set_position(g, x, 0.0, z);
            store.add_tag(g, "Tree");
        }
        store.add_tag(g3, "burnt");
        store.set_in_limbo(g4, true);

        let found = store.find_entities(
            0.0,
            0.0,
            5.0,
            &["tree".to_string()],
            &["BURNT".to_string()],
            &[],
        );
        // g4 is in limbo, g3 has cant-tag "burnt", g2 (dist 1) before g1 (dist 3).
        assert_eq!(found, vec![g2, g1]);

        // Removing a tag updates the bloom filter cleanly.
        store.remove_tag(g2, "tree");
        let found2 = store.find_entities(0.0, 0.0, 5.0, &["tree".to_string()], &[], &[]);
        assert_eq!(found2, vec![g3, g1]);
    }

    #[test]
    fn anim_advancement_emits_animover_and_animqueueover_for_non_looping_queue() {
        let mut store = EntityStore::new();
        let g = store.create_entity().unwrap();
        let mut anim = AnimStateData::default();
        anim.current_anim = "chop_pre".to_string();
        anim.looping = false;
        anim.done = false;
        anim.duration_sec = 0.2;
        anim.queue.push_back(("chop_loop".to_string(), false));
        store.get_mut(g).unwrap().anim = Some(anim);
        store.set_anim_active(g, true);

        assert!(store.advance_animations(0.1, false).is_empty());
        let ev1 = store.advance_animations(0.15, false);
        assert_eq!(ev1, vec![(g, "animover")]);
        assert_eq!(store.get(g).unwrap().anim.as_ref().unwrap().current_anim, "chop_loop");

        let ev2 = store.advance_animations(0.25, false);
        assert_eq!(ev2, vec![(g, "animover"), (g, "animqueueover")]);
        assert!(store.get(g).unwrap().anim.as_ref().unwrap().done);
    }

    #[test]
    fn dynamic_light_sampling_combines_ambient_and_enabled_lights() {
        let mut store = EntityStore::new();
        store.ambient_light = [0.05, 0.05, 0.05];
        let torch = store.create_entity().unwrap();
        store.mark_component(torch, NativeComponentKind::Transform);
        store.set_position(torch, 10.0, 0.0, 10.0);
        let mut light = LightData::default();
        light.enabled = true;
        light.radius = 6.0;
        light.intensity = 0.9;
        light.falloff = 0.5;
        store.get_mut(torch).unwrap().light = Some(light);
        store.set_light_active(torch, true);

        let near = store.get_light_at_point(10.0, 10.0);
        let far = store.get_light_at_point(30.0, 30.0);
        assert!(near > 0.85, "expected bright near torch, got {near}");
        assert!((far - 0.05).abs() < 0.01, "expected ambient far away, got {far}");
    }

    #[test]
    fn unparent_and_retire_parent_restore_local_spatial_coords() {
        let mut store = EntityStore::new();
        let parent = store.create_entity().unwrap();
        let child = store.create_entity().unwrap();
        store.mark_component(parent, NativeComponentKind::Transform);
        store.mark_component(child, NativeComponentKind::Transform);
        store.set_position(parent, 50.0, 0.0, 50.0);
        store.set_position(child, 2.0, 0.0, 3.0);
        assert!(store.set_parent(child, Some(parent)));

        // While parented, spatial query sees child at world (52, 53).
        assert_eq!(store.find_entities(52.0, 53.0, 0.5, &[], &[], &[]), vec![child]);
        assert!(store.find_entities(2.0, 3.0, 0.5, &[], &[], &[]).is_empty());

        // Detaching restores local coordinates (2, 3) immediately.
        assert!(store.set_parent(child, None));
        assert!(store.find_entities(52.0, 53.0, 0.5, &[], &[], &[]).is_empty());
        assert_eq!(store.find_entities(2.0, 3.0, 0.5, &[], &[], &[]), vec![child]);

        // Re-parent and retire parent: orphaned child restores local (2, 3).
        assert!(store.set_parent(child, Some(parent)));
        assert_eq!(store.find_entities(52.0, 53.0, 0.5, &[], &[], &[]), vec![child]);
        assert!(store.retire(parent));
        assert_eq!(store.get(child).unwrap().parent, None);
        assert!(store.find_entities(52.0, 53.0, 0.5, &[], &[], &[]).is_empty());
        assert_eq!(store.find_entities(2.0, 3.0, 0.5, &[], &[], &[]), vec![child]);
    }

    #[test]
    fn step_physics_on_parented_entity_uses_local_pos_without_compounding_offset() {
        let mut store = EntityStore::new();
        let parent = store.create_entity().unwrap();
        let child = store.create_entity().unwrap();
        store.mark_component(parent, NativeComponentKind::Transform);
        store.mark_component(child, NativeComponentKind::Transform);
        store.set_position(parent, 10.0, 0.0, 20.0);
        store.set_position(child, 1.0, 0.0, 2.0);
        assert!(store.set_parent(child, Some(parent)));
        let mut phys = PhysicsData::default();
        phys.motor_vel = [2.0, 0.0, 0.0];
        store.get_mut(child).unwrap().physics = Some(phys);
        store.set_physics_active(child, true);

        // Sync world coords into xs/ys/zs first (simulates intervening FindEntities).
        store.sync_spatial_grid();
        store.step_physics(0.5, None);
        store.sync_spatial_grid();
        store.step_physics(0.5, None);

        // After 1.0s at vx=2, local should be (3, 0, 2) and world (13, 0, 22), NOT compounded.
        let local = store.get(child).unwrap().transform.as_ref().unwrap().pos;
        let world = store.get_world_position(child);
        assert!((local[0] - 3.0).abs() < 1e-4 && (local[2] - 2.0).abs() < 1e-4);
        assert!((world[0] - 13.0).abs() < 1e-4 && (world[2] - 22.0).abs() < 1e-4);

        // World-space passability guard checks (parent + local + delta), not local coords alone.
        let mut tiles = vec![opendst_world::worldsim::world_tiles::GRASS; 16 * 16];
        // Map is 16x16 with scale 4 -> world span [-32, 32]. Make tile at world (14, 22) impassable.
        let map_probe = ServerMap::from_raw(16, 16, tiles.clone());
        let (tx, ty) = map_probe.world_to_tile(14.0, 22.0).unwrap();
        tiles[(ty * 16 + tx) as usize] = opendst_world::worldsim::world_tiles::INVALID;
        let map = ServerMap::from_raw(16, 16, tiles);
        if let Some(p) = store.get_mut(child).unwrap().physics.as_mut() {
            p.collides = true;
            p.collision_mask = 1;
        }
        store.step_physics(0.5, Some(&map));
        let blocked_local = store.get(child).unwrap().transform.as_ref().unwrap().pos;
        assert!((blocked_local[0] - 3.0).abs() < 1e-4);
    }

    #[test]
    fn set_parent_rejects_invalid_and_multi_hop_cycles_without_detaching_old_parent() {
        let mut store = EntityStore::new();
        let a = store.create_entity().unwrap();
        let b = store.create_entity().unwrap();
        let c = store.create_entity().unwrap();
        let old_p = store.create_entity().unwrap();

        assert!(store.set_parent(a, Some(old_p)));
        assert!(store.set_parent(b, Some(a)));
        assert!(store.set_parent(c, Some(b)));

        // Multi-hop cycle (a -> c where c -> b -> a) must fail and preserve old_p.
        assert!(!store.set_parent(a, Some(c)));
        assert_eq!(store.get(a).unwrap().parent, Some(old_p));
        assert!(store.get(old_p).unwrap().children.contains(&a));
        assert!(!store.get(c).unwrap().children.contains(&a));

        // Invalid non-existent parent must also fail and preserve old_p.
        assert!(!store.set_parent(a, Some(999_999)));
        assert_eq!(store.get(a).unwrap().parent, Some(old_p));
        assert!(store.get(old_p).unwrap().children.contains(&a));
    }

    #[test]
    fn get_light_at_point_handles_non_finite_ambient_safely() {
        let mut store = EntityStore::new();
        assert!(!store.set_ambient_colour(f32::NAN, 1.0, 1.0));
        assert!(!store.set_ambient_colour(f32::INFINITY, 0.0, 0.0));
        assert!(store.set_ambient_colour(0.2, 0.2, 0.2));
        // Even if ambient_light is directly corrupted, get_light_at_point stays finite.
        store.ambient_light = [f32::NAN, 0.5, 0.5];
        assert_eq!(store.get_light_at_point(0.0, 0.0), 0.0);
        let torch = store.create_entity().unwrap();
        store.mark_component(torch, NativeComponentKind::Transform);
        store.set_position(torch, 0.0, 0.0, 0.0);
        let mut l = LightData::default();
        l.enabled = true;
        l.radius = 4.0;
        l.intensity = f32::NAN;
        store.get_mut(torch).unwrap().light = Some(l);
        store.set_light_active(torch, true);
        assert_eq!(store.get_light_at_point(0.0, 0.0), 0.0);
    }

    #[test]
    fn find_entities_3d_filters_y_distance_and_inlimbo_tag() {
        let mut store = EntityStore::new();
        let ground = store.create_entity().unwrap();
        let flying = store.create_entity().unwrap();
        let limbo = store.create_entity().unwrap();
        for g in [ground, flying, limbo] {
            store.mark_component(g, NativeComponentKind::Transform);
        }
        store.set_position(ground, 1.0, 0.0, 1.0);
        store.set_position(flying, 1.0, 30.0, 1.0);
        store.set_position(limbo, 1.0, 0.0, 1.0);
        store.add_tag(limbo, "INLIMBO");

        let hits_3d = store.find_entities_3d(0.0, 0.0, 0.0, 10.0, &[], &[], &[]);
        assert_eq!(hits_3d, vec![ground]);
        // Non-finite cy returns empty safely.
        assert!(store
            .find_entities_3d(0.0, f32::NAN, 0.0, 10.0, &[], &[], &[])
            .is_empty());
        // Explicit INLIMBO must-tag still locates limbo entities if requested.
        let limbo_hits =
            store.find_entities_3d(0.0, 0.0, 0.0, 10.0, &["INLIMBO".to_string()], &[], &[]);
        assert_eq!(limbo_hits, vec![limbo]);
    }
}
