//! Thread budget, authoritative simulation commands, and per-tick phase timing telemetry.

use opendst_world::{EntityId, NativeComponentMask, ShardKind, WorldId};
use rayon::{ThreadPool, ThreadPoolBuilder};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::digest::WorldDigest;

#[derive(Debug, Error)]
pub enum SimError {
    #[error("failed to construct Rayon thread pool: {0}")]
    ThreadPool(String),
}

/// Shared worker thread budget for single-world and multi-world execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadBudget {
    /// Requested worker count; `0` selects automatic host parallelism.
    pub workers: usize,
}

impl Default for ThreadBudget {
    fn default() -> Self {
        Self { workers: 0 }
    }
}

impl ThreadBudget {
    pub const fn new(workers: usize) -> Self {
        Self { workers }
    }

    pub fn resolved_workers(self) -> usize {
        if self.workers > 0 {
            self.workers
        } else {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
                .max(1)
        }
    }
}

pub fn build_thread_pool(budget: ThreadBudget) -> Result<ThreadPool, SimError> {
    let threads = budget.resolved_workers();
    ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(|idx| format!("opendst-sim-{idx}"))
        .build()
        .map_err(|e| SimError::ThreadPool(e.to_string()))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SimCommand {
    Spawn {
        prefab: String,
        x: f32,
        z: f32,
        vx: f32,
        vz: f32,
        native_mask: NativeComponentMask,
        dynamic: bool,
        health: f32,
        resource_charges: u16,
    },
    Despawn {
        entity: EntityId,
    },
    SetVelocity {
        entity: EntityId,
        vx: f32,
        vz: f32,
    },
    SetPosition {
        entity: EntityId,
        x: f32,
        z: f32,
    },
    /// Authoritative single-winner resource consumption intent.
    ConsumeResource {
        entity: EntityId,
        amount: u16,
        actor: EntityId,
    },
    ApplyDamage {
        entity: EntityId,
        amount: f32,
    },
    SetSleeping {
        entity: EntityId,
        sleeping: bool,
        wake_tick: u64,
    },
}

/// Worker-emitted state changes. These are sorted and committed serially.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimIntent {
    HarvestResource {
        target: EntityId,
        actor: EntityId,
        amount: u16,
    },
    ApplyDamage {
        target: EntityId,
        actor: EntityId,
        amount_bits: u32,
    },
    WakeEntity {
        target: EntityId,
        actor: EntityId,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TickPhaseTimings {
    pub compute_us: u64,
    pub queue_wait_us: u64,
    pub lock_us: u64,
    pub barrier_us: u64,
    pub serial_commit_us: u64,
    pub total_us: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TickOutcome {
    pub world_id: WorldId,
    pub shard_kind: ShardKind,
    pub tick: u64,
    pub alive_entities: usize,
    pub total_entities: usize,
    pub active_entities: usize,
    pub visible_entities: usize,
    pub dynamic_entities: usize,
    pub query_count: usize,
    pub candidate_pairs: u64,
    pub event_count: usize,
    pub structural_mutations: usize,
    pub bytes_accessed_est: u64,
    pub intents_generated: usize,
    pub intents_committed: usize,
    pub intents_rejected: usize,
    pub timings: TickPhaseTimings,
    pub digest: WorldDigest,
}
