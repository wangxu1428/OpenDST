//! Pure-Rust OpenDST v0.4 simulation layer: deterministic digests, Rayon thread budget,
//! authoritative command execution, parallel tick stepping, and multi-shard orchestration.

pub mod digest;
pub mod scheduler;
pub mod shard;
pub mod sim;

pub use digest::{compute_world_digest, DigestHasher, WorldDigest};
pub use scheduler::{
    build_thread_pool, SimCommand, SimError, ThreadBudget, TickOutcome, TickPhaseTimings,
};
pub use shard::{ShardManager, ShardTickReport, ShardTransferEvent};
pub use sim::{SimEngine, PARALLEL_ENTITY_THRESHOLD, SIM_CHUNK_SIZE, SIM_WORLD_BOUND};
