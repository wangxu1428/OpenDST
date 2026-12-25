use rayon::prelude::*;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::world::{EntityId, ShardKind, WorldConfig, WorldId, WorldInstance};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShardTransferEvent {
    pub from: WorldId,
    pub to: WorldId,
    pub entity_id: EntityId,
    pub prefab: String,
    pub payload_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShardTickReport {
    pub world_id: WorldId,
    pub shard_kind: ShardKind,
    pub tick: u64,
    pub alive_entities: usize,
    pub elapsed_us: u64,
}

#[derive(Default)]
pub struct ShardManager {
    shards: Vec<WorldInstance>,
    next_world_id: u32,
    transfer_queues: FxHashMap<WorldId, Vec<ShardTransferEvent>>,
}

impl ShardManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_shard(&mut self, config: WorldConfig) -> WorldId {
        let id = WorldId(self.next_world_id);
        self.next_world_id = self
            .next_world_id
            .checked_add(1)
            .expect("world ID space exhausted for this shard manager");
        self.shards.push(WorldInstance::new(id, config));
        id
    }

    pub fn shard_count(&self) -> usize {
        self.shards.len()
    }

    pub fn shard(&self, id: WorldId) -> Option<&WorldInstance> {
        self.shards.iter().find(|world| world.world_id() == id)
    }

    pub fn shard_mut(&mut self, id: WorldId) -> Option<&mut WorldInstance> {
        self.shards.iter_mut().find(|world| world.world_id() == id)
    }

    pub fn shards(&self) -> &[WorldInstance] {
        &self.shards
    }

    pub fn enqueue_transfer(&mut self, event: ShardTransferEvent) {
        self.transfer_queues.entry(event.to).or_default().push(event);
    }

    pub fn drain_transfers_for(&mut self, target: WorldId) -> Vec<ShardTransferEvent> {
        self.transfer_queues
            .get_mut(&target)
            .map(std::mem::take)
            .unwrap_or_default()
    }

    pub fn step_all_parallel(&mut self, dt: f32) -> Vec<ShardTickReport> {
        self.shards
            .par_iter_mut()
            .map(|world| {
                let stats = world.step_tick(dt);
                ShardTickReport {
                    world_id: stats.world_id,
                    shard_kind: stats.shard_kind,
                    tick: stats.tick,
                    alive_entities: stats.alive_entities,
                    elapsed_us: stats.elapsed_us,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::components::{NativeComponentKind, NativeComponentMask};
    use crate::{ShardKind, ShardManager, ShardTransferEvent, WorldConfig, WorldId};

    fn config(shard_kind: ShardKind, name: &str, seed: u64) -> WorldConfig {
        WorldConfig {
            shard_kind,
            name: name.into(),
            seed,
        }
    }

    #[test]
    fn master_and_caves_step_in_parallel_with_independent_state() {
        let mut manager = ShardManager::new();
        let master_id = manager.add_shard(config(ShardKind::Master, "master", 10));
        let caves_id = manager.add_shard(config(ShardKind::Caves, "caves", 20));
        let transform = NativeComponentMask::from_kind(NativeComponentKind::Transform);
        let master_entity = manager
            .shard_mut(master_id)
            .unwrap()
            .spawn_entity("rabbit", 0.0, 0.0, transform);
        let caves_entity = manager
            .shard_mut(caves_id)
            .unwrap()
            .spawn_entity("bat", 100.0, 50.0, transform);
        manager
            .shard_mut(master_id)
            .unwrap()
            .set_velocity(master_entity, 4.0, 0.0);
        manager
            .shard_mut(caves_id)
            .unwrap()
            .set_velocity(caves_entity, 0.0, -6.0);

        let reports = manager.step_all_parallel(0.5);
        assert_eq!(manager.shard_count(), 2);
        assert_eq!(reports.len(), 2);
        assert_eq!(manager.shard(master_id).unwrap().position(master_entity), Some((2.0, 0.0)));
        assert_eq!(manager.shard(caves_id).unwrap().position(caves_entity), Some((100.0, 47.0)));
        assert_eq!(manager.shard(master_id).unwrap().tick(), 1);
        assert_eq!(manager.shard(caves_id).unwrap().tick(), 1);
        assert_eq!(manager.shard(master_id).unwrap().config().seed, 10);
        assert_eq!(manager.shard(caves_id).unwrap().config().seed, 20);
        assert!(reports.iter().any(|report| report.world_id == master_id && report.shard_kind == ShardKind::Master));
        assert!(reports.iter().any(|report| report.world_id == caves_id && report.shard_kind == ShardKind::Caves));
    }

    #[test]
    fn transfers_are_queued_by_target_and_drain_once() {
        let mut manager = ShardManager::new();
        let master = manager.add_shard(config(ShardKind::Master, "master", 1));
        let caves = manager.add_shard(config(ShardKind::Caves, "caves", 2));
        let event = ShardTransferEvent {
            from: master,
            to: caves,
            entity_id: crate::EntityId(42),
            prefab: "wormhole".into(),
            payload_json: r#"{"health":75}"#.into(),
        };
        manager.enqueue_transfer(event.clone());
        assert!(manager.drain_transfers_for(master).is_empty());
        assert_eq!(manager.drain_transfers_for(caves), vec![event]);
        assert!(manager.drain_transfers_for(caves).is_empty());
        assert_eq!(manager.shards().len(), 2);
        assert_eq!(manager.shard(master).unwrap().world_id(), WorldId(0));
    }
}
