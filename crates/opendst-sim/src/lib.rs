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
/// Generated read-only vanilla recipe and prefab catalog derived from the offline oracle.
pub mod vanilla_catalog_gen;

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

#[cfg(test)]
mod tests {
    use super::vanilla_catalog_gen::{
        find_vanilla_prefab, find_vanilla_recipe, ORACLE_PREFAB_COUNT, ORACLE_RECIPE_COUNT,
        VANILLA_PREFABS, VANILLA_RECIPES,
    };

    #[test]
    fn vanilla_catalog_gen_matches_oracle_counts_and_key_lookups() {
        assert!(ORACLE_RECIPE_COUNT >= 965);
        assert!(ORACLE_PREFAB_COUNT >= 2234);
        assert_eq!(VANILLA_RECIPES.len(), ORACLE_RECIPE_COUNT);
        assert_eq!(VANILLA_PREFABS.len(), ORACLE_PREFAB_COUNT);

        for recipe in ["campfire", "pickaxe", "axe", "cookpot"] {
            let found = find_vanilla_recipe(recipe).unwrap_or_else(|| panic!("missing recipe {recipe}"));
            assert_eq!(found.name, recipe);
        }
        for prefab in ["campfire", "alterguardian_phase1", "toadstool"] {
            let found = find_vanilla_prefab(prefab).unwrap_or_else(|| panic!("missing prefab {prefab}"));
            assert_eq!(found.name, prefab);
        }

        // Deterministic binary search repeat & strict lexical sort.
        assert_eq!(find_vanilla_recipe("campfire"), find_vanilla_recipe("campfire"));
        assert_eq!(find_vanilla_prefab("toadstool"), find_vanilla_prefab("toadstool"));
        assert!(VANILLA_RECIPES.windows(2).all(|w| w[0].name < w[1].name));
        assert!(VANILLA_PREFABS.windows(2).all(|w| w[0].name < w[1].name));
    }
}