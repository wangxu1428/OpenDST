//! Compact structure-of-arrays storage and prefab defaults for the native sim.

use crate::spatial::FlatSpatialGrid;
use crate::tuning::OfficialTuning;
use opendst_formats::save::WorldMapData;
use std::cell::RefCell;
use rustc_hash::FxHashMap;

thread_local! {
    static LIGHT_QUERY_SLOTS: RefCell<Vec<u32>> = RefCell::new(Vec::with_capacity(16));
}

// Component masks. Keep these stable: the systems module uses them as a cheap
// presence test and snapshots/mod bridges may persist the mask values.
pub const COMP_TRANSFORM: u32 = 1 << 0;
pub const COMP_VELOCITY: u32 = 1 << 1;
pub const COMP_COLLIDER: u32 = 1 << 2;
pub const COMP_STATEGRAPH: u32 = 1 << 3;
pub const COMP_HEALTH: u32 = 1 << 4;
pub const COMP_HUNGER: u32 = 1 << 5;
pub const COMP_SANITY: u32 = 1 << 6;
pub const COMP_TEMPERATURE: u32 = 1 << 7;
pub const COMP_PERISHABLE: u32 = 1 << 8;
pub const COMP_GROWABLE: u32 = 1 << 9;
pub const COMP_PICKABLE: u32 = 1 << 10;
pub const COMP_WORKABLE: u32 = 1 << 11;
pub const COMP_FUELED: u32 = 1 << 12;
pub const COMP_LIGHT: u32 = 1 << 13;
pub const COMP_BURNABLE: u32 = 1 << 14;
pub const COMP_COMBAT: u32 = 1 << 15;
pub const COMP_BRAIN: u32 = 1 << 16;
pub const COMP_LOOT: u32 = 1 << 17;
pub const COMP_INVENTORY_ITEM: u32 = 1 << 18;

// Semantic tag bits are fixed rather than interned so bit tests remain cheap
// and consistent between ECS, spatial queries, and hook consumers.
pub const TAG_PLAYER: u64 = 1 << 0;
pub const TAG_COMBAT: u64 = 1 << 1;
pub const TAG_HOSTILE: u64 = 1 << 2;
pub const TAG_CHARACTER: u64 = 1 << 3;
pub const TAG_MONSTER: u64 = 1 << 4;
pub const TAG_ANIMAL: u64 = 1 << 5;
pub const TAG_TREE: u64 = 1 << 6;
pub const TAG_BOULDER: u64 = 1 << 7;
pub const TAG_PICKABLE: u64 = 1 << 8;
pub const TAG_STRUCTURE: u64 = 1 << 9;
pub const TAG_LIGHTSOURCE: u64 = 1 << 10;
pub const TAG_ITEM: u64 = 1 << 11;
pub const TAG_EDIBLE: u64 = 1 << 12;
pub const TAG_FUEL: u64 = 1 << 13;
pub const TAG_FLAMMABLE: u64 = 1 << 14;
pub const TAG_BOSS: u64 = 1 << 15;
pub const TAG_INLIMBO: u64 = 1 << 16;
pub const TAG_DEAD: u64 = 1 << 17;
pub const TAG_MOD_CUSTOM: u64 = 1 << 18;
pub const TAG_COOKPOT: u64 = 1 << 19;
pub const TAG_SCIENCE: u64 = 1 << 20;
pub const TAG_SOLID: u64 = 1 << 21;

pub const HOOK_ON_SPAWN: u64 = 1 << 0;
pub const HOOK_ON_ATTACK: u64 = 1 << 1;
pub const HOOK_ON_HIT: u64 = 1 << 2;
pub const HOOK_ON_DEATH: u64 = 1 << 3;
pub const HOOK_ON_EAT: u64 = 1 << 4;
pub const HOOK_ON_WORKED: u64 = 1 << 5;
pub const HOOK_ON_PICKED: u64 = 1 << 6;
pub const HOOK_ON_BUILT: u64 = 1 << 7;
pub const HOOK_ON_EQUIP: u64 = 1 << 8;
pub const HOOK_ON_PERISH: u64 = 1 << 9;
pub const HOOK_ON_STATE_CHANGE: u64 = 1 << 10;

/// Compact registry key. `0` is reserved for the fallback `unknown` prefab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize)]
pub struct PrefabId(pub u16);

/// Name-to-ID table. Each distinct prefab name is stored once, not per entity.
#[derive(Debug, Clone)]
pub struct PrefabRegistry {
    names: Vec<String>,
    by_name: FxHashMap<String, PrefabId>,
}

impl Default for PrefabRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl PrefabRegistry {
    pub fn new() -> Self {
        let mut registry = Self { names: Vec::new(), by_name: FxHashMap::default() };
        registry.intern("unknown");
        for name in [
            "wilson", "evergreen", "evergreen_sparse", "deciduoustree", "twiggytree",
            "rock1", "rock2", "grass", "sapling", "berrybush", "spider", "hound",
            "pigman", "beefalo", "rabbit", "tentacle", "deerclops", "dragonfly",
            "campfire", "firepit", "cookpot", "researchlab", "researchlab2", "pighouse",
            "spiderden", "multiplayer_portal", "log", "twigs", "cutgrass", "flint",
            "rocks", "goldnugget", "berries", "monstermeat", "meat", "cookedmeat",
            "meatballs", "monsterlasagna", "pierogi", "meaty_stew", "wetgoop", "spoiled_food",
            "ash", "charcoal", "rope", "boards", "cutstone", "axe", "pickaxe", "torch",
            "spear", "logsuit", "footballhat",
        ] {
            registry.intern(name);
        }
        registry
    }

    /// Interns an ASCII case-insensitive prefab name. On ID exhaustion it
    /// returns the stable `unknown` ID instead of truncating or aliasing IDs.
    pub fn intern(&mut self, name: &str) -> PrefabId {
        let trimmed = name.trim();
        if let Some(id) = self.by_name.get(trimmed) {
            return *id;
        }
        let normalized = trimmed.to_ascii_lowercase();
        if let Some(id) = self.by_name.get(&normalized) {
            return *id;
        }
        if self.names.len() > u16::MAX as usize {
            return PrefabId(0);
        }
        let id = PrefabId(self.names.len() as u16);
        self.names.push(normalized.clone());
        self.by_name.insert(normalized, id);
        id
    }

    pub fn get(&self, name: &str) -> Option<PrefabId> {
        let trimmed = name.trim();
        self.by_name
            .get(trimmed)
            .copied()
            .or_else(|| self.by_name.get(&trimmed.to_ascii_lowercase()).copied())
    }

    pub fn name(&self, id: PrefabId) -> &str {
        self.names.get(id.0 as usize).map(String::as_str).unwrap_or("unknown")
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum SgState {
    #[default]
    Idle,
    RunStart,
    Run,
    RunStop,
    Attack,
    Chop,
    Mine,
    Pick,
    Hit,
    Death,
    Stunned,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum WorkAction {
    #[default]
    None,
    Chop,
    Mine,
    Hammer,
    Dig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum BrainKind {
    #[default]
    None,
    Player,
    Rabbit,
    Spider,
    Hound,
    Pigman,
    Beefalo,
    Tentacle,
    Deerclops,
    Dragonfly,
}

/// Sparse notification emitted only for event bits an entity has subscribed to.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ModHookEvent {
    pub entity_id: u32,
    pub slot: u32,
    pub hook_bit: u64,
    pub other_id: u32,
    pub value: f32,
}

/// Native simulation entity storage. Every entity attribute is a dense column;
/// slots remain stable and dead slots are recycled through `free_slots`.
pub struct EcsWorld {
    pub ids: Vec<u32>,
    pub alive: Vec<u8>,
    pub comp_mask: Vec<u32>,
    pub tag_masks: Vec<u64>,
    pub lua_hook_mask: Vec<u64>,
    pub prefab_id: Vec<u16>,
    pub pos_x: Vec<f32>,
    pub pos_y: Vec<f32>,
    pub pos_z: Vec<f32>,
    pub vel_x: Vec<f32>,
    pub vel_z: Vec<f32>,
    pub facing_rad: Vec<f32>,
    pub collider_radius: Vec<f32>,
    pub sg_state: Vec<SgState>,
    pub sg_timer: Vec<f32>,
    pub hp: Vec<f32>,
    pub max_hp: Vec<f32>,
    pub hunger: Vec<f32>,
    pub max_hunger: Vec<f32>,
    pub sanity: Vec<f32>,
    pub max_sanity: Vec<f32>,
    pub temp: Vec<f32>,
    pub moisture: Vec<f32>,
    pub darkness_timer: Vec<f32>,
    pub perish_rem: Vec<f32>,
    pub perish_max: Vec<f32>,
    pub grow_stage: Vec<u8>,
    pub grow_timer: Vec<f32>,
    pub work_action: Vec<WorkAction>,
    pub work_left: Vec<f32>,
    pub fuel_rem: Vec<f32>,
    pub fuel_max: Vec<f32>,
    pub light_radius: Vec<f32>,
    pub burn_timer: Vec<f32>,
    pub atk_damage: Vec<f32>,
    pub atk_range: Vec<f32>,
    pub atk_period: Vec<f32>,
    pub atk_cd: Vec<f32>,
    pub run_speed: Vec<f32>,
    pub armor_absorb: Vec<f32>,
    pub target_slot: Vec<u32>,
    pub brain_kind: Vec<BrainKind>,
    pub home_x: Vec<f32>,
    pub home_z: Vec<f32>,
    pub stack_count: Vec<u16>,

    pub slots_cache: Vec<u32>,
    pub free_slots: Vec<u32>,
    pub id_to_slot: FxHashMap<u32, u32>,
    pub prefabs: PrefabRegistry,
    pub grid: FlatSpatialGrid,
    pub tuning: OfficialTuning,

    pub tick: u64,
    pub sim_time: f64,
    pub ambient_temp: f32,
    pub is_night: bool,
    pub is_raining: bool,
    pub world_half_bound: f32,
    pub next_id: u32,
    pub pending_hook_events: Vec<ModHookEvent>,
    pub seed: u64,

    pub map_width: u32,
    pub map_height: u32,
    pub map_tile_scale: f32,
    pub map_tiles: Vec<u16>,
    pub tile_id_to_name: FxHashMap<u16, String>,
    pub world_name: String,

    pub(crate) scratch_lights: Vec<(f32, f32, f32)>,
    pub(crate) scratch_nearby: Vec<u32>,
    pub(crate) scratch_actions: Vec<crate::systems::ActionDelta>,
}

impl EcsWorld {
    pub fn new(tuning: OfficialTuning) -> Self {
        Self::with_capacity(tuning, 0)
    }

    pub fn with_capacity(tuning: OfficialTuning, cap: usize) -> Self {
        Self {
            ids: Vec::with_capacity(cap), alive: Vec::with_capacity(cap),
            comp_mask: Vec::with_capacity(cap), tag_masks: Vec::with_capacity(cap),
            lua_hook_mask: Vec::with_capacity(cap), prefab_id: Vec::with_capacity(cap),
            pos_x: Vec::with_capacity(cap), pos_y: Vec::with_capacity(cap), pos_z: Vec::with_capacity(cap),
            vel_x: Vec::with_capacity(cap), vel_z: Vec::with_capacity(cap),
            facing_rad: Vec::with_capacity(cap), collider_radius: Vec::with_capacity(cap),
            sg_state: Vec::with_capacity(cap), sg_timer: Vec::with_capacity(cap),
            hp: Vec::with_capacity(cap), max_hp: Vec::with_capacity(cap),
            hunger: Vec::with_capacity(cap), max_hunger: Vec::with_capacity(cap),
            sanity: Vec::with_capacity(cap), max_sanity: Vec::with_capacity(cap),
            temp: Vec::with_capacity(cap), moisture: Vec::with_capacity(cap),
            darkness_timer: Vec::with_capacity(cap), perish_rem: Vec::with_capacity(cap),
            perish_max: Vec::with_capacity(cap), grow_stage: Vec::with_capacity(cap),
            grow_timer: Vec::with_capacity(cap), work_action: Vec::with_capacity(cap),
            work_left: Vec::with_capacity(cap), fuel_rem: Vec::with_capacity(cap),
            fuel_max: Vec::with_capacity(cap), light_radius: Vec::with_capacity(cap),
            burn_timer: Vec::with_capacity(cap), atk_damage: Vec::with_capacity(cap),
            atk_range: Vec::with_capacity(cap), atk_period: Vec::with_capacity(cap),
            atk_cd: Vec::with_capacity(cap), run_speed: Vec::with_capacity(cap),
            armor_absorb: Vec::with_capacity(cap), target_slot: Vec::with_capacity(cap),
            brain_kind: Vec::with_capacity(cap), home_x: Vec::with_capacity(cap),
            home_z: Vec::with_capacity(cap), stack_count: Vec::with_capacity(cap),
            slots_cache: Vec::with_capacity(cap), free_slots: Vec::new(),
            id_to_slot: FxHashMap::default(), prefabs: PrefabRegistry::new(),
            grid: FlatSpatialGrid::new(), tuning,
            tick: 0, sim_time: 0.0, ambient_temp: 20.0, is_night: false,
            is_raining: false, world_half_bound: 840.0, next_id: 1,
            pending_hook_events: Vec::new(), seed: 0x9e37_79b9_7f4a_7c15,
            map_width: 0, map_height: 0, map_tile_scale: 4.0, map_tiles: Vec::new(),
            tile_id_to_name: FxHashMap::default(), world_name: "world".into(),
            scratch_lights: Vec::new(),
            scratch_nearby: Vec::new(),
            scratch_actions: Vec::new(),
        }
    }

    pub fn slot_of(&self, id: u32) -> Option<usize> {
        self.id_to_slot
            .get(&id)
            .copied()
            .map(|slot| slot as usize)
            .filter(|&slot| self.alive.get(slot).copied() == Some(1))
    }

    pub fn alive_count(&self) -> usize {
        self.alive.iter().filter(|&&alive| alive != 0).count()
    }

    pub fn prefab_name(&self, slot: usize) -> &str {
        self.prefab_id.get(slot).map(|id| self.prefabs.name(PrefabId(*id))).unwrap_or("unknown")
    }

    /// Adds a minimally initialized entity and returns both its stable entity
    /// ID and its SoA slot. Use `spawn_prefab` for gameplay defaults.
    pub fn spawn_raw(&mut self, prefab: &str, x: f32, z: f32) -> (u32, usize) {
        let prefab_id = self.prefabs.intern(prefab);
        let id = self.allocate_id();
        let slot = if let Some(slot) = self.free_slots.pop() {
            slot as usize
        } else {
            let slot = self.ids.len();
            self.push_empty_slot();
            slot
        };
        self.reset_slot(slot);
        self.ids[slot] = id;
        self.alive[slot] = 1;
        self.comp_mask[slot] = COMP_TRANSFORM | COMP_VELOCITY;
        self.prefab_id[slot] = prefab_id.0;
        self.pos_x[slot] = finite_or_zero(x);
        self.pos_y[slot] = 0.0;
        self.pos_z[slot] = finite_or_zero(z);
        self.home_x[slot] = self.pos_x[slot];
        self.home_z[slot] = self.pos_z[slot];
        self.id_to_slot.insert(id, slot as u32);
        self.grid.mark_static_dirty();
        (id, slot)
    }

    /// Creates an entity with native defaults for common survival prefabs.
    /// Returns the unique entity ID; use `slot_of` to resolve its current slot.
    pub fn spawn_prefab(&mut self, prefab: &str, x: f32, z: f32) -> u32 {
        let (id, slot) = self.spawn_raw(prefab, x, z);
        match prefab.trim() {
            "wilson" => {
                self.tag_masks[slot] = TAG_PLAYER | TAG_COMBAT | TAG_CHARACTER;
                self.comp_mask[slot] |= COMP_COLLIDER | COMP_STATEGRAPH | COMP_HEALTH | COMP_HUNGER | COMP_SANITY | COMP_TEMPERATURE | COMP_COMBAT | COMP_BRAIN;
                self.brain_kind[slot] = BrainKind::Player;
                self.set_health(slot, self.tuning.core.wilson_health as f32);
                self.max_hunger[slot] = self.tuning.core.wilson_hunger as f32; self.hunger[slot] = self.max_hunger[slot];
                self.max_sanity[slot] = self.tuning.core.wilson_sanity as f32; self.sanity[slot] = self.max_sanity[slot];
                self.run_speed[slot] = self.tuning.core.wilson_run_speed as f32;
                self.atk_damage[slot] = 10.0; self.atk_range[slot] = 2.0; self.atk_period[slot] = 1.0;
                self.collider_radius[slot] = 0.35;
            }
            "spider" => self.configure_creature(slot, TAG_MONSTER | TAG_HOSTILE | TAG_CHARACTER | TAG_COMBAT, BrainKind::Spider, self.tuning.core.spider_health, self.tuning.core.spider_damage, self.tuning.core.spider_attack_period, self.tuning.core.spider_run_speed),
            "hound" => self.configure_creature(slot, TAG_MONSTER | TAG_HOSTILE | TAG_CHARACTER | TAG_COMBAT, BrainKind::Hound, self.tuning.core.hound_health, self.tuning.core.hound_damage, self.tuning.core.hound_attack_period, self.tuning.core.hound_run_speed),
            "pigman" => self.configure_creature(slot, TAG_CHARACTER | TAG_COMBAT, BrainKind::Pigman, self.tuning.core.pig_health, self.tuning.core.pig_damage, 3.0, self.tuning.core.pig_run_speed),
            "beefalo" => self.configure_creature(slot, TAG_ANIMAL | TAG_CHARACTER | TAG_COMBAT, BrainKind::Beefalo, self.tuning.core.beefalo_health, self.tuning.core.beefalo_damage, 3.0, self.tuning.core.beefalo_run_speed),
            "rabbit" => self.configure_creature(slot, TAG_ANIMAL, BrainKind::Rabbit, self.tuning.core.rabbit_health, 0.0, 0.0, self.tuning.core.rabbit_run_speed),
            "tentacle" => self.configure_creature(slot, TAG_MONSTER | TAG_HOSTILE | TAG_CHARACTER | TAG_COMBAT, BrainKind::Tentacle, self.tuning.core.tentacle_health, self.tuning.core.tentacle_damage, self.tuning.core.tentacle_attack_period, 0.0),
            "deerclops" => self.configure_creature(slot, TAG_MONSTER | TAG_HOSTILE | TAG_CHARACTER | TAG_COMBAT, BrainKind::Deerclops, self.tuning.core.deerclops_health, self.tuning.core.deerclops_damage, 3.0, self.tuning.core.deerclops_run_speed),
            "dragonfly" => self.configure_creature(slot, TAG_MONSTER | TAG_HOSTILE | TAG_CHARACTER | TAG_COMBAT, BrainKind::Dragonfly, self.tuning.core.dragonfly_health, self.tuning.core.dragonfly_damage, 2.0, self.tuning.core.dragonfly_run_speed),
            "evergreen" | "evergreen_sparse" | "deciduoustree" | "twiggytree" => {
                self.tag_masks[slot] = TAG_TREE | TAG_FLAMMABLE;
                self.comp_mask[slot] |= COMP_COLLIDER | COMP_WORKABLE | COMP_GROWABLE | COMP_BURNABLE;
                self.work_action[slot] = WorkAction::Chop;
                self.work_left[slot] = (if prefab.trim() == "evergreen_sparse" {
                    self.tuning.core.evergreen_chops_small
                } else {
                    self.tuning.core.evergreen_chops_tall
                }) as f32;
                self.grow_timer[slot] = 600.0;
                self.collider_radius[slot] = 0.7;
            }
            "rock1" | "rock2" => {
                self.tag_masks[slot] = TAG_BOULDER;
                self.comp_mask[slot] |= COMP_COLLIDER | COMP_WORKABLE | COMP_LOOT;
                self.work_action[slot] = WorkAction::Mine;
                self.work_left[slot] = self.tuning.core.rock_mine_work as f32;
                self.collider_radius[slot] = 0.65;
            }
            "grass" | "sapling" | "berrybush" => {
                self.tag_masks[slot] = TAG_PICKABLE | TAG_FLAMMABLE;
                self.comp_mask[slot] |= COMP_COLLIDER | COMP_PICKABLE | COMP_GROWABLE | COMP_WORKABLE | COMP_BURNABLE;
                self.work_action[slot] = WorkAction::Dig;
                self.work_left[slot] = 1.0;
                self.grow_timer[slot] = 600.0;
                self.collider_radius[slot] = 0.3;
            }
            "campfire" | "firepit" => {
                self.tag_masks[slot] = TAG_STRUCTURE | TAG_LIGHTSOURCE;
                self.comp_mask[slot] |= COMP_COLLIDER | COMP_WORKABLE | COMP_FUELED | COMP_LIGHT;
                self.work_action[slot] = WorkAction::Hammer;
                self.work_left[slot] = 4.0;
                self.fuel_max[slot] = (if prefab.trim() == "campfire" { self.tuning.core.campfire_fuel_max } else { self.tuning.core.firepit_fuel_max }) as f32;
                self.fuel_rem[slot] = self.fuel_max[slot];
                self.light_radius[slot] = if prefab.trim() == "campfire" { 9.0 } else { 12.0 };
                self.burn_timer[slot] = 0.0;
                self.collider_radius[slot] = 0.6;
            }
            "torch" => {
                self.tag_masks[slot] = TAG_ITEM | TAG_LIGHTSOURCE;
                self.comp_mask[slot] |= COMP_INVENTORY_ITEM | COMP_FUELED | COMP_LIGHT;
                self.fuel_max[slot] = self.tuning.core.torch_fuel_max as f32; self.fuel_rem[slot] = self.fuel_max[slot];
                self.light_radius[slot] = 8.0; self.stack_count[slot] = 1;
            }
            "cookpot" | "researchlab" | "researchlab2" | "pighouse" | "spiderden" | "multiplayer_portal" => {
                self.tag_masks[slot] = TAG_STRUCTURE;
                if prefab.trim() == "cookpot" { self.tag_masks[slot] |= TAG_COOKPOT; }
                if prefab.trim() == "researchlab" || prefab.trim() == "researchlab2" { self.tag_masks[slot] |= TAG_SCIENCE; }
                self.comp_mask[slot] |= COMP_COLLIDER | COMP_WORKABLE | COMP_HEALTH;
                self.hp[slot] = 250.0; self.max_hp[slot] = 250.0;
                self.work_action[slot] = WorkAction::Hammer; self.work_left[slot] = 4.0;
                self.collider_radius[slot] = 0.8;
            }
            "berries" | "monstermeat" | "meat" | "cookedmeat" | "meatballs" | "monsterlasagna" | "pierogi" | "meaty_stew" | "wetgoop" => {
                self.tag_masks[slot] = TAG_ITEM | TAG_EDIBLE;
                self.comp_mask[slot] |= COMP_INVENTORY_ITEM | COMP_PERISHABLE;
                self.stack_count[slot] = 1;
                self.perish_max[slot] = (self.tuning.core.perish_med * self.tuning.core.total_day_time).max(1.0) as f32;
                self.perish_rem[slot] = self.perish_max[slot];
            }
            "spoiled_food" => {
                self.tag_masks[slot] = TAG_ITEM | TAG_EDIBLE;
                self.comp_mask[slot] |= COMP_INVENTORY_ITEM;
                self.stack_count[slot] = 1;
            }
            "log" | "twigs" | "cutgrass" | "flint" | "rocks" | "goldnugget" | "ash" | "charcoal" | "rope" | "boards" | "cutstone" => {
                self.tag_masks[slot] = TAG_ITEM;
                self.comp_mask[slot] |= COMP_INVENTORY_ITEM;
                self.stack_count[slot] = 1;
            }
            "axe" | "pickaxe" | "spear" | "logsuit" | "footballhat" => {
                self.tag_masks[slot] = TAG_ITEM;
                self.comp_mask[slot] |= COMP_INVENTORY_ITEM;
                self.stack_count[slot] = 1;
                match prefab.trim() {
                    "axe" => { self.comp_mask[slot] |= COMP_WORKABLE; self.work_action[slot] = WorkAction::Chop; self.atk_damage[slot] = 27.2; }
                    "pickaxe" => { self.comp_mask[slot] |= COMP_WORKABLE; self.work_action[slot] = WorkAction::Mine; self.atk_damage[slot] = 17.0; }
                    "spear" => { self.comp_mask[slot] |= COMP_COMBAT; self.atk_damage[slot] = 34.0; }
                    "logsuit" => self.armor_absorb[slot] = 0.8,
                    "footballhat" => self.armor_absorb[slot] = 0.8,
                    _ => {}
                }
            }
            _ => {
                self.tag_masks[slot] = TAG_ITEM;
                self.comp_mask[slot] |= COMP_INVENTORY_ITEM;
                self.stack_count[slot] = 1;
            }
        }
        if self.comp_mask[slot] & COMP_COLLIDER != 0 {
            self.tag_masks[slot] |= TAG_SOLID;
        }
        id
    }

    fn configure_creature(&mut self, slot: usize, tags: u64, brain: BrainKind, health: f64, damage: f64, period: f64, speed: f64) {
        self.tag_masks[slot] = tags;
        self.comp_mask[slot] |= COMP_COLLIDER | COMP_STATEGRAPH | COMP_HEALTH | COMP_COMBAT | COMP_BRAIN;
        self.set_health(slot, health as f32);
        self.brain_kind[slot] = brain;
        self.atk_damage[slot] = damage as f32;
        self.atk_range[slot] = if brain == BrainKind::Tentacle { 3.0 } else { 1.5 };
        self.atk_period[slot] = period as f32;
        self.run_speed[slot] = speed as f32;
        self.collider_radius[slot] = if brain == BrainKind::Beefalo { 0.8 } else { 0.35 };
        self.work_action[slot] = WorkAction::None;
    }

    fn set_health(&mut self, slot: usize, health: f32) {
        let health = if health.is_finite() { health.max(0.0) } else { 0.0 };
        self.hp[slot] = health;
        self.max_hp[slot] = health;
    }

    fn allocate_id(&mut self) -> u32 {
        loop {
            let candidate = self.next_id.max(1);
            self.next_id = candidate.wrapping_add(1).max(1);
            if !self.id_to_slot.contains_key(&candidate) {
                return candidate;
            }
        }
    }

    fn push_empty_slot(&mut self) {
        self.ids.push(0); self.alive.push(0); self.comp_mask.push(0); self.tag_masks.push(0);
        self.lua_hook_mask.push(0); self.prefab_id.push(0); self.pos_x.push(0.0); self.pos_y.push(0.0); self.pos_z.push(0.0);
        self.vel_x.push(0.0); self.vel_z.push(0.0); self.facing_rad.push(0.0); self.collider_radius.push(0.0);
        self.sg_state.push(SgState::Idle); self.sg_timer.push(0.0); self.hp.push(0.0); self.max_hp.push(0.0);
        self.hunger.push(0.0); self.max_hunger.push(0.0); self.sanity.push(0.0); self.max_sanity.push(0.0);
        self.temp.push(20.0); self.moisture.push(0.0); self.darkness_timer.push(0.0); self.perish_rem.push(0.0);
        self.perish_max.push(0.0); self.grow_stage.push(0); self.grow_timer.push(0.0); self.work_action.push(WorkAction::None);
        self.work_left.push(0.0); self.fuel_rem.push(0.0); self.fuel_max.push(0.0); self.light_radius.push(0.0);
        self.burn_timer.push(0.0); self.atk_damage.push(0.0); self.atk_range.push(0.0); self.atk_period.push(0.0);
        self.atk_cd.push(0.0); self.run_speed.push(0.0); self.armor_absorb.push(0.0); self.target_slot.push(u32::MAX);
        self.brain_kind.push(BrainKind::None); self.home_x.push(0.0); self.home_z.push(0.0); self.stack_count.push(0);
    }

    fn reset_slot(&mut self, i: usize) {
        self.ids[i] = 0; self.alive[i] = 0; self.comp_mask[i] = 0; self.tag_masks[i] = 0;
        self.lua_hook_mask[i] = 0; self.prefab_id[i] = 0; self.pos_x[i] = 0.0; self.pos_y[i] = 0.0; self.pos_z[i] = 0.0;
        self.vel_x[i] = 0.0; self.vel_z[i] = 0.0; self.facing_rad[i] = 0.0; self.collider_radius[i] = 0.0;
        self.sg_state[i] = SgState::Idle; self.sg_timer[i] = 0.0; self.hp[i] = 0.0; self.max_hp[i] = 0.0;
        self.hunger[i] = 0.0; self.max_hunger[i] = 0.0; self.sanity[i] = 0.0; self.max_sanity[i] = 0.0;
        self.temp[i] = self.ambient_temp; self.moisture[i] = 0.0; self.darkness_timer[i] = 0.0;
        self.perish_rem[i] = 0.0; self.perish_max[i] = 0.0; self.grow_stage[i] = 0; self.grow_timer[i] = 0.0;
        self.work_action[i] = WorkAction::None; self.work_left[i] = 0.0; self.fuel_rem[i] = 0.0; self.fuel_max[i] = 0.0;
        self.light_radius[i] = 0.0; self.burn_timer[i] = 0.0; self.atk_damage[i] = 0.0; self.atk_range[i] = 0.0;
        self.atk_period[i] = 0.0; self.atk_cd[i] = 0.0; self.run_speed[i] = 0.0; self.armor_absorb[i] = 0.0;
        self.target_slot[i] = u32::MAX; self.brain_kind[i] = BrainKind::None; self.home_x[i] = 0.0;
        self.home_z[i] = 0.0; self.stack_count[i] = 0;
    }

    pub fn despawn_slot(&mut self, slot: usize) -> bool {
        if self.alive.get(slot).copied() != Some(1) { return false; }
        let id = self.ids[slot];
        self.alive[slot] = 0;
        self.tag_masks[slot] |= TAG_DEAD;
        self.id_to_slot.remove(&id);
        self.free_slots.push(slot as u32);
        self.slots_cache.retain(|cached| *cached as usize != slot);
        self.grid.mark_static_dirty();
        true
    }

    pub fn despawn_id(&mut self, id: u32) -> bool {
        self.slot_of(id).map(|slot| self.despawn_slot(slot)).unwrap_or(false)
    }

    pub fn emit_hook(&mut self, slot: usize, hook_bit: u64, other_id: u32, value: f32) {
        if hook_bit == 0 || self.alive.get(slot).copied() != Some(1) || self.lua_hook_mask[slot] & hook_bit == 0 {
            return;
        }
        self.pending_hook_events.push(ModHookEvent {
            entity_id: self.ids[slot], slot: slot as u32, hook_bit, other_id,
            value: if value.is_finite() { value } else { 0.0 },
        });
    }

    pub fn drain_hook_events(&mut self) -> Vec<ModHookEvent> {
        std::mem::take(&mut self.pending_hook_events)
    }

    pub fn loot_table_for(prefab: &str) -> &'static [(&'static str, u16)] {
        match prefab {
            "spider" => &[("monstermeat", 1), ("silk", 1), ("spidergland", 1)],
            "hound" => &[("monstermeat", 1), ("houndstooth", 1)],
            "pigman" => &[("meat", 1), ("pigskin", 1)],
            "beefalo" => &[("meat", 4), ("beefalowool", 3)],
            "rabbit" => &[("meat", 1)],
            "tentacle" => &[("tentaclespots", 1), ("tentaclespike", 1), ("monstermeat", 1)],
            "deerclops" => &[("eyeball", 1), ("meat", 8)],
            "dragonfly" => &[("dragon_scales", 1), ("meat", 8), ("goldnugget", 8)],
            "evergreen" | "evergreen_sparse" | "deciduoustree" | "twiggytree" => &[("log", 1), ("pinecone", 1)],
            "rock1" | "rock2" => &[("rocks", 2), ("flint", 1), ("goldnugget", 1)],
            "grass" => &[("cutgrass", 1)],
            "sapling" => &[("twigs", 1)],
            "berrybush" => &[("berries", 1)],
            _ => &[],
        }
    }

    /// Approximate local light as summed linear falloff from grid-indexed live sources.
    pub fn light_intensity_at(&self, x: f32, z: f32) -> f32 {
        if !x.is_finite() || !z.is_finite() { return 0.0; }
        let mut intensity = 0.0f32;
        LIGHT_QUERY_SLOTS.with(|out| {
            let mut slots = out.borrow_mut();
            self.grid.query_radius(x, z, 18.0, TAG_LIGHTSOURCE, TAG_INLIMBO, &mut slots);
            for &slot in slots.iter() {
                let i = slot as usize;
                if i >= self.ids.len() || self.alive[i] == 0 || self.comp_mask[i] & COMP_LIGHT == 0 { continue; }
                let radius = self.light_radius[i];
                if !radius.is_finite() || radius <= 0.0 { continue; }
                let distance = (self.pos_x[i] - x).hypot(self.pos_z[i] - z);
                if distance < radius {
                    intensity += (1.0 - distance / radius).clamp(0.0, 1.0);
                }
            }
        });
        intensity.clamp(0.0, 1.0)
    }

    /// Imports terrain metadata and every serialized entity record. The map's
    /// entity `y` coordinate is preserved even though the flat grid is x/z-only.
    pub fn from_world_map(map: &WorldMapData, tuning: OfficialTuning) -> Self {
        let mut world = Self::with_capacity(tuning, map.entities.len());
        world.map_width = map.width;
        world.map_height = map.height;
        world.map_tile_scale = map.tile_scale;
        world.map_tiles.clone_from(&map.tiles);
        world.tile_id_to_name.extend(map.tile_id_to_name.iter().map(|(&id, name)| (id, name.clone())));
        world.world_name.clone_from(&map.world_name);
        if let Some(seed) = map.seed { world.seed = seed; }
        if map.width != 0 && map.height != 0 && map.tile_scale.is_finite() && map.tile_scale > 0.0 {
            world.world_half_bound = (((map.width.max(map.height) as f32 - 1.0) * 0.5) * map.tile_scale).max(0.0);
        }
        for entity in &map.entities {
            let id = world.spawn_prefab(&entity.prefab, entity.x, entity.z);
            if let Some(slot) = world.slot_of(id) { world.pos_y[slot] = finite_or_zero(entity.y); }
        }
        world.rebuild_grid();
        world
    }

    pub fn rebuild_grid(&mut self) {
        self.grid.mark_static_dirty();
        let brains = &self.brain_kind;
        let vx = &self.vel_x;
        let vz = &self.vel_z;
        self.grid.rebuild_split(
            &self.pos_x,
            &self.pos_z,
            &self.tag_masks,
            &self.alive,
            |i| brains[i] != BrainKind::None || vx[i] != 0.0 || vz[i] != 0.0,
        );
    }
}

fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}
