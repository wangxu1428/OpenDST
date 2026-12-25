//! Contiguous SoA world state with generational entity IDs.

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::components::NativeComponentMask;
use crate::map_grid::ServerMap;
use crate::netvars::NetVarStore;
use crate::spatial::FlatSpatialGrid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct WorldId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ShardKind {
    Master,
    Caves,
}

/// Generational entity handle. Stale handles fail generation checks after slot reuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EntityId {
    index: u32,
    generation: u32,
}

impl EntityId {
    pub const fn new(index: u32, generation: u32) -> Self {
        Self { index, generation }
    }

    pub const fn index(self) -> u32 {
        self.index
    }

    pub const fn generation(self) -> u32 {
        self.generation
    }

    pub const fn to_raw(self) -> u64 {
        ((self.generation as u64) << 32) | (self.index as u64)
    }

    pub const fn from_raw(raw: u64) -> Self {
        Self {
            index: (raw & 0xFFFF_FFFF) as u32,
            generation: (raw >> 32) as u32,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldConfig {
    pub shard_kind: ShardKind,
    pub name: String,
    pub seed: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WorldTime {
    pub tick: u64,
    pub sim_time_sec: f64,
    pub dt: f32,
}

impl WorldTime {
    pub const fn new(dt: f32) -> Self {
        Self {
            tick: 0,
            sim_time_sec: 0.0,
            dt,
        }
    }

    pub fn advance(&mut self, dt: f32) {
        self.tick = self.tick.saturating_add(1);
        self.dt = dt;
        self.sim_time_sec += dt as f64;
    }
}

impl Default for WorldTime {
    fn default() -> Self {
        Self::new(1.0 / 30.0)
    }
}

#[derive(Debug, Default, Clone)]
pub struct PrefabInterner {
    names: Vec<String>,
    ids: FxHashMap<String, u32>,
}

impl PrefabInterner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn intern(&mut self, name: &str) -> u32 {
        if let Some(&id) = self.ids.get(name) {
            return id;
        }
        let id = u32::try_from(self.names.len()).expect("prefab interner capacity exhausted");
        let owned = name.to_owned();
        self.names.push(owned.clone());
        self.ids.insert(owned, id);
        id
    }

    pub fn resolve(&self, id: u32) -> Option<&str> {
        self.names.get(id as usize).map(String::as_str)
    }

    pub fn id_of(&self, name: &str) -> Option<u32> {
        self.ids.get(name).copied()
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }
}

/// Pure-Rust Struct-of-Arrays world state.
///
/// Hot simulation columns are kept contiguous without per-entity runtime dispatch
/// metadata or external script/compatibility flags.
pub struct WorldState {
    pub pos_x: Vec<f32>,
    pub pos_z: Vec<f32>,
    pub vel_x: Vec<f32>,
    pub vel_z: Vec<f32>,
    pub alive: Vec<u8>,
    pub dynamic_flag: Vec<u8>,
    pub generations: Vec<u32>,
    pub prefab_ids: Vec<u32>,
    pub native_masks: Vec<u64>,
    pub health: Vec<f32>,
    pub resource_charges: Vec<u16>,
    /// 0 = awake, 1 = sleeping.
    pub sleeping: Vec<u8>,
    /// Tick at which a sleeping entity must wake; `u64::MAX` means no timed wake.
    pub wake_tick: Vec<u64>,
    /// Number of resource charges harvested by this entity.
    pub harvest_count: Vec<u32>,
    prefab_interner: PrefabInterner,
    free_slots: Vec<u32>,
    alive_count: usize,
    spatial_grid: FlatSpatialGrid,
    map: Option<ServerMap>,
    netvars: NetVarStore,
    pub time: WorldTime,
    world_id: WorldId,
    config: WorldConfig,
}

impl WorldState {
    pub fn new(world_id: WorldId, config: WorldConfig) -> Self {
        Self::with_capacity(world_id, config, 0)
    }

    pub fn with_capacity(world_id: WorldId, config: WorldConfig, capacity: usize) -> Self {
        Self {
            pos_x: Vec::with_capacity(capacity),
            pos_z: Vec::with_capacity(capacity),
            vel_x: Vec::with_capacity(capacity),
            vel_z: Vec::with_capacity(capacity),
            alive: Vec::with_capacity(capacity),
            dynamic_flag: Vec::with_capacity(capacity),
            generations: Vec::with_capacity(capacity),
            prefab_ids: Vec::with_capacity(capacity),
            native_masks: Vec::with_capacity(capacity),
            health: Vec::with_capacity(capacity),
            resource_charges: Vec::with_capacity(capacity),
            sleeping: Vec::with_capacity(capacity),
            wake_tick: Vec::with_capacity(capacity),
            harvest_count: Vec::with_capacity(capacity),
            prefab_interner: PrefabInterner::new(),
            free_slots: Vec::new(),
            alive_count: 0,
            spatial_grid: FlatSpatialGrid::new(),
            map: None,
            netvars: NetVarStore::new(),
            time: WorldTime::default(),
            world_id,
            config,
        }
    }

    #[inline]
    pub fn world_id(&self) -> WorldId {
        self.world_id
    }

    #[inline]
    pub fn config(&self) -> &WorldConfig {
        &self.config
    }

    #[inline]
    pub fn shard_kind(&self) -> ShardKind {
        self.config.shard_kind
    }

    #[inline]
    pub fn tick(&self) -> u64 {
        self.time.tick
    }

    #[inline]
    pub fn slot_count(&self) -> usize {
        self.alive.len()
    }

    #[inline]
    pub fn alive_count(&self) -> usize {
        self.alive_count
    }

    pub fn dynamic_count(&self) -> usize {
        let mut count = 0usize;
        for i in 0..self.alive.len() {
            if self.alive[i] != 0 && self.dynamic_flag[i] != 0 {
                count += 1;
            }
        }
        count
    }

    /// Number of living entities that are currently awake.
    pub fn active_count(&self) -> usize {
        (0..self.alive.len())
            .filter(|&i| self.alive[i] != 0 && self.sleeping[i] == 0)
            .count()
    }

    #[inline]
    pub fn free_slot_count(&self) -> usize {
        self.free_slots.len()
    }

    #[inline]
    pub fn resolve_slot(&self, entity_id: EntityId) -> Option<usize> {
        let idx = entity_id.index as usize;
        if idx >= self.alive.len() {
            return None;
        }
        if self.alive[idx] == 0 || self.generations[idx] != entity_id.generation {
            return None;
        }
        Some(idx)
    }

    #[inline]
    pub fn entity_id_at(&self, slot: usize) -> Option<EntityId> {
        if slot < self.alive.len() && self.alive[slot] != 0 {
            Some(EntityId::new(slot as u32, self.generations[slot]))
        } else {
            None
        }
    }

    #[inline]
    pub fn is_alive(&self, entity_id: EntityId) -> bool {
        self.resolve_slot(entity_id).is_some()
    }

    pub fn spawn_entity(
        &mut self,
        prefab: &str,
        x: f32,
        z: f32,
        native_mask: NativeComponentMask,
    ) -> EntityId {
        self.spawn_entity_full(prefab, x, z, 0.0, 0.0, native_mask, false, 100.0, 0)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_entity_full(
        &mut self,
        prefab: &str,
        x: f32,
        z: f32,
        vx: f32,
        vz: f32,
        native_mask: NativeComponentMask,
        dynamic: bool,
        health: f32,
        resource_charges: u16,
    ) -> EntityId {
        let prefab_id = self.prefab_interner.intern(prefab);
        let slot = if let Some(reused) = self.free_slots.pop() {
            reused as usize
        } else {
            let idx = self.pos_x.len();
            assert!(idx < u32::MAX as usize, "entity slot capacity exhausted");
            self.pos_x.push(0.0);
            self.pos_z.push(0.0);
            self.vel_x.push(0.0);
            self.vel_z.push(0.0);
            self.alive.push(0);
            self.dynamic_flag.push(0);
            self.generations.push(1);
            self.prefab_ids.push(0);
            self.native_masks.push(0);
            self.health.push(0.0);
            self.resource_charges.push(0);
            self.sleeping.push(0);
            self.wake_tick.push(u64::MAX);
            self.harvest_count.push(0);
            idx
        };

        let gen = self.generations[slot];
        self.pos_x[slot] = x;
        self.pos_z[slot] = z;
        self.vel_x[slot] = vx;
        self.vel_z[slot] = vz;
        self.alive[slot] = 1;
        self.dynamic_flag[slot] = u8::from(dynamic);
        self.prefab_ids[slot] = prefab_id;
        self.native_masks[slot] = native_mask.raw();
        self.health[slot] = health;
        self.resource_charges[slot] = resource_charges;
        self.sleeping[slot] = 0;
        self.wake_tick[slot] = u64::MAX;
        self.harvest_count[slot] = 0;
        self.alive_count += 1;
        self.spatial_grid.mark_static_dirty();
        EntityId::new(slot as u32, gen)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_entity_sleeping(
        &mut self,
        prefab: &str,
        x: f32,
        z: f32,
        vx: f32,
        vz: f32,
        native_mask: NativeComponentMask,
        dynamic: bool,
        health: f32,
        resource_charges: u16,
        wake_tick: u64,
    ) -> EntityId {
        let entity = self.spawn_entity_full(
            prefab,
            x,
            z,
            vx,
            vz,
            native_mask,
            dynamic,
            health,
            resource_charges,
        );
        self.set_sleeping(entity, true, wake_tick);
        entity
    }

    /// Restore an entity at an explicit `(index, generation)` slot (used by persistence recovery).
    #[allow(clippy::too_many_arguments)]
    pub fn restore_entity_at(
        &mut self,
        index: u32,
        generation: u32,
        prefab: &str,
        x: f32,
        z: f32,
        vx: f32,
        vz: f32,
        native_mask: u64,
        dynamic: bool,
        health: f32,
        resource_charges: u16,
        sleeping: bool,
        wake_tick: u64,
        harvest_count: u32,
    ) {
        let slot = index as usize;
        if slot >= self.alive.len() {
            let new_len = slot + 1;
            self.pos_x.resize(new_len, 0.0);
            self.pos_z.resize(new_len, 0.0);
            self.vel_x.resize(new_len, 0.0);
            self.vel_z.resize(new_len, 0.0);
            self.alive.resize(new_len, 0);
            self.dynamic_flag.resize(new_len, 0);
            self.generations.resize(new_len, 1);
            self.prefab_ids.resize(new_len, 0);
            self.native_masks.resize(new_len, 0);
            self.health.resize(new_len, 0.0);
            self.resource_charges.resize(new_len, 0);
            self.sleeping.resize(new_len, 0);
            self.wake_tick.resize(new_len, u64::MAX);
            self.harvest_count.resize(new_len, 0);
        }
        let prefab_id = self.prefab_interner.intern(prefab);
        if self.alive[slot] == 0 {
            self.alive_count += 1;
        }
        self.pos_x[slot] = x;
        self.pos_z[slot] = z;
        self.vel_x[slot] = vx;
        self.vel_z[slot] = vz;
        self.alive[slot] = 1;
        self.dynamic_flag[slot] = u8::from(dynamic);
        self.generations[slot] = generation;
        self.prefab_ids[slot] = prefab_id;
        self.native_masks[slot] = native_mask;
        self.health[slot] = health;
        self.resource_charges[slot] = resource_charges;
        self.sleeping[slot] = u8::from(sleeping);
        self.wake_tick[slot] = if sleeping { wake_tick } else { u64::MAX };
        self.harvest_count[slot] = harvest_count;
        self.spatial_grid.mark_static_dirty();
    }

    /// Rebuild `free_slots` in descending order after bulk snapshot restoration so reuse is deterministic.
    pub fn rebuild_free_list(&mut self) {
        self.free_slots.clear();
        for slot in (0..self.alive.len()).rev() {
            if self.alive[slot] == 0 {
                self.free_slots.push(slot as u32);
            }
        }
    }

    pub fn despawn_entity(&mut self, entity_id: EntityId) -> bool {
        let Some(slot) = self.resolve_slot(entity_id) else {
            return false;
        };
        let _was_static = self.dynamic_flag[slot] == 0;
        self.alive[slot] = 0;
        self.dynamic_flag[slot] = 0;
        self.vel_x[slot] = 0.0;
        self.vel_z[slot] = 0.0;
        self.native_masks[slot] = 0;
        self.health[slot] = 0.0;
        self.resource_charges[slot] = 0;
        self.sleeping[slot] = 0;
        self.wake_tick[slot] = u64::MAX;
        self.harvest_count[slot] = 0;
        self.generations[slot] = self.generations[slot].wrapping_add(1).max(1);
        self.alive_count -= 1;
        self.free_slots.push(slot as u32);
        self.spatial_grid.mark_static_dirty();
        true
    }

    pub fn set_position(&mut self, entity_id: EntityId, x: f32, z: f32) -> bool {
        let Some(slot) = self.resolve_slot(entity_id) else {
            return false;
        };
        self.pos_x[slot] = x;
        self.pos_z[slot] = z;
        if self.dynamic_flag[slot] == 0 {
            self.spatial_grid.mark_static_dirty();
        }
        true
    }

    pub fn set_velocity(&mut self, entity_id: EntityId, vx: f32, vz: f32) -> bool {
        let Some(slot) = self.resolve_slot(entity_id) else {
            return false;
        };
        self.vel_x[slot] = vx;
        self.vel_z[slot] = vz;
        true
    }

    pub fn set_dynamic(&mut self, entity_id: EntityId, dynamic: bool) -> bool {
        let Some(slot) = self.resolve_slot(entity_id) else {
            return false;
        };
        let flag = u8::from(dynamic);
        if self.dynamic_flag[slot] != flag {
            self.dynamic_flag[slot] = flag;
            self.spatial_grid.mark_static_dirty();
        }
        true
    }

    pub fn set_health(&mut self, entity_id: EntityId, health: f32) -> bool {
        let Some(slot) = self.resolve_slot(entity_id) else {
            return false;
        };
        self.health[slot] = health;
        true
    }

    pub fn set_resource_charges(&mut self, entity_id: EntityId, charges: u16) -> bool {
        let Some(slot) = self.resolve_slot(entity_id) else {
            return false;
        };
        self.resource_charges[slot] = charges;
        true
    }

    /// Set sleep state and, while sleeping, the mandatory wake tick.
    /// Returns true only when the entity exists and its sleep state changed.
    pub fn set_sleeping(&mut self, entity_id: EntityId, sleeping: bool, wake_tick: u64) -> bool {
        let Some(slot) = self.resolve_slot(entity_id) else {
            return false;
        };
        let next_sleeping = u8::from(sleeping);
        let changed = self.sleeping[slot] != next_sleeping;
        self.sleeping[slot] = next_sleeping;
        self.wake_tick[slot] = if sleeping { wake_tick } else { u64::MAX };
        changed
    }

    pub fn is_sleeping(&self, entity_id: EntityId) -> Option<bool> {
        let slot = self.resolve_slot(entity_id)?;
        Some(self.sleeping[slot] != 0)
    }

    pub fn wake_tick(&self, entity_id: EntityId) -> Option<u64> {
        let slot = self.resolve_slot(entity_id)?;
        Some(self.wake_tick[slot])
    }

    pub fn harvest_count(&self, entity_id: EntityId) -> Option<u32> {
        let slot = self.resolve_slot(entity_id)?;
        Some(self.harvest_count[slot])
    }

    pub fn position(&self, entity_id: EntityId) -> Option<(f32, f32)> {
        let slot = self.resolve_slot(entity_id)?;
        Some((self.pos_x[slot], self.pos_z[slot]))
    }

    pub fn velocity(&self, entity_id: EntityId) -> Option<(f32, f32)> {
        let slot = self.resolve_slot(entity_id)?;
        Some((self.vel_x[slot], self.vel_z[slot]))
    }

    pub fn is_dynamic(&self, entity_id: EntityId) -> Option<bool> {
        let slot = self.resolve_slot(entity_id)?;
        Some(self.dynamic_flag[slot] != 0)
    }

    pub fn health(&self, entity_id: EntityId) -> Option<f32> {
        let slot = self.resolve_slot(entity_id)?;
        Some(self.health[slot])
    }

    pub fn resource_charges(&self, entity_id: EntityId) -> Option<u16> {
        let slot = self.resolve_slot(entity_id)?;
        Some(self.resource_charges[slot])
    }

    pub fn prefab_id(&self, entity_id: EntityId) -> Option<u32> {
        let slot = self.resolve_slot(entity_id)?;
        Some(self.prefab_ids[slot])
    }

    pub fn prefab(&self, entity_id: EntityId) -> Option<&str> {
        let slot = self.resolve_slot(entity_id)?;
        self.prefab_interner.resolve(self.prefab_ids[slot])
    }

    pub fn prefab_name(&self, prefab_id: u32) -> Option<&str> {
        self.prefab_interner.resolve(prefab_id)
    }

    pub fn prefab_interner(&self) -> &PrefabInterner {
        &self.prefab_interner
    }

    pub fn native_mask(&self, entity_id: EntityId) -> Option<NativeComponentMask> {
        let slot = self.resolve_slot(entity_id)?;
        Some(NativeComponentMask(self.native_masks[slot]))
    }

    pub fn spatial_grid(&self) -> &FlatSpatialGrid {
        &self.spatial_grid
    }

    pub fn rebuild_spatial_grid(&mut self) {
        let dynamic_flag = &self.dynamic_flag;
        self.spatial_grid.rebuild_split(
            &self.pos_x,
            &self.pos_z,
            &self.native_masks,
            &self.alive,
            |slot| dynamic_flag[slot] != 0,
        );
    }

    pub fn map(&self) -> Option<&ServerMap> {
        self.map.as_ref()
    }

    pub fn map_mut(&mut self) -> Option<&mut ServerMap> {
        self.map.as_mut()
    }

    pub fn set_map(&mut self, map: ServerMap) {
        self.map = Some(map);
    }

    pub fn netvars(&self) -> &NetVarStore {
        &self.netvars
    }

    pub fn netvars_mut(&mut self) -> &mut NetVarStore {
        &mut self.netvars
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::NativeComponentKind;

    fn test_config() -> WorldConfig {
        WorldConfig {
            shard_kind: ShardKind::Master,
            name: "master-test".into(),
            seed: 17,
        }
    }

    #[test]
    fn entity_id_raw_roundtrip() {
        let id = EntityId::new(42, 7);
        assert_eq!(id.index(), 42);
        assert_eq!(id.generation(), 7);
        let raw = id.to_raw();
        assert_eq!(EntityId::from_raw(raw), id);
    }

    #[test]
    fn spawn_despawn_and_generational_reuse() {
        let mut world = WorldState::new(WorldId(4), test_config());
        let mask = NativeComponentMask::from_kind(NativeComponentKind::Transform);
        let first = world.spawn_entity("rabbit", 1.0, 2.0, mask);
        assert_eq!(first.index(), 0);
        assert_eq!(first.generation(), 1);
        assert_eq!(world.position(first), Some((1.0, 2.0)));
        assert_eq!(world.prefab(first), Some("rabbit"));
        assert_eq!(world.native_mask(first), Some(mask));
        assert_eq!(world.alive_count(), 1);

        assert!(world.despawn_entity(first));
        assert!(!world.despawn_entity(first));
        assert!(!world.is_alive(first));
        assert_eq!(world.position(first), None);
        assert_eq!(world.alive_count(), 0);

        let second = world.spawn_entity_full("beefalo", -3.0, 8.0, 1.0, 0.5, mask, true, 500.0, 3);
        assert_ne!(first, second);
        assert_eq!(second.index(), first.index());
        assert_eq!(second.generation(), first.generation() + 1);
        assert_eq!(world.position(first), None);
        assert_eq!(world.prefab(second), Some("beefalo"));
        assert_eq!(world.health(second), Some(500.0));
        assert_eq!(world.resource_charges(second), Some(3));
        assert_eq!(world.is_dynamic(second), Some(true));
        assert_eq!(world.alive_count(), 1);
    }

    #[test]
    fn sleep_wake_and_harvest_columns_follow_entity_lifecycle() {
        let mut world = WorldState::new(WorldId(5), test_config());
        let mask = NativeComponentMask::from_kind(NativeComponentKind::Transform);
        let sleeping = world.spawn_entity_sleeping(
            "rabbit", 2.0, 3.0, 1.0, 0.0, mask, true, 25.0, 0, 9,
        );
        assert_eq!(world.is_sleeping(sleeping), Some(true));
        assert_eq!(world.wake_tick(sleeping), Some(9));
        assert_eq!(world.harvest_count(sleeping), Some(0));
        assert_eq!(world.active_count(), 0);
        assert!(world.set_sleeping(sleeping, false, 0));
        assert_eq!(world.wake_tick(sleeping), Some(u64::MAX));
        assert_eq!(world.active_count(), 1);

        let slot = world.resolve_slot(sleeping).unwrap();
        world.harvest_count[slot] = 4;
        assert!(world.despawn_entity(sleeping));
        let reused = world.spawn_entity("hare", 0.0, 0.0, mask);
        assert_eq!(reused.index(), sleeping.index());
        assert_eq!(world.is_sleeping(reused), Some(false));
        assert_eq!(world.wake_tick(reused), Some(u64::MAX));
        assert_eq!(world.harvest_count(reused), Some(0));
    }

    #[test]
    fn spatial_grid_rebuild_split_indexes_static_and_dynamic() {
        let mut world = WorldState::new(WorldId(8), test_config());
        let transform = NativeComponentMask::from_kind(NativeComponentKind::Transform);
        let s = world.spawn_entity_full("evergreen", 0.0, 0.0, 0.0, 0.0, transform, false, 100.0, 0);
        let d = world.spawn_entity_full("hare", 2.0, 0.0, 1.0, 0.0, transform, true, 25.0, 0);
        world.rebuild_spatial_grid();
        let mut found = Vec::new();
        world
            .spatial_grid()
            .query_radius(1.0, 0.0, 3.0, transform.raw(), 0, &mut found);
        found.sort_unstable();
        assert_eq!(found, vec![s.index(), d.index()]);
    }
}
