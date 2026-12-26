//! Pure-Rust OpenDST v0.4 simulation layer: deterministic digests, Rayon thread budget,
//! authoritative command execution, parallel tick stepping, and multi-shard orchestration.

pub mod ai;
pub mod bosses;
pub mod bosses_ext;
pub mod caves;
pub mod characters;
pub mod characters_ext;
pub mod climate;
pub mod cooking_full;
pub mod data;
pub mod digest;
pub mod ecosystem;
pub mod farming_full;
pub mod lunar;
pub mod ocean;
pub mod ruins;
pub mod scheduler;
pub mod shard;
pub mod sim;
pub mod survival;

pub use digest::{compute_legacy_world_digest, compute_world_digest, DigestHasher, WorldDigest};
pub use scheduler::{
    build_thread_pool, SimCommand, SimError, SimIntent, ThreadBudget, TickOutcome,
    TickPhaseTimings,
};
pub use shard::{ShardManager, ShardTickReport, ShardTransferEvent};
pub use sim::{
    integrate_batch_chunked8, integrate_batch_scalar, SimEngine, PARALLEL_ENTITY_THRESHOLD,
    SIM_CHUNK_SIZE, SIM_WORLD_BOUND,
};
pub use survival::{
    craft_recipe_from_code, pack_sg_facing, v09_player_id_to_slot, AudioEvent, AudioEventKind,
    CraftRecipe, Day1World, DayPhase, EntityAnimState, InventorySlot, ItemKind, PendingOutFreeze,
    Phase2WorldData, Phase2WorldHudFields, PlayerLightState, PlayerSurvivalState, PromptKind,
    ShardWalRecord, ShardWalState, SurvivalCommand, SurvivalEntity, SurvivalEntityKind,
    SurvivalNetEntity, SurvivalScenario, V07HudFields, V07WorldData, V08CasOutcome, V08RaidData,
    V08RaidHudFields, V09CaveHudFields, V09ShardData, V10ParityData, V10ParityHudFields,
    WorldClock,
};