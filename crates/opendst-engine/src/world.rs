use std::time::Instant;

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::components::{NativeComponentKind, NativeComponentMask};
use crate::hooks::DirtyHookTracker;
use crate::spatial::FlatSpatialGrid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct WorldId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ShardKind {
    Master,
    Caves,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EntityId(pub u32);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldConfig {
    pub shard_kind: ShardKind,
    pub name: String,
    pub seed: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldTickStats {
    pub world_id: WorldId,
    pub shard_kind: ShardKind,
    pub tick: u64,
    pub alive_entities: usize,
    pub fast_path_entities: usize,
    pub lua_fallback_entities: usize,
    pub elapsed_us: u64,
}

pub struct WorldInstance {
    pos_x: Vec<f32>,
    pos_z: Vec<f32>,
    vel_x: Vec<f32>,
    vel_z: Vec<f32>,
    alive: Vec<bool>,
    prefabs: Vec<String>,
    native_masks: Vec<NativeComponentMask>,
    entity_ids: Vec<EntityId>,
    slot_by_id: FxHashMap<EntityId, usize>,
    free_slots: Vec<usize>,
    spatial_grid: FlatSpatialGrid,
    hooks: DirtyHookTracker,
    pub tick: u64,
    world_id: WorldId,
    config: WorldConfig,
    next_entity_id: u32,
}

impl WorldInstance {
    pub fn new(world_id: WorldId, config: WorldConfig) -> Self {
        Self {
            pos_x: Vec::new(),
            pos_z: Vec::new(),
            vel_x: Vec::new(),
            vel_z: Vec::new(),
            alive: Vec::new(),
            prefabs: Vec::new(),
            native_masks: Vec::new(),
            entity_ids: Vec::new(),
            slot_by_id: FxHashMap::default(),
            free_slots: Vec::new(),
            spatial_grid: FlatSpatialGrid::new(),
            hooks: DirtyHookTracker::new(),
            tick: 0,
            world_id,
            config,
            next_entity_id: 0,
        }
    }

    pub fn world_id(&self) -> WorldId {
        self.world_id
    }

    pub fn config(&self) -> &WorldConfig {
        &self.config
    }

    pub fn shard_kind(&self) -> ShardKind {
        self.config.shard_kind
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn alive_count(&self) -> usize {
        self.alive.iter().filter(|&&is_alive| is_alive).count()
    }

    pub fn spawn_entity(
        &mut self,
        prefab: impl Into<String>,
        x: f32,
        z: f32,
        native_mask: NativeComponentMask,
    ) -> EntityId {
        let entity_id = EntityId(self.next_entity_id);
        self.next_entity_id = self
            .next_entity_id
            .checked_add(1)
            .expect("entity ID space exhausted for this world");
        let prefab = prefab.into();
        let slot = if let Some(slot) = self.free_slots.pop() {
            slot
        } else {
            let slot = self.pos_x.len();
            self.pos_x.push(0.0);
            self.pos_z.push(0.0);
            self.vel_x.push(0.0);
            self.vel_z.push(0.0);
            self.alive.push(false);
            self.prefabs.push(String::new());
            self.native_masks.push(NativeComponentMask::EMPTY);
            self.entity_ids.push(EntityId(0));
            slot
        };

        self.pos_x[slot] = x;
        self.pos_z[slot] = z;
        self.vel_x[slot] = 0.0;
        self.vel_z[slot] = 0.0;
        self.alive[slot] = true;
        self.prefabs[slot] = prefab.clone();
        self.native_masks[slot] = native_mask;
        self.entity_ids[slot] = entity_id;
        self.slot_by_id.insert(entity_id, slot);
        self.hooks.ensure_slot(slot, &prefab);
        self.spatial_grid.mark_static_dirty();
        entity_id
    }

    pub fn despawn_entity(&mut self, entity_id: EntityId) -> bool {
        let Some(slot) = self.slot_by_id.remove(&entity_id) else {
            return false;
        };
        self.alive[slot] = false;
        self.vel_x[slot] = 0.0;
        self.vel_z[slot] = 0.0;
        self.prefabs[slot].clear();
        self.native_masks[slot] = NativeComponentMask::EMPTY;
        self.hooks.clear_slot(slot);
        self.free_slots.push(slot);
        self.spatial_grid.mark_static_dirty();
        true
    }

    pub fn set_velocity(&mut self, entity_id: EntityId, vx: f32, vz: f32) -> bool {
        let Some(&slot) = self.slot_by_id.get(&entity_id) else {
            return false;
        };
        self.vel_x[slot] = vx;
        self.vel_z[slot] = vz;
        true
    }

    pub fn position(&self, entity_id: EntityId) -> Option<(f32, f32)> {
        let &slot = self.slot_by_id.get(&entity_id)?;
        Some((self.pos_x[slot], self.pos_z[slot]))
    }

    pub fn prefab(&self, entity_id: EntityId) -> Option<&str> {
        let &slot = self.slot_by_id.get(&entity_id)?;
        Some(self.prefabs[slot].as_str())
    }

    pub fn native_mask(&self, entity_id: EntityId) -> Option<NativeComponentMask> {
        let &slot = self.slot_by_id.get(&entity_id)?;
        Some(self.native_masks[slot])
    }

    pub fn slot_of(&self, entity_id: EntityId) -> Option<usize> {
        self.slot_by_id.get(&entity_id).copied()
    }

    pub fn spatial_grid(&self) -> &FlatSpatialGrid {
        &self.spatial_grid
    }

    pub fn hooks(&self) -> &DirtyHookTracker {
        &self.hooks
    }

    pub fn hooks_mut(&mut self) -> &mut DirtyHookTracker {
        &mut self.hooks
    }

    pub fn step_tick(&mut self, dt: f32) -> WorldTickStats {
        let started = Instant::now();
        let mut fast_path_entities = 0;
        let mut lua_fallback_entities = 0;
        let transform_bit = NativeComponentKind::Transform.bit();

        for slot in 0..self.alive.len() {
            if !self.alive[slot] {
                continue;
            }
            if self.hooks.can_use_rust_fast_path(slot, transform_bit) {
                self.pos_x[slot] += self.vel_x[slot] * dt;
                self.pos_z[slot] += self.vel_z[slot] * dt;
                fast_path_entities += 1;
            } else {
                lua_fallback_entities += 1;
            }
        }

        let slots: Vec<u32> = (0..self.alive.len()).map(|slot| slot as u32).collect();
        let tags: Vec<u64> = self.native_masks.iter().map(|mask| mask.raw()).collect();
        let alive: Vec<u8> = self.alive.iter().map(|&value| u8::from(value)).collect();
        self.spatial_grid
            .rebuild(&slots, &self.pos_x, &self.pos_z, &tags, &alive);

        self.tick = self.tick.saturating_add(1);
        WorldTickStats {
            world_id: self.world_id,
            shard_kind: self.config.shard_kind,
            tick: self.tick,
            alive_entities: self.alive_count(),
            fast_path_entities,
            lua_fallback_entities,
            elapsed_us: started.elapsed().as_micros() as u64,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::components::{NativeComponentKind, NativeComponentMask};
    use crate::{ShardKind, WorldConfig, WorldId, WorldInstance};

    fn config() -> WorldConfig {
        WorldConfig {
            shard_kind: ShardKind::Master,
            name: "master-test".into(),
            seed: 17,
        }
    }

    #[test]
    fn spawn_despawn_and_reuse_slot_with_fresh_entity_id() {
        let mut world = WorldInstance::new(WorldId(4), config());
        let mask = NativeComponentMask::from_kind(NativeComponentKind::Transform);
        let first = world.spawn_entity("rabbit", 1.0, 2.0, mask);
        let first_slot = world.slot_of(first).expect("first entity slot");
        assert_eq!(world.position(first), Some((1.0, 2.0)));
        assert_eq!(world.prefab(first), Some("rabbit"));
        assert_eq!(world.native_mask(first), Some(mask));
        assert_eq!(world.alive_count(), 1);

        assert!(world.despawn_entity(first));
        assert!(!world.despawn_entity(first));
        assert_eq!(world.position(first), None);
        assert_eq!(world.alive_count(), 0);

        let second = world.spawn_entity("beefalo", -3.0, 8.0, mask);
        assert_ne!(first, second);
        assert_eq!(world.slot_of(second), Some(first_slot));
        assert_eq!(world.prefab(second), Some("beefalo"));
        assert_eq!(world.alive_count(), 1);
    }

    #[test]
    fn tick_counts_fast_and_lua_fallback_entities_and_refreshes_grid() {
        let mut world = WorldInstance::new(WorldId(8), config());
        let transform = NativeComponentMask::from_kind(NativeComponentKind::Transform);
        let fast = world.spawn_entity("hare", 0.0, 0.0, transform);
        let fallback = world.spawn_entity("hare", 20.0, 0.0, transform);
        assert!(world.set_velocity(fast, 2.0, 1.0));
        assert!(world.set_velocity(fallback, 10.0, 0.0));
        let fallback_slot = world.slot_of(fallback).unwrap();
        world
            .hooks_mut()
            .mark_entity_hooked(fallback_slot, NativeComponentKind::Transform.bit());

        let stats = world.step_tick(0.5);
        assert_eq!(stats.world_id, WorldId(8));
        assert_eq!(stats.shard_kind, ShardKind::Master);
        assert_eq!(stats.tick, 1);
        assert_eq!(stats.alive_entities, 2);
        assert_eq!(stats.fast_path_entities, 1);
        assert_eq!(stats.lua_fallback_entities, 1);
        assert_eq!(world.position(fast), Some((1.0, 0.5)));
        assert_eq!(world.position(fallback), Some((20.0, 0.0)));

        let mut found = Vec::new();
        world.spatial_grid().query_radius(
            1.0,
            0.5,
            0.0,
            NativeComponentKind::Transform.bit(),
            0,
            &mut found,
        );
        assert_eq!(found, vec![world.slot_of(fast).unwrap() as u32]);
    }
}
