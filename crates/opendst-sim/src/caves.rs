//! Pure-Rust Stage 5 (`v0.9`) Cave Survival & Two-Phase Atomic Shard Migration Engine.
//!
//! Strictly deterministic (fixed `dt`, seeded SplitMix64 PRNG, canonical BTree/ID ordering,
//! SipHash-free 128-bit dual FNV-1a digests via [`crate::digest::DigestHasher`]), zero Lua,
//! zero Klei assets, and zero fabricated oracle constants.
//!
//! - [`tuning`]: Official Steam DST Stage 5 oracle constants verified 1:1 against
//!   `.cache/dst_oracle/tuning_evaluated.json` (72 entries covering all 33+ core Stage 5 keys).
//! - [`cave_tiles`]: Official Steam DST cave `GROUND` tile IDs verified against
//!   `.cache/dst_oracle/world_tiles.json`.
//! - [`engine_defaults`]: Explicitly segregated non-oracle engine defaults (never mixed into
//!   [`v09_tuning_entries`]).
//! - [`CaveWorldState`]: Perpetual cave darkness, cave sanity drain & Charlie, `FlowerCave`
//!   lightbulb harvesting, `Lantern`/`MinerHat`/`WormLight`, deterministic [`EarthquakeScheduler`],
//!   and deterministic StateGraphs for `Bat`, `DepthWorm`, and `Monkey`.
//! - [`ShardMigrationLedger`]: Two-phase WAL-backed atomic player migration (`Prepared`,
//!   `InFlight`, `Committed`, `RolledBack`) enforcing `max_simultaneous_shards_for_player == 1`,
//!   monotonic `migration_epoch`, zero item duplication/loss, and crash-recovery rollback.

use std::collections::{BTreeMap, BTreeSet};

use opendst_world::ShardKind;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::digest::{DigestHasher, WorldDigest};

pub use tuning::v09_tuning_entries;

/// Verified official Steam DST Stage 5 (`v0.9`) tuning constants.
///
/// Every constant in this module exists verbatim in `.cache/dst_oracle/tuning_evaluated.json`
/// (`evaluated_values`) and matches `docs/V09_SPEC.md` Section 1. Non-oracle engine defaults
/// live strictly in [`engine_defaults`] and are NEVER included in [`v09_tuning_entries`].
pub mod tuning {
    // Light & Fuel
    pub const LANTERN_LIGHTTIME: f64 = 468.0;
    pub const MINERHAT_LIGHTTIME: f64 = 468.0;
    pub const TORCH_FUEL: f64 = 75.0;
    pub const FLOWER_CAVE_LIGHT_TIME: f64 = 90.0;
    pub const FLOWER_CAVE_WITHERED_LIGHT_TIME: f64 = 20.0;
    pub const FLOWER_CAVE_RECHARGE_TIME: f64 = 110.0;
    pub const FLOWER_CAVE_REGROW_TIME: f64 = 1440.0;
    pub const FLOWER_CAVE_REGROWTH_TIME: f64 = 2400.0;
    pub const WORMLIGHT_DURATION: f64 = 240.0;
    pub const WORMLIGHT_RADIUS: f64 = 3.0;
    pub const CAVE_LIGHT_WAKE_TIME: f64 = 4.0;

    // Sanity
    pub const SANITY_NIGHT_DARK: f64 = -50.0 / 60.0;
    pub const SANITY_NIGHT_LIGHT: f64 = -5.0 / 60.0;
    pub const SANITY_NIGHT_MID: f64 = -5.0 / 60.0;
    pub const SANITY_BECOME_SANE_THRESH: f64 = 0.175;
    pub const SANITY_BECOME_INSANE_THRESH: f64 = 0.15;

    // Cave Environment
    pub const CAVES_TEMP_MULT: f64 = 0.6;
    pub const CAVES_TEMP_LOCUS: f64 = 0.0;
    pub const CAVES_MOISTURE_MULT: f64 = 3.0;

    // Earthquake
    pub const CAVEIN_BOULDER_MINE: f64 = 3.0;
    pub const QUAKE_BLOCKER_RANGE: f64 = 40.0;
    pub const QUAKE_FREQUENCY_MULTIPLIER: f64 = 1.0;
    pub const ROPEBRIDGE_EARTHQUAKE_DAMAGE_TAKEN: f64 = 50.0;
    pub const ROPEBRIDGE_EARTHQUAKE_TIMETOBREAK: f64 = 3.0;

    // Bat & Bat Spawners
    pub const BAT_HEALTH: f64 = 50.0;
    pub const BAT_DAMAGE: f64 = 20.0;
    pub const BAT_ATTACK_PERIOD: f64 = 1.0;
    pub const BAT_ATTACK_DIST: f64 = 1.5;
    pub const BAT_HIT_DIST: f64 = 1.0;
    pub const BAT_TARGET_DIST: f64 = 8.0;
    pub const BAT_WALK_SPEED: f64 = 8.0;
    pub const BAT_ESCAPE_RADIUS: f64 = 40.0;
    pub const BAT_ESCAPE_TIME: f64 = 60.0;
    pub const CAVE_ENTRANCE_BATS_MAX_CHILDREN: f64 = 6.0;
    pub const CAVE_ENTRANCE_BATS_REGEN_PERIOD: f64 = 60.0;
    pub const CAVE_ENTRANCE_BATS_SPAWN_PERIOD: f64 = 1.0;
    pub const BATCAVE_MAX_CHILDREN: f64 = 4.0;
    pub const BATCAVE_REGEN_PERIOD: f64 = 120.0;
    pub const BATCAVE_SPAWN_PERIOD: f64 = 20.0;

    // Depths Worm
    pub const WORM_HEALTH: f64 = 900.0;
    pub const WORM_DAMAGE: f64 = 75.0;
    pub const WORM_ATTACK_PERIOD: f64 = 4.0;
    pub const WORM_ATTACK_DIST: f64 = 3.0;
    pub const WORM_TARGET_DIST: f64 = 20.0;
    pub const WORM_CHASE_TIME: f64 = 20.0;
    pub const WORM_CHASE_DIST: f64 = 50.0;
    pub const WORM_WANDER_DIST: f64 = 30.0;
    pub const WORM_LURE_TIME: f64 = 30.0;
    pub const WORM_LURE_VARIANCE: f64 = 10.0;
    pub const WORM_LURE_COOLDOWN: f64 = 30.0;
    pub const WORM_FOOD_DIST: f64 = 15.0;
    pub const WORM_EATING_COOLDOWN: f64 = 30.0;

    // Splumonkey
    pub const MONKEY_HEALTH: f64 = 125.0;
    pub const MONKEY_MELEE_DAMAGE: f64 = 20.0;
    pub const MONKEY_MELEE_RANGE: f64 = 3.0;
    pub const MONKEY_ATTACK_PERIOD: f64 = 2.0;
    pub const MONKEY_MOVE_SPEED: f64 = 7.0;
    pub const MONKEY_RANGED_DAMAGE: f64 = 0.0;
    pub const MONKEY_RANGED_RANGE: f64 = 17.0;

    // Bunnyman
    pub const BUNNYMAN_HEALTH: f64 = 200.0;
    pub const BUNNYMAN_DAMAGE: f64 = 40.0;
    pub const BUNNYMAN_ATTACK_PERIOD: f64 = 2.0;
    pub const BUNNYMAN_WALK_SPEED: f64 = 3.0;
    pub const BUNNYMAN_RUN_SPEED: f64 = 6.0;
    pub const BUNNYMAN_SEE_MEAT_DIST: f64 = 8.0;

    // Cave Flora & Bonus Mobs (verified in tuning_evaluated.json)
    pub const CAVE_BANANA_GROW_TIME: f64 = 1920.0;
    pub const CAVE_BANANA_TREE_REGROWTH_TIME: f64 = 2400.0;
    pub const SLURTLE_HEALTH: f64 = 1200.0;
    pub const SLURTLE_DAMAGE: f64 = 25.0;
    pub const SLURTLE_SHELL_ABSORB: f64 = 0.95;
    pub const SPIDER_HIDER_HEALTH: f64 = 225.0;
    pub const SPIDER_SPITTER_HEALTH: f64 = 350.0;

    /// Returns all 72 verified official Steam DST Stage 5 cave oracle entries from
    /// `docs/V09_SPEC.md` Section 1 (encompassing all 33+ core Stage 5 constants).
    /// Zero fabricated or non-oracle keys appear in this list.
    pub fn v09_tuning_entries() -> Vec<(&'static str, f64)> {
        vec![
            // Light & Fuel (11)
            ("LANTERN_LIGHTTIME", LANTERN_LIGHTTIME),
            ("MINERHAT_LIGHTTIME", MINERHAT_LIGHTTIME),
            ("TORCH_FUEL", TORCH_FUEL),
            ("FLOWER_CAVE_LIGHT_TIME", FLOWER_CAVE_LIGHT_TIME),
            (
                "FLOWER_CAVE_WITHERED_LIGHT_TIME",
                FLOWER_CAVE_WITHERED_LIGHT_TIME,
            ),
            ("FLOWER_CAVE_RECHARGE_TIME", FLOWER_CAVE_RECHARGE_TIME),
            ("FLOWER_CAVE_REGROW_TIME", FLOWER_CAVE_REGROW_TIME),
            ("FLOWER_CAVE_REGROWTH_TIME", FLOWER_CAVE_REGROWTH_TIME),
            ("WORMLIGHT_DURATION", WORMLIGHT_DURATION),
            ("WORMLIGHT_RADIUS", WORMLIGHT_RADIUS),
            ("CAVE_LIGHT_WAKE_TIME", CAVE_LIGHT_WAKE_TIME),
            // Sanity (5)
            ("SANITY_NIGHT_DARK", SANITY_NIGHT_DARK),
            ("SANITY_NIGHT_LIGHT", SANITY_NIGHT_LIGHT),
            ("SANITY_NIGHT_MID", SANITY_NIGHT_MID),
            ("SANITY_BECOME_SANE_THRESH", SANITY_BECOME_SANE_THRESH),
            ("SANITY_BECOME_INSANE_THRESH", SANITY_BECOME_INSANE_THRESH),
            // Environment (3)
            ("CAVES_TEMP_MULT", CAVES_TEMP_MULT),
            ("CAVES_TEMP_LOCUS", CAVES_TEMP_LOCUS),
            ("CAVES_MOISTURE_MULT", CAVES_MOISTURE_MULT),
            // Earthquake (5)
            ("CAVEIN_BOULDER_MINE", CAVEIN_BOULDER_MINE),
            ("QUAKE_BLOCKER_RANGE", QUAKE_BLOCKER_RANGE),
            ("QUAKE_FREQUENCY_MULTIPLIER", QUAKE_FREQUENCY_MULTIPLIER),
            (
                "ROPEBRIDGE_EARTHQUAKE_DAMAGE_TAKEN",
                ROPEBRIDGE_EARTHQUAKE_DAMAGE_TAKEN,
            ),
            (
                "ROPEBRIDGE_EARTHQUAKE_TIMETOBREAK",
                ROPEBRIDGE_EARTHQUAKE_TIMETOBREAK,
            ),
            // Bat & Bat Spawners (15)
            ("BAT_HEALTH", BAT_HEALTH),
            ("BAT_DAMAGE", BAT_DAMAGE),
            ("BAT_ATTACK_PERIOD", BAT_ATTACK_PERIOD),
            ("BAT_ATTACK_DIST", BAT_ATTACK_DIST),
            ("BAT_HIT_DIST", BAT_HIT_DIST),
            ("BAT_TARGET_DIST", BAT_TARGET_DIST),
            ("BAT_WALK_SPEED", BAT_WALK_SPEED),
            ("BAT_ESCAPE_RADIUS", BAT_ESCAPE_RADIUS),
            ("BAT_ESCAPE_TIME", BAT_ESCAPE_TIME),
            (
                "CAVE_ENTRANCE_BATS_MAX_CHILDREN",
                CAVE_ENTRANCE_BATS_MAX_CHILDREN,
            ),
            (
                "CAVE_ENTRANCE_BATS_REGEN_PERIOD",
                CAVE_ENTRANCE_BATS_REGEN_PERIOD,
            ),
            (
                "CAVE_ENTRANCE_BATS_SPAWN_PERIOD",
                CAVE_ENTRANCE_BATS_SPAWN_PERIOD,
            ),
            ("BATCAVE_MAX_CHILDREN", BATCAVE_MAX_CHILDREN),
            ("BATCAVE_REGEN_PERIOD", BATCAVE_REGEN_PERIOD),
            ("BATCAVE_SPAWN_PERIOD", BATCAVE_SPAWN_PERIOD),
            // Depths Worm (13)
            ("WORM_HEALTH", WORM_HEALTH),
            ("WORM_DAMAGE", WORM_DAMAGE),
            ("WORM_ATTACK_PERIOD", WORM_ATTACK_PERIOD),
            ("WORM_ATTACK_DIST", WORM_ATTACK_DIST),
            ("WORM_TARGET_DIST", WORM_TARGET_DIST),
            ("WORM_CHASE_TIME", WORM_CHASE_TIME),
            ("WORM_CHASE_DIST", WORM_CHASE_DIST),
            ("WORM_WANDER_DIST", WORM_WANDER_DIST),
            ("WORM_LURE_TIME", WORM_LURE_TIME),
            ("WORM_LURE_VARIANCE", WORM_LURE_VARIANCE),
            ("WORM_LURE_COOLDOWN", WORM_LURE_COOLDOWN),
            ("WORM_FOOD_DIST", WORM_FOOD_DIST),
            ("WORM_EATING_COOLDOWN", WORM_EATING_COOLDOWN),
            // Splumonkey (7)
            ("MONKEY_HEALTH", MONKEY_HEALTH),
            ("MONKEY_MELEE_DAMAGE", MONKEY_MELEE_DAMAGE),
            ("MONKEY_MELEE_RANGE", MONKEY_MELEE_RANGE),
            ("MONKEY_ATTACK_PERIOD", MONKEY_ATTACK_PERIOD),
            ("MONKEY_MOVE_SPEED", MONKEY_MOVE_SPEED),
            ("MONKEY_RANGED_DAMAGE", MONKEY_RANGED_DAMAGE),
            ("MONKEY_RANGED_RANGE", MONKEY_RANGED_RANGE),
            // Bunnyman (6)
            ("BUNNYMAN_HEALTH", BUNNYMAN_HEALTH),
            ("BUNNYMAN_DAMAGE", BUNNYMAN_DAMAGE),
            ("BUNNYMAN_ATTACK_PERIOD", BUNNYMAN_ATTACK_PERIOD),
            ("BUNNYMAN_WALK_SPEED", BUNNYMAN_WALK_SPEED),
            ("BUNNYMAN_RUN_SPEED", BUNNYMAN_RUN_SPEED),
            ("BUNNYMAN_SEE_MEAT_DIST", BUNNYMAN_SEE_MEAT_DIST),
            // Cave Flora & Bonus Mobs (7)
            ("CAVE_BANANA_GROW_TIME", CAVE_BANANA_GROW_TIME),
            (
                "CAVE_BANANA_TREE_REGROWTH_TIME",
                CAVE_BANANA_TREE_REGROWTH_TIME,
            ),
            ("SLURTLE_HEALTH", SLURTLE_HEALTH),
            ("SLURTLE_DAMAGE", SLURTLE_DAMAGE),
            ("SLURTLE_SHELL_ABSORB", SLURTLE_SHELL_ABSORB),
            ("SPIDER_HIDER_HEALTH", SPIDER_HIDER_HEALTH),
            ("SPIDER_SPITTER_HEALTH", SPIDER_SPITTER_HEALTH),
        ]
    }
}

/// Official Steam DST cave `GROUND` tile IDs verified against `.cache/dst_oracle/world_tiles.json`.
pub mod cave_tiles {
    pub const CAVE: u16 = 13;
    pub const FUNGUS: u16 = 14;
    pub const SINKHOLE: u16 = 15;
    pub const UNDERROCK: u16 = 16;
    pub const MUD: u16 = 17;
    pub const BRICK: u16 = 18;
    pub const BRICK_GLOW: u16 = 19;
    pub const TILES: u16 = 20;
    pub const TILES_GLOW: u16 = 21;
    pub const TRIM: u16 = 22;
    pub const TRIM_GLOW: u16 = 23;
    pub const FUNGUSRED: u16 = 24;
    pub const FUNGUSGREEN: u16 = 25;
    pub const FUNGUSMOON: u16 = 46;
    pub const FUNGUSMOON_NOISE: u16 = 120;
    pub const CAVE_NOISE: u16 = 126;
    pub const FUNGUS_NOISE: u16 = 127;
    pub const WALL_ROCKY: u16 = 151;
    pub const WALL_CAVE: u16 = 154;
    pub const WALL_FUNGUS: u16 = 155;
    pub const WALL_SINKHOLE: u16 = 156;
    pub const WALL_MUD: u16 = 157;

    pub fn v09_cave_tile_entries() -> Vec<(&'static str, u16)> {
        vec![
            ("CAVE", CAVE),
            ("FUNGUS", FUNGUS),
            ("SINKHOLE", SINKHOLE),
            ("UNDERROCK", UNDERROCK),
            ("MUD", MUD),
            ("BRICK", BRICK),
            ("BRICK_GLOW", BRICK_GLOW),
            ("TILES", TILES),
            ("TILES_GLOW", TILES_GLOW),
            ("TRIM", TRIM),
            ("TRIM_GLOW", TRIM_GLOW),
            ("FUNGUSRED", FUNGUSRED),
            ("FUNGUSGREEN", FUNGUSGREEN),
            ("FUNGUSMOON", FUNGUSMOON),
            ("FUNGUSMOON_NOISE", FUNGUSMOON_NOISE),
            ("CAVE_NOISE", CAVE_NOISE),
            ("FUNGUS_NOISE", FUNGUS_NOISE),
            ("WALL_ROCKY", WALL_ROCKY),
            ("WALL_CAVE", WALL_CAVE),
            ("WALL_FUNGUS", WALL_FUNGUS),
            ("WALL_SINKHOLE", WALL_SINKHOLE),
            ("WALL_MUD", WALL_MUD),
        ]
    }

    pub const fn is_cave_tile(tile_id: u16) -> bool {
        matches!(
            tile_id,
            CAVE | FUNGUS
                | SINKHOLE
                | UNDERROCK
                | MUD
                | BRICK
                | BRICK_GLOW
                | TILES
                | TILES_GLOW
                | TRIM
                | TRIM_GLOW
                | FUNGUSRED
                | FUNGUSGREEN
                | FUNGUSMOON
                | FUNGUSMOON_NOISE
                | CAVE_NOISE
                | FUNGUS_NOISE
                | WALL_ROCKY
                | WALL_CAVE
                | WALL_FUNGUS
                | WALL_SINKHOLE
                | WALL_MUD
        )
    }
}

/// Non-oracle `engine_default` cave parameters explicitly segregated from [`tuning`].
///
/// Per `docs/V09_SPEC.md` Section 1 ("Honest Oracle Absence Note"), keys such as
/// `LIGHTBULB_LIGHTTIME`, `PERISH_CAVE_LIGHT_MULT`, `QUAKING_COOLDOWN`, `QUAKING_TIME`,
/// `QUAKE_DURATION`, `WORM_WALK_SPEED`, `MONKEY_WALK_SPEED`, and `MONKEY_RUN_SPEED` do NOT
/// exist as standalone entries in `.cache/dst_oracle/tuning_evaluated.json`. All engine-side
/// gameplay defaults below are explicitly marked non-oracle and NEVER exported via
/// [`v09_tuning_entries`].
pub mod engine_defaults {
    /// Engine default (non-oracle): 18% of `LANTERN_LIGHTTIME` (84.24s) restored per lightbulb.
    pub const LIGHTBULB_REFUEL_FRACTION: f64 = 0.18;
    /// Engine default (non-oracle): active lantern illumination radius in world units.
    pub const LANTERN_LIGHT_RADIUS: f32 = 7.5;
    /// Engine default (non-oracle): active miner hat illumination radius in world units.
    pub const MINERHAT_LIGHT_RADIUS: f32 = 8.5;
    /// Engine default (non-oracle): lit `flower_cave` illumination radius in world units.
    pub const FLOWER_CAVE_LIGHT_RADIUS: f32 = 4.5;
    /// Engine default (non-oracle): natural sinkhole light beam radius after `CAVE_LIGHT_WAKE_TIME`.
    pub const SINKHOLE_LIGHT_RADIUS: f32 = 6.0;
    /// Engine default (non-oracle): handheld torch light radius in world units.
    pub const TORCH_LIGHT_RADIUS: f32 = 5.0;

    /// Engine default (non-oracle): earthquake warning rumble duration before debris falls (s).
    pub const QUAKE_WARNING_SECONDS: f32 = 6.0;
    /// Engine default (non-oracle): earthquake active debris-falling duration (s).
    pub const QUAKE_ACTIVE_SECONDS: f32 = 12.0;
    /// Engine default (non-oracle): base calm cooldown between earthquakes before multiplier (s).
    pub const QUAKE_COOLDOWN_SECONDS: f32 = 240.0;
    /// Engine default (non-oracle): seconds between spawned falling debris waves during quake.
    pub const QUAKE_DROP_INTERVAL_SECONDS: f32 = 1.5;
    /// Engine default (non-oracle): warning shadow lead time before falling debris impacts (s).
    pub const QUAKE_DEBRIS_WARN_SECONDS: f32 = 1.0;
    /// Engine default (non-oracle): damage dealt to a player directly struck by falling debris.
    pub const QUAKE_DEBRIS_DAMAGE: f32 = 25.0;
    /// Engine default (non-oracle): impact radius for falling debris hitting a player.
    pub const QUAKE_DEBRIS_HIT_RADIUS: f32 = 1.25;

    /// Engine default (non-oracle): Depths Worm underground/chase locomotion speed (units/s).
    pub const WORM_MOVE_SPEED: f32 = 5.5;
    /// Engine default (non-oracle): Depths Worm emerge telegraph duration (s).
    pub const WORM_EMERGE_SECONDS: f32 = 0.5;
    /// Engine default (non-oracle): Depths Worm bite windup duration (s).
    pub const WORM_WINDUP_SECONDS: f32 = 0.6;

    /// Engine default (non-oracle): Splumonkey poop-fling sanity penalty (HP damage is oracle `0`).
    pub const MONKEY_SANITY_FLING_PENALTY: f32 = 5.0;
    /// Engine default (non-oracle): Splumonkey flee duration after taking damage (s).
    pub const MONKEY_FLEE_SECONDS: f32 = 3.5;

    /// Engine default (non-oracle): Charlie darkness warning threshold (matches `survival.rs`).
    pub const CHARLIE_WARN_SECONDS: f32 = 5.0;
    /// Engine default (non-oracle): Charlie darkness strike threshold (matches `survival.rs`).
    pub const CHARLIE_ATTACK_SECONDS: f32 = 8.0;
    /// Engine default (non-oracle): Charlie darkness strike damage bypassing armor.
    pub const CHARLIE_DAMAGE: f32 = 100.0;

    /// Engine default (non-oracle): portal (`cave_entrance`/`cave_exit`) interaction radius.
    pub const PORTAL_INTERACT_RADIUS: f32 = 2.5;
    /// Engine default (non-oracle): cave flora harvest interaction radius.
    pub const HARVEST_INTERACT_RADIUS: f32 = 3.2;
    /// Engine default (non-oracle): ground drop pickup radius.
    pub const PICKUP_RADIUS: f32 = 2.6;
    /// Engine default (non-oracle): default main inventory slot capacity.
    pub const INVENTORY_SLOTS: usize = 15;

    /// Explicit non-oracle engine default entries for telemetry/introspection.
    pub fn v09_engine_default_entries() -> Vec<(&'static str, f64)> {
        vec![
            ("engine_default::LIGHTBULB_REFUEL_FRACTION", LIGHTBULB_REFUEL_FRACTION),
            ("engine_default::LANTERN_LIGHT_RADIUS", f64::from(LANTERN_LIGHT_RADIUS)),
            ("engine_default::MINERHAT_LIGHT_RADIUS", f64::from(MINERHAT_LIGHT_RADIUS)),
            ("engine_default::FLOWER_CAVE_LIGHT_RADIUS", f64::from(FLOWER_CAVE_LIGHT_RADIUS)),
            ("engine_default::SINKHOLE_LIGHT_RADIUS", f64::from(SINKHOLE_LIGHT_RADIUS)),
            ("engine_default::QUAKE_WARNING_SECONDS", f64::from(QUAKE_WARNING_SECONDS)),
            ("engine_default::QUAKE_ACTIVE_SECONDS", f64::from(QUAKE_ACTIVE_SECONDS)),
            ("engine_default::QUAKE_COOLDOWN_SECONDS", f64::from(QUAKE_COOLDOWN_SECONDS)),
            ("engine_default::QUAKE_DROP_INTERVAL_SECONDS", f64::from(QUAKE_DROP_INTERVAL_SECONDS)),
            ("engine_default::WORM_MOVE_SPEED", f64::from(WORM_MOVE_SPEED)),
            ("engine_default::CHARLIE_WARN_SECONDS", f64::from(CHARLIE_WARN_SECONDS)),
            ("engine_default::CHARLIE_ATTACK_SECONDS", f64::from(CHARLIE_ATTACK_SECONDS)),
            ("engine_default::CHARLIE_DAMAGE", f64::from(CHARLIE_DAMAGE)),
        ]
    }
}

// ---------------------------------------------------------------------------
// Deterministic Seeded PRNG (SplitMix64)
// ---------------------------------------------------------------------------

/// Deterministic, portable, serializable SplitMix64 PRNG (zero OS entropy).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaveRng {
    state: u64,
}

impl CaveRng {
    pub const fn new(seed: u64) -> Self {
        Self {
            state: seed.wrapping_add(0x9E37_79B9_7F4A_7C15),
        }
    }

    pub const fn raw_state(&self) -> u64 {
        self.state
    }

    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform float in `[0.0, 1.0)`.
    #[inline]
    pub fn next_f32_unit(&mut self) -> f32 {
        let bits = (self.next_u64() >> 40) as u32;
        (bits as f32) / ((1u32 << 24) as f32)
    }

    /// Uniform float in `[min, max)`.
    #[inline]
    pub fn range_f32(&mut self, min: f32, max: f32) -> f32 {
        min + self.next_f32_unit() * (max - min)
    }

    /// Uniform integer in `0..bound`.
    #[inline]
    pub fn next_u32_bounded(&mut self, bound: u32) -> u32 {
        if bound <= 1 {
            return 0;
        }
        (self.next_u64() % u64::from(bound)) as u32
    }
}

// ---------------------------------------------------------------------------
// Canonical Shard Helpers & Item Codes
// ---------------------------------------------------------------------------

#[inline]
pub const fn shard_kind_code(kind: ShardKind) -> u8 {
    match kind {
        ShardKind::Master => 0,
        ShardKind::Caves => 1,
    }
}

#[inline]
pub const fn shard_kind_from_code(code: u8) -> Option<ShardKind> {
    match code {
        0 => Some(ShardKind::Master),
        1 => Some(ShardKind::Caves),
        _ => None,
    }
}

/// Canonical cave & migration item codes (codes `0..=7` align with `survival::ItemKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u16)]
pub enum CaveItemKind {
    None = 0,
    Twigs = 1,
    CutGrass = 2,
    Flint = 3,
    Log = 4,
    Berries = 5,
    Pinecone = 6,
    Axe = 7,
    Rocks = 20,
    GoldNugget = 21,
    Nitre = 22,
    Marble = 23,
    Rope = 24,
    Pickaxe = 25,
    Spear = 26,
    Torch = 27,
    Lightbulb = 30,
    Lantern = 31,
    MinerHat = 32,
    WormLight = 33,
    RedGem = 40,
    BlueGem = 41,
    CaveinBoulder = 42,
    Batwing = 50,
    Guano = 51,
    MonsterMeat = 52,
    CaveBanana = 53,
    Morsel = 54,
}

impl CaveItemKind {
    pub const fn code(self) -> u16 {
        self as u16
    }

    pub const fn is_meat_code(code: u16) -> bool {
        matches!(code, 50 | 52 | 54)
    }
}

// ---------------------------------------------------------------------------
// Two-Phase WAL-Backed Atomic Shard Migration Engine
// ---------------------------------------------------------------------------

/// Phase of a two-phase WAL-backed player migration transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum MigrationPhase {
    Prepared = 1,
    InFlight = 2,
    Committed = 3,
    RolledBack = 4,
}

impl MigrationPhase {
    pub const fn code(self) -> u8 {
        self as u8
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Committed | Self::RolledBack)
    }
}

/// Individually tracked item stack with globally unique monotonic `item_uid`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MigratedItemStack {
    pub item_uid: u64,
    pub item_kind: u16,
    pub count: u16,
    pub durability_uses: u16,
    pub freshness_permille: u16,
}

impl MigratedItemStack {
    pub const fn new(
        item_uid: u64,
        item_kind: u16,
        count: u16,
        durability_uses: u16,
        freshness_permille: u16,
    ) -> Self {
        Self {
            item_uid,
            item_kind,
            count,
            durability_uses,
            freshness_permille,
        }
    }

    fn hash_into(&self, h: &mut DigestHasher) {
        h.write_u64(self.item_uid);
        h.write_u16(self.item_kind);
        h.write_u16(self.count);
        h.write_u16(self.durability_uses);
        h.write_u16(self.freshness_permille);
    }

    fn write_canonical(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.item_uid.to_le_bytes());
        out.extend_from_slice(&self.item_kind.to_le_bytes());
        out.extend_from_slice(&self.count.to_le_bytes());
        out.extend_from_slice(&self.durability_uses.to_le_bytes());
        out.extend_from_slice(&self.freshness_permille.to_le_bytes());
    }

    fn read_canonical(cursor: &mut ByteCursor<'_>) -> Result<Self, MigrationError> {
        Ok(Self {
            item_uid: cursor.read_u64()?,
            item_kind: cursor.read_u16()?,
            count: cursor.read_u16()?,
            durability_uses: cursor.read_u16()?,
            freshness_permille: cursor.read_u16()?,
        })
    }
}

/// Player survival vitals carried atomically across shard boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PlayerVitalsSnapshot {
    pub hp: f32,
    pub max_hp: f32,
    pub hunger: f32,
    pub max_hunger: f32,
    pub sanity: f32,
    pub max_sanity: f32,
    pub wetness: f32,
    pub charlie_hits: u16,
    pub kills: u16,
}

impl Default for PlayerVitalsSnapshot {
    fn default() -> Self {
        Self {
            hp: 150.0,
            max_hp: 150.0,
            hunger: 150.0,
            max_hunger: 150.0,
            sanity: 200.0,
            max_sanity: 200.0,
            wetness: 0.0,
            charlie_hits: 0,
            kills: 0,
        }
    }
}

/// Player equipment, independent light fuels/toggles, and active wormlight buff carried atomically across shard boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct EquipmentSnapshot {
    pub hands: Option<MigratedItemStack>,
    pub head: Option<MigratedItemStack>,
    pub body: Option<MigratedItemStack>,
    pub lantern_fuel_s: f32,
    pub lantern_lit: bool,
    pub miner_hat_fuel_s: f32,
    pub miner_hat_lit: bool,
    pub wormlight_s: f32,
}

/// Player science/tech progression carried atomically across shard boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TechProgressSnapshot {
    pub tech_tier: u8,
    pub prototyped_mask: u32,
}

/// Full atomic player migration payload carrying vitals, inventory, backpack, equipment,
/// tech progression, temperature, and cryptographic-grade 128-bit `item_conservation_hash`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerMigrationPayload {
    pub player_id: u64,
    pub transfer_id: u64,
    pub migration_epoch: u64,
    pub source_shard: ShardKind,
    pub target_shard: ShardKind,
    pub target_portal_id: u32,
    pub one_time_ticket: u64,
    pub vitals: PlayerVitalsSnapshot,
    pub temperature: f32,
    pub inventory: Vec<MigratedItemStack>,
    pub backpack: Vec<MigratedItemStack>,
    pub equipment: EquipmentSnapshot,
    pub tech: TechProgressSnapshot,
    pub day: u32,
    pub phase_time: f32,
    pub item_conservation_hash: WorldDigest,
}

impl PlayerMigrationPayload {
    /// Constructs a payload and seals its canonical `item_conservation_hash`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        player_id: u64,
        source_shard: ShardKind,
        vitals: PlayerVitalsSnapshot,
        temperature: f32,
        inventory: Vec<MigratedItemStack>,
        backpack: Vec<MigratedItemStack>,
        equipment: EquipmentSnapshot,
        tech: TechProgressSnapshot,
        day: u32,
        phase_time: f32,
    ) -> Self {
        let mut payload = Self {
            player_id,
            transfer_id: 0,
            migration_epoch: 0,
            source_shard,
            target_shard: source_shard,
            target_portal_id: 0,
            one_time_ticket: 0,
            vitals,
            temperature,
            inventory,
            backpack,
            equipment,
            tech,
            day,
            phase_time,
            item_conservation_hash: WorldDigest::default(),
        };
        payload.refresh_conservation_hash();
        payload
    }

    /// Collects references to every carried item stack (main inventory, backpack, and equipment).
    pub fn all_item_stacks(&self) -> Vec<&MigratedItemStack> {
        let mut out = Vec::with_capacity(self.inventory.len() + self.backpack.len() + 3);
        out.extend(self.inventory.iter());
        out.extend(self.backpack.iter());
        if let Some(ref s) = self.equipment.hands {
            out.push(s);
        }
        if let Some(ref s) = self.equipment.head {
            out.push(s);
        }
        if let Some(ref s) = self.equipment.body {
            out.push(s);
        }
        out
    }

    /// Computes a canonical 128-bit digest of all carried items sorted by `item_uid`.
    /// Order-independent across slot moves so transferring/sorting never causes false mismatches,
    /// while any duplicated, altered, or missing item changes the hash deterministically.
    pub fn compute_item_conservation_hash(&self) -> WorldDigest {
        let mut stacks: Vec<MigratedItemStack> =
            self.all_item_stacks().into_iter().copied().collect();
        stacks.sort_by_key(|s| (s.item_uid, s.item_kind, s.count));

        let mut h = DigestHasher::new();
        h.write_str("ODST_ITEM_LEDGER_V09");
        h.write_u64(self.player_id);
        h.write_u32(stacks.len() as u32);
        for s in &stacks {
            s.hash_into(&mut h);
        }
        h.finish()
    }

    /// Recomputes and stores `self.item_conservation_hash`.
    pub fn refresh_conservation_hash(&mut self) -> WorldDigest {
        let digest = self.compute_item_conservation_hash();
        self.item_conservation_hash = digest;
        digest
    }

    /// Verifies zero duplicate `item_uid`s, nonzero stack counts, and exact conservation hash.
    pub fn verify_item_conservation(&self) -> Result<(), MigrationError> {
        let mut seen = BTreeSet::new();
        for stack in self.all_item_stacks() {
            if stack.count == 0 {
                return Err(MigrationError::ZeroCountItemStack {
                    item_uid: stack.item_uid,
                });
            }
            if !seen.insert(stack.item_uid) {
                return Err(MigrationError::DuplicateItemUid {
                    item_uid: stack.item_uid,
                });
            }
        }
        let actual = self.compute_item_conservation_hash();
        if actual != self.item_conservation_hash {
            return Err(MigrationError::ItemConservationMismatch {
                expected: self.item_conservation_hash,
                actual,
            });
        }
        Ok(())
    }

    /// Total count per `item_kind` across inventory, backpack, and equipment.
    pub fn item_counts_by_kind(&self) -> BTreeMap<u16, u64> {
        let mut counts = BTreeMap::new();
        for stack in self.all_item_stacks() {
            *counts.entry(stack.item_kind).or_insert(0) += u64::from(stack.count);
        }
        counts
    }

    /// Total number of items summed across all stacks.
    pub fn total_item_count(&self) -> u64 {
        self.all_item_stacks()
            .into_iter()
            .map(|s| u64::from(s.count))
            .sum()
    }

    /// Canonical little-endian binary encoding with trailing 128-bit integrity digest.
    pub fn to_canonical_bytes(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(256);
        buf.extend_from_slice(b"ODMP"); // OpenDST Migration Payload magic
        buf.push(1u8); // format version 1
        buf.extend_from_slice(&self.player_id.to_le_bytes());
        buf.extend_from_slice(&self.transfer_id.to_le_bytes());
        buf.extend_from_slice(&self.migration_epoch.to_le_bytes());
        buf.push(shard_kind_code(self.source_shard));
        buf.push(shard_kind_code(self.target_shard));
        buf.extend_from_slice(&self.target_portal_id.to_le_bytes());
        buf.extend_from_slice(&self.one_time_ticket.to_le_bytes());

        // Vitals + temperature
        buf.extend_from_slice(&self.vitals.hp.to_le_bytes());
        buf.extend_from_slice(&self.vitals.max_hp.to_le_bytes());
        buf.extend_from_slice(&self.vitals.hunger.to_le_bytes());
        buf.extend_from_slice(&self.vitals.max_hunger.to_le_bytes());
        buf.extend_from_slice(&self.vitals.sanity.to_le_bytes());
        buf.extend_from_slice(&self.vitals.max_sanity.to_le_bytes());
        buf.extend_from_slice(&self.vitals.wetness.to_le_bytes());
        buf.extend_from_slice(&self.vitals.charlie_hits.to_le_bytes());
        buf.extend_from_slice(&self.vitals.kills.to_le_bytes());
        buf.extend_from_slice(&self.temperature.to_le_bytes());

        // Tech & day clock
        buf.push(self.tech.tech_tier);
        buf.extend_from_slice(&self.tech.prototyped_mask.to_le_bytes());
        buf.extend_from_slice(&self.day.to_le_bytes());
        buf.extend_from_slice(&self.phase_time.to_le_bytes());

        // Equipment & independent light/buff state
        buf.extend_from_slice(&self.equipment.lantern_fuel_s.to_le_bytes());
        buf.push(u8::from(self.equipment.lantern_lit));
        buf.extend_from_slice(&self.equipment.miner_hat_fuel_s.to_le_bytes());
        buf.push(u8::from(self.equipment.miner_hat_lit));
        buf.extend_from_slice(&self.equipment.wormlight_s.to_le_bytes());
        for opt in [
            self.equipment.hands,
            self.equipment.head,
            self.equipment.body,
        ] {
            match opt {
                Some(s) => {
                    buf.push(1u8);
                    s.write_canonical(&mut buf);
                }
                None => buf.push(0u8),
            }
        }

        // Inventory & backpack
        buf.extend_from_slice(&(self.inventory.len() as u32).to_le_bytes());
        for s in &self.inventory {
            s.write_canonical(&mut buf);
        }
        buf.extend_from_slice(&(self.backpack.len() as u32).to_le_bytes());
        for s in &self.backpack {
            s.write_canonical(&mut buf);
        }

        // Item conservation hash
        buf.extend_from_slice(&self.item_conservation_hash.lo.to_le_bytes());
        buf.extend_from_slice(&self.item_conservation_hash.hi.to_le_bytes());

        // Frame checksum
        let mut h = DigestHasher::new();
        h.write_bytes(&buf);
        let frame_digest = h.finish();
        buf.extend_from_slice(&frame_digest.lo.to_le_bytes());
        buf.extend_from_slice(&frame_digest.hi.to_le_bytes());
        buf
    }

    /// Decodes canonical binary framing, verifies trailing checksum, and validates item conservation.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, MigrationError> {
        if bytes.len() < 16 + 5 {
            return Err(MigrationError::SerializationError(
                "truncated migration payload frame".into(),
            ));
        }
        let body_len = bytes.len() - 16;
        let body = &bytes[..body_len];
        let mut h = DigestHasher::new();
        h.write_bytes(body);
        let computed = h.finish();
        let mut tail = ByteCursor::new(&bytes[body_len..]);
        let expected = WorldDigest {
            lo: tail.read_u64()?,
            hi: tail.read_u64()?,
        };
        if computed != expected {
            return Err(MigrationError::SerializationError(
                "migration payload frame checksum mismatch".into(),
            ));
        }

        let mut c = ByteCursor::new(body);
        let magic = c.read_exact(4)?;
        if magic != b"ODMP" {
            return Err(MigrationError::SerializationError(
                "invalid migration payload magic".into(),
            ));
        }
        let version = c.read_u8()?;
        if version != 1 {
            return Err(MigrationError::SerializationError(format!(
                "unsupported migration payload version {version}"
            )));
        }

        let player_id = c.read_u64()?;
        let transfer_id = c.read_u64()?;
        let migration_epoch = c.read_u64()?;
        let source_shard = shard_kind_from_code(c.read_u8()?).ok_or_else(|| {
            MigrationError::SerializationError("invalid source_shard code".into())
        })?;
        let target_shard = shard_kind_from_code(c.read_u8()?).ok_or_else(|| {
            MigrationError::SerializationError("invalid target_shard code".into())
        })?;
        let target_portal_id = c.read_u32()?;
        let one_time_ticket = c.read_u64()?;

        let vitals = PlayerVitalsSnapshot {
            hp: c.read_f32()?,
            max_hp: c.read_f32()?,
            hunger: c.read_f32()?,
            max_hunger: c.read_f32()?,
            sanity: c.read_f32()?,
            max_sanity: c.read_f32()?,
            wetness: c.read_f32()?,
            charlie_hits: c.read_u16()?,
            kills: c.read_u16()?,
        };
        let temperature = c.read_f32()?;
        let tech = TechProgressSnapshot {
            tech_tier: c.read_u8()?,
            prototyped_mask: c.read_u32()?,
        };
        let day = c.read_u32()?;
        let phase_time = c.read_f32()?;

        let read_bool = |cursor: &mut ByteCursor<'_>| -> Result<bool, MigrationError> {
            match cursor.read_u8()? {
                0 => Ok(false),
                1 => Ok(true),
                other => Err(MigrationError::SerializationError(format!(
                    "invalid bool tag {other}"
                ))),
            }
        };
        let lantern_fuel_s = c.read_f32()?;
        let lantern_lit = read_bool(&mut c)?;
        let miner_hat_fuel_s = c.read_f32()?;
        let miner_hat_lit = read_bool(&mut c)?;
        let wormlight_s = c.read_f32()?;
        let read_opt = |cursor: &mut ByteCursor<'_>| -> Result<Option<MigratedItemStack>, MigrationError> {
            match cursor.read_u8()? {
                0 => Ok(None),
                1 => Ok(Some(MigratedItemStack::read_canonical(cursor)?)),
                other => Err(MigrationError::SerializationError(format!(
                    "invalid option tag {other}"
                ))),
            }
        };
        let hands = read_opt(&mut c)?;
        let head = read_opt(&mut c)?;
        let body_eq = read_opt(&mut c)?;
        let equipment = EquipmentSnapshot {
            hands,
            head,
            body: body_eq,
            lantern_fuel_s,
            lantern_lit,
            miner_hat_fuel_s,
            miner_hat_lit,
            wormlight_s,
        };

        let inv_len = c.read_u32()? as usize;
        if inv_len > 256 {
            return Err(MigrationError::SerializationError(
                "inventory length exceeds protocol limit".into(),
            ));
        }
        let mut inventory = Vec::with_capacity(inv_len);
        for _ in 0..inv_len {
            inventory.push(MigratedItemStack::read_canonical(&mut c)?);
        }

        let bp_len = c.read_u32()? as usize;
        if bp_len > 256 {
            return Err(MigrationError::SerializationError(
                "backpack length exceeds protocol limit".into(),
            ));
        }
        let mut backpack = Vec::with_capacity(bp_len);
        for _ in 0..bp_len {
            backpack.push(MigratedItemStack::read_canonical(&mut c)?);
        }

        let item_conservation_hash = WorldDigest {
            lo: c.read_u64()?,
            hi: c.read_u64()?,
        };

        if c.remaining() != 0 {
            return Err(MigrationError::SerializationError(
                "unexpected trailing bytes in migration payload".into(),
            ));
        }

        let payload = Self {
            player_id,
            transfer_id,
            migration_epoch,
            source_shard,
            target_shard,
            target_portal_id,
            one_time_ticket,
            vitals,
            temperature,
            inventory,
            backpack,
            equipment,
            tech,
            day,
            phase_time,
            item_conservation_hash,
        };
        payload.verify_item_conservation()?;
        Ok(payload)
    }

    fn hash_into(&self, h: &mut DigestHasher) {
        h.write_u64(self.player_id);
        h.write_u64(self.transfer_id);
        h.write_u64(self.migration_epoch);
        h.write_u8(shard_kind_code(self.source_shard));
        h.write_u8(shard_kind_code(self.target_shard));
        h.write_u32(self.target_portal_id);
        h.write_u64(self.one_time_ticket);
        h.write_f32(self.vitals.hp);
        h.write_f32(self.vitals.max_hp);
        h.write_f32(self.vitals.hunger);
        h.write_f32(self.vitals.max_hunger);
        h.write_f32(self.vitals.sanity);
        h.write_f32(self.vitals.max_sanity);
        h.write_f32(self.vitals.wetness);
        h.write_u16(self.vitals.charlie_hits);
        h.write_u16(self.vitals.kills);
        h.write_f32(self.temperature);
        h.write_u8(self.tech.tech_tier);
        h.write_u32(self.tech.prototyped_mask);
        h.write_u32(self.day);
        h.write_f32(self.phase_time);
        h.write_f32(self.equipment.lantern_fuel_s);
        h.write_u8(u8::from(self.equipment.lantern_lit));
        h.write_f32(self.equipment.miner_hat_fuel_s);
        h.write_u8(u8::from(self.equipment.miner_hat_lit));
        h.write_f32(self.equipment.wormlight_s);
        h.write_u64(self.item_conservation_hash.lo);
        h.write_u64(self.item_conservation_hash.hi);
    }
}

struct ByteCursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> ByteCursor<'a> {
    const fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    const fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn read_exact(&mut self, n: usize) -> Result<&'a [u8], MigrationError> {
        if self.remaining() < n {
            return Err(MigrationError::SerializationError(
                "unexpected EOF decoding migration payload".into(),
            ));
        }
        let slice = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, MigrationError> {
        Ok(self.read_exact(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16, MigrationError> {
        let bytes: [u8; 2] = self.read_exact(2)?.try_into().unwrap();
        Ok(u16::from_le_bytes(bytes))
    }

    fn read_u32(&mut self) -> Result<u32, MigrationError> {
        let bytes: [u8; 4] = self.read_exact(4)?.try_into().unwrap();
        Ok(u32::from_le_bytes(bytes))
    }

    fn read_u64(&mut self) -> Result<u64, MigrationError> {
        let bytes: [u8; 8] = self.read_exact(8)?.try_into().unwrap();
        Ok(u64::from_le_bytes(bytes))
    }

    fn read_f32(&mut self) -> Result<f32, MigrationError> {
        Ok(f32::from_bits(self.read_u32()?))
    }
}

/// Errors returned by [`ShardMigrationLedger`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MigrationError {
    #[error("player {player_id} is already active on shard {existing_shard:?}")]
    PlayerAlreadyActive {
        player_id: u64,
        existing_shard: ShardKind,
    },
    #[error("player {player_id} is not active on expected shard {expected_shard:?}")]
    PlayerNotActiveOnSource {
        player_id: u64,
        expected_shard: ShardKind,
    },
    #[error("cannot migrate player {player_id} to same shard {shard:?}")]
    SameShardTransfer { player_id: u64, shard: ShardKind },
    #[error("player {player_id} already has pending transfer {existing_transfer_id}")]
    TransferAlreadyPending {
        player_id: u64,
        existing_transfer_id: u64,
    },
    #[error("migration transfer {transfer_id} not found")]
    TransferNotFound { transfer_id: u64 },
    #[error("transfer {transfer_id} is in phase {current:?}, expected {expected:?}")]
    InvalidPhaseTransition {
        transfer_id: u64,
        current: MigrationPhase,
        expected: MigrationPhase,
    },
    #[error("stale migration epoch for player {player_id}: provided {provided} <= committed {current_epoch}")]
    StaleMigrationEpoch {
        player_id: u64,
        provided: u64,
        current_epoch: u64,
    },
    #[error("invalid one-time ticket for transfer {transfer_id}")]
    InvalidOneTimeTicket { transfer_id: u64 },
    #[error("item conservation hash mismatch: expected {expected}, actual {actual}")]
    ItemConservationMismatch {
        expected: WorldDigest,
        actual: WorldDigest,
    },
    #[error("duplicate item_uid {item_uid} detected across shard ledger")]
    DuplicateItemUid { item_uid: u64 },
    #[error("zero-count item stack detected for item_uid {item_uid}")]
    ZeroCountItemStack { item_uid: u64 },
    #[error("migration invariant violated: {0}")]
    InvariantViolation(String),
    #[error("migration serialization error: {0}")]
    SerializationError(String),
}

/// Durable Write-Ahead Log record for a two-phase shard migration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MigrationWalEntry {
    pub transfer_id: u64,
    pub player_id: u64,
    pub source_shard: ShardKind,
    pub target_shard: ShardKind,
    pub migration_epoch: u64,
    pub phase: MigrationPhase,
    pub item_conservation_hash: WorldDigest,
    pub payload: PlayerMigrationPayload,
    pub created_tick: u64,
    pub updated_tick: u64,
    pub reason: Option<String>,
}

/// Audit summary verifying atomic shard ownership and item conservation invariants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationAuditReport {
    pub max_simultaneous_shards_for_player: usize,
    pub duplicate_item_uids: usize,
    pub stuck_in_flight_count: usize,
    pub total_tracked_items: u64,
    pub total_committed_migrations: usize,
    pub total_rolled_back_migrations: usize,
    pub ledger_digest: WorldDigest,
}

/// Two-Phase WAL-backed Atomic Shard Migration Ledger.
///
/// Guarantees:
/// 1. `max_simultaneous_shards_for_player <= 1` on every tick and across every phase transition.
/// 2. Zero item duplication (`duplicate_item_uid_count() == 0`) and zero silent item loss.
/// 3. Strictly monotonic `migration_epoch: u64` rejecting stale or replayed transfers.
/// 4. Deterministic crash recovery & rollback if a target (or source) shard dies while `InFlight`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShardMigrationLedger {
    next_transfer_id: u64,
    next_item_uid: u64,
    /// `shard_code (0=Master, 1=Caves) -> (player_id -> authoritative payload)`.
    active_by_shard: BTreeMap<u8, BTreeMap<u64, PlayerMigrationPayload>>,
    /// Players locked in `Prepared` on their source shard (`player_id -> transfer_id`).
    prepared_locks: BTreeMap<u64, u64>,
    /// Single-owner escrow for payloads currently `InFlight` (`transfer_id -> payload`).
    /// While `InFlight`, the player is removed from `active_by_shard` and held ONLY here
    /// until either `commit_migration` promotes them onto `target_shard` or `rollback_migration`
    /// restores them onto `source_shard`.
    in_flight_escrow: BTreeMap<u64, PlayerMigrationPayload>,
    /// Last committed monotonic `migration_epoch` per `player_id`.
    committed_epoch_by_player: BTreeMap<u64, u64>,
    /// Highest allocated monotonic `migration_epoch` per `player_id` (never reused after rollback).
    allocated_epoch_by_player: BTreeMap<u64, u64>,
    /// Ordered WAL entries keyed in ascending `transfer_id` order.
    wal: Vec<MigrationWalEntry>,
    /// High-water mark of simultaneous active shards observed for any single player.
    max_simultaneous_shards_seen: usize,
}

impl Default for ShardMigrationLedger {
    fn default() -> Self {
        Self::new()
    }
}

impl ShardMigrationLedger {
    pub fn new() -> Self {
        let mut active_by_shard = BTreeMap::new();
        active_by_shard.insert(shard_kind_code(ShardKind::Master), BTreeMap::new());
        active_by_shard.insert(shard_kind_code(ShardKind::Caves), BTreeMap::new());
        Self {
            next_transfer_id: 1,
            next_item_uid: 1,
            active_by_shard,
            prepared_locks: BTreeMap::new(),
            in_flight_escrow: BTreeMap::new(),
            committed_epoch_by_player: BTreeMap::new(),
            allocated_epoch_by_player: BTreeMap::new(),
            wal: Vec::new(),
            max_simultaneous_shards_seen: 0,
        }
    }

    /// Allocates a globally unique monotonic item UID.
    pub fn allocate_item_uid(&mut self) -> u64 {
        let uid = self.next_item_uid;
        self.next_item_uid = self
            .next_item_uid
            .checked_add(1)
            .expect("item_uid space exhausted");
        uid
    }

    /// Ensures the internal UID counter stays strictly above any externally imported UID.
    fn advance_uid_waterline(&mut self, payload: &PlayerMigrationPayload) {
        for stack in payload.all_item_stacks() {
            if stack.item_uid >= self.next_item_uid {
                self.next_item_uid = stack.item_uid.saturating_add(1);
            }
        }
    }

    /// Registers a brand-new player on `shard` at `migration_epoch = 0`.
    pub fn register_player_on_shard(
        &mut self,
        shard: ShardKind,
        mut payload: PlayerMigrationPayload,
    ) -> Result<(), MigrationError> {
        payload.verify_item_conservation()?;
        if let Some(existing) = self.active_shard_of(payload.player_id) {
            return Err(MigrationError::PlayerAlreadyActive {
                player_id: payload.player_id,
                existing_shard: existing,
            });
        }
        if let Some(&tid) = self.prepared_locks.get(&payload.player_id) {
            return Err(MigrationError::TransferAlreadyPending {
                player_id: payload.player_id,
                existing_transfer_id: tid,
            });
        }
        if let Some((&tid, _)) = self
            .in_flight_escrow
            .iter()
            .find(|(_, p)| p.player_id == payload.player_id)
        {
            return Err(MigrationError::TransferAlreadyPending {
                player_id: payload.player_id,
                existing_transfer_id: tid,
            });
        }

        // Reject any item_uid already owned by another player anywhere in the ledger.
        self.ensure_no_uid_collision(payload.player_id, &payload)?;

        payload.source_shard = shard;
        payload.target_shard = shard;
        payload.migration_epoch = 0;
        payload.transfer_id = 0;
        payload.one_time_ticket = 0;
        payload.refresh_conservation_hash();

        let player_id = payload.player_id;
        self.advance_uid_waterline(&payload);
        self.active_by_shard
            .entry(shard_kind_code(shard))
            .or_default()
            .insert(player_id, payload);
        self.committed_epoch_by_player.entry(player_id).or_insert(0);
        self.allocated_epoch_by_player.entry(player_id).or_insert(0);
        self.record_simultaneous_shards_hwm(player_id);
        Ok(())
    }

    /// Updates an active player's authoritative state on their current shard (e.g., after
    /// harvesting lightbulbs or looting earthquake drops in Caves) prior to initiating a transfer.
    pub fn sync_active_player_payload(
        &mut self,
        shard: ShardKind,
        mut payload: PlayerMigrationPayload,
    ) -> Result<(), MigrationError> {
        let player_id = payload.player_id;
        if let Some(&tid) = self.prepared_locks.get(&player_id) {
            return Err(MigrationError::TransferAlreadyPending {
                player_id,
                existing_transfer_id: tid,
            });
        }
        if let Some((&tid, _)) = self
            .in_flight_escrow
            .iter()
            .find(|(_, p)| p.player_id == player_id)
        {
            return Err(MigrationError::TransferAlreadyPending {
                player_id,
                existing_transfer_id: tid,
            });
        }
        if self.active_shard_of(player_id) != Some(shard) {
            return Err(MigrationError::PlayerNotActiveOnSource {
                player_id,
                expected_shard: shard,
            });
        }

        payload.refresh_conservation_hash();
        payload.verify_item_conservation()?;
        self.ensure_no_uid_collision(player_id, &payload)?;

        let current_epoch = self.migration_epoch(player_id);
        payload.source_shard = shard;
        payload.target_shard = shard;
        payload.migration_epoch = current_epoch;
        self.advance_uid_waterline(&payload);

        self.active_by_shard
            .entry(shard_kind_code(shard))
            .or_default()
            .insert(player_id, payload);
        self.record_simultaneous_shards_hwm(player_id);
        Ok(())
    }

    /// Phase 1 (`Prepared`): locks player on `source_shard`, allocates monotonic `transfer_id`
    /// and strictly increasing `migration_epoch`, generates deterministic `one_time_ticket`,
    /// verifies `item_conservation_hash`, and writes a durable WAL `Prepared` entry.
    pub fn prepare_migration(
        &mut self,
        player_id: u64,
        source_shard: ShardKind,
        target_shard: ShardKind,
        target_portal_id: u32,
        tick: u64,
    ) -> Result<u64, MigrationError> {
        if source_shard == target_shard {
            return Err(MigrationError::SameShardTransfer {
                player_id,
                shard: source_shard,
            });
        }
        if let Some(&tid) = self.prepared_locks.get(&player_id) {
            return Err(MigrationError::TransferAlreadyPending {
                player_id,
                existing_transfer_id: tid,
            });
        }
        if let Some((&tid, _)) = self
            .in_flight_escrow
            .iter()
            .find(|(_, p)| p.player_id == player_id)
        {
            return Err(MigrationError::TransferAlreadyPending {
                player_id,
                existing_transfer_id: tid,
            });
        }

        let source_code = shard_kind_code(source_shard);
        let mut payload = self
            .active_by_shard
            .get(&source_code)
            .and_then(|m| m.get(&player_id))
            .cloned()
            .ok_or(MigrationError::PlayerNotActiveOnSource {
                player_id,
                expected_shard: source_shard,
            })?;

        payload.verify_item_conservation()?;

        let transfer_id = self.next_transfer_id;
        self.next_transfer_id = self
            .next_transfer_id
            .checked_add(1)
            .expect("transfer_id space exhausted");

        let next_epoch = self
            .allocated_epoch_by_player
            .get(&player_id)
            .copied()
            .unwrap_or(0)
            .checked_add(1)
            .expect("migration_epoch space exhausted");
        self.allocated_epoch_by_player.insert(player_id, next_epoch);

        let ticket = Self::derive_one_time_ticket(
            player_id,
            transfer_id,
            next_epoch,
            source_shard,
            target_shard,
            tick,
            payload.item_conservation_hash,
        );

        payload.transfer_id = transfer_id;
        payload.migration_epoch = next_epoch;
        payload.source_shard = source_shard;
        payload.target_shard = target_shard;
        payload.target_portal_id = target_portal_id;
        payload.one_time_ticket = ticket;
        payload.refresh_conservation_hash();

        let hash = payload.item_conservation_hash;
        self.prepared_locks.insert(player_id, transfer_id);
        self.wal.push(MigrationWalEntry {
            transfer_id,
            player_id,
            source_shard,
            target_shard,
            migration_epoch: next_epoch,
            phase: MigrationPhase::Prepared,
            item_conservation_hash: hash,
            payload,
            created_tick: tick,
            updated_tick: tick,
            reason: None,
        });

        self.record_simultaneous_shards_hwm(player_id);
        Ok(transfer_id)
    }

    /// Phase 2a (`Prepared -> InFlight`): atomically detaches player from `source_shard`'s active
    /// table into single-owner `in_flight_escrow` so the player is NEVER active on two shards
    /// simultaneously and items exist in exactly one place.
    pub fn begin_in_flight(
        &mut self,
        transfer_id: u64,
        tick: u64,
    ) -> Result<PlayerMigrationPayload, MigrationError> {
        let idx = self
            .wal_index(transfer_id)
            .ok_or(MigrationError::TransferNotFound { transfer_id })?;
        let (phase, player_id, source_shard, epoch) = {
            let e = &self.wal[idx];
            (e.phase, e.player_id, e.source_shard, e.migration_epoch)
        };
        if phase != MigrationPhase::Prepared {
            return Err(MigrationError::InvalidPhaseTransition {
                transfer_id,
                current: phase,
                expected: MigrationPhase::Prepared,
            });
        }
        let committed_epoch = self.migration_epoch(player_id);
        if epoch <= committed_epoch {
            return Err(MigrationError::StaleMigrationEpoch {
                player_id,
                provided: epoch,
                current_epoch: committed_epoch,
            });
        }

        self.wal[idx].payload.verify_item_conservation()?;

        // Atomically remove from source active map and move into in-flight escrow.
        let source_code = shard_kind_code(source_shard);
        let removed = self
            .active_by_shard
            .get_mut(&source_code)
            .and_then(|m| m.remove(&player_id));
        if removed.is_none() {
            return Err(MigrationError::PlayerNotActiveOnSource {
                player_id,
                expected_shard: source_shard,
            });
        }
        self.prepared_locks.remove(&player_id);

        let payload = self.wal[idx].payload.clone();
        self.in_flight_escrow.insert(transfer_id, payload.clone());
        self.wal[idx].phase = MigrationPhase::InFlight;
        self.wal[idx].updated_tick = tick;
        self.record_simultaneous_shards_hwm(player_id);
        Ok(payload)
    }

    /// Phase 2b (`InFlight -> Committed`): validates `one_time_ticket`, monotonic `migration_epoch`,
    /// and `item_conservation_hash`, then promotes the player from escrow into `target_shard`
    /// as the single authoritative owner.
    pub fn commit_migration(
        &mut self,
        transfer_id: u64,
        one_time_ticket: u64,
        tick: u64,
    ) -> Result<PlayerMigrationPayload, MigrationError> {
        let idx = self
            .wal_index(transfer_id)
            .ok_or(MigrationError::TransferNotFound { transfer_id })?;
        let (phase, player_id, target_shard, epoch, expected_ticket) = {
            let e = &self.wal[idx];
            (
                e.phase,
                e.player_id,
                e.target_shard,
                e.migration_epoch,
                e.payload.one_time_ticket,
            )
        };
        if phase != MigrationPhase::InFlight {
            return Err(MigrationError::InvalidPhaseTransition {
                transfer_id,
                current: phase,
                expected: MigrationPhase::InFlight,
            });
        }
        if one_time_ticket != expected_ticket {
            return Err(MigrationError::InvalidOneTimeTicket { transfer_id });
        }
        let committed_epoch = self.migration_epoch(player_id);
        if epoch <= committed_epoch {
            return Err(MigrationError::StaleMigrationEpoch {
                player_id,
                provided: epoch,
                current_epoch: committed_epoch,
            });
        }
        if let Some(existing) = self.active_shard_of(player_id) {
            return Err(MigrationError::PlayerAlreadyActive {
                player_id,
                existing_shard: existing,
            });
        }

        {
            let payload_ref = self
                .in_flight_escrow
                .get(&transfer_id)
                .ok_or(MigrationError::TransferNotFound { transfer_id })?;
            payload_ref.verify_item_conservation()?;
            if payload_ref.item_conservation_hash != self.wal[idx].item_conservation_hash {
                return Err(MigrationError::ItemConservationMismatch {
                    expected: self.wal[idx].item_conservation_hash,
                    actual: payload_ref.item_conservation_hash,
                });
            }
        }
        let payload = self
            .in_flight_escrow
            .remove(&transfer_id)
            .ok_or(MigrationError::TransferNotFound { transfer_id })?;

        let target_code = shard_kind_code(target_shard);
        self.active_by_shard
            .entry(target_code)
            .or_default()
            .insert(player_id, payload.clone());
        self.committed_epoch_by_player.insert(player_id, epoch);
        self.wal[idx].phase = MigrationPhase::Committed;
        self.wal[idx].updated_tick = tick;
        self.record_simultaneous_shards_hwm(player_id);
        Ok(payload)
    }

    /// Aborts a `Prepared` or `InFlight` transfer cleanly back to `source_shard` with zero item
    /// loss and zero duplication. The aborted epoch stays burned in `allocated_epoch_by_player`
    /// so stale packets from the failed attempt can never replay.
    pub fn rollback_migration(
        &mut self,
        transfer_id: u64,
        reason: impl Into<String>,
        tick: u64,
    ) -> Result<PlayerMigrationPayload, MigrationError> {
        let idx = self
            .wal_index(transfer_id)
            .ok_or(MigrationError::TransferNotFound { transfer_id })?;
        let (phase, player_id, source_shard) = {
            let e = &self.wal[idx];
            (e.phase, e.player_id, e.source_shard)
        };

        let restored = match phase {
            MigrationPhase::Prepared => {
                let source_code = shard_kind_code(source_shard);
                let restored = self
                    .active_by_shard
                    .get(&source_code)
                    .and_then(|m| m.get(&player_id))
                    .cloned()
                    .ok_or(MigrationError::PlayerNotActiveOnSource {
                        player_id,
                        expected_shard: source_shard,
                    })?;
                self.prepared_locks.remove(&player_id);
                restored
            }
            MigrationPhase::InFlight => {
                {
                    let payload_ref = self
                        .in_flight_escrow
                        .get(&transfer_id)
                        .ok_or(MigrationError::TransferNotFound { transfer_id })?;
                    payload_ref.verify_item_conservation()?;
                }
                let mut payload = self
                    .in_flight_escrow
                    .remove(&transfer_id)
                    .ok_or(MigrationError::TransferNotFound { transfer_id })?;
                let last_committed = self.migration_epoch(player_id);
                payload.source_shard = source_shard;
                payload.target_shard = source_shard;
                payload.migration_epoch = last_committed;
                payload.transfer_id = 0;
                payload.one_time_ticket = 0;
                payload.refresh_conservation_hash();

                let source_code = shard_kind_code(source_shard);
                self.active_by_shard
                    .entry(source_code)
                    .or_default()
                    .insert(player_id, payload.clone());
                payload
            }
            MigrationPhase::Committed | MigrationPhase::RolledBack => {
                return Err(MigrationError::InvalidPhaseTransition {
                    transfer_id,
                    current: phase,
                    expected: MigrationPhase::InFlight,
                });
            }
        };

        self.wal[idx].phase = MigrationPhase::RolledBack;
        self.wal[idx].updated_tick = tick;
        self.wal[idx].reason = Some(reason.into());
        self.record_simultaneous_shards_hwm(player_id);
        Ok(restored)
    }

    /// Deterministic crash recovery when `crashed_shard` dies and cold-restarts.
    ///
    /// - Any `InFlight` transfer targeting (or sourced from) `crashed_shard` has NOT committed:
    ///   escrow staging is purged and the player is atomically rolled back to `Active` on
    ///   `source_shard` with exact item conservation and zero stuck `InFlight` locks.
    /// - Any `Prepared` transfer involving `crashed_shard` is rolled back cleanly, releasing
    ///   source locks.
    ///
    /// Returns the sorted list of rolled-back `transfer_id`s.
    pub fn recover_from_shard_crash(
        &mut self,
        crashed_shard: ShardKind,
        tick: u64,
    ) -> Result<Vec<u64>, MigrationError> {
        let targets: Vec<(u64, MigrationPhase, bool)> = self
            .wal
            .iter()
            .filter(|e| {
                !e.phase.is_terminal()
                    && (e.target_shard == crashed_shard || e.source_shard == crashed_shard)
            })
            .map(|e| (e.transfer_id, e.phase, e.target_shard == crashed_shard))
            .collect();

        let mut rolled_back = Vec::with_capacity(targets.len());
        for (transfer_id, phase, target_died) in targets {
            let reason = match (phase, target_died) {
                (MigrationPhase::InFlight, true) => "target_shard_crashed_in_flight",
                (MigrationPhase::InFlight, false) => "source_shard_crashed_in_flight",
                (MigrationPhase::Prepared, true) => "target_shard_crashed_while_prepared",
                (MigrationPhase::Prepared, false) => "source_shard_crashed_while_prepared",
                _ => "shard_crash_recovery",
            };
            self.rollback_migration(transfer_id, reason, tick)?;
            rolled_back.push(transfer_id);
        }

        // Verify post-recovery integrity strictly.
        self.verify_all_invariants()?;
        Ok(rolled_back)
    }

    pub fn active_shards_for_player(&self, player_id: u64) -> Vec<ShardKind> {
        let mut shards = Vec::new();
        for (&code, map) in &self.active_by_shard {
            if map.contains_key(&player_id) {
                if let Some(kind) = shard_kind_from_code(code) {
                    shards.push(kind);
                }
            }
        }
        shards
    }

    pub fn active_shard_of(&self, player_id: u64) -> Option<ShardKind> {
        self.active_shards_for_player(player_id).into_iter().next()
    }

    pub fn active_player(&self, shard: ShardKind, player_id: u64) -> Option<&PlayerMigrationPayload> {
        self.active_by_shard
            .get(&shard_kind_code(shard))
            .and_then(|m| m.get(&player_id))
    }

    pub fn migration_epoch(&self, player_id: u64) -> u64 {
        self.committed_epoch_by_player
            .get(&player_id)
            .copied()
            .unwrap_or(0)
    }

    pub fn highest_allocated_epoch(&self, player_id: u64) -> u64 {
        self.allocated_epoch_by_player
            .get(&player_id)
            .copied()
            .unwrap_or(0)
    }

    pub fn wal_entry(&self, transfer_id: u64) -> Option<&MigrationWalEntry> {
        self.wal.iter().find(|e| e.transfer_id == transfer_id)
    }

    pub fn wal_entries(&self) -> &[MigrationWalEntry] {
        &self.wal
    }

    pub fn max_simultaneous_shards_for_player(&self) -> usize {
        self.max_simultaneous_shards_seen
    }

    pub fn has_in_flight_transfers(&self) -> bool {
        !self.in_flight_escrow.is_empty()
    }

    /// Counts any duplicate `item_uid`s across all active shards AND in-flight escrow.
    /// Must always equal `0`.
    pub fn duplicate_item_uid_count(&self) -> usize {
        let mut seen = BTreeSet::new();
        let mut dupes = 0usize;
        for players in self.active_by_shard.values() {
            for payload in players.values() {
                for stack in payload.all_item_stacks() {
                    if !seen.insert(stack.item_uid) {
                        dupes += 1;
                    }
                }
            }
        }
        for payload in self.in_flight_escrow.values() {
            for stack in payload.all_item_stacks() {
                if !seen.insert(stack.item_uid) {
                    dupes += 1;
                }
            }
        }
        dupes
    }

    /// Global item count per `item_kind` across all active shards + in-flight escrow.
    pub fn global_item_counts_by_kind(&self) -> BTreeMap<u16, u64> {
        let mut totals = BTreeMap::new();
        for players in self.active_by_shard.values() {
            for payload in players.values() {
                for (kind, qty) in payload.item_counts_by_kind() {
                    *totals.entry(kind).or_insert(0) += qty;
                }
            }
        }
        for payload in self.in_flight_escrow.values() {
            for (kind, qty) in payload.item_counts_by_kind() {
                *totals.entry(kind).or_insert(0) += qty;
            }
        }
        totals
    }

    /// Verifies every hard Stage 5 migration invariant and returns an audit report.
    pub fn verify_all_invariants(&self) -> Result<MigrationAuditReport, MigrationError> {
        if self.max_simultaneous_shards_seen > 1 {
            return Err(MigrationError::InvariantViolation(format!(
                "max_simultaneous_shards_for_player {} > 1",
                self.max_simultaneous_shards_seen
            )));
        }

        // Check every active player appears on at most 1 shard and passes item conservation.
        let mut active_players = BTreeSet::new();
        let mut total_items = 0u64;
        for players in self.active_by_shard.values() {
            for (&pid, payload) in players {
                if !active_players.insert(pid) {
                    return Err(MigrationError::InvariantViolation(format!(
                        "player {pid} active on multiple shards simultaneously"
                    )));
                }
                payload.verify_item_conservation()?;
                total_items += payload.total_item_count();
            }
        }

        // Check in-flight escrow players are NOT also active on any shard.
        for (&tid, payload) in &self.in_flight_escrow {
            if active_players.contains(&payload.player_id) {
                return Err(MigrationError::InvariantViolation(format!(
                    "player {} simultaneously active and in_flight transfer {tid}",
                    payload.player_id
                )));
            }
            payload.verify_item_conservation()?;
            total_items += payload.total_item_count();
        }

        let dupes = self.duplicate_item_uid_count();
        if dupes != 0 {
            return Err(MigrationError::InvariantViolation(format!(
                "detected {dupes} duplicate item_uid(s)"
            )));
        }

        let committed = self
            .wal
            .iter()
            .filter(|e| e.phase == MigrationPhase::Committed)
            .count();
        let rolled_back = self
            .wal
            .iter()
            .filter(|e| e.phase == MigrationPhase::RolledBack)
            .count();
        let stuck_in_flight = self
            .wal
            .iter()
            .filter(|e| e.phase == MigrationPhase::InFlight)
            .count();

        if stuck_in_flight != self.in_flight_escrow.len() {
            return Err(MigrationError::InvariantViolation(format!(
                "WAL InFlight count ({stuck_in_flight}) != escrow count ({})",
                self.in_flight_escrow.len()
            )));
        }

        Ok(MigrationAuditReport {
            max_simultaneous_shards_for_player: self.max_simultaneous_shards_seen,
            duplicate_item_uids: dupes,
            stuck_in_flight_count: stuck_in_flight,
            total_tracked_items: total_items,
            total_committed_migrations: committed,
            total_rolled_back_migrations: rolled_back,
            ledger_digest: self.ledger_digest(),
        })
    }

    /// Deterministic 128-bit digest of the entire migration ledger & WAL.
    pub fn ledger_digest(&self) -> WorldDigest {
        let mut h = DigestHasher::new();
        h.write_str("ODST_SHARD_LEDGER_V09");
        h.write_u64(self.next_transfer_id);
        h.write_u64(self.next_item_uid);
        h.write_u64(self.max_simultaneous_shards_seen as u64);

        for (&shard_code, players) in &self.active_by_shard {
            h.write_u8(shard_code);
            h.write_u32(players.len() as u32);
            for (&pid, payload) in players {
                h.write_u64(pid);
                payload.hash_into(&mut h);
            }
        }

        h.write_u32(self.prepared_locks.len() as u32);
        for (&pid, &tid) in &self.prepared_locks {
            h.write_u64(pid);
            h.write_u64(tid);
        }

        h.write_u32(self.in_flight_escrow.len() as u32);
        for (&tid, payload) in &self.in_flight_escrow {
            h.write_u64(tid);
            payload.hash_into(&mut h);
        }

        h.write_u32(self.committed_epoch_by_player.len() as u32);
        for (&pid, &epoch) in &self.committed_epoch_by_player {
            h.write_u64(pid);
            h.write_u64(epoch);
        }

        h.write_u32(self.allocated_epoch_by_player.len() as u32);
        for (&pid, &epoch) in &self.allocated_epoch_by_player {
            h.write_u64(pid);
            h.write_u64(epoch);
        }

        h.write_u32(self.wal.len() as u32);
        for e in &self.wal {
            h.write_u64(e.transfer_id);
            h.write_u64(e.player_id);
            h.write_u8(shard_kind_code(e.source_shard));
            h.write_u8(shard_kind_code(e.target_shard));
            h.write_u64(e.migration_epoch);
            h.write_u8(e.phase.code());
            h.write_u64(e.item_conservation_hash.lo);
            h.write_u64(e.item_conservation_hash.hi);
            h.write_u64(e.created_tick);
            h.write_u64(e.updated_tick);
            match &e.reason {
                Some(r) => {
                    h.write_u8(1);
                    h.write_str(r);
                }
                None => h.write_u8(0),
            }
        }
        h.finish()
    }

    fn wal_index(&self, transfer_id: u64) -> Option<usize> {
        self.wal.iter().position(|e| e.transfer_id == transfer_id)
    }

    fn record_simultaneous_shards_hwm(&mut self, player_id: u64) {
        let count = self.active_shards_for_player(player_id).len();
        if count > self.max_simultaneous_shards_seen {
            self.max_simultaneous_shards_seen = count;
        }
    }

    fn ensure_no_uid_collision(
        &self,
        owner_player_id: u64,
        candidate: &PlayerMigrationPayload,
    ) -> Result<(), MigrationError> {
        let mut other_uids = BTreeSet::new();
        for players in self.active_by_shard.values() {
            for (&pid, p) in players {
                if pid == owner_player_id {
                    continue;
                }
                for s in p.all_item_stacks() {
                    other_uids.insert(s.item_uid);
                }
            }
        }
        for p in self.in_flight_escrow.values() {
            if p.player_id == owner_player_id {
                continue;
            }
            for s in p.all_item_stacks() {
                other_uids.insert(s.item_uid);
            }
        }
        for s in candidate.all_item_stacks() {
            if other_uids.contains(&s.item_uid) {
                return Err(MigrationError::DuplicateItemUid {
                    item_uid: s.item_uid,
                });
            }
        }
        Ok(())
    }

    fn derive_one_time_ticket(
        player_id: u64,
        transfer_id: u64,
        epoch: u64,
        source: ShardKind,
        target: ShardKind,
        tick: u64,
        conservation: WorldDigest,
    ) -> u64 {
        let mut h = DigestHasher::new();
        h.write_str("ODST_TICKET_V09");
        h.write_u64(player_id);
        h.write_u64(transfer_id);
        h.write_u64(epoch);
        h.write_u8(shard_kind_code(source));
        h.write_u8(shard_kind_code(target));
        h.write_u64(tick);
        h.write_u64(conservation.lo);
        h.write_u64(conservation.hi);
        let d = h.finish();
        (d.lo ^ d.hi.rotate_left(17)) | 1
    }
}

// ---------------------------------------------------------------------------
// Cave Survival Entities, Lighting, Flora, Quakes & Creature StateGraphs
// ---------------------------------------------------------------------------

/// Errors returned by [`CaveWorldState`] interaction methods.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CaveError {
    #[error("player {0} not found in cave world")]
    PlayerNotFound(u64),
    #[error("flower_cave {0} not found")]
    FlowerNotFound(u32),
    #[error("flower_cave {0} has no lightbulbs available")]
    FlowerEmpty(u32),
    #[error("player {player_id} is too far ({distance_tenths} tenths) from target")]
    OutOfRange { player_id: u64, distance_tenths: u32 },
    #[error("player {0} has no lantern")]
    NoLantern(u64),
    #[error("player {player_id} needs {required} lightbulb(s), only has {available}")]
    InsufficientLightbulbs {
        player_id: u64,
        required: u16,
        available: u16,
    },
    #[error("quake drop {0} not found")]
    QuakeDropNotFound(u64),
    #[error("cave-in boulder {0} must be mined before pickup")]
    BoulderNotMined(u64),
    #[error("creature {0} not found or already dead")]
    CreatureNotFound(u32),
}

/// Linked sinkhole / rope exit portal in the cave shard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CavePortal {
    pub portal_id: u32,
    pub target_shard: ShardKind,
    pub target_portal_id: u32,
    pub x: f32,
    pub z: f32,
    /// If true, projects a natural daylight cone after `CAVE_LIGHT_WAKE_TIME` (4.0s).
    pub emits_sinkhole_beam: bool,
}

impl CavePortal {
    pub fn is_beam_awake(&self, sim_time_s: f64) -> bool {
        self.emits_sinkhole_beam && sim_time_s >= tuning::CAVE_LIGHT_WAKE_TIME
    }
}

/// Handheld or ground-placed Lantern driven by official `LANTERN_LIGHTTIME = 468.0`s.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LanternState {
    pub fuel_s: f32,
    pub lit: bool,
    /// When `Some((x, z))`, lantern is placed on the ground emitting a static light pool.
    pub dropped_pos: Option<(f32, f32)>,
}

impl LanternState {
    pub fn new_full() -> Self {
        Self {
            fuel_s: tuning::LANTERN_LIGHTTIME as f32,
            lit: true,
            dropped_pos: None,
        }
    }

    pub fn new(fuel_s: f32, lit: bool) -> Self {
        let clamped = if fuel_s.is_finite() {
            fuel_s.clamp(0.0, tuning::LANTERN_LIGHTTIME as f32)
        } else {
            0.0
        };
        Self {
            fuel_s: clamped,
            lit: lit && clamped > 0.0,
            dropped_pos: None,
        }
    }

    pub fn set_lit(&mut self, lit: bool) -> bool {
        self.lit = lit && self.fuel_s > 0.0;
        self.lit
    }

    pub fn toggle(&mut self) -> bool {
        let next = !self.lit;
        self.set_lit(next)
    }

    /// Refuels lantern with `count` lightbulbs using explicit engine default fraction
    /// (`0.18 * LANTERN_LIGHTTIME = 84.24s` per bulb), clamped to `LANTERN_LIGHTTIME`.
    pub fn refuel_with_lightbulbs(&mut self, count: u16) -> f32 {
        let max_fuel = tuning::LANTERN_LIGHTTIME as f32;
        let per_bulb =
            (tuning::LANTERN_LIGHTTIME * engine_defaults::LIGHTBULB_REFUEL_FRACTION) as f32;
        let before = self.fuel_s;
        self.fuel_s = (self.fuel_s + per_bulb * f32::from(count)).min(max_fuel);
        self.fuel_s - before
    }

    pub fn light_radius(&self) -> f32 {
        if self.lit && self.fuel_s > 0.0 {
            engine_defaults::LANTERN_LIGHT_RADIUS
        } else {
            0.0
        }
    }

    pub fn step(&mut self, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        if self.lit && self.fuel_s > 0.0 {
            self.fuel_s = (self.fuel_s - dt).max(0.0);
            if self.fuel_s <= 0.0 {
                self.lit = false;
            }
        }
    }
}

/// Head-slot Miner Hat driven by official `MINERHAT_LIGHTTIME = 468.0`s.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MinerHatState {
    pub fuel_s: f32,
    pub lit: bool,
}

impl MinerHatState {
    pub fn new_full() -> Self {
        Self {
            fuel_s: tuning::MINERHAT_LIGHTTIME as f32,
            lit: true,
        }
    }

    pub fn new(fuel_s: f32, lit: bool) -> Self {
        let clamped = if fuel_s.is_finite() {
            fuel_s.clamp(0.0, tuning::MINERHAT_LIGHTTIME as f32)
        } else {
            0.0
        };
        Self {
            fuel_s: clamped,
            lit: lit && clamped > 0.0,
        }
    }

    pub fn set_lit(&mut self, lit: bool) -> bool {
        self.lit = lit && self.fuel_s > 0.0;
        self.lit
    }

    pub fn refuel_with_lightbulbs(&mut self, count: u16) -> f32 {
        let max_fuel = tuning::MINERHAT_LIGHTTIME as f32;
        let per_bulb =
            (tuning::MINERHAT_LIGHTTIME * engine_defaults::LIGHTBULB_REFUEL_FRACTION) as f32;
        let before = self.fuel_s;
        self.fuel_s = (self.fuel_s + per_bulb * f32::from(count)).min(max_fuel);
        self.fuel_s - before
    }

    pub fn light_radius(&self) -> f32 {
        if self.lit && self.fuel_s > 0.0 {
            engine_defaults::MINERHAT_LIGHT_RADIUS
        } else {
            0.0
        }
    }

    pub fn step(&mut self, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        if self.lit && self.fuel_s > 0.0 {
            self.fuel_s = (self.fuel_s - dt).max(0.0);
            if self.fuel_s <= 0.0 {
                self.lit = false;
            }
        }
    }
}

/// Static light emitter (campfire, firepit, placed light source) in the cave world.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GroundLightSource {
    pub id: u32,
    pub x: f32,
    pub z: f32,
    pub radius: f32,
    pub fuel_s: f32,
    pub infinite: bool,
}

/// Cave Light Flower (`flower_cave`) yielding harvestable `Lightbulb` items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlowerCave {
    pub id: u32,
    pub x: f32,
    pub z: f32,
    pub bulbs_max: u8,
    pub bulbs_available: u8,
    pub withered: bool,
    pub lit: bool,
    pub light_timer_s: f32,
    pub recharge_timer_s: f32,
    pub regrow_timer_s: f32,
}

impl FlowerCave {
    pub fn new(id: u32, x: f32, z: f32, bulbs_max: u8, withered: bool) -> Self {
        let bulbs = bulbs_max.clamp(1, 3);
        let light_duration = if withered {
            tuning::FLOWER_CAVE_WITHERED_LIGHT_TIME as f32
        } else {
            tuning::FLOWER_CAVE_LIGHT_TIME as f32
        };
        Self {
            id,
            x,
            z,
            bulbs_max: bulbs,
            bulbs_available: bulbs,
            withered,
            lit: true,
            light_timer_s: light_duration,
            recharge_timer_s: 0.0,
            regrow_timer_s: 0.0,
        }
    }

    pub fn active_light_radius(&self) -> f32 {
        if self.lit && self.bulbs_available > 0 {
            engine_defaults::FLOWER_CAVE_LIGHT_RADIUS
        } else {
            0.0
        }
    }

    pub fn step(&mut self, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        if self.bulbs_available == 0 {
            self.lit = false;
            self.regrow_timer_s = (self.regrow_timer_s - dt).max(0.0);
            if self.regrow_timer_s <= 0.0 {
                self.bulbs_available = self.bulbs_max;
                self.lit = true;
                self.light_timer_s = if self.withered {
                    tuning::FLOWER_CAVE_WITHERED_LIGHT_TIME as f32
                } else {
                    tuning::FLOWER_CAVE_LIGHT_TIME as f32
                };
            }
            return;
        }

        if self.lit {
            self.light_timer_s = (self.light_timer_s - dt).max(0.0);
            if self.light_timer_s <= 0.0 {
                self.lit = false;
                self.recharge_timer_s = tuning::FLOWER_CAVE_RECHARGE_TIME as f32;
            }
        } else {
            self.recharge_timer_s = (self.recharge_timer_s - dt).max(0.0);
            if self.recharge_timer_s <= 0.0 {
                self.lit = true;
                self.light_timer_s = if self.withered {
                    tuning::FLOWER_CAVE_WITHERED_LIGHT_TIME as f32
                } else {
                    tuning::FLOWER_CAVE_LIGHT_TIME as f32
                };
            }
        }
    }
}

/// Deterministic earthquake scheduler phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum EarthquakePhase {
    Idle = 0,
    Warning = 1,
    Quaking = 2,
}

impl EarthquakePhase {
    pub const fn code(self) -> u8 {
        self as u8
    }
}

/// Cave earthquake falling debris loot categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum QuakeDropKind {
    Rocks = 0,
    Flint = 1,
    GoldNugget = 2,
    Nitre = 3,
    Marble = 4,
    RedGem = 5,
    BlueGem = 6,
    CaveinBoulder = 7,
}

impl QuakeDropKind {
    pub const fn item_kind(self) -> CaveItemKind {
        match self {
            Self::Rocks => CaveItemKind::Rocks,
            Self::Flint => CaveItemKind::Flint,
            Self::GoldNugget => CaveItemKind::GoldNugget,
            Self::Nitre => CaveItemKind::Nitre,
            Self::Marble => CaveItemKind::Marble,
            Self::RedGem => CaveItemKind::RedGem,
            Self::BlueGem => CaveItemKind::BlueGem,
            Self::CaveinBoulder => CaveItemKind::CaveinBoulder,
        }
    }
}

/// Falling debris shadow warning prior to impact.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FallingDebris {
    pub id: u64,
    pub x: f32,
    pub z: f32,
    pub kind: QuakeDropKind,
    pub impact_timer_s: f32,
}

/// Landed earthquake debris loot on the cave floor.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct QuakeDrop {
    pub id: u64,
    pub x: f32,
    pub z: f32,
    pub kind: QuakeDropKind,
    pub item_uid: u64,
    /// Nonzero (`CAVEIN_BOULDER_MINE = 3`) for cave-in boulders requiring pickaxe strikes.
    pub mine_hits_remaining: u8,
}

/// Deterministic PRNG-driven cave earthquake scheduler (`Idle -> Warning -> Quaking -> Idle`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EarthquakeScheduler {
    pub phase: EarthquakePhase,
    pub phase_timer_s: f32,
    pub drop_accumulator_s: f32,
    pub frequency_multiplier: f32,
    pub warning_duration_s: f32,
    pub quake_duration_s: f32,
    pub cooldown_duration_s: f32,
    pub drop_interval_s: f32,
    pub quake_count: u32,
    pub total_drops_spawned: u64,
    pub blocked_drops_count: u64,
    pub next_debris_id: u64,
    pub quake_blockers: Vec<(f32, f32)>,
    pub pending_debris: Vec<FallingDebris>,
    pub landed_drops: Vec<QuakeDrop>,
}

impl Default for EarthquakeScheduler {
    fn default() -> Self {
        Self::new_with_initial_cooldown(engine_defaults::QUAKE_COOLDOWN_SECONDS)
    }
}

impl EarthquakeScheduler {
    pub fn new_with_initial_cooldown(initial_cooldown_s: f32) -> Self {
        let sanitized_cd = if initial_cooldown_s.is_finite() {
            initial_cooldown_s.max(0.0)
        } else {
            engine_defaults::QUAKE_COOLDOWN_SECONDS
        };
        Self {
            phase: EarthquakePhase::Idle,
            phase_timer_s: sanitized_cd,
            drop_accumulator_s: 0.0,
            frequency_multiplier: tuning::QUAKE_FREQUENCY_MULTIPLIER as f32,
            warning_duration_s: engine_defaults::QUAKE_WARNING_SECONDS,
            quake_duration_s: engine_defaults::QUAKE_ACTIVE_SECONDS,
            cooldown_duration_s: engine_defaults::QUAKE_COOLDOWN_SECONDS,
            drop_interval_s: engine_defaults::QUAKE_DROP_INTERVAL_SECONDS,
            quake_count: 0,
            total_drops_spawned: 0,
            blocked_drops_count: 0,
            next_debris_id: 1,
            quake_blockers: Vec::new(),
            pending_debris: Vec::new(),
            landed_drops: Vec::new(),
        }
    }

    pub fn add_quake_blocker(&mut self, x: f32, z: f32) {
        self.quake_blockers.push((x, z));
    }

    pub fn is_blocked_at(&self, x: f32, z: f32) -> bool {
        let range = tuning::QUAKE_BLOCKER_RANGE as f32;
        let range_sq = range * range;
        self.quake_blockers
            .iter()
            .any(|&(bx, bz)| dist_sq(x, z, bx, bz) <= range_sq)
    }

    /// Forces immediate transition into `Warning` phase for deterministic scenarios/tests.
    pub fn trigger_warning_now(&mut self) {
        self.phase = EarthquakePhase::Warning;
        self.phase_timer_s = self.warning_duration_s;
        self.drop_accumulator_s = 0.0;
    }

    fn pick_drop_kind(rng: &mut CaveRng) -> QuakeDropKind {
        // Weighted deterministic cave loot table covering rocks, flint, gold, nitre, marble,
        // red/blue gems, and cave-in boulders.
        match rng.next_u32_bounded(100) {
            0..=35 => QuakeDropKind::Rocks,
            36..=58 => QuakeDropKind::Flint,
            59..=72 => QuakeDropKind::GoldNugget,
            73..=80 => QuakeDropKind::Nitre,
            81..=86 => QuakeDropKind::Marble,
            87..=91 => QuakeDropKind::RedGem,
            92..=95 => QuakeDropKind::BlueGem,
            _ => QuakeDropKind::CaveinBoulder,
        }
    }

    /// Computes earthquake structural damage to a rope bridge over `elapsed_quake_s` using
    /// verified oracle constants `ROPEBRIDGE_EARTHQUAKE_DAMAGE_TAKEN` and `ROPEBRIDGE_EARTHQUAKE_TIMETOBREAK`.
    pub fn ropebridge_quake_damage(elapsed_quake_s: f32) -> f32 {
        if elapsed_quake_s.is_finite()
            && elapsed_quake_s >= tuning::ROPEBRIDGE_EARTHQUAKE_TIMETOBREAK as f32
        {
            tuning::ROPEBRIDGE_EARTHQUAKE_DAMAGE_TAKEN as f32
        } else {
            0.0
        }
    }
}

/// Ground loot item dropped by creatures or stolen by monkeys.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GroundLootItem {
    pub drop_id: u64,
    pub x: f32,
    pub z: f32,
    pub stack: MigratedItemStack,
}

// ---------------------------------------------------------------------------
// Cave Creature StateGraphs: Bat, Depths Worm, Splumonkey
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum BatSpawnerKind {
    BatCave = 0,
    CaveEntrance = 1,
}

impl BatSpawnerKind {
    pub const fn max_children(self) -> u8 {
        match self {
            Self::BatCave => tuning::BATCAVE_MAX_CHILDREN as u8,
            Self::CaveEntrance => tuning::CAVE_ENTRANCE_BATS_MAX_CHILDREN as u8,
        }
    }

    pub const fn regen_period_s(self) -> f32 {
        match self {
            Self::BatCave => tuning::BATCAVE_REGEN_PERIOD as f32,
            Self::CaveEntrance => tuning::CAVE_ENTRANCE_BATS_REGEN_PERIOD as f32,
        }
    }

    pub const fn spawn_period_s(self) -> f32 {
        match self {
            Self::BatCave => tuning::BATCAVE_SPAWN_PERIOD as f32,
            Self::CaveEntrance => tuning::CAVE_ENTRANCE_BATS_SPAWN_PERIOD as f32,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatSpawner {
    pub id: u32,
    pub kind: BatSpawnerKind,
    pub x: f32,
    pub z: f32,
    pub stored_children: u8,
    pub active_children: u8,
    pub regen_timer_s: f32,
    pub spawn_timer_s: f32,
}

impl BatSpawner {
    pub fn new(id: u32, kind: BatSpawnerKind, x: f32, z: f32) -> Self {
        Self {
            id,
            kind,
            x,
            z,
            stored_children: kind.max_children(),
            active_children: 0,
            regen_timer_s: kind.regen_period_s(),
            spawn_timer_s: kind.spawn_period_s(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum BatState {
    Idle,
    Chase { target_player: u64 },
    AttackCooldown { target_player: u64, timer_s: f32 },
    Escape { timer_s: f32 },
    Dead,
}

impl BatState {
    fn tag(&self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::Chase { .. } => 1,
            Self::AttackCooldown { .. } => 2,
            Self::Escape { .. } => 3,
            Self::Dead => 4,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatEntity {
    pub id: u32,
    pub spawner_id: Option<u32>,
    pub home_x: f32,
    pub home_z: f32,
    pub x: f32,
    pub z: f32,
    pub hp: f32,
    pub state: BatState,
}

impl BatEntity {
    pub fn new(id: u32, x: f32, z: f32, spawner_id: Option<u32>) -> Self {
        Self {
            id,
            spawner_id,
            home_x: x,
            home_z: z,
            x,
            z,
            hp: tuning::BAT_HEALTH as f32,
            state: BatState::Idle,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum DepthWormState {
    Burrowed { lure_cooldown_s: f32 },
    Lure { remaining_s: f32 },
    EmergeAmbush { target_player: u64, timer_s: f32 },
    Chase { target_player: u64, chase_elapsed_s: f32 },
    AttackWindup { target_player: u64, timer_s: f32 },
    AttackCooldown { target_player: u64, timer_s: f32 },
    EatCooldown { timer_s: f32 },
    Dead,
}

impl DepthWormState {
    fn tag(&self) -> u8 {
        match self {
            Self::Burrowed { .. } => 0,
            Self::Lure { .. } => 1,
            Self::EmergeAmbush { .. } => 2,
            Self::Chase { .. } => 3,
            Self::AttackWindup { .. } => 4,
            Self::AttackCooldown { .. } => 5,
            Self::EatCooldown { .. } => 6,
            Self::Dead => 7,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DepthWormEntity {
    pub id: u32,
    pub home_x: f32,
    pub home_z: f32,
    pub x: f32,
    pub z: f32,
    pub hp: f32,
    pub state: DepthWormState,
}

impl DepthWormEntity {
    pub fn new(id: u32, x: f32, z: f32) -> Self {
        Self {
            id,
            home_x: x,
            home_z: z,
            x,
            z,
            hp: tuning::WORM_HEALTH as f32,
            state: DepthWormState::Burrowed {
                lure_cooldown_s: tuning::WORM_LURE_COOLDOWN as f32,
            },
        }
    }

    /// Emits a glow-berry light radius (`WORMLIGHT_RADIUS = 3.0`) while actively luring.
    pub fn lure_light_radius(&self) -> f32 {
        match self.state {
            DepthWormState::Lure { .. } => tuning::WORMLIGHT_RADIUS as f32,
            _ => 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum MonkeyState {
    Wander,
    StealItem { target_drop_id: u64 },
    Chase { target_player: u64 },
    AttackCooldown { target_player: u64, timer_s: f32 },
    Flee { threat_x: f32, threat_z: f32, timer_s: f32 },
    Dead,
}

impl MonkeyState {
    fn tag(&self) -> u8 {
        match self {
            Self::Wander => 0,
            Self::StealItem { .. } => 1,
            Self::Chase { .. } => 2,
            Self::AttackCooldown { .. } => 3,
            Self::Flee { .. } => 4,
            Self::Dead => 5,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonkeyEntity {
    pub id: u32,
    pub home_x: f32,
    pub home_z: f32,
    pub x: f32,
    pub z: f32,
    pub hp: f32,
    pub hostile_to: Option<u64>,
    pub state: MonkeyState,
    pub stolen_items: Vec<MigratedItemStack>,
}

impl MonkeyEntity {
    pub fn new(id: u32, x: f32, z: f32) -> Self {
        Self {
            id,
            home_x: x,
            home_z: z,
            x,
            z,
            hp: tuning::MONKEY_HEALTH as f32,
            hostile_to: None,
            state: MonkeyState::Wander,
            stolen_items: Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Cave Player State & Events
// ---------------------------------------------------------------------------

/// Authoritative cave survival state for a player inside `ShardKind::Caves`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CavePlayerState {
    pub player_id: u64,
    pub x: f32,
    pub z: f32,
    pub vitals: PlayerVitalsSnapshot,
    pub temperature: f32,
    pub insane: bool,
    pub darkness_seconds: f32,
    pub charlie_warned: bool,
    pub tech: TechProgressSnapshot,
    pub lantern: Option<LanternState>,
    pub miner_hat: Option<MinerHatState>,
    pub wormlight_s: f32,
    pub inventory: Vec<MigratedItemStack>,
    pub backpack: Vec<MigratedItemStack>,
    pub equipment: EquipmentSnapshot,
}

impl CavePlayerState {
    pub fn new(player_id: u64, x: f32, z: f32) -> Self {
        Self {
            player_id,
            x,
            z,
            vitals: PlayerVitalsSnapshot::default(),
            temperature: 15.0,
            insane: false,
            darkness_seconds: 0.0,
            charlie_warned: false,
            tech: TechProgressSnapshot::default(),
            lantern: None,
            miner_hat: None,
            wormlight_s: 0.0,
            inventory: Vec::new(),
            backpack: Vec::new(),
            equipment: EquipmentSnapshot::default(),
        }
    }

    pub fn is_alive(&self) -> bool {
        self.vitals.hp > 0.0
    }

    pub fn has_meat_in_inventory(&self) -> bool {
        self.inventory
            .iter()
            .chain(self.backpack.iter())
            .any(|s| CaveItemKind::is_meat_code(s.item_kind))
    }

    /// Exports this cave player's authoritative state into a sealed [`PlayerMigrationPayload`].
    pub fn to_migration_payload(
        &self,
        source_shard: ShardKind,
        day: u32,
        phase_time: f32,
    ) -> PlayerMigrationPayload {
        let mut equipment = self.equipment;
        if let Some(lantern) = self.lantern {
            equipment.lantern_fuel_s = lantern.fuel_s;
            equipment.lantern_lit = lantern.lit;
        } else {
            equipment.lantern_fuel_s = 0.0;
            equipment.lantern_lit = false;
        }
        if let Some(hat) = self.miner_hat {
            equipment.miner_hat_fuel_s = hat.fuel_s;
            equipment.miner_hat_lit = hat.lit;
        } else {
            equipment.miner_hat_fuel_s = 0.0;
            equipment.miner_hat_lit = false;
        }
        equipment.wormlight_s = if self.wormlight_s.is_finite() {
            self.wormlight_s
                .clamp(0.0, tuning::WORMLIGHT_DURATION as f32)
        } else {
            0.0
        };
        PlayerMigrationPayload::new(
            self.player_id,
            source_shard,
            self.vitals,
            self.temperature,
            self.inventory.clone(),
            self.backpack.clone(),
            equipment,
            self.tech,
            day,
            phase_time,
        )
    }

    /// Hydrates a [`CavePlayerState`] from a verified [`PlayerMigrationPayload`] upon arriving in Caves.
    pub fn from_migration_payload(
        payload: &PlayerMigrationPayload,
        spawn_x: f32,
        spawn_z: f32,
    ) -> Result<Self, MigrationError> {
        payload.verify_item_conservation()?;
        let lantern = payload
            .equipment
            .hands
            .filter(|s| s.item_kind == CaveItemKind::Lantern.code())
            .map(|_| {
                LanternState::new(
                    payload.equipment.lantern_fuel_s,
                    payload.equipment.lantern_lit,
                )
            });
        let miner_hat = payload
            .equipment
            .head
            .filter(|s| s.item_kind == CaveItemKind::MinerHat.code())
            .map(|_| {
                MinerHatState::new(
                    payload.equipment.miner_hat_fuel_s,
                    payload.equipment.miner_hat_lit,
                )
            });
        let wormlight_s = if payload.equipment.wormlight_s.is_finite() {
            payload
                .equipment
                .wormlight_s
                .clamp(0.0, tuning::WORMLIGHT_DURATION as f32)
        } else {
            0.0
        };
        let mut equipment = payload.equipment;
        equipment.lantern_fuel_s = lantern.map(|l| l.fuel_s).unwrap_or(0.0);
        equipment.lantern_lit = lantern.map(|l| l.lit).unwrap_or(false);
        equipment.miner_hat_fuel_s = miner_hat.map(|m| m.fuel_s).unwrap_or(0.0);
        equipment.miner_hat_lit = miner_hat.map(|m| m.lit).unwrap_or(false);
        equipment.wormlight_s = wormlight_s;
        let sanity_ratio = if payload.vitals.max_sanity > 0.0 {
            f64::from(payload.vitals.sanity / payload.vitals.max_sanity)
        } else {
            1.0
        };
        Ok(Self {
            player_id: payload.player_id,
            x: spawn_x,
            z: spawn_z,
            vitals: payload.vitals,
            temperature: payload.temperature,
            insane: sanity_ratio <= tuning::SANITY_BECOME_INSANE_THRESH,
            darkness_seconds: 0.0,
            charlie_warned: false,
            tech: payload.tech,
            lantern,
            miner_hat,
            wormlight_s,
            inventory: payload.inventory.clone(),
            backpack: payload.backpack.clone(),
            equipment,
        })
    }
}

/// Deterministic simulation events emitted by [`CaveWorldState::step`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CaveEvent {
    CharlieWarning { player_id: u64 },
    CharlieAttack { player_id: u64, damage: f32 },
    EarthquakeWarning,
    EarthquakeStarted { quake_number: u32 },
    EarthquakeEnded { quake_number: u32 },
    QuakeDebrisLanded { drop_id: u64, kind: QuakeDropKind, x: f32, z: f32 },
    QuakeDebrisHitPlayer { player_id: u64, drop_id: u64, damage: f32 },
    BatSpawned { bat_id: u32, spawner_id: u32 },
    BatAttackedPlayer { bat_id: u32, player_id: u64, damage: f32 },
    BatKilled { bat_id: u32, killer_player: Option<u64> },
    WormEmerged { worm_id: u32, target_player: u64 },
    WormAttackedPlayer { worm_id: u32, player_id: u64, damage: f32 },
    WormKilled { worm_id: u32, killer_player: Option<u64> },
    MonkeyStoleItem { monkey_id: u32, item_uid: u64 },
    MonkeyAttackedPlayer { monkey_id: u32, player_id: u64, damage: f32 },
    MonkeyFlungPoop { monkey_id: u32, player_id: u64, hp_damage: f32, sanity_delta: f32 },
    MonkeyKilled { monkey_id: u32, killer_player: Option<u64> },
}

// ---------------------------------------------------------------------------
// CaveWorldState
// ---------------------------------------------------------------------------

/// Complete deterministic pure-Rust Cave Survival World State.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaveWorldState {
    pub seed: u64,
    pub tick: u64,
    pub sim_time_s: f64,
    pub surface_season_temp_c: f32,
    pub surface_rain_rate: f32,
    pub rng: CaveRng,
    pub next_item_uid: u64,
    pub next_creature_id: u32,
    pub next_ground_drop_id: u64,
    pub portals: Vec<CavePortal>,
    pub flower_caves: BTreeMap<u32, FlowerCave>,
    pub ground_lights: BTreeMap<u32, GroundLightSource>,
    pub earthquake: EarthquakeScheduler,
    pub bat_spawners: BTreeMap<u32, BatSpawner>,
    pub bats: BTreeMap<u32, BatEntity>,
    pub worms: BTreeMap<u32, DepthWormEntity>,
    pub monkeys: BTreeMap<u32, MonkeyEntity>,
    pub ground_loot: BTreeMap<u64, GroundLootItem>,
    pub players: BTreeMap<u64, CavePlayerState>,
}

impl CaveWorldState {
    pub fn new(seed: u64) -> Self {
        Self {
            seed,
            tick: 0,
            sim_time_s: 0.0,
            surface_season_temp_c: 20.0,
            surface_rain_rate: 0.0,
            rng: CaveRng::new(seed),
            next_item_uid: 100_000,
            next_creature_id: 1,
            next_ground_drop_id: 1,
            portals: Vec::new(),
            flower_caves: BTreeMap::new(),
            ground_lights: BTreeMap::new(),
            earthquake: EarthquakeScheduler::default(),
            bat_spawners: BTreeMap::new(),
            bats: BTreeMap::new(),
            worms: BTreeMap::new(),
            monkeys: BTreeMap::new(),
            ground_loot: BTreeMap::new(),
            players: BTreeMap::new(),
        }
    }

    /// Preset matching `docs/V09_SPEC.md` §2.2 (`v09_caves_under`): rope exit portal (`101 -> 1`),
    /// `flower_cave` clusters, `batcave`, `worm` patrol further out, `monkey`, and prompt quake.
    pub fn v09_caves_under_preset(seed: u64) -> Self {
        let mut world = Self::new(seed);
        world.portals.push(CavePortal {
            portal_id: 101,
            target_shard: ShardKind::Master,
            target_portal_id: 1,
            x: 0.0,
            z: 0.0,
            emits_sinkhole_beam: true,
        });
        world
            .flower_caves
            .insert(1, FlowerCave::new(1, 5.0, 2.0, 2, false));
        world
            .flower_caves
            .insert(2, FlowerCave::new(2, -6.0, 4.0, 3, false));
        world
            .flower_caves
            .insert(3, FlowerCave::new(3, 12.0, -5.0, 1, true));
        world
            .bat_spawners
            .insert(1, BatSpawner::new(1, BatSpawnerKind::BatCave, 18.0, 0.0));
        world.spawn_worm(35.0, 25.0);
        world.spawn_monkey(-20.0, -18.0);
        world.earthquake = EarthquakeScheduler::new_with_initial_cooldown(10.0);
        world
    }

    /// Ambient sunlight in `ShardKind::Caves` is permanently `0.0`.
    pub const fn ambient_sunlight(&self) -> f32 {
        0.0
    }

    /// Cave ambient temperature scaled around `CAVES_TEMP_LOCUS` by `CAVES_TEMP_MULT = 0.6`.
    pub fn cave_ambient_temperature(&self) -> f32 {
        let locus = tuning::CAVES_TEMP_LOCUS as f32;
        let mult = tuning::CAVES_TEMP_MULT as f32;
        locus + (self.surface_season_temp_c - locus) * mult
    }

    /// Cave moisture rate scaled by `CAVES_MOISTURE_MULT = 3.0`.
    pub fn cave_moisture_rate(&self) -> f32 {
        self.surface_rain_rate * (tuning::CAVES_MOISTURE_MULT as f32)
    }

    pub fn allocate_item_uid(&mut self) -> u64 {
        let uid = self.next_item_uid;
        self.next_item_uid = self.next_item_uid.checked_add(1).expect("item_uid overflow");
        uid
    }

    pub fn add_player(&mut self, player: CavePlayerState) {
        for s in player
            .inventory
            .iter()
            .chain(player.backpack.iter())
            .chain(player.equipment.hands.iter())
            .chain(player.equipment.head.iter())
            .chain(player.equipment.body.iter())
        {
            if s.item_uid >= self.next_item_uid {
                self.next_item_uid = s.item_uid.saturating_add(1);
            }
        }
        self.players.insert(player.player_id, player);
    }

    pub fn remove_player(&mut self, player_id: u64) -> Option<CavePlayerState> {
        self.players.remove(&player_id)
    }

    pub fn move_player(&mut self, player_id: u64, x: f32, z: f32) -> Result<(), CaveError> {
        let p = self
            .players
            .get_mut(&player_id)
            .ok_or(CaveError::PlayerNotFound(player_id))?;
        if x.is_finite() && z.is_finite() {
            p.x = x;
            p.z = z;
        }
        Ok(())
    }

    pub fn spawn_bat(&mut self, x: f32, z: f32, spawner_id: Option<u32>) -> u32 {
        let id = self.next_creature_id;
        self.next_creature_id += 1;
        self.bats.insert(id, BatEntity::new(id, x, z, spawner_id));
        id
    }

    pub fn spawn_worm(&mut self, x: f32, z: f32) -> u32 {
        let id = self.next_creature_id;
        self.next_creature_id += 1;
        self.worms.insert(id, DepthWormEntity::new(id, x, z));
        id
    }

    pub fn spawn_monkey(&mut self, x: f32, z: f32) -> u32 {
        let id = self.next_creature_id;
        self.next_creature_id += 1;
        self.monkeys.insert(id, MonkeyEntity::new(id, x, z));
        id
    }

    pub fn spawn_ground_loot(&mut self, x: f32, z: f32, stack: MigratedItemStack) -> u64 {
        if stack.item_uid >= self.next_item_uid {
            self.next_item_uid = stack.item_uid.saturating_add(1);
        }
        let drop_id = self.next_ground_drop_id;
        self.next_ground_drop_id += 1;
        self.ground_loot
            .insert(drop_id, GroundLootItem { drop_id, x, z, stack });
        drop_id
    }

    /// Returns `true` if `(x, z)` is illuminated by any active cave light source.
    pub fn is_point_in_light(&self, x: f32, z: f32) -> bool {
        // 1. Sinkhole daylight beams (awake after CAVE_LIGHT_WAKE_TIME = 4.0s).
        let sink_r2 = engine_defaults::SINKHOLE_LIGHT_RADIUS * engine_defaults::SINKHOLE_LIGHT_RADIUS;
        for portal in &self.portals {
            if portal.is_beam_awake(self.sim_time_s) && dist_sq(x, z, portal.x, portal.z) <= sink_r2 {
                return true;
            }
        }

        // 2. Lit flower_cave clusters.
        for flower in self.flower_caves.values() {
            let r = flower.active_light_radius();
            if r > 0.0 && dist_sq(x, z, flower.x, flower.z) <= r * r {
                return true;
            }
        }

        // 3. Static ground lights (campfires/firepits).
        for light in self.ground_lights.values() {
            if light.radius > 0.0
                && (light.infinite || light.fuel_s > 0.0)
                && dist_sq(x, z, light.x, light.z) <= light.radius * light.radius
            {
                return true;
            }
        }

        // 4. Player-carried or ground-placed lanterns, miner hats, and wormlight buffs.
        for p in self.players.values() {
            if !p.is_alive() {
                continue;
            }
            if let Some(lantern) = p.lantern {
                let r = lantern.light_radius();
                if r > 0.0 {
                    let (lx, lz) = lantern.dropped_pos.unwrap_or((p.x, p.z));
                    if dist_sq(x, z, lx, lz) <= r * r {
                        return true;
                    }
                }
            }
            if let Some(hat) = p.miner_hat {
                let r = hat.light_radius();
                if r > 0.0 && dist_sq(x, z, p.x, p.z) <= r * r {
                    return true;
                }
            }
            if p.wormlight_s > 0.0 {
                let r = tuning::WORMLIGHT_RADIUS as f32;
                if dist_sq(x, z, p.x, p.z) <= r * r {
                    return true;
                }
            }
        }

        // 5. Depths worm glowing lure (`WORMLIGHT_RADIUS = 3.0`).
        for worm in self.worms.values() {
            let r = worm.lure_light_radius();
            if r > 0.0 && dist_sq(x, z, worm.x, worm.z) <= r * r {
                return true;
            }
        }

        false
    }

    /// Returns `true` if `player_id` is currently illuminated inside the cave.
    pub fn player_in_light(&self, player_id: u64) -> bool {
        self.players
            .get(&player_id)
            .map(|p| self.is_point_in_light(p.x, p.z))
            .unwrap_or(false)
    }

    /// Harvests all available `Lightbulb`s from `flower_id` into `player_id`'s inventory.
    pub fn harvest_flower_cave(
        &mut self,
        player_id: u64,
        flower_id: u32,
    ) -> Result<u16, CaveError> {
        let (px, pz) = {
            let p = self
                .players
                .get(&player_id)
                .ok_or(CaveError::PlayerNotFound(player_id))?;
            (p.x, p.z)
        };
        let (fx, fz, avail) = {
            let f = self
                .flower_caves
                .get(&flower_id)
                .ok_or(CaveError::FlowerNotFound(flower_id))?;
            (f.x, f.z, f.bulbs_available)
        };
        if avail == 0 {
            return Err(CaveError::FlowerEmpty(flower_id));
        }
        let d = dist_sq(px, pz, fx, fz).sqrt();
        if !d.is_finite() || d > engine_defaults::HARVEST_INTERACT_RADIUS {
            return Err(CaveError::OutOfRange {
                player_id,
                distance_tenths: if d.is_finite() { (d * 10.0) as u32 } else { u32::MAX },
            });
        }

        let harvested = u16::from(avail);
        if let Some(f) = self.flower_caves.get_mut(&flower_id) {
            f.bulbs_available = 0;
            f.lit = false;
            f.regrow_timer_s = tuning::FLOWER_CAVE_REGROW_TIME as f32;
        }

        let uid = self.allocate_item_uid();
        let stack = MigratedItemStack::new(
            uid,
            CaveItemKind::Lightbulb.code(),
            harvested,
            0,
            1000,
        );
        if let Some(p) = self.players.get_mut(&player_id) {
            p.inventory.push(stack);
        }
        Ok(harvested)
    }

    /// Consumes `bulbs_to_consume` `Lightbulb` items from `player_id`'s inventory and refuels
    /// their lantern (clamped to `LANTERN_LIGHTTIME = 468.0`s).
    pub fn refuel_player_lantern(
        &mut self,
        player_id: u64,
        bulbs_to_consume: u16,
    ) -> Result<f32, CaveError> {
        let p = self
            .players
            .get_mut(&player_id)
            .ok_or(CaveError::PlayerNotFound(player_id))?;
        if p.lantern.is_none() {
            return Err(CaveError::NoLantern(player_id));
        }
        let available: u16 = p
            .inventory
            .iter()
            .filter(|s| s.item_kind == CaveItemKind::Lightbulb.code())
            .map(|s| s.count)
            .sum();
        if available < bulbs_to_consume {
            return Err(CaveError::InsufficientLightbulbs {
                player_id,
                required: bulbs_to_consume,
                available,
            });
        }

        let mut remaining = bulbs_to_consume;
        for stack in &mut p.inventory {
            if remaining == 0 {
                break;
            }
            if stack.item_kind == CaveItemKind::Lightbulb.code() {
                let take = stack.count.min(remaining);
                stack.count -= take;
                remaining -= take;
            }
        }
        p.inventory.retain(|s| s.count > 0);

        let added = p
            .lantern
            .as_mut()
            .unwrap()
            .refuel_with_lightbulbs(bulbs_to_consume);
        if let Some(l) = p.lantern {
            p.equipment.lantern_fuel_s = l.fuel_s;
            p.equipment.lantern_lit = l.lit;
        }
        Ok(added)
    }

    /// Toggles or sets whether `player_id`'s lantern is lit.
    pub fn set_player_lantern_lit(
        &mut self,
        player_id: u64,
        lit: bool,
    ) -> Result<bool, CaveError> {
        let p = self
            .players
            .get_mut(&player_id)
            .ok_or(CaveError::PlayerNotFound(player_id))?;
        let lit_now = p
            .lantern
            .as_mut()
            .ok_or(CaveError::NoLantern(player_id))?
            .set_lit(lit);
        p.equipment.lantern_lit = lit_now;
        Ok(lit_now)
    }

    /// Places `player_id`'s lantern on the cave floor at their current position.
    pub fn drop_player_lantern(&mut self, player_id: u64) -> Result<(), CaveError> {
        let p = self
            .players
            .get_mut(&player_id)
            .ok_or(CaveError::PlayerNotFound(player_id))?;
        let (x, z) = (p.x, p.z);
        let lantern = p.lantern.as_mut().ok_or(CaveError::NoLantern(player_id))?;
        lantern.dropped_pos = Some((x, z));
        Ok(())
    }

    /// Applies one pickaxe strike to a cave-in boulder (`CAVEIN_BOULDER_MINE = 3` total hits).
    /// Returns remaining hits (`0` when broken into pickable `Rocks`).
    pub fn mine_cavein_boulder(
        &mut self,
        player_id: u64,
        drop_id: u64,
    ) -> Result<u8, CaveError> {
        if !self.players.contains_key(&player_id) {
            return Err(CaveError::PlayerNotFound(player_id));
        }
        let drop = self
            .earthquake
            .landed_drops
            .iter_mut()
            .find(|d| d.id == drop_id)
            .ok_or(CaveError::QuakeDropNotFound(drop_id))?;
        drop.mine_hits_remaining = drop.mine_hits_remaining.saturating_sub(1);
        if drop.mine_hits_remaining == 0 && drop.kind == QuakeDropKind::CaveinBoulder {
            drop.kind = QuakeDropKind::Rocks;
        }
        Ok(drop.mine_hits_remaining)
    }

    /// Picks up a landed earthquake drop into `player_id`'s inventory preserving its `item_uid`.
    pub fn pickup_quake_drop(
        &mut self,
        player_id: u64,
        drop_id: u64,
    ) -> Result<MigratedItemStack, CaveError> {
        let (px, pz) = {
            let p = self
                .players
                .get(&player_id)
                .ok_or(CaveError::PlayerNotFound(player_id))?;
            (p.x, p.z)
        };
        let pos = self
            .earthquake
            .landed_drops
            .iter()
            .position(|d| d.id == drop_id)
            .ok_or(CaveError::QuakeDropNotFound(drop_id))?;
        let drop = self.earthquake.landed_drops[pos];
        if drop.mine_hits_remaining > 0 {
            return Err(CaveError::BoulderNotMined(drop_id));
        }
        let d = dist_sq(px, pz, drop.x, drop.z).sqrt();
        if !d.is_finite() || d > engine_defaults::PICKUP_RADIUS {
            return Err(CaveError::OutOfRange {
                player_id,
                distance_tenths: if d.is_finite() { (d * 10.0) as u32 } else { u32::MAX },
            });
        }
        self.earthquake.landed_drops.remove(pos);
        let stack = MigratedItemStack::new(drop.item_uid, drop.kind.item_kind().code(), 1, 0, 1000);
        if let Some(p) = self.players.get_mut(&player_id) {
            p.inventory.push(stack);
        }
        Ok(stack)
    }

    /// Deals deterministic melee/ranged damage to a `BatEntity`. Returns `true` if killed.
    pub fn damage_bat(
        &mut self,
        bat_id: u32,
        damage: f32,
        attacker_player: Option<u64>,
    ) -> Result<bool, CaveError> {
        let (killed, bx, bz, spawner_id) = {
            let bat = self
                .bats
                .get_mut(&bat_id)
                .ok_or(CaveError::CreatureNotFound(bat_id))?;
            if bat.state == BatState::Dead {
                return Err(CaveError::CreatureNotFound(bat_id));
            }
            if !damage.is_finite() || damage <= 0.0 {
                return Ok(false);
            }
            bat.hp = (bat.hp - damage).max(0.0);
            if bat.hp <= 0.0 {
                bat.state = BatState::Dead;
                (true, bat.x, bat.z, bat.spawner_id)
            } else {
                if let Some(pid) = attacker_player {
                    bat.state = BatState::Chase { target_player: pid };
                }
                (false, bat.x, bat.z, bat.spawner_id)
            }
        };
        if killed {
            if let Some(sid) = spawner_id {
                if let Some(spawner) = self.bat_spawners.get_mut(&sid) {
                    spawner.active_children = spawner.active_children.saturating_sub(1);
                }
            }
            if let Some(pid) = attacker_player {
                if let Some(p) = self.players.get_mut(&pid) {
                    p.vitals.kills = p.vitals.kills.saturating_add(1);
                }
            }
            let uid = self.allocate_item_uid();
            self.spawn_ground_loot(
                bx,
                bz,
                MigratedItemStack::new(uid, CaveItemKind::Batwing.code(), 1, 0, 1000),
            );
        }
        Ok(killed)
    }

    /// Deals deterministic damage to a `DepthWormEntity`. Returns `true` if killed (drops `WormLight`).
    pub fn damage_worm(
        &mut self,
        worm_id: u32,
        damage: f32,
        attacker_player: Option<u64>,
    ) -> Result<bool, CaveError> {
        let (killed, wx, wz) = {
            let worm = self
                .worms
                .get_mut(&worm_id)
                .ok_or(CaveError::CreatureNotFound(worm_id))?;
            if worm.state == DepthWormState::Dead {
                return Err(CaveError::CreatureNotFound(worm_id));
            }
            if !damage.is_finite() || damage <= 0.0 {
                return Ok(false);
            }
            worm.hp = (worm.hp - damage).max(0.0);
            if worm.hp <= 0.0 {
                worm.state = DepthWormState::Dead;
                (true, worm.x, worm.z)
            } else {
                if let Some(pid) = attacker_player {
                    if matches!(
                        worm.state,
                        DepthWormState::Burrowed { .. } | DepthWormState::Lure { .. }
                    ) {
                        worm.state = DepthWormState::EmergeAmbush {
                            target_player: pid,
                            timer_s: engine_defaults::WORM_EMERGE_SECONDS,
                        };
                    }
                }
                (false, worm.x, worm.z)
            }
        };
        if killed {
            if let Some(pid) = attacker_player {
                if let Some(p) = self.players.get_mut(&pid) {
                    p.vitals.kills = p.vitals.kills.saturating_add(1);
                }
            }
            let uid_light = self.allocate_item_uid();
            self.spawn_ground_loot(
                wx,
                wz,
                MigratedItemStack::new(uid_light, CaveItemKind::WormLight.code(), 1, 0, 1000),
            );
            let uid_meat = self.allocate_item_uid();
            self.spawn_ground_loot(
                wx + 0.5,
                wz,
                MigratedItemStack::new(uid_meat, CaveItemKind::MonsterMeat.code(), 4, 0, 1000),
            );
        }
        Ok(killed)
    }

    /// Deals deterministic damage to a `MonkeyEntity`. On death, drops all stolen items back
    /// on the ground (enforcing zero silent item loss) plus a `CaveBanana`.
    pub fn damage_monkey(
        &mut self,
        monkey_id: u32,
        damage: f32,
        attacker_player: Option<u64>,
    ) -> Result<bool, CaveError> {
        let attacker_pos = attacker_player
            .and_then(|pid| self.players.get(&pid))
            .map(|p| (p.x, p.z));
        let (killed, mx, mz, stolen) = {
            let m = self
                .monkeys
                .get_mut(&monkey_id)
                .ok_or(CaveError::CreatureNotFound(monkey_id))?;
            if m.state == MonkeyState::Dead {
                return Err(CaveError::CreatureNotFound(monkey_id));
            }
            if !damage.is_finite() || damage <= 0.0 {
                return Ok(false);
            }
            m.hp = (m.hp - damage).max(0.0);
            if m.hp <= 0.0 {
                m.state = MonkeyState::Dead;
                (true, m.x, m.z, std::mem::take(&mut m.stolen_items))
            } else {
                m.hostile_to = attacker_player;
                if let Some((tx, tz)) = attacker_pos {
                    m.state = MonkeyState::Flee {
                        threat_x: tx,
                        threat_z: tz,
                        timer_s: engine_defaults::MONKEY_FLEE_SECONDS,
                    };
                }
                (false, m.x, m.z, Vec::new())
            }
        };
        if killed {
            if let Some(pid) = attacker_player {
                if let Some(p) = self.players.get_mut(&pid) {
                    p.vitals.kills = p.vitals.kills.saturating_add(1);
                }
            }
            for stack in stolen {
                self.spawn_ground_loot(mx, mz, stack);
            }
            let uid = self.allocate_item_uid();
            self.spawn_ground_loot(
                mx,
                mz,
                MigratedItemStack::new(uid, CaveItemKind::CaveBanana.code(), 1, 0, 1000),
            );
        }
        Ok(killed)
    }

    /// Advances the entire cave simulation deterministically by fixed `dt` seconds.
    pub fn step(&mut self, dt: f32) -> Vec<CaveEvent> {
        let mut events = Vec::new();
        if !dt.is_finite() || dt <= 0.0 {
            return events;
        }
        self.tick = self.tick.saturating_add(1);
        self.sim_time_s += f64::from(dt);

        // 1. Step flower_cave light/recharge/regrow cycles & ground light fuels.
        for flower in self.flower_caves.values_mut() {
            flower.step(dt);
        }
        for light in self.ground_lights.values_mut() {
            if !light.infinite && light.fuel_s > 0.0 {
                light.fuel_s = (light.fuel_s - dt).max(0.0);
            }
        }

        // 2. Step player lights first, then evaluate cave darkness, sanity drain, hysteresis, & Charlie.
        let ambient_temp = self.cave_ambient_temperature();
        let moisture_rate = self.cave_moisture_rate();
        let player_ids: Vec<u64> = self.players.keys().copied().collect();

        for &pid in &player_ids {
            if let Some(p) = self.players.get_mut(&pid) {
                if let Some(ref mut lantern) = p.lantern {
                    lantern.step(dt);
                    p.equipment.lantern_fuel_s = lantern.fuel_s;
                    p.equipment.lantern_lit = lantern.lit;
                }
                if let Some(ref mut hat) = p.miner_hat {
                    hat.step(dt);
                    p.equipment.miner_hat_fuel_s = hat.fuel_s;
                    p.equipment.miner_hat_lit = hat.lit;
                }
                if p.wormlight_s > 0.0 {
                    p.wormlight_s = (p.wormlight_s - dt).max(0.0);
                }
                p.equipment.wormlight_s = p.wormlight_s;
            }
        }

        for &pid in &player_ids {
            let in_light = self.player_in_light(pid);
            let p = self.players.get_mut(&pid).unwrap();
            if !p.is_alive() {
                continue;
            }

            // Climate approach & cave moisture scaling.
            if ambient_temp.is_finite() {
                p.temperature += (ambient_temp - p.temperature) * (dt * 0.05).min(1.0);
            }
            if moisture_rate.is_finite() && moisture_rate > 0.0 {
                p.vitals.wetness = (p.vitals.wetness + moisture_rate * dt).min(100.0);
            }

            // Perpetual cave sanity drain & Charlie darkness rule.
            if in_light {
                p.vitals.sanity =
                    (p.vitals.sanity + (tuning::SANITY_NIGHT_LIGHT as f32) * dt).max(0.0);
                p.darkness_seconds = 0.0;
                p.charlie_warned = false;
            } else {
                p.vitals.sanity =
                    (p.vitals.sanity + (tuning::SANITY_NIGHT_DARK as f32) * dt).max(0.0);
                p.darkness_seconds += dt;
                if !p.charlie_warned && p.darkness_seconds >= engine_defaults::CHARLIE_WARN_SECONDS
                {
                    p.charlie_warned = true;
                    events.push(CaveEvent::CharlieWarning { player_id: pid });
                }
                if p.darkness_seconds >= engine_defaults::CHARLIE_ATTACK_SECONDS {
                    let dmg = engine_defaults::CHARLIE_DAMAGE;
                    p.vitals.hp = (p.vitals.hp - dmg).max(0.0);
                    p.vitals.charlie_hits = p.vitals.charlie_hits.saturating_add(1);
                    p.darkness_seconds = 0.0;
                    p.charlie_warned = false;
                    events.push(CaveEvent::CharlieAttack {
                        player_id: pid,
                        damage: dmg,
                    });
                }
            }

            // Shadow insanity hysteresis (`0.15` enter / `0.175` exit).
            if p.vitals.max_sanity > 0.0 {
                let ratio = f64::from(p.vitals.sanity / p.vitals.max_sanity);
                if !p.insane && ratio <= tuning::SANITY_BECOME_INSANE_THRESH {
                    p.insane = true;
                } else if p.insane && ratio >= tuning::SANITY_BECOME_SANE_THRESH {
                    p.insane = false;
                }
            }
        }

        // 3. Step deterministic EarthquakeScheduler.
        self.step_earthquake(dt, &mut events);

        // 4. Step BatSpawners & Bats.
        self.step_bat_spawners(dt, &mut events);
        self.step_bats(dt, &mut events);

        // 5. Step Depths Worms.
        self.step_worms(dt, &mut events);

        // 6. Step Splumonkeys.
        self.step_monkeys(dt, &mut events);

        events
    }

    fn step_earthquake(&mut self, dt: f32, events: &mut Vec<CaveEvent>) {
        // Tick pending falling debris shadows toward impact.
        let mut landed = Vec::new();
        let mut still_falling = Vec::new();
        for mut debris in std::mem::take(&mut self.earthquake.pending_debris) {
            debris.impact_timer_s -= dt;
            if debris.impact_timer_s <= 0.0 {
                landed.push(debris);
            } else {
                still_falling.push(debris);
            }
        }
        self.earthquake.pending_debris = still_falling;

        let hit_r2 = engine_defaults::QUAKE_DEBRIS_HIT_RADIUS
            * engine_defaults::QUAKE_DEBRIS_HIT_RADIUS;
        for debris in landed {
            let uid = self.allocate_item_uid();
            let mine_hits = if debris.kind == QuakeDropKind::CaveinBoulder {
                tuning::CAVEIN_BOULDER_MINE as u8
            } else {
                0
            };
            self.earthquake.landed_drops.push(QuakeDrop {
                id: debris.id,
                x: debris.x,
                z: debris.z,
                kind: debris.kind,
                item_uid: uid,
                mine_hits_remaining: mine_hits,
            });
            events.push(CaveEvent::QuakeDebrisLanded {
                drop_id: debris.id,
                kind: debris.kind,
                x: debris.x,
                z: debris.z,
            });

            for (&pid, player) in &mut self.players {
                if player.is_alive() && dist_sq(player.x, player.z, debris.x, debris.z) <= hit_r2 {
                    let dmg = engine_defaults::QUAKE_DEBRIS_DAMAGE;
                    player.vitals.hp = (player.vitals.hp - dmg).max(0.0);
                    events.push(CaveEvent::QuakeDebrisHitPlayer {
                        player_id: pid,
                        drop_id: debris.id,
                        damage: dmg,
                    });
                }
            }
        }

        // Advance phase machine (`Idle -> Warning -> Quaking -> Idle`).
        let prev_phase_timer_s = self.earthquake.phase_timer_s;
        self.earthquake.phase_timer_s -= dt;
        match self.earthquake.phase {
            EarthquakePhase::Idle => {
                if self.earthquake.phase_timer_s <= 0.0 {
                    self.earthquake.phase = EarthquakePhase::Warning;
                    self.earthquake.phase_timer_s = self.earthquake.warning_duration_s;
                    self.earthquake.drop_accumulator_s = 0.0;
                    events.push(CaveEvent::EarthquakeWarning);
                }
            }
            EarthquakePhase::Warning => {
                if self.earthquake.phase_timer_s <= 0.0 {
                    self.earthquake.phase = EarthquakePhase::Quaking;
                    self.earthquake.phase_timer_s = self.earthquake.quake_duration_s;
                    self.earthquake.quake_count = self.earthquake.quake_count.saturating_add(1);
                    self.earthquake.drop_accumulator_s = 0.0;
                    events.push(CaveEvent::EarthquakeStarted {
                        quake_number: self.earthquake.quake_count,
                    });
                }
            }
            EarthquakePhase::Quaking => {
                // Cap accumulated drop time to remaining quake duration and bound per-step drops
                // so huge finite `dt` cannot spin or OOM due to f32 precision loss.
                const MAX_QUAKE_DROPS_PER_STEP: usize = 512;
                let effective_dt = if prev_phase_timer_s.is_finite() {
                    dt.min(prev_phase_timer_s.max(0.0))
                } else {
                    0.0
                };
                if !self.earthquake.drop_accumulator_s.is_finite() {
                    self.earthquake.drop_accumulator_s = 0.0;
                }
                self.earthquake.drop_accumulator_s += effective_dt;
                let interval = if self.earthquake.drop_interval_s.is_finite() {
                    self.earthquake.drop_interval_s.max(0.05)
                } else {
                    engine_defaults::QUAKE_DROP_INTERVAL_SECONDS
                };
                let anchor = self
                    .players
                    .values()
                    .find(|p| p.is_alive())
                    .map(|p| (p.x, p.z))
                    .unwrap_or((0.0, 0.0));

                let mut spawned_this_step = 0usize;
                while self.earthquake.drop_accumulator_s >= interval
                    && spawned_this_step < MAX_QUAKE_DROPS_PER_STEP
                {
                    self.earthquake.drop_accumulator_s -= interval;
                    spawned_this_step += 1;
                    let dx = self.rng.range_f32(-14.0, 14.0);
                    let dz = self.rng.range_f32(-14.0, 14.0);
                    let tx = anchor.0 + dx;
                    let tz = anchor.1 + dz;
                    if self.earthquake.is_blocked_at(tx, tz) {
                        self.earthquake.blocked_drops_count += 1;
                        continue;
                    }
                    let id = self.earthquake.next_debris_id;
                    self.earthquake.next_debris_id += 1;
                    let kind = EarthquakeScheduler::pick_drop_kind(&mut self.rng);
                    self.earthquake.total_drops_spawned += 1;
                    self.earthquake.pending_debris.push(FallingDebris {
                        id,
                        x: tx,
                        z: tz,
                        kind,
                        impact_timer_s: engine_defaults::QUAKE_DEBRIS_WARN_SECONDS,
                    });
                }
                if spawned_this_step >= MAX_QUAKE_DROPS_PER_STEP {
                    self.earthquake.drop_accumulator_s =
                        self.earthquake.drop_accumulator_s.rem_euclid(interval);
                }

                if self.earthquake.phase_timer_s <= 0.0 {
                    let qnum = self.earthquake.quake_count;
                    self.earthquake.phase = EarthquakePhase::Idle;
                    let mult = if self.earthquake.frequency_multiplier.is_finite() {
                        self.earthquake.frequency_multiplier.max(0.01)
                    } else {
                        1.0
                    };
                    self.earthquake.phase_timer_s = self.earthquake.cooldown_duration_s / mult;
                    self.earthquake.drop_accumulator_s = 0.0;
                    events.push(CaveEvent::EarthquakeEnded { quake_number: qnum });
                }
            }
        }
    }

    fn step_bat_spawners(&mut self, dt: f32, events: &mut Vec<CaveEvent>) {
        let spawner_ids: Vec<u32> = self.bat_spawners.keys().copied().collect();
        for sid in spawner_ids {
            let mut should_spawn: Option<(f32, f32)> = None;
            if let Some(spawner) = self.bat_spawners.get_mut(&sid) {
                let cap = spawner.kind.max_children();
                let total = spawner.stored_children.saturating_add(spawner.active_children);
                if total < cap {
                    spawner.regen_timer_s -= dt;
                    if spawner.regen_timer_s <= 0.0 {
                        spawner.stored_children = spawner.stored_children.saturating_add(1);
                        spawner.regen_timer_s = spawner.kind.regen_period_s();
                    }
                }
                if spawner.stored_children > 0 && spawner.active_children < cap {
                    spawner.spawn_timer_s -= dt;
                    if spawner.spawn_timer_s <= 0.0 {
                        spawner.stored_children -= 1;
                        spawner.active_children += 1;
                        spawner.spawn_timer_s = spawner.kind.spawn_period_s();
                        should_spawn = Some((spawner.x, spawner.z));
                    }
                }
            }
            if let Some((sx, sz)) = should_spawn {
                let bat_id = self.spawn_bat(sx, sz, Some(sid));
                events.push(CaveEvent::BatSpawned {
                    bat_id,
                    spawner_id: sid,
                });
            }
        }
    }

    fn step_bats(&mut self, dt: f32, events: &mut Vec<CaveEvent>) {
        let target_dist = tuning::BAT_TARGET_DIST as f32;
        let attack_dist = tuning::BAT_ATTACK_DIST as f32;
        let hit_dist = tuning::BAT_HIT_DIST as f32;
        let walk_speed = tuning::BAT_WALK_SPEED as f32;
        let attack_period = tuning::BAT_ATTACK_PERIOD as f32;
        let escape_radius = tuning::BAT_ESCAPE_RADIUS as f32;
        let escape_time = tuning::BAT_ESCAPE_TIME as f32;
        let bat_damage = tuning::BAT_DAMAGE as f32;

        let bat_ids: Vec<u32> = self.bats.keys().copied().collect();
        for bid in bat_ids {
            let state = self.bats[&bid].state;
            if state == BatState::Dead {
                continue;
            }
            match state {
                BatState::Idle => {
                    let (bx, bz, hx, hz) = {
                        let b = &self.bats[&bid];
                        (b.x, b.z, b.home_x, b.home_z)
                    };
                    if dist_sq(bx, bz, hx, hz) > escape_radius * escape_radius {
                        self.bats.get_mut(&bid).unwrap().state = BatState::Escape {
                            timer_s: escape_time,
                        };
                    } else if let Some((pid, _)) = self.nearest_alive_player(bx, bz, target_dist) {
                        self.bats.get_mut(&bid).unwrap().state =
                            BatState::Chase { target_player: pid };
                    }
                }
                BatState::Chase { target_player } => {
                    let target_pos = self
                        .players
                        .get(&target_player)
                        .filter(|p| p.is_alive())
                        .map(|p| (p.x, p.z));
                    let Some((tx, tz)) = target_pos else {
                        self.bats.get_mut(&bid).unwrap().state = BatState::Idle;
                        continue;
                    };

                    let b = self.bats.get_mut(&bid).unwrap();
                    let home_d2 = dist_sq(b.x, b.z, b.home_x, b.home_z);
                    let target_d = dist_sq(b.x, b.z, tx, tz).sqrt();
                    if home_d2 > escape_radius * escape_radius
                        || target_d > escape_radius
                    {
                        b.state = BatState::Escape {
                            timer_s: escape_time,
                        };
                        continue;
                    }

                    if target_d > hit_dist {
                        let step = (walk_speed * dt).min((target_d - hit_dist * 0.5).max(0.0));
                        let (nx, nz) = step_towards(b.x, b.z, tx, tz, step);
                        b.x = nx;
                        b.z = nz;
                    }

                    let post_d = dist_sq(b.x, b.z, tx, tz).sqrt();
                    if post_d <= attack_dist {
                        b.state = BatState::AttackCooldown {
                            target_player,
                            timer_s: attack_period,
                        };
                        if let Some(p) = self.players.get_mut(&target_player) {
                            p.vitals.hp = (p.vitals.hp - bat_damage).max(0.0);
                        }
                        events.push(CaveEvent::BatAttackedPlayer {
                            bat_id: bid,
                            player_id: target_player,
                            damage: bat_damage,
                        });
                    }
                }
                BatState::AttackCooldown {
                    target_player,
                    mut timer_s,
                } => {
                    timer_s -= dt;
                    let b = self.bats.get_mut(&bid).unwrap();
                    if timer_s <= 0.0 {
                        let alive = self
                            .players
                            .get(&target_player)
                            .map(|p| p.is_alive())
                            .unwrap_or(false);
                        b.state = if alive {
                            BatState::Chase { target_player }
                        } else {
                            BatState::Idle
                        };
                    } else {
                        b.state = BatState::AttackCooldown {
                            target_player,
                            timer_s,
                        };
                    }
                }
                BatState::Escape { mut timer_s } => {
                    timer_s -= dt;
                    let b = self.bats.get_mut(&bid).unwrap();
                    let (nx, nz) = step_towards(b.x, b.z, b.home_x, b.home_z, walk_speed * dt);
                    b.x = nx;
                    b.z = nz;
                    if timer_s <= 0.0 || dist_sq(b.x, b.z, b.home_x, b.home_z) <= 1.0 {
                        b.state = BatState::Idle;
                    } else {
                        b.state = BatState::Escape { timer_s };
                    }
                }
                BatState::Dead => {}
            }
        }
    }

    fn step_worms(&mut self, dt: f32, events: &mut Vec<CaveEvent>) {
        let target_dist = tuning::WORM_TARGET_DIST as f32;
        let attack_dist = tuning::WORM_ATTACK_DIST as f32;
        let attack_period = tuning::WORM_ATTACK_PERIOD as f32;
        let worm_damage = tuning::WORM_DAMAGE as f32;
        let chase_time = tuning::WORM_CHASE_TIME as f32;
        let chase_dist = tuning::WORM_CHASE_DIST as f32;
        let food_dist = tuning::WORM_FOOD_DIST as f32;
        let lure_time = tuning::WORM_LURE_TIME as f32;
        let lure_variance = tuning::WORM_LURE_VARIANCE as f32;
        let lure_cooldown = tuning::WORM_LURE_COOLDOWN as f32;
        let eat_cooldown = tuning::WORM_EATING_COOLDOWN as f32;
        let move_speed = engine_defaults::WORM_MOVE_SPEED;

        let worm_ids: Vec<u32> = self.worms.keys().copied().collect();
        for wid in worm_ids {
            let state = self.worms[&wid].state;
            if state == DepthWormState::Dead {
                continue;
            }
            match state {
                DepthWormState::Burrowed { mut lure_cooldown_s } => {
                    let (wx, wz) = {
                        let w = &self.worms[&wid];
                        (w.x, w.z)
                    };
                    if let Some((pid, _)) = self.nearest_alive_player(wx, wz, target_dist) {
                        self.worms.get_mut(&wid).unwrap().state = DepthWormState::EmergeAmbush {
                            target_player: pid,
                            timer_s: engine_defaults::WORM_EMERGE_SECONDS,
                        };
                        events.push(CaveEvent::WormEmerged {
                            worm_id: wid,
                            target_player: pid,
                        });
                        continue;
                    }

                    // Check for edible ground bait within WORM_FOOD_DIST (15.0).
                    let bait_id = self
                        .ground_loot
                        .values()
                        .find(|g| {
                            (g.stack.item_kind == CaveItemKind::Berries.code()
                                || g.stack.item_kind == CaveItemKind::Lightbulb.code()
                                || CaveItemKind::is_meat_code(g.stack.item_kind))
                                && dist_sq(wx, wz, g.x, g.z) <= food_dist * food_dist
                        })
                        .map(|g| g.drop_id);
                    if let Some(bid) = bait_id {
                        self.ground_loot.remove(&bid);
                        self.worms.get_mut(&wid).unwrap().state = DepthWormState::EatCooldown {
                            timer_s: eat_cooldown,
                        };
                        continue;
                    }

                    lure_cooldown_s -= dt;
                    if lure_cooldown_s <= 0.0 {
                        let jitter = self.rng.range_f32(-lure_variance, lure_variance);
                        let duration = (lure_time + jitter).max(5.0);
                        self.worms.get_mut(&wid).unwrap().state =
                            DepthWormState::Lure { remaining_s: duration };
                    } else {
                        self.worms.get_mut(&wid).unwrap().state =
                            DepthWormState::Burrowed { lure_cooldown_s };
                    }
                }
                DepthWormState::Lure { mut remaining_s } => {
                    let (wx, wz) = {
                        let w = &self.worms[&wid];
                        (w.x, w.z)
                    };
                    if let Some((pid, _)) = self.nearest_alive_player(wx, wz, food_dist) {
                        self.worms.get_mut(&wid).unwrap().state = DepthWormState::EmergeAmbush {
                            target_player: pid,
                            timer_s: engine_defaults::WORM_EMERGE_SECONDS,
                        };
                        events.push(CaveEvent::WormEmerged {
                            worm_id: wid,
                            target_player: pid,
                        });
                        continue;
                    }
                    remaining_s -= dt;
                    if remaining_s <= 0.0 {
                        self.worms.get_mut(&wid).unwrap().state = DepthWormState::Burrowed {
                            lure_cooldown_s: lure_cooldown,
                        };
                    } else {
                        self.worms.get_mut(&wid).unwrap().state =
                            DepthWormState::Lure { remaining_s };
                    }
                }
                DepthWormState::EmergeAmbush {
                    target_player,
                    mut timer_s,
                } => {
                    timer_s -= dt;
                    let w = self.worms.get_mut(&wid).unwrap();
                    if timer_s <= 0.0 {
                        w.state = DepthWormState::Chase {
                            target_player,
                            chase_elapsed_s: 0.0,
                        };
                    } else {
                        w.state = DepthWormState::EmergeAmbush {
                            target_player,
                            timer_s,
                        };
                    }
                }
                DepthWormState::Chase {
                    target_player,
                    mut chase_elapsed_s,
                } => {
                    chase_elapsed_s += dt;
                    let target_pos = self
                        .players
                        .get(&target_player)
                        .filter(|p| p.is_alive())
                        .map(|p| (p.x, p.z));
                    let Some((tx, tz)) = target_pos else {
                        self.worms.get_mut(&wid).unwrap().state = DepthWormState::Burrowed {
                            lure_cooldown_s: lure_cooldown,
                        };
                        continue;
                    };

                    let w = self.worms.get_mut(&wid).unwrap();
                    let home_d = dist_sq(w.x, w.z, w.home_x, w.home_z).sqrt();
                    if chase_elapsed_s >= chase_time || home_d > chase_dist {
                        w.state = DepthWormState::Burrowed {
                            lure_cooldown_s: lure_cooldown,
                        };
                        continue;
                    }

                    let d = dist_sq(w.x, w.z, tx, tz).sqrt();
                    if d <= attack_dist {
                        w.state = DepthWormState::AttackWindup {
                            target_player,
                            timer_s: engine_defaults::WORM_WINDUP_SECONDS,
                        };
                    } else {
                        let (nx, nz) = step_towards(w.x, w.z, tx, tz, move_speed * dt);
                        w.x = nx;
                        w.z = nz;
                        w.state = DepthWormState::Chase {
                            target_player,
                            chase_elapsed_s,
                        };
                    }
                }
                DepthWormState::AttackWindup {
                    target_player,
                    mut timer_s,
                } => {
                    timer_s -= dt;
                    if timer_s <= 0.0 {
                        let (wx, wz) = {
                            let w = &self.worms[&wid];
                            (w.x, w.z)
                        };
                        if let Some(p) = self.players.get_mut(&target_player) {
                            if p.is_alive()
                                && dist_sq(wx, wz, p.x, p.z)
                                    <= (attack_dist + 0.5) * (attack_dist + 0.5)
                            {
                                p.vitals.hp = (p.vitals.hp - worm_damage).max(0.0);
                                events.push(CaveEvent::WormAttackedPlayer {
                                    worm_id: wid,
                                    player_id: target_player,
                                    damage: worm_damage,
                                });
                            }
                        }
                        self.worms.get_mut(&wid).unwrap().state = DepthWormState::AttackCooldown {
                            target_player,
                            timer_s: attack_period,
                        };
                    } else {
                        self.worms.get_mut(&wid).unwrap().state = DepthWormState::AttackWindup {
                            target_player,
                            timer_s,
                        };
                    }
                }
                DepthWormState::AttackCooldown {
                    target_player,
                    mut timer_s,
                } => {
                    timer_s -= dt;
                    let w = self.worms.get_mut(&wid).unwrap();
                    if timer_s <= 0.0 {
                        let alive = self
                            .players
                            .get(&target_player)
                            .map(|p| p.is_alive())
                            .unwrap_or(false);
                        w.state = if alive {
                            DepthWormState::Chase {
                                target_player,
                                chase_elapsed_s: 0.0,
                            }
                        } else {
                            DepthWormState::Burrowed {
                                lure_cooldown_s: lure_cooldown,
                            }
                        };
                    } else {
                        w.state = DepthWormState::AttackCooldown {
                            target_player,
                            timer_s,
                        };
                    }
                }
                DepthWormState::EatCooldown { mut timer_s } => {
                    timer_s -= dt;
                    let w = self.worms.get_mut(&wid).unwrap();
                    if timer_s <= 0.0 {
                        w.state = DepthWormState::Burrowed {
                            lure_cooldown_s: lure_cooldown,
                        };
                    } else {
                        w.state = DepthWormState::EatCooldown { timer_s };
                    }
                }
                DepthWormState::Dead => {}
            }
        }
    }

    fn step_monkeys(&mut self, dt: f32, events: &mut Vec<CaveEvent>) {
        let melee_range = tuning::MONKEY_MELEE_RANGE as f32;
        let melee_dmg = tuning::MONKEY_MELEE_DAMAGE as f32;
        let ranged_range = tuning::MONKEY_RANGED_RANGE as f32;
        let ranged_dmg = tuning::MONKEY_RANGED_DAMAGE as f32;
        let attack_period = tuning::MONKEY_ATTACK_PERIOD as f32;
        let move_speed = tuning::MONKEY_MOVE_SPEED as f32;

        let monkey_ids: Vec<u32> = self.monkeys.keys().copied().collect();
        for mid in monkey_ids {
            let state = self.monkeys[&mid].state;
            if state == MonkeyState::Dead {
                continue;
            }
            match state {
                MonkeyState::Wander => {
                    let (mx, mz, hostile_to) = {
                        let m = &self.monkeys[&mid];
                        (m.x, m.z, m.hostile_to)
                    };
                    if let Some(pid) = hostile_to {
                        if self.players.get(&pid).map(|p| p.is_alive()).unwrap_or(false) {
                            self.monkeys.get_mut(&mid).unwrap().state =
                                MonkeyState::Chase { target_player: pid };
                            continue;
                        }
                    }
                    // Opportunistically steal nearest dropped ground item within ranged sight.
                    let loot_target = self
                        .ground_loot
                        .values()
                        .filter(|g| dist_sq(mx, mz, g.x, g.z) <= ranged_range * ranged_range)
                        .min_by(|a, b| {
                            dist_sq(mx, mz, a.x, a.z)
                                .total_cmp(&dist_sq(mx, mz, b.x, b.z))
                                .then_with(|| a.drop_id.cmp(&b.drop_id))
                        })
                        .map(|g| g.drop_id);
                    if let Some(drop_id) = loot_target {
                        self.monkeys.get_mut(&mid).unwrap().state =
                            MonkeyState::StealItem { target_drop_id: drop_id };
                    }
                }
                MonkeyState::StealItem { target_drop_id } => {
                    let Some(loot) = self.ground_loot.get(&target_drop_id).copied() else {
                        self.monkeys.get_mut(&mid).unwrap().state = MonkeyState::Wander;
                        continue;
                    };
                    let m = self.monkeys.get_mut(&mid).unwrap();
                    let d = dist_sq(m.x, m.z, loot.x, loot.z).sqrt();
                    if d <= 1.2 {
                        if let Some(stolen) = self.ground_loot.remove(&target_drop_id) {
                            let item_uid = stolen.stack.item_uid;
                            m.stolen_items.push(stolen.stack);
                            m.state = MonkeyState::Wander;
                            events.push(CaveEvent::MonkeyStoleItem {
                                monkey_id: mid,
                                item_uid,
                            });
                        }
                    } else {
                        let (nx, nz) = step_towards(m.x, m.z, loot.x, loot.z, move_speed * dt);
                        m.x = nx;
                        m.z = nz;
                    }
                }
                MonkeyState::Chase { target_player } => {
                    let target_pos = self
                        .players
                        .get(&target_player)
                        .filter(|p| p.is_alive())
                        .map(|p| (p.x, p.z));
                    let Some((tx, tz)) = target_pos else {
                        let m = self.monkeys.get_mut(&mid).unwrap();
                        m.hostile_to = None;
                        m.state = MonkeyState::Wander;
                        continue;
                    };
                    let m = self.monkeys.get_mut(&mid).unwrap();
                    let d = dist_sq(m.x, m.z, tx, tz).sqrt();
                    if d <= melee_range {
                        m.state = MonkeyState::AttackCooldown {
                            target_player,
                            timer_s: attack_period,
                        };
                        if let Some(p) = self.players.get_mut(&target_player) {
                            p.vitals.hp = (p.vitals.hp - melee_dmg).max(0.0);
                        }
                        events.push(CaveEvent::MonkeyAttackedPlayer {
                            monkey_id: mid,
                            player_id: target_player,
                            damage: melee_dmg,
                        });
                    } else if d <= ranged_range && d > melee_range * 2.5 {
                        // Poop fling: oracle `MONKEY_RANGED_DAMAGE = 0` HP damage + sanity nuisance.
                        m.state = MonkeyState::AttackCooldown {
                            target_player,
                            timer_s: attack_period,
                        };
                        let san_delta = -engine_defaults::MONKEY_SANITY_FLING_PENALTY;
                        if let Some(p) = self.players.get_mut(&target_player) {
                            p.vitals.hp = (p.vitals.hp - ranged_dmg).max(0.0);
                            p.vitals.sanity = (p.vitals.sanity + san_delta).max(0.0);
                        }
                        events.push(CaveEvent::MonkeyFlungPoop {
                            monkey_id: mid,
                            player_id: target_player,
                            hp_damage: ranged_dmg,
                            sanity_delta: san_delta,
                        });
                    } else {
                        let (nx, nz) = step_towards(m.x, m.z, tx, tz, move_speed * dt);
                        m.x = nx;
                        m.z = nz;
                    }
                }
                MonkeyState::AttackCooldown {
                    target_player,
                    mut timer_s,
                } => {
                    timer_s -= dt;
                    let m = self.monkeys.get_mut(&mid).unwrap();
                    if timer_s <= 0.0 {
                        m.state = MonkeyState::Chase { target_player };
                    } else {
                        m.state = MonkeyState::AttackCooldown {
                            target_player,
                            timer_s,
                        };
                    }
                }
                MonkeyState::Flee {
                    threat_x,
                    threat_z,
                    mut timer_s,
                } => {
                    timer_s -= dt;
                    let m = self.monkeys.get_mut(&mid).unwrap();
                    let away_x = m.x + (m.x - threat_x);
                    let away_z = m.z + (m.z - threat_z);
                    let (nx, nz) = step_towards(m.x, m.z, away_x, away_z, move_speed * dt);
                    m.x = nx;
                    m.z = nz;
                    if timer_s <= 0.0 {
                        m.state = match m.hostile_to {
                            Some(pid) => MonkeyState::Chase { target_player: pid },
                            None => MonkeyState::Wander,
                        };
                    } else {
                        m.state = MonkeyState::Flee {
                            threat_x,
                            threat_z,
                            timer_s,
                        };
                    }
                }
                MonkeyState::Dead => {}
            }
        }
    }

    fn nearest_alive_player(&self, x: f32, z: f32, max_dist: f32) -> Option<(u64, f32)> {
        let max_d2 = max_dist * max_dist;
        self.players
            .values()
            .filter(|p| p.is_alive())
            .filter_map(|p| {
                let d2 = dist_sq(x, z, p.x, p.z);
                if d2 <= max_d2 {
                    Some((p.player_id, d2))
                } else {
                    None
                }
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)))
    }

    /// Deterministic 128-bit SipHash-free digest of the complete cave survival state.
    pub fn cave_digest(&self) -> WorldDigest {
        let mut h = DigestHasher::new();
        h.write_str("ODST_CAVE_WORLD_V09");
        h.write_u64(self.seed);
        h.write_u64(self.tick);
        h.write_f64(self.sim_time_s);
        h.write_f32(self.surface_season_temp_c);
        h.write_f32(self.surface_rain_rate);
        h.write_u64(self.rng.raw_state());
        h.write_u64(self.next_item_uid);
        h.write_u32(self.next_creature_id);
        h.write_u64(self.next_ground_drop_id);

        h.write_u32(self.portals.len() as u32);
        for p in &self.portals {
            h.write_u32(p.portal_id);
            h.write_u8(shard_kind_code(p.target_shard));
            h.write_u32(p.target_portal_id);
            h.write_f32(p.x);
            h.write_f32(p.z);
            h.write_u8(u8::from(p.emits_sinkhole_beam));
        }

        h.write_u32(self.flower_caves.len() as u32);
        for f in self.flower_caves.values() {
            h.write_u32(f.id);
            h.write_f32(f.x);
            h.write_f32(f.z);
            h.write_u8(f.bulbs_max);
            h.write_u8(f.bulbs_available);
            h.write_u8(u8::from(f.withered));
            h.write_u8(u8::from(f.lit));
            h.write_f32(f.light_timer_s);
            h.write_f32(f.recharge_timer_s);
            h.write_f32(f.regrow_timer_s);
        }

        h.write_u32(self.ground_lights.len() as u32);
        for l in self.ground_lights.values() {
            h.write_u32(l.id);
            h.write_f32(l.x);
            h.write_f32(l.z);
            h.write_f32(l.radius);
            h.write_f32(l.fuel_s);
            h.write_u8(u8::from(l.infinite));
        }

        // Earthquake scheduler
        h.write_u8(self.earthquake.phase.code());
        h.write_f32(self.earthquake.phase_timer_s);
        h.write_f32(self.earthquake.drop_accumulator_s);
        h.write_f32(self.earthquake.frequency_multiplier);
        h.write_u32(self.earthquake.quake_count);
        h.write_u64(self.earthquake.total_drops_spawned);
        h.write_u64(self.earthquake.blocked_drops_count);
        h.write_u32(self.earthquake.quake_blockers.len() as u32);
        for &(bx, bz) in &self.earthquake.quake_blockers {
            h.write_f32(bx);
            h.write_f32(bz);
        }
        h.write_u32(self.earthquake.pending_debris.len() as u32);
        for d in &self.earthquake.pending_debris {
            h.write_u64(d.id);
            h.write_f32(d.x);
            h.write_f32(d.z);
            h.write_u8(d.kind as u8);
            h.write_f32(d.impact_timer_s);
        }
        h.write_u32(self.earthquake.landed_drops.len() as u32);
        for d in &self.earthquake.landed_drops {
            h.write_u64(d.id);
            h.write_f32(d.x);
            h.write_f32(d.z);
            h.write_u8(d.kind as u8);
            h.write_u64(d.item_uid);
            h.write_u8(d.mine_hits_remaining);
        }

        // Spawners & creatures (canonical BTreeMap ascending ID order)
        h.write_u32(self.bat_spawners.len() as u32);
        for s in self.bat_spawners.values() {
            h.write_u32(s.id);
            h.write_u8(s.kind as u8);
            h.write_u8(s.stored_children);
            h.write_u8(s.active_children);
            h.write_f32(s.regen_timer_s);
            h.write_f32(s.spawn_timer_s);
        }

        h.write_u32(self.bats.len() as u32);
        for b in self.bats.values() {
            h.write_u32(b.id);
            h.write_f32(b.x);
            h.write_f32(b.z);
            h.write_f32(b.hp);
            h.write_u8(b.state.tag());
        }

        h.write_u32(self.worms.len() as u32);
        for w in self.worms.values() {
            h.write_u32(w.id);
            h.write_f32(w.x);
            h.write_f32(w.z);
            h.write_f32(w.hp);
            h.write_u8(w.state.tag());
        }

        h.write_u32(self.monkeys.len() as u32);
        for m in self.monkeys.values() {
            h.write_u32(m.id);
            h.write_f32(m.x);
            h.write_f32(m.z);
            h.write_f32(m.hp);
            h.write_u8(m.state.tag());
            h.write_u32(m.stolen_items.len() as u32);
            for s in &m.stolen_items {
                s.hash_into(&mut h);
            }
        }

        h.write_u32(self.ground_loot.len() as u32);
        for g in self.ground_loot.values() {
            h.write_u64(g.drop_id);
            h.write_f32(g.x);
            h.write_f32(g.z);
            g.stack.hash_into(&mut h);
        }

        h.write_u32(self.players.len() as u32);
        for p in self.players.values() {
            h.write_u64(p.player_id);
            h.write_f32(p.x);
            h.write_f32(p.z);
            h.write_f32(p.vitals.hp);
            h.write_f32(p.vitals.hunger);
            h.write_f32(p.vitals.sanity);
            h.write_f32(p.vitals.wetness);
            h.write_u16(p.vitals.charlie_hits);
            h.write_u16(p.vitals.kills);
            h.write_f32(p.temperature);
            h.write_u8(u8::from(p.insane));
            h.write_f32(p.darkness_seconds);
            h.write_u8(u8::from(p.charlie_warned));
            h.write_f32(p.wormlight_s);
            match p.lantern {
                Some(l) => {
                    h.write_u8(1);
                    h.write_f32(l.fuel_s);
                    h.write_u8(u8::from(l.lit));
                    match l.dropped_pos {
                        Some((dx, dz)) => {
                            h.write_u8(1);
                            h.write_f32(dx);
                            h.write_f32(dz);
                        }
                        None => h.write_u8(0),
                    }
                }
                None => h.write_u8(0),
            }
            match p.miner_hat {
                Some(m) => {
                    h.write_u8(1);
                    h.write_f32(m.fuel_s);
                    h.write_u8(u8::from(m.lit));
                }
                None => h.write_u8(0),
            }
            h.write_u32(p.inventory.len() as u32);
            for s in &p.inventory {
                s.hash_into(&mut h);
            }
            h.write_u32(p.backpack.len() as u32);
            for s in &p.backpack {
                s.hash_into(&mut h);
            }
            h.write_f32(p.equipment.lantern_fuel_s);
            h.write_u8(u8::from(p.equipment.lantern_lit));
            h.write_f32(p.equipment.miner_hat_fuel_s);
            h.write_u8(u8::from(p.equipment.miner_hat_lit));
            h.write_f32(p.equipment.wormlight_s);
            for opt in [p.equipment.hands, p.equipment.head, p.equipment.body] {
                match opt {
                    Some(s) => {
                        h.write_u8(1);
                        s.hash_into(&mut h);
                    }
                    None => h.write_u8(0),
                }
            }
        }

        h.finish()
    }
}

/// Top-level convenience wrapper computing [`CaveWorldState::cave_digest`].
pub fn cave_digest(state: &CaveWorldState) -> WorldDigest {
    state.cave_digest()
}

#[inline]
fn dist_sq(ax: f32, az: f32, bx: f32, bz: f32) -> f32 {
    let dx = ax - bx;
    let dz = az - bz;
    dx * dx + dz * dz
}

#[inline]
fn step_towards(x: f32, z: f32, tx: f32, tz: f32, max_step: f32) -> (f32, f32) {
    if !max_step.is_finite() || max_step <= 0.0 {
        return (x, z);
    }
    let dx = tx - x;
    let dz = tz - z;
    let d = (dx * dx + dz * dz).sqrt();
    if !d.is_finite() || d <= 1e-6 {
        return (x, z);
    }
    if d <= max_step {
        (tx, tz)
    } else {
        (x + dx / d * max_step, z + dz / d * max_step)
    }
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn assert_serde_bounds<T: Serialize + for<'de> Deserialize<'de>>() {}

    #[test]
    fn v09_oracle_tuning_entries_match_all_verified_constants_and_forbid_fabrications() {
        let entries = v09_tuning_entries();
        assert!(
            entries.len() >= 33,
            "expected at least 33 Stage 5 oracle constants, got {}",
            entries.len()
        );
        assert_eq!(entries.len(), 72);

        // No duplicate keys.
        let mut map = BTreeMap::new();
        for &(k, v) in &entries {
            assert!(
                map.insert(k, v).is_none(),
                "duplicate oracle tuning key: {k}"
            );
        }

        // Verify ALL 72 Stage 5 official DST oracle constants (exact f64 bit parity with
        // .cache/dst_oracle/tuning_evaluated.json).
        let expected_all_72: [(&str, f64); 72] = [
            ("LANTERN_LIGHTTIME", 468.0),
            ("MINERHAT_LIGHTTIME", 468.0),
            ("TORCH_FUEL", 75.0),
            ("FLOWER_CAVE_LIGHT_TIME", 90.0),
            ("FLOWER_CAVE_WITHERED_LIGHT_TIME", 20.0),
            ("FLOWER_CAVE_RECHARGE_TIME", 110.0),
            ("FLOWER_CAVE_REGROW_TIME", 1440.0),
            ("FLOWER_CAVE_REGROWTH_TIME", 2400.0),
            ("WORMLIGHT_DURATION", 240.0),
            ("WORMLIGHT_RADIUS", 3.0),
            ("CAVE_LIGHT_WAKE_TIME", 4.0),
            ("SANITY_NIGHT_DARK", -0.8333333333333334),
            ("SANITY_NIGHT_LIGHT", -0.08333333333333333),
            ("SANITY_NIGHT_MID", -0.08333333333333333),
            ("SANITY_BECOME_SANE_THRESH", 0.175),
            ("SANITY_BECOME_INSANE_THRESH", 0.15),
            ("CAVES_TEMP_MULT", 0.6),
            ("CAVES_TEMP_LOCUS", 0.0),
            ("CAVES_MOISTURE_MULT", 3.0),
            ("CAVEIN_BOULDER_MINE", 3.0),
            ("QUAKE_BLOCKER_RANGE", 40.0),
            ("QUAKE_FREQUENCY_MULTIPLIER", 1.0),
            ("ROPEBRIDGE_EARTHQUAKE_DAMAGE_TAKEN", 50.0),
            ("ROPEBRIDGE_EARTHQUAKE_TIMETOBREAK", 3.0),
            ("BAT_HEALTH", 50.0),
            ("BAT_DAMAGE", 20.0),
            ("BAT_ATTACK_PERIOD", 1.0),
            ("BAT_ATTACK_DIST", 1.5),
            ("BAT_HIT_DIST", 1.0),
            ("BAT_TARGET_DIST", 8.0),
            ("BAT_WALK_SPEED", 8.0),
            ("BAT_ESCAPE_RADIUS", 40.0),
            ("BAT_ESCAPE_TIME", 60.0),
            ("CAVE_ENTRANCE_BATS_MAX_CHILDREN", 6.0),
            ("CAVE_ENTRANCE_BATS_REGEN_PERIOD", 60.0),
            ("CAVE_ENTRANCE_BATS_SPAWN_PERIOD", 1.0),
            ("BATCAVE_MAX_CHILDREN", 4.0),
            ("BATCAVE_REGEN_PERIOD", 120.0),
            ("BATCAVE_SPAWN_PERIOD", 20.0),
            ("WORM_HEALTH", 900.0),
            ("WORM_DAMAGE", 75.0),
            ("WORM_ATTACK_PERIOD", 4.0),
            ("WORM_ATTACK_DIST", 3.0),
            ("WORM_TARGET_DIST", 20.0),
            ("WORM_CHASE_TIME", 20.0),
            ("WORM_CHASE_DIST", 50.0),
            ("WORM_WANDER_DIST", 30.0),
            ("WORM_LURE_TIME", 30.0),
            ("WORM_LURE_VARIANCE", 10.0),
            ("WORM_LURE_COOLDOWN", 30.0),
            ("WORM_FOOD_DIST", 15.0),
            ("WORM_EATING_COOLDOWN", 30.0),
            ("MONKEY_HEALTH", 125.0),
            ("MONKEY_MELEE_DAMAGE", 20.0),
            ("MONKEY_MELEE_RANGE", 3.0),
            ("MONKEY_ATTACK_PERIOD", 2.0),
            ("MONKEY_MOVE_SPEED", 7.0),
            ("MONKEY_RANGED_DAMAGE", 0.0),
            ("MONKEY_RANGED_RANGE", 17.0),
            ("BUNNYMAN_HEALTH", 200.0),
            ("BUNNYMAN_DAMAGE", 40.0),
            ("BUNNYMAN_ATTACK_PERIOD", 2.0),
            ("BUNNYMAN_WALK_SPEED", 3.0),
            ("BUNNYMAN_RUN_SPEED", 6.0),
            ("BUNNYMAN_SEE_MEAT_DIST", 8.0),
            ("CAVE_BANANA_GROW_TIME", 1920.0),
            ("CAVE_BANANA_TREE_REGROWTH_TIME", 2400.0),
            ("SLURTLE_HEALTH", 1200.0),
            ("SLURTLE_DAMAGE", 25.0),
            ("SLURTLE_SHELL_ABSORB", 0.95),
            ("SPIDER_HIDER_HEALTH", 225.0),
            ("SPIDER_SPITTER_HEALTH", 350.0),
        ];
        for (k, expected) in expected_all_72 {
            let actual = *map
                .get(k)
                .unwrap_or_else(|| panic!("missing official oracle key {k}"));
            assert_eq!(
                actual.to_bits(),
                expected.to_bits(),
                "oracle mismatch for {k}: actual={actual} expected={expected}"
            );
        }

        // Strictly forbid fabricated non-oracle keys documented in V09_SPEC.md Section 1.
        for absent in [
            "LIGHTBULB_LIGHTTIME",
            "PERISH_CAVE_LIGHT_MULT",
            "QUAKING_COOLDOWN",
            "QUAKING_TIME",
            "QUAKE_DURATION",
            "WORM_WALK_SPEED",
            "MONKEY_WALK_SPEED",
            "MONKEY_RUN_SPEED",
        ] {
            assert!(
                !map.contains_key(absent),
                "non-oracle key {absent} must NEVER be fabricated inside v09_tuning_entries()"
            );
        }

        // Verify engine defaults are explicitly segregated & prefixed.
        let defaults = engine_defaults::v09_engine_default_entries();
        assert!(!defaults.is_empty());
        for (k, _) in defaults {
            assert!(k.starts_with("engine_default::"));
        }

        // Verify official cave GROUND tile IDs from world_tiles.json.
        let tiles = cave_tiles::v09_cave_tile_entries();
        assert_eq!(tiles.len(), 22);
        assert_eq!(cave_tiles::CAVE, 13);
        assert_eq!(cave_tiles::FUNGUS, 14);
        assert_eq!(cave_tiles::SINKHOLE, 15);
        assert_eq!(cave_tiles::UNDERROCK, 16);
        assert_eq!(cave_tiles::MUD, 17);
        assert_eq!(cave_tiles::FUNGUSMOON, 46);
        assert_eq!(cave_tiles::WALL_MUD, 157);
        assert!(cave_tiles::is_cave_tile(cave_tiles::CAVE));
        assert!(!cave_tiles::is_cave_tile(2));
    }

    #[test]
    fn cave_darkness_charlie_vs_lantern_light_and_lightbulb_refueling() {
        let dt = 1.0 / 30.0;
        let mut world = CaveWorldState::new(1337);
        assert_eq!(world.ambient_sunlight(), 0.0);
        world.surface_season_temp_c = 25.0;
        world.surface_rain_rate = 1.0;
        assert!((world.cave_ambient_temperature() - 15.0).abs() < 1e-5);
        assert!((world.cave_moisture_rate() - 3.0).abs() < 1e-5);

        // Player 1 stands in total darkness; Player 2 carries a lit lantern.
        let mut p1 = CavePlayerState::new(1, 50.0, 50.0);
        p1.vitals.sanity = 100.0;
        let mut p2 = CavePlayerState::new(2, -50.0, -50.0);
        p2.vitals.sanity = 100.0;
        p2.lantern = Some(LanternState::new(100.0, true));
        world.add_player(p1);
        world.add_player(p2);

        // Place a flower_cave next to player 2 for lightbulb harvesting later.
        world
            .flower_caves
            .insert(10, FlowerCave::new(10, -49.0, -50.0, 2, false));

        // Step 8.5 seconds (255 ticks at 30 Hz).
        let mut charlie_warned_p1 = false;
        let mut charlie_hit_p1 = false;
        let mut charlie_hit_p2 = false;
        for _ in 0..255 {
            for ev in world.step(dt) {
                match ev {
                    CaveEvent::CharlieWarning { player_id: 1 } => charlie_warned_p1 = true,
                    CaveEvent::CharlieAttack {
                        player_id: 1,
                        damage,
                    } => {
                        assert_eq!(damage, engine_defaults::CHARLIE_DAMAGE);
                        charlie_hit_p1 = true;
                    }
                    CaveEvent::CharlieAttack { player_id: 2, .. } => charlie_hit_p2 = true,
                    _ => {}
                }
            }
        }

        assert!(charlie_warned_p1, "player 1 in cave darkness must hear Charlie warning");
        assert!(charlie_hit_p1, "player 1 in cave darkness must be struck by Charlie");
        assert!(!charlie_hit_p2, "player 2 with lit lantern must suffer 0 Charlie hits");

        let p1_after = &world.players[&1];
        let p2_after = &world.players[&2];
        assert_eq!(p1_after.vitals.charlie_hits, 1);
        assert!((p1_after.vitals.hp - 50.0).abs() < 1e-3);
        assert_eq!(p2_after.vitals.charlie_hits, 0);
        assert_eq!(p2_after.vitals.hp, 150.0);

        // Sanity drain in darkness (-50/60 * 8.5 = -7.083) is 10x steeper than in light (-5/60 * 8.5 = -0.708).
        assert!((p1_after.vitals.sanity - (100.0 - (50.0 / 60.0) * 8.5)).abs() < 0.05);
        assert!((p2_after.vitals.sanity - (100.0 - (5.0 / 60.0) * 8.5)).abs() < 0.05);

        // Harvest 2 lightbulbs from flower_cave 10 and refuel player 2's lantern.
        let harvested = world.harvest_flower_cave(2, 10).unwrap();
        assert_eq!(harvested, 2);
        assert_eq!(world.flower_caves[&10].bulbs_available, 0);
        assert_eq!(
            world.flower_caves[&10].regrow_timer_s,
            tuning::FLOWER_CAVE_REGROW_TIME as f32
        );

        let fuel_before = world.players[&2].lantern.unwrap().fuel_s;
        let added = world.refuel_player_lantern(2, 2).unwrap();
        let expected_add =
            (2.0 * tuning::LANTERN_LIGHTTIME * engine_defaults::LIGHTBULB_REFUEL_FRACTION) as f32;
        assert!((added - expected_add).abs() < 1e-3);
        assert!((world.players[&2].lantern.unwrap().fuel_s - (fuel_before + expected_add)).abs() < 1e-3);

        // Turning off lantern pauses fuel consumption.
        assert!(!world.set_player_lantern_lit(2, false).unwrap());
        let paused_fuel = world.players[&2].lantern.unwrap().fuel_s;
        world.step(1.0);
        assert_eq!(world.players[&2].lantern.unwrap().fuel_s, paused_fuel);
    }

    #[test]
    fn sinkhole_beam_wakes_after_cave_light_wake_time_and_sanity_hysteresis() {
        let mut world = CaveWorldState::v09_caves_under_preset(42);
        let mut p = CavePlayerState::new(1, 0.5, 0.5);
        p.vitals.sanity = 30.05; // just above 0.15 * 200 = 30.0
        world.add_player(p);

        // Before CAVE_LIGHT_WAKE_TIME (4.0s), sinkhole beam is not awake yet.
        assert!(!world.player_in_light(1));
        world.step(1.0); // sim_time = 1.0 -> dark drain drops sanity below 30.0 -> insane!
        assert!(world.players[&1].insane);

        // Advance past 4.0s: sinkhole light wakes up.
        for _ in 0..4 {
            world.step(1.0);
        }
        assert!(world.player_in_light(1));

        // Hysteresis check: sanity at 16% (32/200) stays insane; at 18% (36/200) exits insanity.
        world.players.get_mut(&1).unwrap().vitals.sanity = 32.5;
        world.step(0.01);
        assert!(world.players[&1].insane);
        world.players.get_mut(&1).unwrap().vitals.sanity = 36.0;
        world.step(0.01);
        assert!(!world.players[&1].insane);
    }

    #[test]
    fn deterministic_earthquake_scheduler_drops_and_quake_blocker_range() {
        let dt = 0.25;
        let run = |with_blocker: bool| {
            let mut w = CaveWorldState::new(9001);
            let mut p = CavePlayerState::new(1, 0.0, 0.0);
            p.lantern = Some(LanternState::new_full());
            w.add_player(p);
            if with_blocker {
                w.earthquake.add_quake_blocker(0.0, 0.0);
            }
            w.earthquake.drop_interval_s = 0.25;
            w.earthquake.trigger_warning_now();

            let mut saw_started = false;
            let mut saw_ended = false;
            // Warning (6s) + Quaking (12s) + settling (2s) = 20s = 80 steps.
            for _ in 0..80 {
                for ev in w.step(dt) {
                    if matches!(ev, CaveEvent::EarthquakeStarted { .. }) {
                        saw_started = true;
                    }
                    if matches!(ev, CaveEvent::EarthquakeEnded { .. }) {
                        saw_ended = true;
                    }
                }
            }
            (w, saw_started, saw_ended)
        };

        let (w1, s1, e1) = run(false);
        let (w2, s2, e2) = run(false);
        assert!(s1 && e1 && s2 && e2);
        assert_eq!(w1.earthquake.phase, EarthquakePhase::Idle);
        assert_eq!(w1.earthquake.quake_count, 1);
        assert!(w1.earthquake.landed_drops.len() >= 40);
        // Bit-exact deterministic replay.
        assert_eq!(w1.cave_digest(), w2.cave_digest());
        assert_eq!(w1.earthquake.landed_drops, w2.earthquake.landed_drops);

        // Verify diverse cave drops (rocks, flint, gold, gems/boulders) appeared.
        let mut kinds = BTreeSet::new();
        for d in &w1.earthquake.landed_drops {
            kinds.insert(d.kind as u8);
        }
        assert!(kinds.contains(&(QuakeDropKind::Rocks as u8)));
        assert!(kinds.contains(&(QuakeDropKind::Flint as u8)));
        assert!(kinds.contains(&(QuakeDropKind::GoldNugget as u8)));
        assert!(
            kinds.contains(&(QuakeDropKind::RedGem as u8))
                || kinds.contains(&(QuakeDropKind::BlueGem as u8))
        );

        // Verify QUAKE_BLOCKER_RANGE = 40.0 blocks all drops near anchor (0, 0).
        let (wb, sb, eb) = run(true);
        assert!(sb && eb);
        assert_eq!(wb.earthquake.landed_drops.len(), 0);
        assert!(wb.earthquake.blocked_drops_count >= 40);

        // Verify CAVEIN_BOULDER_MINE = 3 pickaxe strikes before pickup.
        let mut wm = CaveWorldState::new(77);
        let mut p = CavePlayerState::new(1, 0.0, 0.0);
        p.lantern = Some(LanternState::new_full());
        wm.add_player(p);
        wm.earthquake.landed_drops.push(QuakeDrop {
            id: 99,
            x: 0.5,
            z: 0.0,
            kind: QuakeDropKind::CaveinBoulder,
            item_uid: 555,
            mine_hits_remaining: tuning::CAVEIN_BOULDER_MINE as u8,
        });
        assert!(matches!(
            wm.pickup_quake_drop(1, 99),
            Err(CaveError::BoulderNotMined(99))
        ));
        assert_eq!(wm.mine_cavein_boulder(1, 99).unwrap(), 2);
        assert_eq!(wm.mine_cavein_boulder(1, 99).unwrap(), 1);
        assert_eq!(wm.mine_cavein_boulder(1, 99).unwrap(), 0);
        let picked = wm.pickup_quake_drop(1, 99).unwrap();
        assert_eq!(picked.item_uid, 555);
        assert_eq!(picked.item_kind, CaveItemKind::Rocks.code());
    }

    #[test]
    fn cave_creature_stategraphs_bat_depth_worm_and_monkey() {
        let dt = 0.1;
        let mut world = CaveWorldState::new(2026);
        let mut p = CavePlayerState::new(1, 0.0, 0.0);
        p.lantern = Some(LanternState::new_full());
        world.add_player(p);

        // 1. Bat within BAT_TARGET_DIST (8.0) chases at 8 u/s and strikes for BAT_DAMAGE (20).
        let bat_id = world.spawn_bat(5.0, 0.0, None);
        let mut bat_hit = false;
        for _ in 0..15 {
            for ev in world.step(dt) {
                if let CaveEvent::BatAttackedPlayer {
                    bat_id: id,
                    player_id: 1,
                    damage,
                } = ev
                {
                    if id == bat_id {
                        assert_eq!(damage, tuning::BAT_DAMAGE as f32);
                        bat_hit = true;
                    }
                }
            }
        }
        assert!(bat_hit, "bat must aggro, close distance, and deal 20 damage");
        assert!(world.damage_bat(bat_id, tuning::BAT_HEALTH as f32, Some(1)).unwrap());
        assert_eq!(world.bats[&bat_id].state, BatState::Dead);
        assert_eq!(world.players[&1].vitals.kills, 1);

        // 2. Depths Worm within WORM_TARGET_DIST (20.0) emerges, chases, winds up, and bites for 75.
        world.players.get_mut(&1).unwrap().vitals.hp = 150.0;
        let worm_id = world.spawn_worm(8.0, 0.0);
        let mut worm_emerged = false;
        let mut worm_hit = false;
        for _ in 0..40 {
            for ev in world.step(dt) {
                match ev {
                    CaveEvent::WormEmerged { worm_id: id, .. } if id == worm_id => {
                        worm_emerged = true;
                    }
                    CaveEvent::WormAttackedPlayer {
                        worm_id: id,
                        player_id: 1,
                        damage,
                    } if id == worm_id => {
                        assert_eq!(damage, tuning::WORM_DAMAGE as f32);
                        worm_hit = true;
                    }
                    _ => {}
                }
            }
        }
        assert!(worm_emerged && worm_hit);
        assert!(!world.damage_worm(worm_id, 400.0, Some(1)).unwrap());
        assert!(world.damage_worm(worm_id, 500.0, Some(1)).unwrap());
        assert_eq!(world.worms[&worm_id].state, DepthWormState::Dead);
        assert!(world
            .ground_loot
            .values()
            .any(|g| g.stack.item_kind == CaveItemKind::WormLight.code()));

        // 3. Splumonkey steals dropped item and returns it on death (zero item loss).
        let monkey_id = world.spawn_monkey(20.0, 0.0);
        let stolen_uid = world.allocate_item_uid();
        world.spawn_ground_loot(
            22.0,
            0.0,
            MigratedItemStack::new(stolen_uid, CaveItemKind::GoldNugget.code(), 3, 0, 1000),
        );
        let mut stole_event = false;
        for _ in 0..20 {
            for ev in world.step(dt) {
                if matches!(
                    ev,
                    CaveEvent::MonkeyStoleItem {
                        monkey_id: id,
                        item_uid,
                    } if id == monkey_id && item_uid == stolen_uid
                ) {
                    stole_event = true;
                }
            }
        }
        assert!(stole_event, "monkey should steal nearby dropped gold");
        assert_eq!(world.monkeys[&monkey_id].stolen_items.len(), 1);

        // Killing the monkey drops the stolen item back with identical item_uid.
        assert!(world
            .damage_monkey(monkey_id, tuning::MONKEY_HEALTH as f32, Some(1))
            .unwrap());
        assert!(world
            .ground_loot
            .values()
            .any(|g| g.stack.item_uid == stolen_uid && g.stack.count == 3));
    }

    #[test]
    fn atomic_forest_caves_forest_roundtrip_conserves_items_and_single_home() {
        let mut ledger = ShardMigrationLedger::new();
        let uid_axe = ledger.allocate_item_uid();
        let uid_twigs = ledger.allocate_item_uid();
        let uid_lantern = ledger.allocate_item_uid();
        let uid_bp_gold = ledger.allocate_item_uid();

        let initial_payload = PlayerMigrationPayload::new(
            777,
            ShardKind::Master,
            PlayerVitalsSnapshot {
                hp: 140.0,
                max_hp: 150.0,
                hunger: 120.0,
                max_hunger: 150.0,
                sanity: 185.0,
                max_sanity: 200.0,
                wetness: 4.5,
                charlie_hits: 0,
                kills: 2,
            },
            18.5,
            vec![
                MigratedItemStack::new(uid_axe, CaveItemKind::Axe.code(), 1, 88, 1000),
                MigratedItemStack::new(uid_twigs, CaveItemKind::Twigs.code(), 12, 0, 1000),
            ],
            vec![MigratedItemStack::new(
                uid_bp_gold,
                CaveItemKind::GoldNugget.code(),
                4,
                0,
                1000,
            )],
            EquipmentSnapshot {
                hands: Some(MigratedItemStack::new(
                    uid_lantern,
                    CaveItemKind::Lantern.code(),
                    1,
                    0,
                    1000,
                )),
                head: None,
                body: None,
                lantern_fuel_s: 300.0,
                lantern_lit: true,
                miner_hat_fuel_s: 0.0,
                miner_hat_lit: false,
                wormlight_s: 0.0,
            },
            TechProgressSnapshot {
                tech_tier: 1,
                prototyped_mask: 0b1011,
            },
            2,
            120.0,
        );
        let pre_hash = initial_payload.item_conservation_hash;
        let pre_counts = initial_payload.item_counts_by_kind();

        // Canonical binary framing roundtrip + tamper detection.
        let encoded = initial_payload.to_canonical_bytes();
        let decoded = PlayerMigrationPayload::from_canonical_bytes(&encoded).unwrap();
        assert_eq!(decoded, initial_payload);
        let mut tampered = encoded.clone();
        tampered[20] ^= 0xFF;
        assert!(PlayerMigrationPayload::from_canonical_bytes(&tampered).is_err());

        ledger
            .register_player_on_shard(ShardKind::Master, initial_payload)
            .unwrap();
        assert_eq!(ledger.active_shard_of(777), Some(ShardKind::Master));
        assert_eq!(ledger.migration_epoch(777), 0);
        assert_eq!(ledger.max_simultaneous_shards_for_player(), 1);

        // --- Leg 1: Forest (Master) -> Caves ---
        let t1 = ledger
            .prepare_migration(777, ShardKind::Master, ShardKind::Caves, 101, 100)
            .unwrap();
        assert_eq!(ledger.wal_entry(t1).unwrap().phase, MigrationPhase::Prepared);
        assert_eq!(ledger.active_shards_for_player(777), vec![ShardKind::Master]);

        // Duplicate prepare while locked must fail.
        assert!(matches!(
            ledger.prepare_migration(777, ShardKind::Master, ShardKind::Caves, 101, 101),
            Err(MigrationError::TransferAlreadyPending { .. })
        ));

        let inflight1 = ledger.begin_in_flight(t1, 102).unwrap();
        assert_eq!(ledger.wal_entry(t1).unwrap().phase, MigrationPhase::InFlight);
        assert!(ledger.active_shards_for_player(777).is_empty());
        assert_eq!(ledger.duplicate_item_uid_count(), 0);
        assert_eq!(inflight1.item_conservation_hash, pre_hash);

        // Forged one-time ticket rejected.
        assert!(matches!(
            ledger.commit_migration(t1, inflight1.one_time_ticket ^ 0x1234, 103),
            Err(MigrationError::InvalidOneTimeTicket { .. })
        ));

        let arrived_caves = ledger
            .commit_migration(t1, inflight1.one_time_ticket, 104)
            .unwrap();
        assert_eq!(ledger.wal_entry(t1).unwrap().phase, MigrationPhase::Committed);
        assert_eq!(ledger.active_shard_of(777), Some(ShardKind::Caves));
        assert_eq!(ledger.migration_epoch(777), 1);
        assert_eq!(arrived_caves.item_conservation_hash, pre_hash);
        assert_eq!(arrived_caves.item_counts_by_kind(), pre_counts);
        assert_eq!(ledger.duplicate_item_uid_count(), 0);

        // Replaying commit on already-committed transfer fails cleanly.
        assert!(matches!(
            ledger.commit_migration(t1, inflight1.one_time_ticket, 105),
            Err(MigrationError::InvalidPhaseTransition { .. })
        ));

        // --- Cave Gameplay: harvest 2 lightbulbs, consume 1 to refuel lantern ---
        let mut cave = CaveWorldState::v09_caves_under_preset(1337);
        let cave_player = CavePlayerState::from_migration_payload(&arrived_caves, 4.5, 2.0).unwrap();
        cave.add_player(cave_player);
        assert_eq!(cave.harvest_flower_cave(777, 1).unwrap(), 2);
        cave.refuel_player_lantern(777, 1).unwrap();
        cave.step(1.0);
        assert_eq!(cave.players[&777].vitals.charlie_hits, 0);

        let updated_cave_payload =
            cave.players[&777].to_migration_payload(ShardKind::Caves, 2, 130.0);
        ledger
            .sync_active_player_payload(ShardKind::Caves, updated_cave_payload.clone())
            .unwrap();

        // --- Leg 2: Caves -> Forest (Master) ---
        let t2 = ledger
            .prepare_migration(777, ShardKind::Caves, ShardKind::Master, 1, 200)
            .unwrap();
        let inflight2 = ledger.begin_in_flight(t2, 201).unwrap();
        let returned_master = ledger
            .commit_migration(t2, inflight2.one_time_ticket, 202)
            .unwrap();

        assert_eq!(ledger.active_shard_of(777), Some(ShardKind::Master));
        assert_eq!(ledger.migration_epoch(777), 2);
        assert_eq!(
            returned_master.item_conservation_hash,
            updated_cave_payload.item_conservation_hash
        );

        // Ledger conservation formula: pre + acquired - consumed == post.
        let post_counts = returned_master.item_counts_by_kind();
        assert_eq!(post_counts.get(&CaveItemKind::Axe.code()), Some(&1));
        assert_eq!(post_counts.get(&CaveItemKind::Twigs.code()), Some(&12));
        assert_eq!(post_counts.get(&CaveItemKind::GoldNugget.code()), Some(&4));
        assert_eq!(post_counts.get(&CaveItemKind::Lantern.code()), Some(&1));
        assert_eq!(
            post_counts.get(&CaveItemKind::Lightbulb.code()),
            Some(&1),
            "2 harvested - 1 consumed for lantern refuel == 1 lightbulb"
        );

        let audit = ledger.verify_all_invariants().unwrap();
        assert_eq!(audit.max_simultaneous_shards_for_player, 1);
        assert_eq!(audit.duplicate_item_uids, 0);
        assert_eq!(audit.stuck_in_flight_count, 0);
        assert_eq!(audit.total_committed_migrations, 2);
        assert_eq!(audit.total_rolled_back_migrations, 0);
    }

    #[test]
    fn in_flight_target_shard_crash_recovers_cleanly_without_stuck_lock_or_duplication() {
        let mut ledger = ShardMigrationLedger::new();
        let uid1 = ledger.allocate_item_uid();
        let uid2 = ledger.allocate_item_uid();
        let payload = PlayerMigrationPayload::new(
            99,
            ShardKind::Master,
            PlayerVitalsSnapshot::default(),
            21.0,
            vec![
                MigratedItemStack::new(uid1, CaveItemKind::Flint.code(), 10, 0, 1000),
                MigratedItemStack::new(uid2, CaveItemKind::Pickaxe.code(), 1, 33, 1000),
            ],
            vec![],
            EquipmentSnapshot::default(),
            TechProgressSnapshot {
                tech_tier: 2,
                prototyped_mask: 0xFF,
            },
            3,
            45.0,
        );
        let original_hash = payload.item_conservation_hash;
        ledger
            .register_player_on_shard(ShardKind::Master, payload)
            .unwrap();

        // Prepare & move InFlight toward Caves, then crash Caves before Commit!
        let t_crash = ledger
            .prepare_migration(99, ShardKind::Master, ShardKind::Caves, 101, 500)
            .unwrap();
        let inflight = ledger.begin_in_flight(t_crash, 501).unwrap();
        assert_eq!(inflight.migration_epoch, 1);
        assert!(ledger.has_in_flight_transfers());
        assert!(ledger.active_shards_for_player(99).is_empty());

        // Target shard (Caves) crashes while transfer is InFlight!
        let recovered = ledger
            .recover_from_shard_crash(ShardKind::Caves, 510)
            .unwrap();
        assert_eq!(recovered, vec![t_crash]);

        // Verify: no stuck InFlight lock, RolledBack WAL entry, restored Active on Master,
        // exact item conservation hash, zero duplicate UIDs, max_simultaneous_shards == 1.
        let wal_entry = ledger.wal_entry(t_crash).unwrap();
        assert_eq!(wal_entry.phase, MigrationPhase::RolledBack);
        assert_eq!(
            wal_entry.reason.as_deref(),
            Some("target_shard_crashed_in_flight")
        );
        assert!(!ledger.has_in_flight_transfers());
        assert_eq!(ledger.active_shard_of(99), Some(ShardKind::Master));
        assert_eq!(ledger.active_shards_for_player(99), vec![ShardKind::Master]);
        assert_eq!(ledger.migration_epoch(99), 0);
        assert_eq!(ledger.highest_allocated_epoch(99), 1);

        let restored = ledger.active_player(ShardKind::Master, 99).unwrap();
        assert_eq!(restored.item_conservation_hash, original_hash);
        assert_eq!(restored.total_item_count(), 11);

        // Late commit from the crashed/rolled-back transfer is strictly rejected.
        assert!(matches!(
            ledger.commit_migration(t_crash, inflight.one_time_ticket, 515),
            Err(MigrationError::InvalidPhaseTransition {
                current: MigrationPhase::RolledBack,
                ..
            })
        ));

        // Retry after Caves reboots succeeds cleanly with strictly higher monotonic epoch (2)!
        let t_retry = ledger
            .prepare_migration(99, ShardKind::Master, ShardKind::Caves, 101, 600)
            .unwrap();
        let inflight_retry = ledger.begin_in_flight(t_retry, 601).unwrap();
        assert_eq!(inflight_retry.migration_epoch, 2);
        let committed = ledger
            .commit_migration(t_retry, inflight_retry.one_time_ticket, 602)
            .unwrap();
        assert_eq!(committed.item_conservation_hash, original_hash);
        assert_eq!(ledger.active_shard_of(99), Some(ShardKind::Caves));
        assert_eq!(ledger.migration_epoch(99), 2);

        let audit = ledger.verify_all_invariants().unwrap();
        assert_eq!(audit.max_simultaneous_shards_for_player, 1);
        assert_eq!(audit.duplicate_item_uids, 0);
        assert_eq!(audit.stuck_in_flight_count, 0);
        assert_eq!(audit.total_committed_migrations, 1);
        assert_eq!(audit.total_rolled_back_migrations, 1);
    }

    #[test]
    fn cave_digest_determinism_and_serde_bounds() {
        assert_serde_bounds::<CaveWorldState>();
        assert_serde_bounds::<ShardMigrationLedger>();
        assert_serde_bounds::<PlayerMigrationPayload>();
        assert_serde_bounds::<MigrationWalEntry>();
        assert_serde_bounds::<MigrationPhase>();
        assert_serde_bounds::<EarthquakeScheduler>();
        assert_serde_bounds::<EarthquakePhase>();
        assert_serde_bounds::<BatEntity>();
        assert_serde_bounds::<DepthWormEntity>();
        assert_serde_bounds::<MonkeyEntity>();
        assert_serde_bounds::<FlowerCave>();
        assert_serde_bounds::<LanternState>();

        let mut a = CaveWorldState::v09_caves_under_preset(54321);
        let mut b = CaveWorldState::v09_caves_under_preset(54321);
        a.add_player(CavePlayerState::new(1, 2.0, 2.0));
        b.add_player(CavePlayerState::new(1, 2.0, 2.0));

        for _ in 0..120 {
            a.step(1.0 / 30.0);
            b.step(1.0 / 30.0);
        }
        assert_eq!(cave_digest(&a), cave_digest(&b));

        // Perturbing state changes digest deterministically.
        b.move_player(1, 3.0, 2.0).unwrap();
        assert_ne!(cave_digest(&a), cave_digest(&b));
    }

    #[test]
    fn bat_spawner_caps_worm_lure_bait_and_monkey_ranged_fling() {
        let mut world = CaveWorldState::new(31415);

        // BatCave respects BATCAVE_MAX_CHILDREN = 4 and spawns every BATCAVE_SPAWN_PERIOD = 20s.
        world
            .bat_spawners
            .insert(1, BatSpawner::new(1, BatSpawnerKind::BatCave, 100.0, 100.0));
        for _ in 0..100 {
            world.step(1.0);
        }
        assert_eq!(world.bats.len(), tuning::BATCAVE_MAX_CHILDREN as usize);
        assert_eq!(world.bat_spawners[&1].active_children, 4);
        assert_eq!(world.bat_spawners[&1].stored_children, 0);

        // Depths worm lure light (WORMLIGHT_RADIUS = 3.0) activates after WORM_LURE_COOLDOWN (30s).
        let mut lure_world = CaveWorldState::new(27182);
        let wid = lure_world.spawn_worm(0.0, 0.0);
        assert!(!lure_world.is_point_in_light(1.0, 0.0));
        for _ in 0..31 {
            lure_world.step(1.0);
        }
        assert!(matches!(
            lure_world.worms[&wid].state,
            DepthWormState::Lure { .. }
        ));
        assert!(lure_world.is_point_in_light(2.5, 0.0));
        assert!(!lure_world.is_point_in_light(4.0, 0.0));

        // Monkey ranged poop fling deals oracle MONKEY_RANGED_DAMAGE = 0 HP and reduces sanity.
        let mut mworld = CaveWorldState::new(999);
        let mut p = CavePlayerState::new(1, 0.0, 0.0);
        p.lantern = Some(LanternState::new_full());
        mworld.add_player(p);
        let mid = mworld.spawn_monkey(12.0, 0.0);
        mworld.monkeys.get_mut(&mid).unwrap().hostile_to = Some(1);
        let hp_before = mworld.players[&1].vitals.hp;
        let san_before = mworld.players[&1].vitals.sanity;
        let mut saw_fling = false;
        for _ in 0..5 {
            for ev in mworld.step(0.1) {
                if let CaveEvent::MonkeyFlungPoop {
                    hp_damage,
                    sanity_delta,
                    ..
                } = ev
                {
                    assert_eq!(hp_damage, 0.0);
                    assert!(sanity_delta < 0.0);
                    saw_fling = true;
                }
            }
        }
        assert!(saw_fling);
        assert_eq!(mworld.players[&1].vitals.hp, hp_before);
        assert!(mworld.players[&1].vitals.sanity < san_before - 4.0);
    }

    #[test]
    fn dropped_lantern_light_pool_and_duplicate_item_uid_rejection() {
        let mut world = CaveWorldState::new(88);
        let mut p = CavePlayerState::new(1, 0.0, 0.0);
        p.lantern = Some(LanternState::new_full());
        world.add_player(p);
        assert!(world.player_in_light(1));
        world.drop_player_lantern(1).unwrap();
        // Moving within LANTERN_LIGHT_RADIUS (7.5) stays illuminated; moving outside enters dark.
        world.move_player(1, 6.0, 0.0).unwrap();
        assert!(world.player_in_light(1));
        world.move_player(1, 10.0, 0.0).unwrap();
        assert!(!world.player_in_light(1));

        // ShardMigrationLedger strictly rejects duplicate item_uids and tampered hashes.
        let mut ledger = ShardMigrationLedger::new();
        let dup_uid = ledger.allocate_item_uid();
        let p1 = PlayerMigrationPayload::new(
            1,
            ShardKind::Master,
            PlayerVitalsSnapshot::default(),
            20.0,
            vec![MigratedItemStack::new(
                dup_uid,
                CaveItemKind::Lantern.code(),
                1,
                0,
                1000,
            )],
            vec![],
            EquipmentSnapshot::default(),
            TechProgressSnapshot::default(),
            1,
            0.0,
        );
        ledger.register_player_on_shard(ShardKind::Master, p1).unwrap();

        let p2_dup = PlayerMigrationPayload::new(
            2,
            ShardKind::Caves,
            PlayerVitalsSnapshot::default(),
            12.0,
            vec![MigratedItemStack::new(
                dup_uid,
                CaveItemKind::Lantern.code(),
                1,
                0,
                1000,
            )],
            vec![],
            EquipmentSnapshot::default(),
            TechProgressSnapshot::default(),
            1,
            0.0,
        );
        assert!(matches!(
            ledger.register_player_on_shard(ShardKind::Caves, p2_dup),
            Err(MigrationError::DuplicateItemUid { item_uid }) if item_uid == dup_uid
        ));

        // Tampered conservation hash rejected.
        let uid_ok = ledger.allocate_item_uid();
        let mut tampered = PlayerMigrationPayload::new(
            3,
            ShardKind::Master,
            PlayerVitalsSnapshot::default(),
            20.0,
            vec![MigratedItemStack::new(
                uid_ok,
                CaveItemKind::Flint.code(),
                5,
                0,
                1000,
            )],
            vec![],
            EquipmentSnapshot::default(),
            TechProgressSnapshot::default(),
            1,
            0.0,
        );
        tampered.inventory[0].count = 99;
        assert!(matches!(
            ledger.register_player_on_shard(ShardKind::Master, tampered),
            Err(MigrationError::ItemConservationMismatch { .. })
        ));
    }

    #[test]
    fn dual_lantern_and_miner_hat_fuels_lit_flags_and_wormlight_survive_round_trip_migration() {
        let mut ledger = ShardMigrationLedger::new();
        let uid_lantern = ledger.allocate_item_uid();
        let uid_hat = ledger.allocate_item_uid();

        // Equip BOTH Lantern (400.0s, lit=true) and MinerHat (120.0s, lit=false) plus active wormlight (180.0s).
        let eq = EquipmentSnapshot {
            hands: Some(MigratedItemStack::new(
                uid_lantern,
                CaveItemKind::Lantern.code(),
                1,
                0,
                1000,
            )),
            head: Some(MigratedItemStack::new(
                uid_hat,
                CaveItemKind::MinerHat.code(),
                1,
                0,
                1000,
            )),
            body: None,
            lantern_fuel_s: 400.0,
            lantern_lit: true,
            miner_hat_fuel_s: 120.0,
            miner_hat_lit: false,
            wormlight_s: 180.0,
        };
        let initial = PlayerMigrationPayload::new(
            42,
            ShardKind::Master,
            PlayerVitalsSnapshot::default(),
            18.0,
            vec![],
            vec![],
            eq,
            TechProgressSnapshot::default(),
            5,
            50.0,
        );

        // Verify canonical wire encoding round-trips all fields faithfully.
        let bytes = initial.to_canonical_bytes();
        let decoded = PlayerMigrationPayload::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded, initial);
        assert_eq!(decoded.equipment.lantern_fuel_s, 400.0);
        assert!(decoded.equipment.lantern_lit);
        assert_eq!(decoded.equipment.miner_hat_fuel_s, 120.0);
        assert!(!decoded.equipment.miner_hat_lit);
        assert_eq!(decoded.equipment.wormlight_s, 180.0);

        // Leg 1: Master -> Caves
        ledger
            .register_player_on_shard(ShardKind::Master, initial)
            .unwrap();
        let t1 = ledger
            .prepare_migration(42, ShardKind::Master, ShardKind::Caves, 101, 10)
            .unwrap();
        let inflight1 = ledger.begin_in_flight(t1, 11).unwrap();
        let arrived_caves = ledger
            .commit_migration(t1, inflight1.one_time_ticket, 12)
            .unwrap();

        let mut cave_player =
            CavePlayerState::from_migration_payload(&arrived_caves, 10.0, 20.0).unwrap();
        assert_eq!(cave_player.lantern.unwrap().fuel_s, 400.0);
        assert!(cave_player.lantern.unwrap().lit);
        assert_eq!(cave_player.miner_hat.unwrap().fuel_s, 120.0);
        assert!(
            !cave_player.miner_hat.unwrap().lit,
            "toggled-off miner hat must remain unlit across migration"
        );
        assert_eq!(cave_player.wormlight_s, 180.0);

        // Toggle lantern OFF and miner hat ON before migrating back to verify both directions!
        cave_player.lantern.as_mut().unwrap().set_lit(false);
        cave_player.miner_hat.as_mut().unwrap().set_lit(true);

        // Leg 2: Caves -> Master
        let return_payload = cave_player.to_migration_payload(ShardKind::Caves, 5, 60.0);
        ledger
            .sync_active_player_payload(ShardKind::Caves, return_payload)
            .unwrap();
        let t2 = ledger
            .prepare_migration(42, ShardKind::Caves, ShardKind::Master, 201, 20)
            .unwrap();
        let inflight2 = ledger.begin_in_flight(t2, 21).unwrap();
        let returned_master = ledger
            .commit_migration(t2, inflight2.one_time_ticket, 22)
            .unwrap();

        let rehydrated =
            CavePlayerState::from_migration_payload(&returned_master, 0.0, 0.0).unwrap();
        assert_eq!(rehydrated.lantern.unwrap().fuel_s, 400.0);
        assert!(!rehydrated.lantern.unwrap().lit);
        assert_eq!(rehydrated.miner_hat.unwrap().fuel_s, 120.0);
        assert!(rehydrated.miner_hat.unwrap().lit);
        assert_eq!(rehydrated.wormlight_s, 180.0);
    }

    #[test]
    fn commit_and_rollback_preserve_escrow_on_corrupt_payload_error() {
        let mut ledger = ShardMigrationLedger::new();
        let uid = ledger.allocate_item_uid();
        let payload = PlayerMigrationPayload::new(
            77,
            ShardKind::Master,
            PlayerVitalsSnapshot::default(),
            20.0,
            vec![MigratedItemStack::new(
                uid,
                CaveItemKind::Flint.code(),
                2,
                0,
                1000,
            )],
            vec![],
            EquipmentSnapshot::default(),
            TechProgressSnapshot::default(),
            1,
            0.0,
        );
        ledger
            .register_player_on_shard(ShardKind::Master, payload)
            .unwrap();
        let tid = ledger
            .prepare_migration(77, ShardKind::Master, ShardKind::Caves, 101, 1)
            .unwrap();
        let inflight = ledger.begin_in_flight(tid, 2).unwrap();

        // Corrupt the escrowed payload in-place so conservation verification fails.
        ledger.in_flight_escrow.get_mut(&tid).unwrap().inventory[0].count = 999;

        assert!(matches!(
            ledger.commit_migration(tid, inflight.one_time_ticket, 3),
            Err(MigrationError::ItemConservationMismatch { .. })
        ));
        // Escrow entry MUST still exist (not silently dropped before validation!).
        assert!(ledger.in_flight_escrow.contains_key(&tid));
        assert_eq!(ledger.wal_entry(tid).unwrap().phase, MigrationPhase::InFlight);

        assert!(matches!(
            ledger.rollback_migration(tid, "corrupt_check", 4),
            Err(MigrationError::ItemConservationMismatch { .. })
        ));
        assert!(ledger.in_flight_escrow.contains_key(&tid));
        assert_eq!(ledger.wal_entry(tid).unwrap().phase, MigrationPhase::InFlight);
    }

    #[test]
    fn cave_world_guards_non_finite_inputs_and_huge_dt_quake_loop() {
        let mut world = CaveWorldState::v09_caves_under_preset(555);
        let mut p = CavePlayerState::new(1, 0.0, 0.0);
        p.lantern = Some(LanternState::new_full());
        p.miner_hat = Some(MinerHatState::new_full());
        p.wormlight_s = 100.0;
        world.add_player(p);

        let bat_id = world.spawn_bat(5.0, 0.0, None);
        let worm_id = world.spawn_worm(8.0, 0.0);
        let monkey_id = world.spawn_monkey(10.0, 0.0);
        let bat_hp = world.bats[&bat_id].hp;
        let worm_hp = world.worms[&worm_id].hp;
        let monkey_hp = world.monkeys[&monkey_id].hp;

        // NaN / Inf / negative / zero damage must NOT kill, heal, or aggro cave creatures.
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -50.0, 0.0] {
            assert_eq!(world.damage_bat(bat_id, bad, Some(1)).unwrap(), false);
            assert_eq!(world.bats[&bat_id].hp, bat_hp);
            assert_eq!(world.bats[&bat_id].state, BatState::Idle);

            assert_eq!(world.damage_worm(worm_id, bad, Some(1)).unwrap(), false);
            assert_eq!(world.worms[&worm_id].hp, worm_hp);

            assert_eq!(world.damage_monkey(monkey_id, bad, Some(1)).unwrap(), false);
            assert_eq!(world.monkeys[&monkey_id].hp, monkey_hp);
            assert_eq!(world.monkeys[&monkey_id].state, MonkeyState::Wander);
        }

        // Non-finite LanternState / MinerHatState fuel sanitizes to 0.0 unlit.
        let bad_lantern = LanternState::new(f32::NAN, true);
        assert_eq!(bad_lantern.fuel_s, 0.0);
        assert!(!bad_lantern.lit);
        let bad_hat = MinerHatState::new(f32::INFINITY, true);
        assert_eq!(bad_hat.fuel_s, 0.0);
        assert!(!bad_hat.lit);

        // Non-finite dt in step() is safely ignored (no NaN poisoning, no Inf quake loop).
        world.earthquake.phase = EarthquakePhase::Quaking;
        world.earthquake.phase_timer_s = 10.0;
        let before_tick = world.tick;
        let before_time = world.sim_time_s;
        for bad_dt in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0, 0.0] {
            assert!(world.step(bad_dt).is_empty());
            assert_eq!(world.tick, before_tick);
            assert_eq!(world.sim_time_s, before_time);
            assert!(world.players[&1].vitals.sanity.is_finite());
            assert!(world.players[&1].temperature.is_finite());
        }

        // Huge finite dt (1e12, where f32 subtraction loses 0.5 interval) must terminate cleanly!
        let evs = world.step(1e12);
        assert!(evs
            .iter()
            .any(|e| matches!(e, CaveEvent::EarthquakeEnded { .. })));
        assert_eq!(world.earthquake.phase, EarthquakePhase::Idle);
        assert!(world.earthquake.phase_timer_s.is_finite());
        assert!(world.earthquake.drop_accumulator_s.is_finite());
        assert!(
            world.earthquake.total_drops_spawned <= 512,
            "huge dt during quake must remain bounded, got {}",
            world.earthquake.total_drops_spawned
        );
    }
}
