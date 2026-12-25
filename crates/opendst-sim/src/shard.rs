//! Multi-shard manager sharing a single bounded Rayon thread budget.

use std::sync::Arc;

use opendst_world::{EntityId, ShardKind, WorldConfig, WorldId, WorldState};
use rayon::prelude::*;
use rayon::ThreadPool;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::digest::WorldDigest;
use crate::scheduler::{build_thread_pool, SimError, ThreadBudget, TickPhaseTimings};
use crate::sim::SimEngine;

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
    pub dynamic_entities: usize,
    pub event_count: usize,
    pub timings: TickPhaseTimings,
    pub digest: WorldDigest,
}

pub struct ShardManager {
    shards: Vec<WorldState>,
    next_world_id: u32,
    transfer_queues: FxHashMap<WorldId, Vec<ShardTransferEvent>>,
    budget: ThreadBudget,
    pool: Arc<ThreadPool>,
    engine: SimEngine,
}

impl ShardManager {
    pub fn new(budget: ThreadBudget) -> Result<Self, SimError> {
        let pool = Arc::new(build_thread_pool(budget)?);
        Ok(Self {
            shards: Vec::new(),
            next_world_id: 0,
            transfer_queues: FxHashMap::default(),
            budget,
            pool,
            engine: SimEngine::new(),
        })
    }

    pub fn thread_budget(&self) -> ThreadBudget {
        self.budget
    }

    pub fn pool(&self) -> &ThreadPool {
        &self.pool
    }

    pub fn resolved_threads(&self) -> usize {
        self.pool.current_num_threads()
    }

    pub fn add_shard(&mut self, config: WorldConfig) -> WorldId {
        let id = WorldId(self.next_world_id);
        self.next_world_id = self
            .next_world_id
            .checked_add(1)
            .expect("world ID space exhausted for this shard manager");
        self.shards.push(WorldState::new(id, config));
        id
    }

    pub fn shard_count(&self) -> usize {
        self.shards.len()
    }

    pub fn shard(&self, id: WorldId) -> Option<&WorldState> {
        self.shards.iter().find(|world| world.world_id() == id)
    }

    pub fn shard_mut(&mut self, id: WorldId) -> Option<&mut WorldState> {
        self.shards.iter_mut().find(|world| world.world_id() == id)
    }

    pub fn shards(&self) -> &[WorldState] {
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

    /// Advance all shards concurrently under the single shared Rayon thread pool.
    pub fn step_all_parallel(&mut self, dt: f32) -> Vec<ShardTickReport> {
        let pool = Arc::clone(&self.pool);
        let engine = &self.engine;
        let mut reports: Vec<ShardTickReport> = pool.install(|| {
            self.shards
                .par_iter_mut()
                .map(|world| {
                    let out = engine.step_tick(world, dt, &[], &pool, 8.0, 4);
                    ShardTickReport {
                        world_id: out.world_id,
                        shard_kind: out.shard_kind,
                        tick: out.tick,
                        alive_entities: out.alive_entities,
                        dynamic_entities: out.dynamic_entities,
                        event_count: out.event_count,
                        timings: out.timings,
                        digest: out.digest,
                    }
                })
                .collect()
        });
        reports.sort_by_key(|r| r.world_id);
        reports
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opendst_world::{NativeComponentKind, NativeComponentMask};

    fn config(shard_kind: ShardKind, name: &str, seed: u64) -> WorldConfig {
        WorldConfig {
            shard_kind,
            name: name.into(),
            seed,
        }
    }

    #[test]
    fn master_and_caves_step_under_shared_thread_budget() {
        let mut manager = ShardManager::new(ThreadBudget::new(2)).unwrap();
        let master_id = manager.add_shard(config(ShardKind::Master, "master", 10));
        let caves_id = manager.add_shard(config(ShardKind::Caves, "caves", 20));
        let transform = NativeComponentMask::from_kind(NativeComponentKind::Transform);
        let master_entity = manager.shard_mut(master_id).unwrap().spawn_entity_full(
            "rabbit", 0.0, 0.0, 4.0, 0.0, transform, true, 25.0, 0,
        );
        let caves_entity = manager.shard_mut(caves_id).unwrap().spawn_entity_full(
            "bat", 100.0, 50.0, 0.0, -6.0, transform, true, 50.0, 0,
        );

        let reports = manager.step_all_parallel(0.5);
        assert_eq!(manager.shard_count(), 2);
        assert_eq!(manager.resolved_threads(), 2);
        assert_eq!(reports.len(), 2);
        assert_eq!(
            manager.shard(master_id).unwrap().position(master_entity),
            Some((2.0, 0.0))
        );
        assert_eq!(
            manager.shard(caves_id).unwrap().position(caves_entity),
            Some((100.0, 47.0))
        );
        assert_eq!(reports[0].world_id, master_id);
        assert_eq!(reports[1].world_id, caves_id);
    }

    #[test]
    fn transfers_are_queued_by_target_and_drain_once() {
        let mut manager = ShardManager::new(ThreadBudget::new(1)).unwrap();
        let master = manager.add_shard(config(ShardKind::Master, "master", 1));
        let caves = manager.add_shard(config(ShardKind::Caves, "caves", 2));
        let event = ShardTransferEvent {
            from: master,
            to: caves,
            entity_id: EntityId::new(42, 1),
            prefab: "wormhole".into(),
            payload_json: r#"{"health":75}"#.into(),
        };
        manager.enqueue_transfer(event.clone());
        assert_eq!(manager.drain_transfers_for(caves), vec![event]);
        assert!(manager.drain_transfers_for(caves).is_empty());
    }
}
