//! Pure-Rust deterministic extended DST seasonal & cave bosses (`v2.1`).
//!
//! Covers 6 major bosses alongside Stage 4's Deerclops and Bearger (`bosses.rs`):
//! 1. `Dragonfly` (`dragonfly`) + `Lavae` adds
//! 2. `MooseGoose` (`moose`) + `Mossling` (`mossling`)
//! 3. `Antlion` (`antlion`)
//! 4. `BeeQueen` (`beequeen`) + `GrumbleBee` (`beeguard`)
//! 5. `AncientGuardian` (`minotaur`)
//! 6. `Klaus` (`klaus`) + Red/Blue `GemDeer`
//!
//! Architecture guarantees:
//! - Pure Rust, zero scripting-VM dependencies, zero wall-clock timers.
//! - Fully deterministic (`BTreeMap`, `DeterministicRng`, dual FNV-1a `DigestHasher`).
//! - Serde-serializable manager state for save/load & replay parity.
//! - All combat constants aligned verbatim with `.cache/dst_oracle/bosses_full.json`.

use crate::bosses::{ArmorKind, DeterministicRng, SeasonKind, TargetPlayerView};
use crate::{DigestHasher, WorldDigest};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Exact oracle tuning constants verified against `.cache/dst_oracle/bosses_full.json`.
pub mod tuning {
    // 1. Dragonfly (`dragonfly`)
    pub const DRAGONFLY_HEALTH: f64 = 27500.0;
    pub const DRAGONFLY_DAMAGE: f64 = 150.0;
    pub const DRAGONFLY_FIRE_DAMAGE: f64 = 300.0;
    pub const DRAGONFLY_ATTACK_PERIOD: f64 = 4.0;
    pub const DRAGONFLY_FIRE_ATTACK_PERIOD: f64 = 3.0;
    pub const DRAGONFLY_SPEED: f64 = 5.0;
    pub const DRAGONFLY_FIRE_SPEED: f64 = 7.0;
    pub const DRAGONFLY_ATTACK_RANGE: f64 = 4.0;
    pub const DRAGONFLY_HIT_RANGE: f64 = 5.0;
    pub const DRAGONFLY_FIRE_HIT_RANGE: f64 = 6.0;
    pub const DRAGONFLY_AGGRO_DIST: f64 = 15.0;
    pub const DRAGONFLY_RESET_DIST: f64 = 60.0;
    pub const DRAGONFLY_STUN: f64 = 1250.0;
    pub const DRAGONFLY_STUN_PERIOD: f64 = 5.0;
    pub const DRAGONFLY_STUN_DURATION: f64 = 10.0;
    pub const DRAGONFLY_STUN_COOLDOWN: f64 = 60.0;
    pub const DRAGONFLY_STUN_RESIST: f64 = 250.0;
    pub const DRAGONFLY_BREAKOFF_DAMAGE: f64 = 2500.0;
    pub const DRAGONFLY_ENRAGE_DURATION: f64 = 60.0;
    pub const DRAGONFLY_POUND_CD: f64 = 20.0;
    pub const DRAGONFLY_FREEZE_THRESHOLD: f64 = 8.0;
    pub const DRAGONFLY_ENRAGED_FREEZE_THRESHOLD: f64 = 12.0;
    pub const DRAGONFLY_FREEZE_RESIST: f64 = 100.0;
    pub const DRAGONFLY_HIT_RECOVERY: f64 = 2.0;
    pub const DRAGONFLY_FLYING_HIT_RECOVERY: f64 = 4.0;
    pub const DRAGONFLY_RESPAWN_TIME: f64 = 9600.0;

    // 2. Moose/Goose (`moose`) & Mossling (`mossling`)
    pub const MOOSE_HEALTH: f64 = 6000.0;
    pub const MOOSE_DAMAGE: f64 = 150.0;
    pub const MOOSE_ATTACK_PERIOD: f64 = 3.0;
    pub const MOOSE_WALK_SPEED: f64 = 8.0;
    pub const MOOSE_RUN_SPEED: f64 = 12.0;
    pub const MOOSE_ATTACK_RANGE: f64 = 5.5;
    pub const MOOSE_EGG_DAMAGE: f64 = 10.0;
    pub const MOOSE_EGG_HATCH_TIMER: f64 = 960.0;
    pub const MOOSE_EGG_NUM_MOSSLINGS: usize = 5;

    pub const MOSSLING_HEALTH: f64 = 525.0;
    pub const MOSSLING_DAMAGE: f64 = 50.0;
    pub const MOSSLING_ATTACK_PERIOD: f64 = 3.0;
    pub const MOSSLING_WALK_SPEED: f64 = 8.0;
    pub const MOSSLING_ATTACK_RANGE: f64 = 2.0;

    // 3. Antlion (`antlion`)
    pub const ANTLION_HEALTH: f64 = 6000.0;
    pub const ANTLION_MAX_ATTACK_PERIOD: f64 = 4.0;
    pub const ANTLION_MIN_ATTACK_PERIOD: f64 = 2.0;
    pub const ANTLION_CAST_RANGE: f64 = 15.0;
    pub const ANTLION_CAST_MAX_RANGE: f64 = 20.0;
    pub const ANTLION_DEAGGRO_DIST: f64 = 30.0;
    pub const ANTLION_EAT_HEALING: f64 = 200.0;
    pub const ANTLION_HIT_RECOVERY: f64 = 1.0;
    pub const ANTLION_RAGE_TIME_INITIAL: f64 = 2016.0;
    pub const ANTLION_RAGE_TIME_MIN: f64 = 480.0;
    pub const ANTLION_RAGE_TIME_MAX: f64 = 2880.0;
    pub const ANTLION_RAGE_TIME_FAILURE_SCALE: f64 = 0.8;
    pub const ANTLION_RAGE_TIME_HAPPY_PERCENT: f64 = 0.95;
    pub const ANTLION_RAGE_TIME_UNHAPPY_PERCENT: f64 = 0.6;
    pub const ANTLION_TRIBUTE_TO_RAGE_TIME: f64 = 160.0;
    pub const ANTLION_SLOW_DOWN: f64 = 0.4;
    pub const ANTLION_SPEED_UP: f64 = -0.2;
    pub const ANTLION_WALL_CD: f64 = 20.0;

    // 4. Bee Queen (`beequeen`)
    pub const BEEQUEEN_HEALTH: f64 = 22500.0;
    pub const BEEQUEEN_DAMAGE: f64 = 120.0;
    pub const BEEQUEEN_ATTACK_PERIOD: f64 = 2.0;
    pub const BEEQUEEN_SPEED: f64 = 4.0;
    pub const BEEQUEEN_DODGE_SPEED: f64 = 6.0;
    pub const BEEQUEEN_ATTACK_RANGE: f64 = 4.0;
    pub const BEEQUEEN_HIT_RANGE: f64 = 6.0;
    pub const BEEQUEEN_CHASE_TO_RANGE: f64 = 8.0;
    pub const BEEQUEEN_AGGRO_DIST: f64 = 15.0;
    pub const BEEQUEEN_DEAGGRO_DIST: f64 = 60.0;
    pub const BEEQUEEN_EPICSCARE_RANGE: f64 = 10.0;
    pub const BEEQUEEN_FOCUSTARGET_CD: [f64; 4] = [0.0, 0.0, 20.0, 16.0];
    pub const BEEQUEEN_FOCUSTARGET_RANGE: f64 = 20.0;
    pub const BEEQUEEN_HONEYTRAIL_SPEED_PENALTY: f64 = 0.4;
    pub const BEEQUEEN_MIN_GUARDS_PER_SPAWN: usize = 4;
    pub const BEEQUEEN_MAX_GUARDS_PER_SPAWN: usize = 5;
    pub const BEEQUEEN_TOTAL_GUARDS: usize = 8;
    pub const BEEQUEEN_SPAWNGUARDS_CD: [f64; 4] = [18.0, 16.0, 7.0, 12.0];
    pub const BEEQUEEN_SPAWNGUARDS_CHAIN: [u8; 4] = [0, 1, 0, 1];
    pub const BEEQUEEN_MAX_STUN_LOCKS: u8 = 4;
    pub const BEEQUEEN_HIT_RECOVERY: f64 = 1.0;
    pub const BEEQUEEN_DODGE_HIT_RECOVERY: f64 = 2.0;
    pub const BEEQUEEN_RESPAWN_TIME: f64 = 9600.0;

    // 5. Ancient Guardian (`minotaur`)
    pub const MINOTAUR_HEALTH: f64 = 10000.0;
    pub const MINOTAUR_DAMAGE: f64 = 100.0;
    pub const MINOTAUR_ATTACK_PERIOD: f64 = 2.0;
    pub const MINOTAUR_WALK_SPEED: f64 = 5.0;
    pub const MINOTAUR_RUN_SPEED: f64 = 17.0;
    pub const MINOTAUR_TARGET_DIST: f64 = 25.0;
    pub const MINOTAUR_LEAP_CD: f64 = 10.0;

    // 6. Klaus (`klaus`)
    pub const KLAUS_HEALTH: f64 = 10000.0;
    pub const KLAUS_HEALTH_REZ: f64 = 0.5;
    pub const KLAUS_HEALTH_REGEN: f64 = 25.0;
    pub const KLAUS_DAMAGE: f64 = 75.0;
    pub const KLAUS_ATTACK_PERIOD: f64 = 3.0;
    pub const KLAUS_SPEED: f64 = 2.75;
    pub const KLAUS_ATTACK_RANGE: f64 = 3.0;
    pub const KLAUS_HIT_RANGE: f64 = 4.0;
    pub const KLAUS_AGGRO_DIST: f64 = 15.0;
    pub const KLAUS_DEAGGRO_DIST: f64 = 30.0;
    pub const KLAUS_CHOMP_CD: f64 = 6.0;
    pub const KLAUS_CHOMP_HIT_RANGE: f64 = 3.5;
    pub const KLAUS_CHOMP_MIN_RANGE: f64 = 4.5;
    pub const KLAUS_CHOMP_MAX_RANGE: f64 = 9.0;
    pub const KLAUS_CHOMP_RANGE: f64 = 7.0;
    pub const KLAUS_COMMAND_CD: f64 = 6.0;
    pub const KLAUS_ENRAGE_SCALE: f64 = 1.4;
    pub const KLAUS_EPICSCARE_RANGE: f64 = 10.0;
    pub const KLAUS_HIT_RECOVERY: f64 = 1.0;
    pub const KLAUS_NAUGHTY_MIN_SPAWNS: usize = 2;
    pub const KLAUS_NAUGHTY_MAX_SPAWNS: usize = 6;

    // 7. Toadstool (`toadstool`) & Misery Toadstool (`toadstool_dark`)
    pub const TOADSTOOL_HEALTH: f64 = 52500.0;
    pub const TOADSTOOL_DARK_HEALTH: f64 = 99999.0;
    pub const TOADSTOOL_DAMAGE_LVL: [f64; 4] = [100.0, 120.0, 150.0, 250.0];
    pub const TOADSTOOL_DARK_DAMAGE_LVL: [f64; 4] = [150.0, 175.0, 225.0, 300.0];
    pub const TOADSTOOL_ABSORPTION_LVL: [f64; 4] = [0.0, 0.2, 0.4, 0.8];
    pub const TOADSTOOL_DARK_ABSORPTION_LVL: [f64; 4] = [0.0, 0.25, 0.5, 0.99];
    pub const TOADSTOOL_ATTACK_PERIOD_LVL: [f64; 4] = [3.5, 3.0, 2.5, 2.0];
    pub const TOADSTOOL_SPEED_LVL: [f64; 4] = [0.6, 0.8, 1.2, 3.2];
    pub const TOADSTOOL_ATTACK_RANGE: f64 = 7.0;
    pub const TOADSTOOL_AGGRO_DIST: f64 = 15.0;
    pub const TOADSTOOL_DEAGGRO_DIST: f64 = 25.0;
    pub const TOADSTOOL_EPICSCARE_RANGE: f64 = 10.0;
    pub const TOADSTOOL_HIT_RECOVERY_LVL: [f64; 4] = [1.0, 1.5, 2.0, 3.0];
    pub const TOADSTOOL_MUSHROOMBOMB_CD: f64 = 5.0;
    pub const TOADSTOOL_MUSHROOMBOMB_MIN_RANGE: f64 = 4.0;
    pub const TOADSTOOL_MUSHROOMBOMB_MAX_RANGE: f64 = 8.75;
    pub const TOADSTOOL_MUSHROOMBOMB_RADIUS: f64 = 3.5;
    pub const TOADSTOOL_MUSHROOMBOMB_COUNT_PHASE: [usize; 3] = [4, 5, 6];
    pub const TOADSTOOL_MUSHROOMSPROUT_CD: f64 = 45.0;
    pub const TOADSTOOL_MUSHROOMSPROUT_CHOPS: u8 = 10;
    pub const TOADSTOOL_DARK_MUSHROOMSPROUT_CHOPS: u8 = 14;
    pub const TOADSTOOL_MUSHROOMSPROUT_DURATION: f64 = 15.0;
    pub const TOADSTOOL_MUSHROOMSPROUT_MIN_RANGE: f64 = 6.0;
    pub const TOADSTOOL_MUSHROOMSPROUT_MAX_RANGE: f64 = 10.0;
    pub const TOADSTOOL_MUSHROOMSPROUT_NUM: usize = 8;
    pub const TOADSTOOL_POUND_CD: f64 = 20.0;
    pub const TOADSTOOL_SPOREBOMB_ATTACK_RANGE: f64 = 10.0;
    pub const TOADSTOOL_SPOREBOMB_HIT_RANGE: f64 = 14.0;
    pub const TOADSTOOL_SPOREBOMB_CD_PHASE: [f64; 3] = [14.0, 10.0, 10.0];
    pub const TOADSTOOL_SPOREBOMB_TIMER: f64 = 3.5;
    pub const TOADSTOOL_SPORECLOUD_DAMAGE: f64 = 20.0;
    pub const TOADSTOOL_SPORECLOUD_LIFETIME: f64 = 60.0;
    pub const TOADSTOOL_SPORECLOUD_RADIUS: f64 = 3.5;
    pub const TOADSTOOL_SPORECLOUD_TICK: f64 = 1.0;
    pub const TOADSTOOL_SPORECLOUD_ROT: f64 = 0.07;
    pub const TOADSTOOL_RESPAWN_TIME: f64 = 9600.0;
}

/// Non-oracle stategraph / add parameters separated cleanly from `tuning`.
pub mod engine_defaults {
    pub const LAVAE_HEALTH: f32 = 500.0;
    pub const LAVAE_DAMAGE: f32 = 50.0;
    pub const LAVAE_ATTACK_PERIOD: f32 = 2.0;
    pub const LAVAE_COUNT_PER_WAVE: usize = 3;
    pub const DRAGONFLY_FIRE_RING_HITS: u8 = 3;
    pub const DRAGONFLY_FIRE_RING_INTERVAL_S: f32 = 0.65;
    pub const DRAGONFLY_FIRE_RING_RADIUS: f32 = 7.5;
    pub const DRAGONFLY_LAVAE_SPAWN_CD_S: f32 = 18.0;
    pub const DRAGONFLY_BURN_DURATION_S: f32 = 4.0;

    pub const MOOSE_HONK_CD_S: f32 = 10.0;
    pub const MOOSE_HONK_WINDUP_S: f32 = 0.8;
    pub const MOOSE_HONK_RADIUS: f32 = 9.0;
    pub const MOSSLING_WHIRLWIND_CD_S: f32 = 6.0;
    pub const MOSSLING_WHIRLWIND_DURATION_S: f32 = 3.0;
    pub const MOSSLING_WHIRLWIND_RADIUS: f32 = 3.5;
    pub const MOSSLING_WHIRLWIND_DPS: f32 = 28.0;

    pub const ANTLION_SPIKE_DAMAGE: f32 = 50.0;
    pub const ANTLION_SPIKE_WINDUP_S: f32 = 0.75;
    pub const ANTLION_SPIKE_RADIUS: f32 = 2.2;
    pub const ANTLION_WALL_RADIUS: f32 = 14.0;
    pub const ANTLION_WALL_DURATION_S: f32 = 12.0;
    pub const ANTLION_FROZEN_DURATION_S: f32 = 12.0;

    pub const GRUMBLE_BEE_HEALTH: f32 = 180.0;
    pub const GRUMBLE_BEE_DAMAGE: f32 = 10.0;
    pub const GRUMBLE_BEE_PUFFY_DAMAGE: f32 = 20.0;
    pub const GRUMBLE_BEE_ATTACK_PERIOD: f32 = 2.0;
    pub const GRUMBLE_BEE_SPEED: f32 = 6.0;
    pub const BEEQUEEN_HONEY_TRAIL_INTERVAL_S: f32 = 1.5;
    pub const BEEQUEEN_HONEY_TRAIL_RADIUS: f32 = 3.0;
    pub const BEEQUEEN_HONEY_TRAIL_DURATION_S: f32 = 10.0;
    pub const BEEQUEEN_SCREECH_PANIC_S: f32 = 2.5;
    pub const BEEQUEEN_SCREECH_WINDUP_S: f32 = 0.8;

    pub const MINOTAUR_CHARGE_CD_S: f32 = 8.0;
    pub const MINOTAUR_CHARGE_WINDUP_S: f32 = 0.7;
    pub const MINOTAUR_CHARGE_DURATION_S: f32 = 1.6;
    pub const MINOTAUR_CHARGE_HIT_RADIUS: f32 = 3.5;
    pub const MINOTAUR_PILLAR_STUN_S: f32 = 5.0;
    pub const MINOTAUR_STUN_DAMAGE_MULT: f32 = 1.5;
    pub const MINOTAUR_LEAP_WINDUP_S: f32 = 0.9;
    pub const MINOTAUR_LEAP_RADIUS: f32 = 5.5;
    pub const MINOTAUR_LEAP_DAMAGE: f32 = 120.0;
    pub const MINOTAUR_PHASE2_HP_RATIO: f32 = 0.60;
    pub const MINOTAUR_TENTACLE_CD_S: f32 = 7.0;
    pub const MINOTAUR_TENTACLE_DPS: f32 = 34.0;
    pub const MINOTAUR_TENTACLE_DURATION_S: f32 = 8.0;

    pub const GEM_DEER_HEALTH: f32 = 1600.0;
    pub const GEM_DEER_DAMAGE: f32 = 40.0;
    pub const GEM_DEER_SPELL_RADIUS: f32 = 4.5;
    pub const GEM_DEER_SPELL_WINDUP_S: f32 = 1.0;
    pub const GEM_DEER_SPELL_DURATION_S: f32 = 6.0;
    pub const GEM_DEER_ICE_FREEZE_DELTA: f32 = 35.0;
    pub const GEM_DEER_FIRE_BURN_S: f32 = 4.0;
    pub const KLAUS_ENRAGE_DAMAGE_MULT: f32 = 2.0;
    pub const KLAUS_ENRAGE_SPEED_MULT: f32 = super::tuning::KLAUS_ENRAGE_SCALE as f32;
    pub const KLAUS_CHOMP_WINDUP_S: f32 = 0.6;
    pub const KLAUS_CHOMP_DAMAGE_MULT: f32 = 1.5;
    pub const KLAUS_UNCHAIN_DURATION_S: f32 = 1.5;
    pub const KLAUS_KRAMPUS_SACK_CHANCE: f64 = 0.10;
    pub const TOADSTOOL_POUND_WINDUP_S: f32 = 0.75;
    pub const TOADSTOOL_MUSHROOMBOMB_WINDUP_S: f32 = 1.2;
    pub const TOADSTOOL_MUSHROOMBOMB_DAMAGE: f32 = 100.0;
    pub const TOADSTOOL_POUND_PANIC_S: f32 = 1.5;
}

/// Oracle row matching top-level numeric fields of `bosses_full.json`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BossOracleSpec {
    pub id: &'static str,
    pub health: f64,
    pub damage: Option<f64>,
    pub attack_period: f64,
    pub walk_speed: Option<f64>,
    pub run_speed: Option<f64>,
    pub attack_range: Option<f64>,
    pub aggro_dist: Option<f64>,
}

const ORACLE_SPECS: [BossOracleSpec; 8] = [
    BossOracleSpec {
        id: "dragonfly",
        health: tuning::DRAGONFLY_HEALTH,
        damage: Some(tuning::DRAGONFLY_DAMAGE),
        attack_period: tuning::DRAGONFLY_ATTACK_PERIOD,
        walk_speed: Some(tuning::DRAGONFLY_SPEED),
        run_speed: Some(tuning::DRAGONFLY_FIRE_SPEED),
        attack_range: Some(tuning::DRAGONFLY_ATTACK_RANGE),
        aggro_dist: Some(tuning::DRAGONFLY_AGGRO_DIST),
    },
    BossOracleSpec {
        id: "moose",
        health: tuning::MOOSE_HEALTH,
        damage: Some(tuning::MOOSE_DAMAGE),
        attack_period: tuning::MOOSE_ATTACK_PERIOD,
        walk_speed: Some(tuning::MOOSE_WALK_SPEED),
        run_speed: Some(tuning::MOOSE_RUN_SPEED),
        attack_range: Some(tuning::MOOSE_ATTACK_RANGE),
        aggro_dist: None,
    },
    BossOracleSpec {
        id: "mossling",
        health: tuning::MOSSLING_HEALTH,
        damage: Some(tuning::MOSSLING_DAMAGE),
        attack_period: tuning::MOSSLING_ATTACK_PERIOD,
        walk_speed: Some(tuning::MOSSLING_WALK_SPEED),
        run_speed: Some(tuning::MOSSLING_WALK_SPEED),
        attack_range: Some(tuning::MOSSLING_ATTACK_RANGE),
        aggro_dist: None,
    },
    BossOracleSpec {
        id: "antlion",
        health: tuning::ANTLION_HEALTH,
        damage: None,
        attack_period: tuning::ANTLION_MAX_ATTACK_PERIOD,
        walk_speed: None,
        run_speed: None,
        attack_range: Some(tuning::ANTLION_CAST_RANGE),
        aggro_dist: None,
    },
    BossOracleSpec {
        id: "beequeen",
        health: tuning::BEEQUEEN_HEALTH,
        damage: Some(tuning::BEEQUEEN_DAMAGE),
        attack_period: tuning::BEEQUEEN_ATTACK_PERIOD,
        walk_speed: Some(tuning::BEEQUEEN_SPEED),
        run_speed: Some(tuning::BEEQUEEN_SPEED),
        attack_range: Some(tuning::BEEQUEEN_ATTACK_RANGE),
        aggro_dist: Some(tuning::BEEQUEEN_AGGRO_DIST),
    },
    BossOracleSpec {
        id: "minotaur",
        health: tuning::MINOTAUR_HEALTH,
        damage: Some(tuning::MINOTAUR_DAMAGE),
        attack_period: tuning::MINOTAUR_ATTACK_PERIOD,
        walk_speed: Some(tuning::MINOTAUR_WALK_SPEED),
        run_speed: Some(tuning::MINOTAUR_RUN_SPEED),
        attack_range: None,
        aggro_dist: Some(tuning::MINOTAUR_TARGET_DIST),
    },
    BossOracleSpec {
        id: "klaus",
        health: tuning::KLAUS_HEALTH,
        damage: Some(tuning::KLAUS_DAMAGE),
        attack_period: tuning::KLAUS_ATTACK_PERIOD,
        walk_speed: Some(tuning::KLAUS_SPEED),
        run_speed: Some(tuning::KLAUS_SPEED),
        attack_range: Some(tuning::KLAUS_ATTACK_RANGE),
        aggro_dist: Some(tuning::KLAUS_AGGRO_DIST),
    },
    BossOracleSpec {
        id: "toadstool",
        health: tuning::TOADSTOOL_HEALTH,
        damage: Some(tuning::TOADSTOOL_DAMAGE_LVL[0]),
        attack_period: tuning::TOADSTOOL_ATTACK_PERIOD_LVL[0],
        walk_speed: Some(tuning::TOADSTOOL_SPEED_LVL[0]),
        run_speed: Some(tuning::TOADSTOOL_SPEED_LVL[0]),
        attack_range: Some(tuning::TOADSTOOL_ATTACK_RANGE),
        aggro_dist: Some(tuning::TOADSTOOL_AGGRO_DIST),
    },
];

/// Returns all 8 oracle specs covered by `bosses_ext`.
pub fn oracle_specs() -> &'static [BossOracleSpec] {
    &ORACLE_SPECS
}

/// The 7 major extended DST seasonal & cave bosses (discriminants `0..=5` stay stable).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ExtendedBossKind {
    Dragonfly = 0,
    MooseGoose = 1,
    Antlion = 2,
    BeeQueen = 3,
    AncientGuardian = 4,
    Klaus = 5,
    Toadstool = 6,
}

impl ExtendedBossKind {
    pub const ALL: [Self; 7] = [
        Self::Dragonfly,
        Self::MooseGoose,
        Self::Antlion,
        Self::BeeQueen,
        Self::AncientGuardian,
        Self::Klaus,
        Self::Toadstool,
    ];

    pub const fn oracle_id(self) -> &'static str {
        match self {
            Self::Dragonfly => "dragonfly",
            Self::MooseGoose => "moose",
            Self::Antlion => "antlion",
            Self::BeeQueen => "beequeen",
            Self::AncientGuardian => "minotaur",
            Self::Klaus => "klaus",
            Self::Toadstool => "toadstool",
        }
    }

    pub const fn max_health(self) -> f32 {
        match self {
            Self::Dragonfly => tuning::DRAGONFLY_HEALTH as f32,
            Self::MooseGoose => tuning::MOOSE_HEALTH as f32,
            Self::Antlion => tuning::ANTLION_HEALTH as f32,
            Self::BeeQueen => tuning::BEEQUEEN_HEALTH as f32,
            Self::AncientGuardian => tuning::MINOTAUR_HEALTH as f32,
            Self::Klaus => tuning::KLAUS_HEALTH as f32,
            Self::Toadstool => tuning::TOADSTOOL_HEALTH as f32,
        }
    }

    pub const fn base_damage(self) -> f32 {
        match self {
            Self::Dragonfly => tuning::DRAGONFLY_DAMAGE as f32,
            Self::MooseGoose => tuning::MOOSE_DAMAGE as f32,
            Self::Antlion => engine_defaults::ANTLION_SPIKE_DAMAGE,
            Self::BeeQueen => tuning::BEEQUEEN_DAMAGE as f32,
            Self::AncientGuardian => tuning::MINOTAUR_DAMAGE as f32,
            Self::Klaus => tuning::KLAUS_DAMAGE as f32,
            Self::Toadstool => tuning::TOADSTOOL_DAMAGE_LVL[0] as f32,
        }
    }

    pub const fn attack_period(self) -> f32 {
        match self {
            Self::Dragonfly => tuning::DRAGONFLY_ATTACK_PERIOD as f32,
            Self::MooseGoose => tuning::MOOSE_ATTACK_PERIOD as f32,
            Self::Antlion => tuning::ANTLION_MAX_ATTACK_PERIOD as f32,
            Self::BeeQueen => tuning::BEEQUEEN_ATTACK_PERIOD as f32,
            Self::AncientGuardian => tuning::MINOTAUR_ATTACK_PERIOD as f32,
            Self::Klaus => tuning::KLAUS_ATTACK_PERIOD as f32,
            Self::Toadstool => tuning::TOADSTOOL_ATTACK_PERIOD_LVL[0] as f32,
        }
    }

    pub const fn walk_speed(self) -> f32 {
        match self {
            Self::Dragonfly => tuning::DRAGONFLY_SPEED as f32,
            Self::MooseGoose => tuning::MOOSE_WALK_SPEED as f32,
            Self::Antlion => 0.0,
            Self::BeeQueen => tuning::BEEQUEEN_SPEED as f32,
            Self::AncientGuardian => tuning::MINOTAUR_WALK_SPEED as f32,
            Self::Klaus => tuning::KLAUS_SPEED as f32,
            Self::Toadstool => tuning::TOADSTOOL_SPEED_LVL[0] as f32,
        }
    }

    pub const fn run_speed(self) -> f32 {
        match self {
            Self::Dragonfly => tuning::DRAGONFLY_FIRE_SPEED as f32,
            Self::MooseGoose => tuning::MOOSE_RUN_SPEED as f32,
            Self::Antlion => 0.0,
            Self::BeeQueen => tuning::BEEQUEEN_SPEED as f32,
            Self::AncientGuardian => tuning::MINOTAUR_RUN_SPEED as f32,
            Self::Klaus => tuning::KLAUS_SPEED as f32,
            Self::Toadstool => tuning::TOADSTOOL_SPEED_LVL[0] as f32,
        }
    }

    pub const fn attack_range(self) -> f32 {
        match self {
            Self::Dragonfly => tuning::DRAGONFLY_ATTACK_RANGE as f32,
            Self::MooseGoose => tuning::MOOSE_ATTACK_RANGE as f32,
            Self::Antlion => tuning::ANTLION_CAST_RANGE as f32,
            Self::BeeQueen => tuning::BEEQUEEN_ATTACK_RANGE as f32,
            Self::AncientGuardian => 4.0,
            Self::Klaus => tuning::KLAUS_ATTACK_RANGE as f32,
            Self::Toadstool => tuning::TOADSTOOL_ATTACK_RANGE as f32,
        }
    }

    pub const fn aggro_dist(self) -> f32 {
        match self {
            Self::Dragonfly => tuning::DRAGONFLY_AGGRO_DIST as f32,
            Self::MooseGoose => 16.0,
            Self::Antlion => tuning::ANTLION_CAST_RANGE as f32,
            Self::BeeQueen => tuning::BEEQUEEN_AGGRO_DIST as f32,
            Self::AncientGuardian => tuning::MINOTAUR_TARGET_DIST as f32,
            Self::Klaus => tuning::KLAUS_AGGRO_DIST as f32,
            Self::Toadstool => tuning::TOADSTOOL_AGGRO_DIST as f32,
        }
    }

    pub const fn preferred_season(self) -> Option<SeasonKind> {
        match self {
            Self::Dragonfly => None,
            Self::MooseGoose => Some(SeasonKind::Spring),
            Self::Antlion => Some(SeasonKind::Summer),
            Self::BeeQueen => None,
            Self::AncientGuardian => None,
            Self::Klaus => Some(SeasonKind::Winter),
            Self::Toadstool => None,
        }
    }
}

/// Element shared by Klaus's Gem Deer and spell circles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum GemElement {
    Fire = 0,
    Ice = 1,
}

/// Tribute item offered to Antlion.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum AntlionTributeKind {
    Trinket { value_mult: f32 },
    ThermalStoneWarm,
    ThermalStoneFrozen,
}

/// Minion kind owned by extended bosses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum BossMinionKind {
    Lavae = 0,
    Mossling = 1,
    GrumbleBee = 2,
    RedGemDeer = 3,
    BlueGemDeer = 4,
    Sporecap = 5,
}

impl BossMinionKind {
    pub const fn prefab_name(self) -> &'static str {
        match self {
            Self::Lavae => "lavae",
            Self::Mossling => "mossling",
            Self::GrumbleBee => "beeguard",
            Self::RedGemDeer => "deer_red",
            Self::BlueGemDeer => "deer_blue",
            Self::Sporecap => "mushroomsprout",
        }
    }

    pub const fn max_health(self) -> f32 {
        match self {
            Self::Lavae => engine_defaults::LAVAE_HEALTH,
            Self::Mossling => tuning::MOSSLING_HEALTH as f32,
            Self::GrumbleBee => engine_defaults::GRUMBLE_BEE_HEALTH,
            Self::RedGemDeer | Self::BlueGemDeer => engine_defaults::GEM_DEER_HEALTH,
            Self::Sporecap => tuning::TOADSTOOL_MUSHROOMSPROUT_CHOPS as f32,
        }
    }

    pub const fn base_damage(self) -> f32 {
        match self {
            Self::Lavae => engine_defaults::LAVAE_DAMAGE,
            Self::Mossling => tuning::MOSSLING_DAMAGE as f32,
            Self::GrumbleBee => engine_defaults::GRUMBLE_BEE_DAMAGE,
            Self::RedGemDeer | Self::BlueGemDeer => engine_defaults::GEM_DEER_DAMAGE,
            Self::Sporecap => 0.0,
        }
    }

    pub const fn speed(self) -> f32 {
        match self {
            Self::Lavae => 4.5,
            Self::Mossling => tuning::MOSSLING_WALK_SPEED as f32,
            Self::GrumbleBee => engine_defaults::GRUMBLE_BEE_SPEED,
            Self::RedGemDeer | Self::BlueGemDeer => 5.0,
            Self::Sporecap => 0.0,
        }
    }
}

/// Active minion entity spawned by one of the extended bosses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BossMinion {
    pub id: u32,
    pub owner_boss_id: u32,
    pub kind: BossMinionKind,
    pub x: f32,
    pub z: f32,
    pub hp: f32,
    pub max_hp: f32,
    pub attack_cooldown_s: f32,
    pub special_cooldown_s: f32,
    pub enraged: bool,
    pub puffy: bool,
    pub alive: bool,
}

/// Labyrinth pillar that stuns `AncientGuardian` on bull-charge collision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArenaPillar {
    pub id: u32,
    pub x: f32,
    pub z: f32,
    pub radius: f32,
    pub intact: bool,
}

/// Client-facing attack telegraph geometry.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum TelegraphKind {
    FireRing { ring_index: u8 },
    DisarmHonk,
    SandSpike,
    SandWallRing,
    FocusScreech,
    BullCharge { dir_x: f32, dir_z: f32, length: f32 },
    LeapSlam,
    ShadowTentacle,
    ChompLunge { dir_x: f32, dir_z: f32 },
    GemSpellCircle { element: GemElement },
    MushroomBomb,
    SporeBomb,
    ToadstoolPound,
}

/// Pending telegraphed boss attack waiting to detonate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BossAttackTelegraph {
    pub id: u32,
    pub boss_id: u32,
    pub boss_kind: ExtendedBossKind,
    pub kind: TelegraphKind,
    pub x: f32,
    pub z: f32,
    pub radius: f32,
    pub remaining_s: f32,
    pub total_s: f32,
    pub damage: f32,
}

/// Persistent ground hazard geometry for client rendering and simulation ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum HazardZoneKind {
    MagmaPool = 0,
    LightningWhirlwind = 1,
    SandCastleWall = 2,
    SandSpikeTrap = 3,
    HoneyTrail = 4,
    ShadowTentacleField = 5,
    IceSpellCircle = 6,
    FireSpellCircle = 7,
    SporeCloud = 8,
}

/// Active ground hazard zone emitted by bosses or minions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BossHazardZone {
    pub id: u32,
    pub boss_id: u32,
    pub boss_kind: ExtendedBossKind,
    pub kind: HazardZoneKind,
    pub x: f32,
    pub z: f32,
    pub radius: f32,
    pub remaining_s: f32,
    pub slow_ratio: f32,
    pub dps: f32,
    pub tick_timer_s: f32,
}

/// Prefab-based boss loot drop entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BossLootDrop {
    pub prefab: String,
    pub count: u16,
    pub x: f32,
    pub z: f32,
}

/// Deterministic sound cues emitted by boss mechanics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum BossAudioEvent {
    DragonflyRoar = 0,
    DragonflyStun = 1,
    DragonflyEnrage = 2,
    DragonflyFirePound = 3,
    MooseHonk = 4,
    MosslingTornado = 5,
    AntlionRumble = 6,
    AntlionSinkholeWarning = 7,
    AntlionFrozen = 8,
    BeeQueenScreech = 9,
    BeeQueenSpawnGuards = 10,
    MinotaurCharge = 11,
    MinotaurPillarCrash = 12,
    MinotaurLeapSlam = 13,
    MinotaurShadowSummon = 14,
    KlausUnchain = 15,
    KlausEnrage = 16,
    KlausChomp = 17,
    KlausCastIce = 18,
    KlausCastFire = 19,
    BossDefeated = 20,
    ToadstoolRoar = 21,
    ToadstoolPound = 22,
    ToadstoolSporeCloud = 23,
}

/// Status effect flags accumulated for a player during a tick.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayerStatusEffect {
    pub player_id: u32,
    pub disarmed: bool,
    pub freeze_delta: f32,
    pub burn_s: f32,
    pub slow_ratio: f32,
    pub panic_s: f32,
}

/// Player snapshot passed into `ExtendedBossManager::step`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BossTargetInput {
    pub player_id: u32,
    pub x: f32,
    pub z: f32,
    pub alive: bool,
    pub armor: ArmorKind,
    pub insulated_or_blocking: bool,
}

impl BossTargetInput {
    pub const fn from_target_view(view: TargetPlayerView, insulated_or_blocking: bool) -> Self {
        Self {
            player_id: view.player_id,
            x: view.x,
            z: view.z,
            alive: view.alive,
            armor: view.armor,
            insulated_or_blocking,
        }
    }
}

/// Aggregated combat output returned by boss steps and damage calls.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BossCombatOutcome {
    pub player_damage: BTreeMap<u32, f32>,
    pub armor_absorbed: BTreeMap<u32, f32>,
    pub status_effects: BTreeMap<u32, PlayerStatusEffect>,
    pub sinkhole_triggered: bool,
    pub cave_in_triggered: bool,
    pub loot_drops: Vec<BossLootDrop>,
    pub audio_events: Vec<BossAudioEvent>,
}

impl BossCombatOutcome {
    fn add_hit(&mut self, target: &BossTargetInput, raw_damage: f32) {
        if !target.alive || !raw_damage.is_finite() || raw_damage <= 0.0 {
            return;
        }
        let (hp_dmg, absorbed) = target.armor.split_damage(raw_damage);
        if hp_dmg > 0.0 {
            *self.player_damage.entry(target.player_id).or_insert(0.0) += hp_dmg;
        }
        if absorbed > 0.0 {
            *self.armor_absorbed.entry(target.player_id).or_insert(0.0) += absorbed;
        }
    }

    fn status_mut(&mut self, player_id: u32) -> &mut PlayerStatusEffect {
        self.status_effects
            .entry(player_id)
            .or_insert_with(|| PlayerStatusEffect {
                player_id,
                ..PlayerStatusEffect::default()
            })
    }

    fn push_loot(&mut self, prefab: &str, count: u16, x: f32, z: f32) {
        if count > 0 {
            self.loot_drops.push(BossLootDrop {
                prefab: prefab.to_string(),
                count,
                x,
                z,
            });
        }
    }

    pub fn disarmed_players(&self) -> Vec<u32> {
        self.status_effects
            .iter()
            .filter_map(|(&pid, fx)| fx.disarmed.then_some(pid))
            .collect()
    }

    pub fn merge(&mut self, other: Self) {
        for (pid, dmg) in other.player_damage {
            *self.player_damage.entry(pid).or_insert(0.0) += dmg;
        }
        for (pid, abs) in other.armor_absorbed {
            *self.armor_absorbed.entry(pid).or_insert(0.0) += abs;
        }
        for (pid, fx) in other.status_effects {
            let entry = self.status_mut(pid);
            entry.disarmed |= fx.disarmed;
            entry.freeze_delta += fx.freeze_delta;
            entry.burn_s = entry.burn_s.max(fx.burn_s);
            entry.slow_ratio = entry.slow_ratio.max(fx.slow_ratio);
            entry.panic_s = entry.panic_s.max(fx.panic_s);
        }
        self.sinkhole_triggered |= other.sinkhole_triggered;
        self.cave_in_triggered |= other.cave_in_triggered;
        self.loot_drops.extend(other.loot_drops);
        self.audio_events.extend(other.audio_events);
    }
}

// ============================================================================
// Per-Boss State Machines
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum DragonflyPhase {
    Normal = 0,
    Stunned = 1,
    Enraged = 2,
    GroundPound = 3,
    Dead = 4,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DragonflyData {
    pub phase: DragonflyPhase,
    pub stun_window_damage: f32,
    pub stun_window_timer_s: f32,
    pub stun_cooldown_s: f32,
    pub stun_duration_s: f32,
    pub scale_damage_accum: f32,
    pub scales_dropped: bool,
    pub enraged: bool,
    pub enrage_timer_s: f32,
    pub fire_immune: bool,
    pub pound_cooldown_s: f32,
    pub pound_hits_remaining: u8,
    pub pound_hit_timer_s: f32,
    pub lavae_spawn_cooldown_s: f32,
    pub lavae_spawned_once: bool,
    pub magma_pools: Vec<(f32, f32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum MoosePhase {
    Normal = 0,
    HonkWindup = 1,
    Dead = 2,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MooseGooseData {
    pub phase: MoosePhase,
    pub honk_cooldown_s: f32,
    pub honk_windup_s: f32,
    pub egg_laid: bool,
    pub egg_pos: Option<(f32, f32)>,
    pub egg_hatch_timer_s: f32,
    pub egg_hatched: bool,
    pub mosslings_enraged: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum AntlionPhase {
    Passive = 0,
    Appeased = 1,
    Frozen = 2,
    Enraged = 3,
    Dead = 4,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AntlionData {
    pub phase: AntlionPhase,
    pub rage_timer_s: f32,
    pub failure_count: u32,
    pub tribute_count: u32,
    pub frozen_timer_s: f32,
    pub wall_cooldown_s: f32,
    pub cast_cooldown_s: f32,
    pub sinkholes_triggered: u32,
    pub cave_ins_triggered: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BeeQueenData {
    pub phase: u8,
    pub spawn_guards_cd_s: f32,
    pub focus_target_cd_s: f32,
    pub screech_windup_s: f32,
    pub honey_trail_timer_s: f32,
    pub focus_target_player_id: Option<u32>,
    pub guards_focused: bool,
    pub chain_pending: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum MinotaurPhase {
    Chase = 0,
    ChargeWindup = 1,
    Charging = 2,
    Stunned = 3,
    LeapWindup = 4,
    Dead = 5,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AncientGuardianData {
    pub state: MinotaurPhase,
    pub combat_phase: u8,
    pub charge_cooldown_s: f32,
    pub charge_windup_s: f32,
    pub charge_remaining_s: f32,
    pub charge_dir_x: f32,
    pub charge_dir_z: f32,
    pub leap_cooldown_s: f32,
    pub leap_windup_s: f32,
    pub stun_timer_s: f32,
    pub tentacle_cooldown_s: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum KlausAction {
    Chase = 0,
    Unchaining = 1,
    ChompWindup = 2,
    Dead = 3,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KlausData {
    pub action: KlausAction,
    pub phase: u8,
    pub revived: bool,
    pub enraged: bool,
    pub unchain_timer_s: f32,
    pub command_cooldown_s: f32,
    pub chomp_cooldown_s: f32,
    pub chomp_windup_s: f32,
    pub chomp_dir_x: f32,
    pub chomp_dir_z: f32,
    pub gem_deer_killed: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ToadstoolPhase {
    Normal = 0,
    PoundWindup = 1,
    Dead = 2,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToadstoolData {
    pub phase: ToadstoolPhase,
    pub combat_phase: u8,
    pub is_dark: bool,
    pub level: u8,
    pub mushroombomb_cooldown_s: f32,
    pub mushroomsprout_cooldown_s: f32,
    pub sporebomb_cooldown_s: f32,
    pub pound_cooldown_s: f32,
    pub pound_windup_s: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum BossSpecificState {
    Dragonfly(DragonflyData),
    MooseGoose(MooseGooseData),
    Antlion(AntlionData),
    BeeQueen(BeeQueenData),
    AncientGuardian(AncientGuardianData),
    Klaus(KlausData),
    Toadstool(ToadstoolData),
}

/// Complete instance state for one extended boss.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtendedBossInstance {
    pub id: u32,
    pub kind: ExtendedBossKind,
    pub x: f32,
    pub z: f32,
    pub hp: f32,
    pub max_hp: f32,
    pub alive: bool,
    pub attack_cooldown_s: f32,
    pub target_player_id: Option<u32>,
    pub state: BossSpecificState,
}

// ============================================================================
// ExtendedBossManager
// ============================================================================

/// Authoritative deterministic manager for the 6 extended DST bosses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtendedBossManager {
    pub seed: u64,
    pub rng: DeterministicRng,
    pub next_id: u32,
    pub tick_count: u64,
    pub bosses: BTreeMap<u32, ExtendedBossInstance>,
    pub minions: BTreeMap<u32, BossMinion>,
    pub telegraphs: Vec<BossAttackTelegraph>,
    pub hazard_zones: Vec<BossHazardZone>,
    pub pillars: Vec<ArenaPillar>,
}

impl ExtendedBossManager {
    pub fn new(seed: u64) -> Self {
        Self {
            seed,
            rng: DeterministicRng::new(seed ^ 0x5632_3142_4f53_5331),
            next_id: 20_000,
            tick_count: 0,
            bosses: BTreeMap::new(),
            minions: BTreeMap::new(),
            telegraphs: Vec::new(),
            hazard_zones: Vec::new(),
            pillars: Vec::new(),
        }
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        id
    }

    /// Spawns one extended boss with its signature starting arena props / companions.
    pub fn spawn_boss(&mut self, kind: ExtendedBossKind, x: f32, z: f32) -> u32 {
        let id = self.alloc_id();
        let max_hp = kind.max_health();
        let state = match kind {
            ExtendedBossKind::Dragonfly => {
                let pools = vec![(x - 8.0, z - 6.0), (x + 8.0, z - 6.0), (x, z + 9.0)];
                for &(px, pz) in &pools {
                    let hz_id = self.alloc_id();
                    self.hazard_zones.push(BossHazardZone {
                        id: hz_id,
                        boss_id: id,
                        boss_kind: kind,
                        kind: HazardZoneKind::MagmaPool,
                        x: px,
                        z: pz,
                        radius: 2.8,
                        remaining_s: 3600.0,
                        slow_ratio: 0.0,
                        dps: 18.0,
                        tick_timer_s: 0.5,
                    });
                }
                BossSpecificState::Dragonfly(DragonflyData {
                    phase: DragonflyPhase::Normal,
                    stun_window_damage: 0.0,
                    stun_window_timer_s: 0.0,
                    stun_cooldown_s: 0.0,
                    stun_duration_s: 0.0,
                    scale_damage_accum: 0.0,
                    scales_dropped: false,
                    enraged: false,
                    enrage_timer_s: 0.0,
                    fire_immune: false,
                    pound_cooldown_s: 0.0,
                    pound_hits_remaining: 0,
                    pound_hit_timer_s: 0.0,
                    lavae_spawn_cooldown_s: 1.0,
                    lavae_spawned_once: false,
                    magma_pools: pools,
                })
            }
            ExtendedBossKind::MooseGoose => BossSpecificState::MooseGoose(MooseGooseData {
                phase: MoosePhase::Normal,
                honk_cooldown_s: engine_defaults::MOOSE_HONK_CD_S * 0.5,
                honk_windup_s: 0.0,
                egg_laid: false,
                egg_pos: None,
                egg_hatch_timer_s: tuning::MOOSE_EGG_HATCH_TIMER as f32,
                egg_hatched: false,
                mosslings_enraged: false,
            }),
            ExtendedBossKind::Antlion => BossSpecificState::Antlion(AntlionData {
                phase: AntlionPhase::Passive,
                rage_timer_s: tuning::ANTLION_RAGE_TIME_INITIAL as f32,
                failure_count: 0,
                tribute_count: 0,
                frozen_timer_s: 0.0,
                wall_cooldown_s: 2.0,
                cast_cooldown_s: 1.5,
                sinkholes_triggered: 0,
                cave_ins_triggered: 0,
            }),
            ExtendedBossKind::BeeQueen => BossSpecificState::BeeQueen(BeeQueenData {
                phase: 1,
                spawn_guards_cd_s: 2.0,
                focus_target_cd_s: 0.0,
                screech_windup_s: 0.0,
                honey_trail_timer_s: engine_defaults::BEEQUEEN_HONEY_TRAIL_INTERVAL_S,
                focus_target_player_id: None,
                guards_focused: false,
                chain_pending: false,
            }),
            ExtendedBossKind::AncientGuardian => {
                BossSpecificState::AncientGuardian(AncientGuardianData {
                    state: MinotaurPhase::Chase,
                    combat_phase: 1,
                    charge_cooldown_s: 2.5,
                    charge_windup_s: 0.0,
                    charge_remaining_s: 0.0,
                    charge_dir_x: 1.0,
                    charge_dir_z: 0.0,
                    leap_cooldown_s: tuning::MINOTAUR_LEAP_CD as f32,
                    leap_windup_s: 0.0,
                    stun_timer_s: 0.0,
                    tentacle_cooldown_s: engine_defaults::MINOTAUR_TENTACLE_CD_S,
                })
            }
            ExtendedBossKind::Klaus => BossSpecificState::Klaus(KlausData {
                action: KlausAction::Chase,
                phase: 1,
                revived: false,
                enraged: false,
                unchain_timer_s: 0.0,
                command_cooldown_s: tuning::KLAUS_COMMAND_CD as f32 * 0.5,
                chomp_cooldown_s: tuning::KLAUS_CHOMP_CD as f32,
                chomp_windup_s: 0.0,
                chomp_dir_x: 1.0,
                chomp_dir_z: 0.0,
                gem_deer_killed: 0,
            }),
            ExtendedBossKind::Toadstool => BossSpecificState::Toadstool(ToadstoolData {
                phase: ToadstoolPhase::Normal,
                combat_phase: 1,
                is_dark: false,
                level: 0,
                mushroombomb_cooldown_s: tuning::TOADSTOOL_MUSHROOMBOMB_CD as f32,
                mushroomsprout_cooldown_s: 1.0,
                sporebomb_cooldown_s: tuning::TOADSTOOL_SPOREBOMB_CD_PHASE[0] as f32 * 0.5,
                pound_cooldown_s: tuning::TOADSTOOL_POUND_CD as f32 * 0.5,
                pound_windup_s: 0.0,
            }),
        };

        self.bosses.insert(
            id,
            ExtendedBossInstance {
                id,
                kind,
                x,
                z,
                hp: max_hp,
                max_hp,
                alive: true,
                attack_cooldown_s: 0.0,
                target_player_id: None,
                state,
            },
        );

        if kind == ExtendedBossKind::Klaus {
            self.spawn_minion(id, BossMinionKind::RedGemDeer, x - 3.5, z + 2.0);
            self.spawn_minion(id, BossMinionKind::BlueGemDeer, x + 3.5, z + 2.0);
        }

        id
    }

    /// Spawns the Misery Toadstool (`toadstool_dark`, 99,999 HP) variant.
    pub fn spawn_toadstool_dark(&mut self, x: f32, z: f32) -> u32 {
        let id = self.spawn_boss(ExtendedBossKind::Toadstool, x, z);
        if let Some(boss) = self.bosses.get_mut(&id) {
            boss.hp = tuning::TOADSTOOL_DARK_HEALTH as f32;
            boss.max_hp = tuning::TOADSTOOL_DARK_HEALTH as f32;
            if let BossSpecificState::Toadstool(ref mut td) = boss.state {
                td.is_dark = true;
            }
        }
        id
    }

    fn refresh_toadstool_level(&mut self, boss_id: u32) {
        let sporecap_count = self
            .minions
            .values()
            .filter(|m| {
                m.owner_boss_id == boss_id && m.kind == BossMinionKind::Sporecap && m.alive
            })
            .count();
        if let Some(boss) = self.bosses.get_mut(&boss_id) {
            if let BossSpecificState::Toadstool(ref mut td) = boss.state {
                td.level = toadstool_level_for_sporecaps(sporecap_count);
            }
        }
    }

    pub fn add_pillar(&mut self, x: f32, z: f32, radius: f32) -> u32 {
        let id = self.alloc_id();
        self.pillars.push(ArenaPillar {
            id,
            x,
            z,
            radius: radius.max(0.5),
            intact: true,
        });
        id
    }

    pub fn spawn_minion(&mut self, owner_boss_id: u32, kind: BossMinionKind, x: f32, z: f32) -> u32 {
        let id = self.alloc_id();
        let max_hp = kind.max_health();
        self.minions.insert(
            id,
            BossMinion {
                id,
                owner_boss_id,
                kind,
                x,
                z,
                hp: max_hp,
                max_hp,
                attack_cooldown_s: 0.5,
                special_cooldown_s: 2.0,
                enraged: false,
                puffy: false,
                alive: true,
            },
        );
        id
    }

    pub fn alive_boss_count(&self) -> usize {
        self.bosses.values().filter(|b| b.alive).count()
    }

    pub fn living_minions_of(&self, boss_id: u32) -> Vec<&BossMinion> {
        self.minions
            .values()
            .filter(|m| m.owner_boss_id == boss_id && m.alive)
            .collect()
    }

    /// Offers a tribute (or frozen thermal stone) to Antlion.
    pub fn give_antlion_tribute(
        &mut self,
        boss_id: u32,
        tribute: AntlionTributeKind,
    ) -> Option<BossCombatOutcome> {
        let boss = self.bosses.get_mut(&boss_id)?;
        if !boss.alive {
            return None;
        }
        let BossSpecificState::Antlion(ref mut data) = boss.state else {
            return None;
        };
        let mut out = BossCombatOutcome::default();
        match tribute {
            AntlionTributeKind::Trinket { value_mult } => {
                let mult = if value_mult.is_finite() {
                    value_mult.max(0.25)
                } else {
                    1.0
                };
                boss.hp = (boss.hp + tuning::ANTLION_EAT_HEALING as f32).min(boss.max_hp);
                data.rage_timer_s = (data.rage_timer_s
                    + tuning::ANTLION_TRIBUTE_TO_RAGE_TIME as f32 * mult)
                    .min(tuning::ANTLION_RAGE_TIME_MAX as f32);
                data.tribute_count += 1;
                data.phase = AntlionPhase::Appeased;
                out.audio_events.push(BossAudioEvent::AntlionRumble);
            }
            AntlionTributeKind::ThermalStoneWarm => {
                boss.hp = (boss.hp + tuning::ANTLION_EAT_HEALING as f32).min(boss.max_hp);
                data.rage_timer_s = (data.rage_timer_s
                    + tuning::ANTLION_TRIBUTE_TO_RAGE_TIME as f32)
                    .min(tuning::ANTLION_RAGE_TIME_MAX as f32);
                data.tribute_count += 1;
                data.phase = AntlionPhase::Appeased;
                out.audio_events.push(BossAudioEvent::AntlionRumble);
            }
            AntlionTributeKind::ThermalStoneFrozen => {
                data.phase = AntlionPhase::Frozen;
                data.frozen_timer_s = engine_defaults::ANTLION_FROZEN_DURATION_S;
                data.cast_cooldown_s = 1.0;
                out.audio_events.push(BossAudioEvent::AntlionFrozen);
            }
        }
        Some(out)
    }

    /// Hatches Moose/Goose's egg immediately (or when the timer expires), spawning 5 Mosslings.
    pub fn hatch_moose_egg_now(&mut self, boss_id: u32) -> Vec<u32> {
        let (egg_x, egg_z, enraged) = {
            let Some(boss) = self.bosses.get_mut(&boss_id) else {
                return Vec::new();
            };
            let BossSpecificState::MooseGoose(ref mut data) = boss.state else {
                return Vec::new();
            };
            if data.egg_hatched {
                return Vec::new();
            }
            let (ex, ez) = data.egg_pos.unwrap_or((boss.x + 2.0, boss.z + 2.0));
            data.egg_laid = true;
            data.egg_pos = Some((ex, ez));
            data.egg_hatched = true;
            data.egg_hatch_timer_s = 0.0;
            (ex, ez, data.mosslings_enraged || !boss.alive)
        };

        let mut spawned = Vec::with_capacity(tuning::MOOSE_EGG_NUM_MOSSLINGS);
        for i in 0..tuning::MOOSE_EGG_NUM_MOSSLINGS {
            let angle = (i as f32) * (std::f32::consts::TAU / tuning::MOOSE_EGG_NUM_MOSSLINGS as f32);
            let mx = egg_x + angle.cos() * 2.5;
            let mz = egg_z + angle.sin() * 2.5;
            let mid = self.spawn_minion(boss_id, BossMinionKind::Mossling, mx, mz);
            if enraged {
                if let Some(m) = self.minions.get_mut(&mid) {
                    m.enraged = true;
                }
            }
            spawned.push(mid);
        }
        spawned
    }

    /// Applies player/world damage to an extended boss, handling stun windows, immunity,
    /// phase transitions, Klaus revival, and boss loot drops.
    pub fn damage_boss(
        &mut self,
        boss_id: u32,
        raw_damage: f32,
        is_fire_damage: bool,
    ) -> BossCombatOutcome {
        let mut out = BossCombatOutcome::default();
        if !raw_damage.is_finite() || raw_damage <= 0.0 {
            return out;
        }
        let mut enrage_mosslings = false;
        let mut died = false;
        let mut death_kind = None;
        let mut death_pos = (0.0f32, 0.0f32);
        let mut death_klaus_enraged = false;
        let mut death_toadstool_dark = false;

        {
            let Some(boss) = self.bosses.get_mut(&boss_id) else {
                return out;
            };
            if !boss.alive {
                return out;
            }

            let mut effective_damage = raw_damage;
            match &mut boss.state {
                BossSpecificState::Dragonfly(df) => {
                    if is_fire_damage && df.fire_immune {
                        return out;
                    }
                    df.scale_damage_accum += effective_damage;
                    if !df.scales_dropped
                        && df.scale_damage_accum >= tuning::DRAGONFLY_BREAKOFF_DAMAGE as f32
                    {
                        df.scales_dropped = true;
                        out.push_loot("dragon_scales", 1, boss.x, boss.z);
                    }
                    if df.phase != DragonflyPhase::Stunned {
                        if df.stun_window_timer_s <= 0.0 {
                            df.stun_window_damage = 0.0;
                            df.stun_window_timer_s = tuning::DRAGONFLY_STUN_PERIOD as f32;
                        }
                        df.stun_window_damage += effective_damage;
                        if df.stun_cooldown_s <= 0.0
                            && df.stun_window_damage >= tuning::DRAGONFLY_STUN as f32
                        {
                            df.phase = DragonflyPhase::Stunned;
                            df.stun_duration_s = tuning::DRAGONFLY_STUN_DURATION as f32;
                            df.stun_cooldown_s = tuning::DRAGONFLY_STUN_COOLDOWN as f32;
                            df.stun_window_damage = 0.0;
                            df.stun_window_timer_s = 0.0;
                            if !df.scales_dropped {
                                df.scales_dropped = true;
                                out.push_loot("dragon_scales", 1, boss.x, boss.z);
                            }
                            out.audio_events.push(BossAudioEvent::DragonflyStun);
                        }
                    }
                }
                BossSpecificState::Antlion(al) => {
                    if al.phase != AntlionPhase::Dead {
                        al.phase = AntlionPhase::Enraged;
                        al.frozen_timer_s = 0.0;
                    }
                }
                BossSpecificState::AncientGuardian(ag) => {
                    if ag.state == MinotaurPhase::Stunned {
                        effective_damage *= engine_defaults::MINOTAUR_STUN_DAMAGE_MULT;
                    }
                }
                BossSpecificState::Toadstool(td) => {
                    let lvl = (td.level as usize).min(3);
                    let absorption = if td.is_dark {
                        tuning::TOADSTOOL_DARK_ABSORPTION_LVL[lvl]
                    } else {
                        tuning::TOADSTOOL_ABSORPTION_LVL[lvl]
                    } as f32;
                    effective_damage *= (1.0 - absorption).clamp(0.0, 1.0);
                }
                _ => {}
            }

            boss.hp = (boss.hp - effective_damage).max(0.0);

            match &mut boss.state {
                BossSpecificState::BeeQueen(bq) => {
                    bq.phase = beequeen_phase(boss.hp, boss.max_hp);
                }
                BossSpecificState::AncientGuardian(ag) => {
                    if ag.combat_phase == 1
                        && boss.hp > 0.0
                        && boss.hp / boss.max_hp < engine_defaults::MINOTAUR_PHASE2_HP_RATIO
                    {
                        ag.combat_phase = 2;
                        ag.tentacle_cooldown_s = 0.5;
                        out.audio_events.push(BossAudioEvent::MinotaurShadowSummon);
                    }
                }
                BossSpecificState::Klaus(kl) if boss.hp <= 0.0 && !kl.revived => {
                    kl.revived = true;
                    kl.phase = 2;
                    kl.action = KlausAction::Unchaining;
                    kl.unchain_timer_s = engine_defaults::KLAUS_UNCHAIN_DURATION_S;
                    boss.hp = boss.max_hp * tuning::KLAUS_HEALTH_REZ as f32;
                    out.audio_events.push(BossAudioEvent::KlausUnchain);
                    return out;
                }
                BossSpecificState::Toadstool(td) if boss.hp > 0.0 => {
                    td.combat_phase = toadstool_phase(boss.hp, boss.max_hp);
                }
                _ => {}
            }

            if boss.hp <= 0.0 {
                boss.alive = false;
                died = true;
                death_kind = Some(boss.kind);
                death_pos = (boss.x, boss.z);
                match &mut boss.state {
                    BossSpecificState::Dragonfly(df) => df.phase = DragonflyPhase::Dead,
                    BossSpecificState::MooseGoose(mg) => {
                        mg.phase = MoosePhase::Dead;
                        mg.mosslings_enraged = true;
                        enrage_mosslings = true;
                    }
                    BossSpecificState::Antlion(al) => al.phase = AntlionPhase::Dead,
                    BossSpecificState::BeeQueen(_) => {}
                    BossSpecificState::AncientGuardian(ag) => ag.state = MinotaurPhase::Dead,
                    BossSpecificState::Klaus(kl) => {
                        kl.action = KlausAction::Dead;
                        death_klaus_enraged = kl.enraged;
                    }
                    BossSpecificState::Toadstool(td) => {
                        td.phase = ToadstoolPhase::Dead;
                        death_toadstool_dark = td.is_dark;
                    }
                }
                out.audio_events.push(BossAudioEvent::BossDefeated);
            }
        }

        if enrage_mosslings {
            for m in self.minions.values_mut() {
                if m.owner_boss_id == boss_id && m.kind == BossMinionKind::Mossling && m.alive {
                    m.enraged = true;
                }
            }
        }

        if died {
            if let Some(kind) = death_kind {
                self.push_boss_death_loot(
                    kind,
                    death_pos.0,
                    death_pos.1,
                    death_klaus_enraged,
                    death_toadstool_dark,
                    &mut out,
                );
            }
        }
        out
    }

    /// Damages a boss minion and triggers cross-entity reactions (Dragonfly enrage when all
    /// Lavae die; Klaus enrage if a Gem Deer dies before Klaus).
    pub fn damage_minion(&mut self, minion_id: u32, raw_damage: f32) -> BossCombatOutcome {
        let mut out = BossCombatOutcome::default();
        if !raw_damage.is_finite() || raw_damage <= 0.0 {
            return out;
        }
        let (owner_id, kind, died) = {
            let Some(m) = self.minions.get_mut(&minion_id) else {
                return out;
            };
            if !m.alive {
                return out;
            }
            m.hp = (m.hp - raw_damage).max(0.0);
            let died = m.hp <= 0.0;
            if died {
                m.alive = false;
            }
            (m.owner_boss_id, m.kind, died)
        };
        if !died {
            return out;
        }

        match kind {
            BossMinionKind::Lavae => {
                let any_lavae_alive = self
                    .minions
                    .values()
                    .any(|m| m.owner_boss_id == owner_id && m.kind == BossMinionKind::Lavae && m.alive);
                if !any_lavae_alive {
                    let mut fire_rings = Vec::new();
                    if let Some(boss) = self.bosses.get_mut(&owner_id) {
                        if boss.alive {
                            if let BossSpecificState::Dragonfly(ref mut df) = boss.state {
                                if df.lavae_spawned_once && !df.enraged {
                                    df.enraged = true;
                                    df.fire_immune = true;
                                    df.enrage_timer_s = tuning::DRAGONFLY_ENRAGE_DURATION as f32;
                                    df.phase = DragonflyPhase::GroundPound;
                                    df.pound_hits_remaining =
                                        engine_defaults::DRAGONFLY_FIRE_RING_HITS;
                                    df.pound_hit_timer_s = 0.0;
                                    df.pound_cooldown_s = tuning::DRAGONFLY_POUND_CD as f32;
                                    out.audio_events.push(BossAudioEvent::DragonflyEnrage);
                                    fire_rings.push((boss.x, boss.z));
                                }
                            }
                        }
                    }
                    for (bx, bz) in fire_rings {
                        self.queue_telegraph(
                            owner_id,
                            ExtendedBossKind::Dragonfly,
                            TelegraphKind::FireRing { ring_index: 0 },
                            bx,
                            bz,
                            engine_defaults::DRAGONFLY_FIRE_RING_RADIUS,
                            0.4,
                            tuning::DRAGONFLY_FIRE_DAMAGE as f32 * 0.5,
                        );
                    }
                }
            }
            BossMinionKind::RedGemDeer | BossMinionKind::BlueGemDeer => {
                if let Some(boss) = self.bosses.get_mut(&owner_id) {
                    if boss.alive {
                        if let BossSpecificState::Klaus(ref mut kl) = boss.state {
                            kl.gem_deer_killed = kl.gem_deer_killed.saturating_add(1);
                            if !kl.enraged {
                                kl.enraged = true;
                                out.audio_events.push(BossAudioEvent::KlausEnrage);
                            }
                        }
                    }
                }
            }
            BossMinionKind::Mossling => {
                if let Some(m) = self.minions.get(&minion_id) {
                    out.push_loot("drumstick", 1, m.x, m.z);
                    if self.rng.next_f64() < 0.5 {
                        out.push_loot("goose_feather", 1, m.x, m.z);
                    }
                }
            }
            BossMinionKind::GrumbleBee => {
                if let Some(m) = self.minions.get(&minion_id) {
                    out.push_loot("stinger", 1, m.x, m.z);
                }
            }
            BossMinionKind::Sporecap => {
                self.refresh_toadstool_level(owner_id);
            }
        }
        out
    }

    fn push_boss_death_loot(
        &mut self,
        kind: ExtendedBossKind,
        x: f32,
        z: f32,
        klaus_enraged: bool,
        toadstool_dark: bool,
        out: &mut BossCombatOutcome,
    ) {
        match kind {
            ExtendedBossKind::Dragonfly => {
                out.push_loot("dragon_scales", 1, x, z);
                out.push_loot("meat", 8, x, z);
                out.push_loot("redgem", 2, x, z);
                out.push_loot("bluegem", 2, x, z);
                out.push_loot("purplegem", 2, x, z);
                out.push_loot("greengem", 1, x, z);
                out.push_loot("orangegem", 1, x, z);
                out.push_loot("yellowgem", 1, x, z);
                out.push_loot("blueprint", 1, x, z);
            }
            ExtendedBossKind::MooseGoose => {
                out.push_loot("goose_feather", 4, x, z);
                out.push_loot("meat", 6, x, z);
                out.push_loot("drumstick", 2, x, z);
            }
            ExtendedBossKind::Antlion => {
                out.push_loot("townportaltalisman", 4, x, z);
                out.push_loot("blueprint", 1, x, z);
                out.push_loot("trinket_1", 1, x, z);
                out.push_loot("trinket_3", 1, x, z);
            }
            ExtendedBossKind::BeeQueen => {
                out.push_loot("hivehat", 1, x, z);
                out.push_loot("royal_jelly", 6, x, z);
                out.push_loot("honeycomb", 1, x, z);
                out.push_loot("stinger", 3, x, z);
            }
            ExtendedBossKind::AncientGuardian => {
                out.push_loot("minotaurhorn", 1, x, z);
                out.push_loot("largechest", 1, x, z);
                out.push_loot("thulecite", 4, x, z);
                out.push_loot("orangegem", 1, x, z);
                out.push_loot("yellowgem", 1, x, z);
                out.push_loot("greengem", 1, x, z);
            }
            ExtendedBossKind::Klaus => {
                out.push_loot("klaussackkey", 1, x, z);
                out.push_loot("waxpaper", 1, x, z);
                if klaus_enraged || self.rng.next_f64() < engine_defaults::KLAUS_KRAMPUS_SACK_CHANCE
                {
                    out.push_loot("krampus_sack", 1, x, z);
                }
                out.push_loot("redgem", 2, x, z);
                out.push_loot("bluegem", 2, x, z);
                out.push_loot("goldnugget", 4, x, z);
                out.push_loot("charcoal", 2, x, z);
            }
            ExtendedBossKind::Toadstool => {
                out.push_loot("shroom_skin", if toadstool_dark { 2 } else { 1 }, x, z);
                out.push_loot("meat", 6, x, z);
                out.push_loot("red_cap", if toadstool_dark { 3 } else { 2 }, x, z);
                out.push_loot("blue_cap", if toadstool_dark { 3 } else { 2 }, x, z);
                out.push_loot("green_cap", if toadstool_dark { 3 } else { 2 }, x, z);
                out.push_loot("blueprint", 1, x, z);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn queue_telegraph(
        &mut self,
        boss_id: u32,
        boss_kind: ExtendedBossKind,
        kind: TelegraphKind,
        x: f32,
        z: f32,
        radius: f32,
        windup_s: f32,
        damage: f32,
    ) -> u32 {
        let id = self.alloc_id();
        self.telegraphs.push(BossAttackTelegraph {
            id,
            boss_id,
            boss_kind,
            kind,
            x,
            z,
            radius,
            remaining_s: windup_s.max(0.05),
            total_s: windup_s.max(0.05),
            damage,
        });
        id
    }

    #[allow(clippy::too_many_arguments)]
    fn push_hazard(
        &mut self,
        boss_id: u32,
        boss_kind: ExtendedBossKind,
        kind: HazardZoneKind,
        x: f32,
        z: f32,
        radius: f32,
        duration_s: f32,
        slow_ratio: f32,
        dps: f32,
    ) -> u32 {
        let id = self.alloc_id();
        self.hazard_zones.push(BossHazardZone {
            id,
            boss_id,
            boss_kind,
            kind,
            x,
            z,
            radius,
            remaining_s: duration_s.max(0.1),
            slow_ratio,
            dps,
            tick_timer_s: 0.5,
        });
        id
    }

    /// Advances all living bosses, minions, telegraphs, and hazard zones by `dt` seconds.
    pub fn step(&mut self, dt: f32, targets: &[BossTargetInput]) -> BossCombatOutcome {
        let mut out = BossCombatOutcome::default();
        if !dt.is_finite() || dt <= 0.0 {
            return out;
        }
        self.tick_count = self.tick_count.wrapping_add(1);

        let boss_ids: Vec<u32> = self.bosses.keys().copied().collect();
        for boss_id in boss_ids {
            self.step_single_boss(boss_id, dt, targets, &mut out);
        }

        self.step_minions(dt, targets, &mut out);
        self.step_telegraphs(dt, targets, &mut out);
        self.step_hazards(dt, targets, &mut out);
        out
    }

    fn step_single_boss(
        &mut self,
        boss_id: u32,
        dt: f32,
        targets: &[BossTargetInput],
        out: &mut BossCombatOutcome,
    ) {
        let Some(kind) = self.bosses.get(&boss_id).and_then(|b| b.alive.then_some(b.kind)) else {
            return;
        };
        match kind {
            ExtendedBossKind::Dragonfly => self.step_dragonfly(boss_id, dt, targets, out),
            ExtendedBossKind::MooseGoose => self.step_moose(boss_id, dt, targets, out),
            ExtendedBossKind::Antlion => self.step_antlion(boss_id, dt, targets, out),
            ExtendedBossKind::BeeQueen => self.step_beequeen(boss_id, dt, targets, out),
            ExtendedBossKind::AncientGuardian => self.step_minotaur(boss_id, dt, targets, out),
            ExtendedBossKind::Klaus => self.step_klaus(boss_id, dt, targets, out),
            ExtendedBossKind::Toadstool => self.step_toadstool(boss_id, dt, targets, out),
        }
    }

    fn step_toadstool(
        &mut self,
        boss_id: u32,
        dt: f32,
        targets: &[BossTargetInput],
        out: &mut BossCombatOutcome,
    ) {
        let mut spawn_sporecaps: Vec<(f32, f32, bool)> = Vec::new();
        let mut queue_bombs: Vec<(f32, f32, f32)> = Vec::new();
        let mut queue_sporebomb: Option<(f32, f32)> = None;
        let mut queue_pound: Option<(f32, f32, f32)> = None;
        let (bx, bz) = {
            let boss = self.bosses.get(&boss_id).expect("boss exists");
            (boss.x, boss.z)
        };
        let active_sporecaps = self
            .minions
            .values()
            .filter(|m| {
                m.owner_boss_id == boss_id && m.kind == BossMinionKind::Sporecap && m.alive
            })
            .count();
        let nearest = find_nearest_target(bx, bz, targets);

        {
            let boss = self.bosses.get_mut(&boss_id).expect("boss exists");
            boss.attack_cooldown_s = (boss.attack_cooldown_s - dt).max(0.0);
            let BossSpecificState::Toadstool(ref mut td) = boss.state else {
                return;
            };
            td.level = toadstool_level_for_sporecaps(active_sporecaps);
            td.combat_phase = toadstool_phase(boss.hp, boss.max_hp);
            td.mushroombomb_cooldown_s = (td.mushroombomb_cooldown_s - dt).max(0.0);
            td.mushroomsprout_cooldown_s = (td.mushroomsprout_cooldown_s - dt).max(0.0);
            td.sporebomb_cooldown_s = (td.sporebomb_cooldown_s - dt).max(0.0);
            td.pound_cooldown_s = (td.pound_cooldown_s - dt).max(0.0);

            let lvl = (td.level as usize).min(3);
            let damage = if td.is_dark {
                tuning::TOADSTOOL_DARK_DAMAGE_LVL[lvl]
            } else {
                tuning::TOADSTOOL_DAMAGE_LVL[lvl]
            } as f32;

            if td.phase == ToadstoolPhase::PoundWindup {
                td.pound_windup_s = (td.pound_windup_s - dt).max(0.0);
                if td.pound_windup_s <= 0.0 {
                    td.phase = ToadstoolPhase::Normal;
                    td.pound_cooldown_s = tuning::TOADSTOOL_POUND_CD as f32;
                    out.audio_events.push(BossAudioEvent::ToadstoolPound);
                    for t in targets {
                        if t.alive
                            && distance(boss.x, boss.z, t.x, t.z)
                                <= tuning::TOADSTOOL_EPICSCARE_RANGE as f32
                        {
                            out.add_hit(t, damage);
                            out.status_mut(t.player_id).panic_s = out
                                .status_mut(t.player_id)
                                .panic_s
                                .max(engine_defaults::TOADSTOOL_POUND_PANIC_S);
                        }
                    }
                }
                return;
            }

            let Some(target) = nearest else {
                boss.target_player_id = None;
                return;
            };
            let d = distance(boss.x, boss.z, target.x, target.z);
            let max_d = if boss.target_player_id.is_some() {
                tuning::TOADSTOOL_DEAGGRO_DIST as f32
            } else {
                boss.kind.aggro_dist()
            };
            if !(d <= max_d) {
                boss.target_player_id = None;
                return;
            }
            if boss.target_player_id.is_none() {
                out.audio_events.push(BossAudioEvent::ToadstoolRoar);
            }
            boss.target_player_id = Some(target.player_id);

            let phase_idx = (td.combat_phase.clamp(1, 3) - 1) as usize;
            if td.mushroomsprout_cooldown_s <= 0.0
                && active_sporecaps < tuning::TOADSTOOL_MUSHROOMSPROUT_NUM
            {
                td.mushroomsprout_cooldown_s = tuning::TOADSTOOL_MUSHROOMSPROUT_CD as f32;
                let missing = tuning::TOADSTOOL_MUSHROOMSPROUT_NUM - active_sporecaps;
                let min_r = tuning::TOADSTOOL_MUSHROOMSPROUT_MIN_RANGE as f32;
                let max_r = tuning::TOADSTOOL_MUSHROOMSPROUT_MAX_RANGE as f32;
                let radius = (min_r + max_r) * 0.5;
                for i in 0..missing {
                    let angle = (i as f32 / missing.max(1) as f32) * std::f32::consts::TAU;
                    spawn_sporecaps.push((
                        boss.x + angle.cos() * radius,
                        boss.z + angle.sin() * radius,
                        td.is_dark,
                    ));
                }
            }

            if td.mushroombomb_cooldown_s <= 0.0 {
                td.mushroombomb_cooldown_s = tuning::TOADSTOOL_MUSHROOMBOMB_CD as f32;
                let count = tuning::TOADSTOOL_MUSHROOMBOMB_COUNT_PHASE[phase_idx];
                let min_r = tuning::TOADSTOOL_MUSHROOMBOMB_MIN_RANGE as f32;
                let max_r = tuning::TOADSTOOL_MUSHROOMBOMB_MAX_RANGE as f32;
                let radius = (min_r + max_r) * 0.5;
                for i in 0..count {
                    let angle = ((i as f32) + 0.5) / count.max(1) as f32 * std::f32::consts::TAU;
                    queue_bombs.push((
                        boss.x + angle.cos() * radius,
                        boss.z + angle.sin() * radius,
                        engine_defaults::TOADSTOOL_MUSHROOMBOMB_DAMAGE,
                    ));
                }
            }

            if td.sporebomb_cooldown_s <= 0.0
                && d <= tuning::TOADSTOOL_SPOREBOMB_ATTACK_RANGE as f32
            {
                td.sporebomb_cooldown_s = tuning::TOADSTOOL_SPOREBOMB_CD_PHASE[phase_idx] as f32;
                queue_sporebomb = Some((target.x, target.z));
            }

            if td.pound_cooldown_s <= 0.0 && d <= tuning::TOADSTOOL_EPICSCARE_RANGE as f32 {
                td.phase = ToadstoolPhase::PoundWindup;
                td.pound_windup_s = engine_defaults::TOADSTOOL_POUND_WINDUP_S;
                queue_pound = Some((boss.x, boss.z, damage));
            } else if d > tuning::TOADSTOOL_ATTACK_RANGE as f32 {
                let speed = tuning::TOADSTOOL_SPEED_LVL[lvl] as f32;
                let (nx, nz) = move_towards(boss.x, boss.z, target.x, target.z, speed * dt);
                boss.x = nx;
                boss.z = nz;
            } else if boss.attack_cooldown_s <= 0.0 {
                boss.attack_cooldown_s = tuning::TOADSTOOL_ATTACK_PERIOD_LVL[lvl] as f32;
                out.add_hit(target, damage);
            }
        }

        if !spawn_sporecaps.is_empty() {
            for (sx, sz, is_dark) in spawn_sporecaps {
                let mid = self.spawn_minion(boss_id, BossMinionKind::Sporecap, sx, sz);
                if is_dark {
                    if let Some(m) = self.minions.get_mut(&mid) {
                        let chops = tuning::TOADSTOOL_DARK_MUSHROOMSPROUT_CHOPS as f32;
                        m.hp = chops;
                        m.max_hp = chops;
                    }
                }
            }
            self.refresh_toadstool_level(boss_id);
        }
        for (tx, tz, dmg) in queue_bombs {
            self.queue_telegraph(
                boss_id,
                ExtendedBossKind::Toadstool,
                TelegraphKind::MushroomBomb,
                tx,
                tz,
                tuning::TOADSTOOL_MUSHROOMBOMB_RADIUS as f32,
                engine_defaults::TOADSTOOL_MUSHROOMBOMB_WINDUP_S,
                dmg,
            );
        }
        if let Some((sx, sz)) = queue_sporebomb {
            self.queue_telegraph(
                boss_id,
                ExtendedBossKind::Toadstool,
                TelegraphKind::SporeBomb,
                sx,
                sz,
                tuning::TOADSTOOL_SPORECLOUD_RADIUS as f32,
                tuning::TOADSTOOL_SPOREBOMB_TIMER as f32,
                0.0,
            );
        }
        if let Some((px, pz, dmg)) = queue_pound {
            self.queue_telegraph(
                boss_id,
                ExtendedBossKind::Toadstool,
                TelegraphKind::ToadstoolPound,
                px,
                pz,
                tuning::TOADSTOOL_EPICSCARE_RANGE as f32,
                engine_defaults::TOADSTOOL_POUND_WINDUP_S,
                dmg,
            );
        }
    }

    fn step_dragonfly(
        &mut self,
        boss_id: u32,
        dt: f32,
        targets: &[BossTargetInput],
        out: &mut BossCombatOutcome,
    ) {
        let mut spawn_lavae_positions = Vec::new();
        let mut fire_ring_queue = Vec::new();
        let (bx, bz) = {
            let boss = self.bosses.get(&boss_id).expect("boss exists");
            (boss.x, boss.z)
        };
        let nearest = find_nearest_target(bx, bz, targets);

        {
            let boss = self.bosses.get_mut(&boss_id).expect("boss exists");
            boss.attack_cooldown_s = (boss.attack_cooldown_s - dt).max(0.0);
            let BossSpecificState::Dragonfly(ref mut df) = boss.state else {
                return;
            };
            if df.stun_window_timer_s > 0.0 {
                df.stun_window_timer_s = (df.stun_window_timer_s - dt).max(0.0);
                if df.stun_window_timer_s <= 0.0 {
                    df.stun_window_damage = 0.0;
                }
            }
            df.stun_cooldown_s = (df.stun_cooldown_s - dt).max(0.0);
            df.pound_cooldown_s = (df.pound_cooldown_s - dt).max(0.0);
            df.lavae_spawn_cooldown_s = (df.lavae_spawn_cooldown_s - dt).max(0.0);

            if df.phase == DragonflyPhase::Stunned {
                df.stun_duration_s = (df.stun_duration_s - dt).max(0.0);
                if df.stun_duration_s <= 0.0 {
                    df.phase = if df.enraged {
                        DragonflyPhase::Enraged
                    } else {
                        DragonflyPhase::Normal
                    };
                }
                return;
            }

            if df.enraged {
                df.enrage_timer_s = (df.enrage_timer_s - dt).max(0.0);
                if df.enrage_timer_s <= 0.0 {
                    df.enraged = false;
                    df.fire_immune = false;
                    df.phase = DragonflyPhase::Normal;
                }
            }

            if df.pound_hits_remaining > 0 {
                df.pound_hit_timer_s -= dt;
                if df.pound_hit_timer_s <= 0.0 {
                    let ring_index =
                        engine_defaults::DRAGONFLY_FIRE_RING_HITS - df.pound_hits_remaining;
                    df.pound_hits_remaining -= 1;
                    df.pound_hit_timer_s = engine_defaults::DRAGONFLY_FIRE_RING_INTERVAL_S;
                    fire_ring_queue.push((boss.x, boss.z, ring_index));
                    out.audio_events.push(BossAudioEvent::DragonflyFirePound);
                }
            } else if df.enraged && df.pound_cooldown_s <= 0.0 {
                df.pound_hits_remaining = engine_defaults::DRAGONFLY_FIRE_RING_HITS;
                df.pound_hit_timer_s = 0.0;
                df.pound_cooldown_s = tuning::DRAGONFLY_POUND_CD as f32;
                df.phase = DragonflyPhase::GroundPound;
            }

            if let Some(target) = nearest {
                let d = distance(boss.x, boss.z, target.x, target.z);
                let max_d = if boss.target_player_id.is_some() {
                    tuning::DRAGONFLY_RESET_DIST as f32
                } else {
                    tuning::DRAGONFLY_AGGRO_DIST as f32
                };
                if d <= max_d {
                    boss.target_player_id = Some(target.player_id);
                    let speed = if df.enraged {
                        tuning::DRAGONFLY_FIRE_SPEED as f32
                    } else {
                        tuning::DRAGONFLY_SPEED as f32
                    };
                    let hit_range = if df.enraged {
                        tuning::DRAGONFLY_FIRE_HIT_RANGE as f32
                    } else {
                        tuning::DRAGONFLY_ATTACK_RANGE as f32
                    };
                    if d > hit_range {
                        let (nx, nz) = move_towards(boss.x, boss.z, target.x, target.z, speed * dt);
                        boss.x = nx;
                        boss.z = nz;
                    } else if boss.attack_cooldown_s <= 0.0 {
                        let dmg = if df.enraged {
                            tuning::DRAGONFLY_FIRE_DAMAGE as f32
                        } else {
                            tuning::DRAGONFLY_DAMAGE as f32
                        };
                        boss.attack_cooldown_s = if df.enraged {
                            tuning::DRAGONFLY_FIRE_ATTACK_PERIOD as f32
                        } else {
                            tuning::DRAGONFLY_ATTACK_PERIOD as f32
                        };
                        out.add_hit(target, dmg);
                        if df.enraged {
                            out.status_mut(target.player_id).burn_s = out
                                .status_mut(target.player_id)
                                .burn_s
                                .max(engine_defaults::DRAGONFLY_BURN_DURATION_S);
                        }
                        out.audio_events.push(BossAudioEvent::DragonflyRoar);
                    }

                    if !df.enraged && df.lavae_spawn_cooldown_s <= 0.0 && !df.lavae_spawned_once {
                        df.lavae_spawned_once = true;
                        df.lavae_spawn_cooldown_s = engine_defaults::DRAGONFLY_LAVAE_SPAWN_CD_S;
                        for &pos in df.magma_pools.iter().take(engine_defaults::LAVAE_COUNT_PER_WAVE)
                        {
                            spawn_lavae_positions.push(pos);
                        }
                    }
                } else {
                    boss.target_player_id = None;
                }
            } else {
                boss.target_player_id = None;
            }
        }

        for (px, pz) in spawn_lavae_positions {
            self.spawn_minion(boss_id, BossMinionKind::Lavae, px, pz);
        }
        for (rx, rz, ring_index) in fire_ring_queue {
            self.queue_telegraph(
                boss_id,
                ExtendedBossKind::Dragonfly,
                TelegraphKind::FireRing { ring_index },
                rx,
                rz,
                engine_defaults::DRAGONFLY_FIRE_RING_RADIUS + ring_index as f32 * 1.5,
                0.35,
                tuning::DRAGONFLY_FIRE_DAMAGE as f32 * 0.5,
            );
        }
    }

    fn step_moose(
        &mut self,
        boss_id: u32,
        dt: f32,
        targets: &[BossTargetInput],
        out: &mut BossCombatOutcome,
    ) {
        let mut queue_honk = None;
        let mut should_hatch = false;
        let (bx, bz) = {
            let boss = self.bosses.get(&boss_id).expect("boss exists");
            (boss.x, boss.z)
        };
        let nearest = find_nearest_target(bx, bz, targets);

        {
            let boss = self.bosses.get_mut(&boss_id).expect("boss exists");
            boss.attack_cooldown_s = (boss.attack_cooldown_s - dt).max(0.0);
            let BossSpecificState::MooseGoose(ref mut mg) = boss.state else {
                return;
            };
            mg.honk_cooldown_s = (mg.honk_cooldown_s - dt).max(0.0);
            if mg.egg_laid && !mg.egg_hatched {
                mg.egg_hatch_timer_s = (mg.egg_hatch_timer_s - dt).max(0.0);
                if mg.egg_hatch_timer_s <= 0.0 {
                    should_hatch = true;
                }
            }

            if mg.phase == MoosePhase::HonkWindup {
                mg.honk_windup_s = (mg.honk_windup_s - dt).max(0.0);
                if mg.honk_windup_s <= 0.0 {
                    mg.phase = MoosePhase::Normal;
                    mg.honk_cooldown_s = engine_defaults::MOOSE_HONK_CD_S;
                    out.audio_events.push(BossAudioEvent::MooseHonk);
                    for t in targets {
                        if t.alive
                            && distance(boss.x, boss.z, t.x, t.z)
                                <= engine_defaults::MOOSE_HONK_RADIUS
                            && !t.insulated_or_blocking
                        {
                            out.status_mut(t.player_id).disarmed = true;
                        }
                    }
                }
                return;
            }

            if let Some(target) = nearest {
                let d = distance(boss.x, boss.z, target.x, target.z);
                let max_d = if boss.target_player_id.is_some() {
                    32.0
                } else {
                    boss.kind.aggro_dist()
                };
                if d <= max_d {
                    boss.target_player_id = Some(target.player_id);
                    if !mg.egg_laid && boss.hp <= boss.max_hp * 0.85 {
                        mg.egg_laid = true;
                        mg.egg_pos = Some((boss.x + 3.0, boss.z));
                    }
                    if d <= engine_defaults::MOOSE_HONK_RADIUS && mg.honk_cooldown_s <= 0.0 {
                        mg.phase = MoosePhase::HonkWindup;
                        mg.honk_windup_s = engine_defaults::MOOSE_HONK_WINDUP_S;
                        queue_honk = Some((boss.x, boss.z));
                    } else if d > tuning::MOOSE_ATTACK_RANGE as f32 {
                        let speed = if boss.hp < boss.max_hp {
                            tuning::MOOSE_RUN_SPEED as f32
                        } else {
                            tuning::MOOSE_WALK_SPEED as f32
                        };
                        let (nx, nz) = move_towards(boss.x, boss.z, target.x, target.z, speed * dt);
                        boss.x = nx;
                        boss.z = nz;
                    } else if boss.attack_cooldown_s <= 0.0 {
                        boss.attack_cooldown_s = tuning::MOOSE_ATTACK_PERIOD as f32;
                        out.add_hit(target, tuning::MOOSE_DAMAGE as f32);
                    }
                } else {
                    boss.target_player_id = None;
                }
            } else {
                boss.target_player_id = None;
            }
        }

        if let Some((hx, hz)) = queue_honk {
            self.queue_telegraph(
                boss_id,
                ExtendedBossKind::MooseGoose,
                TelegraphKind::DisarmHonk,
                hx,
                hz,
                engine_defaults::MOOSE_HONK_RADIUS,
                engine_defaults::MOOSE_HONK_WINDUP_S,
                0.0,
            );
        }
        if should_hatch {
            self.hatch_moose_egg_now(boss_id);
        }
    }

    fn step_antlion(
        &mut self,
        boss_id: u32,
        dt: f32,
        targets: &[BossTargetInput],
        out: &mut BossCombatOutcome,
    ) {
        let mut spike_telegraphs = Vec::new();
        let mut wall_queue = None;

        {
            let boss = self.bosses.get_mut(&boss_id).expect("boss exists");
            let BossSpecificState::Antlion(ref mut al) = boss.state else {
                return;
            };
            if al.phase == AntlionPhase::Frozen {
                al.frozen_timer_s = (al.frozen_timer_s - dt).max(0.0);
                if al.frozen_timer_s <= 0.0 {
                    al.phase = AntlionPhase::Enraged;
                }
                return;
            }

            if al.phase == AntlionPhase::Passive || al.phase == AntlionPhase::Appeased {
                al.rage_timer_s = (al.rage_timer_s - dt).max(0.0);
                if al.rage_timer_s <= 0.0 {
                    al.failure_count += 1;
                    al.sinkholes_triggered += 1;
                    al.cave_ins_triggered += 1;
                    out.sinkhole_triggered = true;
                    out.cave_in_triggered = true;
                    out.audio_events.push(BossAudioEvent::AntlionSinkholeWarning);
                    let scaled = tuning::ANTLION_RAGE_TIME_INITIAL as f32
                        * (tuning::ANTLION_RAGE_TIME_FAILURE_SCALE as f32)
                            .powi(al.failure_count as i32);
                    al.rage_timer_s = scaled.max(tuning::ANTLION_RAGE_TIME_MIN as f32);
                }
                return;
            }

            // Enraged combat loop
            al.wall_cooldown_s = (al.wall_cooldown_s - dt).max(0.0);
            al.cast_cooldown_s = (al.cast_cooldown_s - dt).max(0.0);
            if let Some(target) = find_nearest_target(boss.x, boss.z, targets) {
                let d = distance(boss.x, boss.z, target.x, target.z);
                if d <= tuning::ANTLION_CAST_MAX_RANGE as f32 {
                    boss.target_player_id = Some(target.player_id);
                    if al.wall_cooldown_s <= 0.0 {
                        al.wall_cooldown_s = tuning::ANTLION_WALL_CD as f32;
                        wall_queue = Some((boss.x, boss.z));
                    }
                    if al.cast_cooldown_s <= 0.0 {
                        let hp_ratio = boss.hp / boss.max_hp;
                        let period = tuning::ANTLION_MIN_ATTACK_PERIOD as f32
                            + (tuning::ANTLION_MAX_ATTACK_PERIOD as f32
                                - tuning::ANTLION_MIN_ATTACK_PERIOD as f32)
                                * hp_ratio;
                        al.cast_cooldown_s = period;
                        for k in 0..4 {
                            let angle = (k as f32) * std::f32::consts::FRAC_PI_2;
                            spike_telegraphs.push((
                                target.x + angle.cos() * 2.5,
                                target.z + angle.sin() * 2.5,
                            ));
                        }
                        spike_telegraphs.push((target.x, target.z));
                        out.audio_events.push(BossAudioEvent::AntlionRumble);
                    }
                }
            }
        }

        if let Some((wx, wz)) = wall_queue {
            self.queue_telegraph(
                boss_id,
                ExtendedBossKind::Antlion,
                TelegraphKind::SandWallRing,
                wx,
                wz,
                engine_defaults::ANTLION_WALL_RADIUS,
                0.6,
                0.0,
            );
            self.push_hazard(
                boss_id,
                ExtendedBossKind::Antlion,
                HazardZoneKind::SandCastleWall,
                wx,
                wz,
                engine_defaults::ANTLION_WALL_RADIUS,
                engine_defaults::ANTLION_WALL_DURATION_S,
                tuning::ANTLION_SLOW_DOWN as f32,
                0.0,
            );
        }
        for (sx, sz) in spike_telegraphs {
            self.queue_telegraph(
                boss_id,
                ExtendedBossKind::Antlion,
                TelegraphKind::SandSpike,
                sx,
                sz,
                engine_defaults::ANTLION_SPIKE_RADIUS,
                engine_defaults::ANTLION_SPIKE_WINDUP_S,
                engine_defaults::ANTLION_SPIKE_DAMAGE,
            );
        }
    }

    fn step_beequeen(
        &mut self,
        boss_id: u32,
        dt: f32,
        targets: &[BossTargetInput],
        out: &mut BossCombatOutcome,
    ) {
        let alive_guards = self
            .minions
            .values()
            .filter(|m| {
                m.owner_boss_id == boss_id && m.kind == BossMinionKind::GrumbleBee && m.alive
            })
            .count();
        let mut spawn_guard_count = 0usize;
        let mut boss_pos;
        let mut drop_honey = false;
        let mut queue_screech = false;
        let mut focus_target = None;

        {
            let boss = self.bosses.get_mut(&boss_id).expect("boss exists");
            boss.attack_cooldown_s = (boss.attack_cooldown_s - dt).max(0.0);
            boss_pos = (boss.x, boss.z);
            let BossSpecificState::BeeQueen(ref mut bq) = boss.state else {
                return;
            };
            bq.phase = beequeen_phase(boss.hp, boss.max_hp);
            let phase_idx = (bq.phase.clamp(1, 4) - 1) as usize;
            bq.spawn_guards_cd_s = (bq.spawn_guards_cd_s - dt).max(0.0);
            bq.focus_target_cd_s = (bq.focus_target_cd_s - dt).max(0.0);
            bq.honey_trail_timer_s = (bq.honey_trail_timer_s - dt).max(0.0);

            if bq.screech_windup_s > 0.0 {
                bq.screech_windup_s = (bq.screech_windup_s - dt).max(0.0);
                if bq.screech_windup_s <= 0.0 {
                    bq.guards_focused = true;
                    focus_target = bq.focus_target_player_id;
                    out.audio_events.push(BossAudioEvent::BeeQueenScreech);
                    for t in targets {
                        if t.alive
                            && distance(boss.x, boss.z, t.x, t.z)
                                <= tuning::BEEQUEEN_EPICSCARE_RANGE as f32
                        {
                            out.status_mut(t.player_id).panic_s = out
                                .status_mut(t.player_id)
                                .panic_s
                                .max(engine_defaults::BEEQUEEN_SCREECH_PANIC_S);
                        }
                    }
                }
            }

            if let Some(target) = find_nearest_target(boss.x, boss.z, targets) {
                let d = distance(boss.x, boss.z, target.x, target.z);
                let max_d = if boss.target_player_id.is_some() {
                    tuning::BEEQUEEN_DEAGGRO_DIST as f32
                } else {
                    tuning::BEEQUEEN_AGGRO_DIST as f32
                };
                if d <= max_d {
                    boss.target_player_id = Some(target.player_id);
                    if bq.honey_trail_timer_s <= 0.0 {
                        bq.honey_trail_timer_s = engine_defaults::BEEQUEEN_HONEY_TRAIL_INTERVAL_S;
                        drop_honey = true;
                    }
                    if alive_guards < tuning::BEEQUEEN_TOTAL_GUARDS && bq.spawn_guards_cd_s <= 0.0 {
                        let room = tuning::BEEQUEEN_TOTAL_GUARDS - alive_guards;
                        let desired = if self.rng.next_f64() < 0.5 {
                            tuning::BEEQUEEN_MIN_GUARDS_PER_SPAWN
                        } else {
                            tuning::BEEQUEEN_MAX_GUARDS_PER_SPAWN
                        };
                        spawn_guard_count = desired.min(room);
                        bq.spawn_guards_cd_s = tuning::BEEQUEEN_SPAWNGUARDS_CD[phase_idx] as f32;
                        bq.chain_pending = tuning::BEEQUEEN_SPAWNGUARDS_CHAIN[phase_idx] > 0;
                        out.audio_events.push(BossAudioEvent::BeeQueenSpawnGuards);
                    }
                    if bq.phase >= 3
                        && bq.focus_target_cd_s <= 0.0
                        && bq.screech_windup_s <= 0.0
                        && d <= tuning::BEEQUEEN_FOCUSTARGET_RANGE as f32
                    {
                        bq.focus_target_cd_s = tuning::BEEQUEEN_FOCUSTARGET_CD[phase_idx] as f32;
                        bq.focus_target_player_id = Some(target.player_id);
                        bq.screech_windup_s = engine_defaults::BEEQUEEN_SCREECH_WINDUP_S;
                        queue_screech = true;
                    }
                    if d > tuning::BEEQUEEN_ATTACK_RANGE as f32 {
                        let (nx, nz) = move_towards(
                            boss.x,
                            boss.z,
                            target.x,
                            target.z,
                            tuning::BEEQUEEN_SPEED as f32 * dt,
                        );
                        boss.x = nx;
                        boss.z = nz;
                        boss_pos = (nx, nz);
                    } else if boss.attack_cooldown_s <= 0.0 {
                        boss.attack_cooldown_s = tuning::BEEQUEEN_ATTACK_PERIOD as f32;
                        out.add_hit(target, tuning::BEEQUEEN_DAMAGE as f32);
                    }
                } else {
                    boss.target_player_id = None;
                }
            } else {
                boss.target_player_id = None;
            }
        }

        if drop_honey {
            self.push_hazard(
                boss_id,
                ExtendedBossKind::BeeQueen,
                HazardZoneKind::HoneyTrail,
                boss_pos.0,
                boss_pos.1,
                engine_defaults::BEEQUEEN_HONEY_TRAIL_RADIUS,
                engine_defaults::BEEQUEEN_HONEY_TRAIL_DURATION_S,
                tuning::BEEQUEEN_HONEYTRAIL_SPEED_PENALTY as f32,
                0.0,
            );
        }
        if spawn_guard_count > 0 {
            for i in 0..spawn_guard_count {
                let angle = (i as f32) * (std::f32::consts::TAU / spawn_guard_count as f32);
                self.spawn_minion(
                    boss_id,
                    BossMinionKind::GrumbleBee,
                    boss_pos.0 + angle.cos() * 3.0,
                    boss_pos.1 + angle.sin() * 3.0,
                );
            }
        }
        if queue_screech {
            self.queue_telegraph(
                boss_id,
                ExtendedBossKind::BeeQueen,
                TelegraphKind::FocusScreech,
                boss_pos.0,
                boss_pos.1,
                tuning::BEEQUEEN_EPICSCARE_RANGE as f32,
                engine_defaults::BEEQUEEN_SCREECH_WINDUP_S,
                0.0,
            );
        }
        if focus_target.is_some() {
            for m in self.minions.values_mut() {
                if m.owner_boss_id == boss_id && m.kind == BossMinionKind::GrumbleBee && m.alive {
                    m.puffy = true;
                }
            }
        }
    }

    fn step_minotaur(
        &mut self,
        boss_id: u32,
        dt: f32,
        targets: &[BossTargetInput],
        out: &mut BossCombatOutcome,
    ) {
        let mut charge_telegraph = None;
        let mut leap_telegraph = None;
        let mut tentacle_telegraph = None;

        let (bx, bz) = {
            let boss = self.bosses.get(&boss_id).expect("boss exists");
            (boss.x, boss.z)
        };
        let nearest = find_nearest_target(bx, bz, targets);

        {
            let boss = self.bosses.get_mut(&boss_id).expect("boss exists");
            boss.attack_cooldown_s = (boss.attack_cooldown_s - dt).max(0.0);
            let BossSpecificState::AncientGuardian(ref mut ag) = boss.state else {
                return;
            };
            ag.charge_cooldown_s = (ag.charge_cooldown_s - dt).max(0.0);
            ag.leap_cooldown_s = (ag.leap_cooldown_s - dt).max(0.0);
            ag.tentacle_cooldown_s = (ag.tentacle_cooldown_s - dt).max(0.0);

            if ag.combat_phase == 2 && ag.tentacle_cooldown_s <= 0.0 {
                if let Some(t) = nearest {
                    ag.tentacle_cooldown_s = engine_defaults::MINOTAUR_TENTACLE_CD_S;
                    tentacle_telegraph = Some((t.x, t.z));
                    out.audio_events.push(BossAudioEvent::MinotaurShadowSummon);
                }
            }

            match ag.state {
                MinotaurPhase::Stunned => {
                    ag.stun_timer_s = (ag.stun_timer_s - dt).max(0.0);
                    if ag.stun_timer_s <= 0.0 {
                        ag.state = MinotaurPhase::Chase;
                    }
                }
                MinotaurPhase::ChargeWindup => {
                    ag.charge_windup_s = (ag.charge_windup_s - dt).max(0.0);
                    if ag.charge_windup_s <= 0.0 {
                        ag.state = MinotaurPhase::Charging;
                        ag.charge_remaining_s = engine_defaults::MINOTAUR_CHARGE_DURATION_S;
                        out.audio_events.push(BossAudioEvent::MinotaurCharge);
                    }
                }
                MinotaurPhase::Charging => {
                    let step_len = tuning::MINOTAUR_RUN_SPEED as f32 * dt;
                    boss.x += ag.charge_dir_x * step_len;
                    boss.z += ag.charge_dir_z * step_len;
                    ag.charge_remaining_s = (ag.charge_remaining_s - dt).max(0.0);

                    // Pillar collision check
                    let mut hit_pillar = false;
                    for pillar in &mut self.pillars {
                        if pillar.intact
                            && distance(boss.x, boss.z, pillar.x, pillar.z) <= pillar.radius + 1.5
                        {
                            pillar.intact = false;
                            hit_pillar = true;
                            break;
                        }
                    }
                    if hit_pillar {
                        ag.state = MinotaurPhase::Stunned;
                        ag.stun_timer_s = engine_defaults::MINOTAUR_PILLAR_STUN_S;
                        ag.charge_remaining_s = 0.0;
                        ag.charge_cooldown_s = engine_defaults::MINOTAUR_CHARGE_CD_S;
                        out.audio_events.push(BossAudioEvent::MinotaurPillarCrash);
                    } else {
                        for t in targets {
                            if t.alive
                                && distance(boss.x, boss.z, t.x, t.z)
                                    <= engine_defaults::MINOTAUR_CHARGE_HIT_RADIUS
                                && boss.attack_cooldown_s <= 0.0
                            {
                                out.add_hit(t, tuning::MINOTAUR_DAMAGE as f32);
                                boss.attack_cooldown_s = 0.4;
                            }
                        }
                        if ag.charge_remaining_s <= 0.0 {
                            ag.state = MinotaurPhase::Chase;
                            ag.charge_cooldown_s = engine_defaults::MINOTAUR_CHARGE_CD_S;
                        }
                    }
                }
                MinotaurPhase::LeapWindup => {
                    ag.leap_windup_s = (ag.leap_windup_s - dt).max(0.0);
                    if ag.leap_windup_s <= 0.0 {
                        ag.state = MinotaurPhase::Chase;
                        ag.leap_cooldown_s = tuning::MINOTAUR_LEAP_CD as f32;
                        out.audio_events.push(BossAudioEvent::MinotaurLeapSlam);
                    }
                }
                MinotaurPhase::Chase => {
                    if let Some(target) = nearest {
                        let d = distance(boss.x, boss.z, target.x, target.z);
                        if d <= tuning::MINOTAUR_TARGET_DIST as f32 {
                            boss.target_player_id = Some(target.player_id);
                            if ag.charge_cooldown_s <= 0.0 && d >= 5.0 {
                                let (dx, dz) = normalize(target.x - boss.x, target.z - boss.z);
                                ag.charge_dir_x = dx;
                                ag.charge_dir_z = dz;
                                ag.state = MinotaurPhase::ChargeWindup;
                                ag.charge_windup_s = engine_defaults::MINOTAUR_CHARGE_WINDUP_S;
                                charge_telegraph = Some((boss.x, boss.z, dx, dz));
                            } else if ag.leap_cooldown_s <= 0.0 {
                                ag.state = MinotaurPhase::LeapWindup;
                                ag.leap_windup_s = engine_defaults::MINOTAUR_LEAP_WINDUP_S;
                                leap_telegraph = Some((target.x, target.z));
                            } else if d > 4.0 {
                                let (nx, nz) = move_towards(
                                    boss.x,
                                    boss.z,
                                    target.x,
                                    target.z,
                                    tuning::MINOTAUR_WALK_SPEED as f32 * dt,
                                );
                                boss.x = nx;
                                boss.z = nz;
                            } else if boss.attack_cooldown_s <= 0.0 {
                                boss.attack_cooldown_s = tuning::MINOTAUR_ATTACK_PERIOD as f32;
                                out.add_hit(target, tuning::MINOTAUR_DAMAGE as f32);
                            }
                        }
                    }
                }
                MinotaurPhase::Dead => {}
            }
        }

        if let Some((cx, cz, dx, dz)) = charge_telegraph {
            self.queue_telegraph(
                boss_id,
                ExtendedBossKind::AncientGuardian,
                TelegraphKind::BullCharge {
                    dir_x: dx,
                    dir_z: dz,
                    length: tuning::MINOTAUR_RUN_SPEED as f32
                        * engine_defaults::MINOTAUR_CHARGE_DURATION_S,
                },
                cx,
                cz,
                engine_defaults::MINOTAUR_CHARGE_HIT_RADIUS,
                engine_defaults::MINOTAUR_CHARGE_WINDUP_S,
                0.0,
            );
        }
        if let Some((lx, lz)) = leap_telegraph {
            self.queue_telegraph(
                boss_id,
                ExtendedBossKind::AncientGuardian,
                TelegraphKind::LeapSlam,
                lx,
                lz,
                engine_defaults::MINOTAUR_LEAP_RADIUS,
                engine_defaults::MINOTAUR_LEAP_WINDUP_S,
                engine_defaults::MINOTAUR_LEAP_DAMAGE,
            );
        }
        if let Some((tx, tz)) = tentacle_telegraph {
            self.queue_telegraph(
                boss_id,
                ExtendedBossKind::AncientGuardian,
                TelegraphKind::ShadowTentacle,
                tx,
                tz,
                3.5,
                0.7,
                0.0,
            );
        }
    }

    fn step_klaus(
        &mut self,
        boss_id: u32,
        dt: f32,
        targets: &[BossTargetInput],
        out: &mut BossCombatOutcome,
    ) {
        let mut spell_casts: Vec<(f32, f32, GemElement)> = Vec::new();
        let mut chomp_telegraph = None;

        let (bx, bz) = {
            let boss = self.bosses.get(&boss_id).expect("boss exists");
            (boss.x, boss.z)
        };
        let nearest = find_nearest_target(bx, bz, targets);

        let living_deer: Vec<(BossMinionKind, f32, f32)> = self
            .minions
            .values()
            .filter(|m| {
                m.owner_boss_id == boss_id
                    && m.alive
                    && matches!(m.kind, BossMinionKind::RedGemDeer | BossMinionKind::BlueGemDeer)
            })
            .map(|m| (m.kind, m.x, m.z))
            .collect();

        {
            let boss = self.bosses.get_mut(&boss_id).expect("boss exists");
            boss.attack_cooldown_s = (boss.attack_cooldown_s - dt).max(0.0);
            let BossSpecificState::Klaus(ref mut kl) = boss.state else {
                return;
            };
            if kl.action == KlausAction::Unchaining {
                kl.unchain_timer_s = (kl.unchain_timer_s - dt).max(0.0);
                if kl.unchain_timer_s <= 0.0 {
                    kl.action = KlausAction::Chase;
                }
                return;
            }

            kl.command_cooldown_s = (kl.command_cooldown_s - dt).max(0.0);
            kl.chomp_cooldown_s = (kl.chomp_cooldown_s - dt).max(0.0);

            let dmg_mult = if kl.enraged {
                engine_defaults::KLAUS_ENRAGE_DAMAGE_MULT
            } else {
                1.0
            };
            let speed_mult = if kl.enraged {
                engine_defaults::KLAUS_ENRAGE_SPEED_MULT
            } else {
                1.0
            };

            if kl.action == KlausAction::ChompWindup {
                kl.chomp_windup_s = (kl.chomp_windup_s - dt).max(0.0);
                if kl.chomp_windup_s <= 0.0 {
                    kl.action = KlausAction::Chase;
                    kl.chomp_cooldown_s = tuning::KLAUS_CHOMP_CD as f32;
                    boss.x += kl.chomp_dir_x * tuning::KLAUS_CHOMP_RANGE as f32;
                    boss.z += kl.chomp_dir_z * tuning::KLAUS_CHOMP_RANGE as f32;
                    out.audio_events.push(BossAudioEvent::KlausChomp);
                    for t in targets {
                        if t.alive
                            && distance(boss.x, boss.z, t.x, t.z)
                                <= tuning::KLAUS_CHOMP_HIT_RANGE as f32
                        {
                            out.add_hit(
                                t,
                                tuning::KLAUS_DAMAGE as f32
                                    * engine_defaults::KLAUS_CHOMP_DAMAGE_MULT
                                    * dmg_mult,
                            );
                        }
                    }
                }
                return;
            }

            if let Some(target) = nearest {
                let d = distance(boss.x, boss.z, target.x, target.z);
                let max_d = if boss.target_player_id.is_some() {
                    tuning::KLAUS_DEAGGRO_DIST as f32
                } else {
                    tuning::KLAUS_AGGRO_DIST as f32
                };
                if d <= max_d {
                    boss.target_player_id = Some(target.player_id);
                    if kl.command_cooldown_s <= 0.0 && !living_deer.is_empty() {
                        kl.command_cooldown_s = tuning::KLAUS_COMMAND_CD as f32;
                        for &(dk, _, _) in &living_deer {
                            let elem = if dk == BossMinionKind::RedGemDeer {
                                GemElement::Fire
                            } else {
                                GemElement::Ice
                            };
                            spell_casts.push((target.x, target.z, elem));
                            out.audio_events.push(match elem {
                                GemElement::Fire => BossAudioEvent::KlausCastFire,
                                GemElement::Ice => BossAudioEvent::KlausCastIce,
                            });
                        }
                    }

                    if kl.phase >= 2
                        && kl.chomp_cooldown_s <= 0.0
                        && d >= tuning::KLAUS_CHOMP_MIN_RANGE as f32
                        && d <= tuning::KLAUS_CHOMP_MAX_RANGE as f32
                    {
                        let (dx, dz) = normalize(target.x - boss.x, target.z - boss.z);
                        kl.chomp_dir_x = dx;
                        kl.chomp_dir_z = dz;
                        kl.action = KlausAction::ChompWindup;
                        kl.chomp_windup_s = engine_defaults::KLAUS_CHOMP_WINDUP_S;
                        chomp_telegraph = Some((boss.x, boss.z, dx, dz));
                    } else if d > tuning::KLAUS_ATTACK_RANGE as f32 {
                        let (nx, nz) = move_towards(
                            boss.x,
                            boss.z,
                            target.x,
                            target.z,
                            tuning::KLAUS_SPEED as f32 * speed_mult * dt,
                        );
                        boss.x = nx;
                        boss.z = nz;
                    } else if boss.attack_cooldown_s <= 0.0 {
                        boss.attack_cooldown_s = tuning::KLAUS_ATTACK_PERIOD as f32;
                        out.add_hit(target, tuning::KLAUS_DAMAGE as f32 * dmg_mult);
                    }
                } else {
                    boss.target_player_id = None;
                }
            } else {
                boss.target_player_id = None;
            }
        }

        for (sx, sz, element) in spell_casts {
            self.queue_telegraph(
                boss_id,
                ExtendedBossKind::Klaus,
                TelegraphKind::GemSpellCircle { element },
                sx,
                sz,
                engine_defaults::GEM_DEER_SPELL_RADIUS,
                engine_defaults::GEM_DEER_SPELL_WINDUP_S,
                0.0,
            );
        }
        if let Some((cx, cz, dx, dz)) = chomp_telegraph {
            self.queue_telegraph(
                boss_id,
                ExtendedBossKind::Klaus,
                TelegraphKind::ChompLunge {
                    dir_x: dx,
                    dir_z: dz,
                },
                cx,
                cz,
                tuning::KLAUS_CHOMP_HIT_RANGE as f32,
                engine_defaults::KLAUS_CHOMP_WINDUP_S,
                0.0,
            );
        }
    }

    fn step_minions(&mut self, dt: f32, targets: &[BossTargetInput], out: &mut BossCombatOutcome) {
        let mut whirlwinds = Vec::new();
        let ids: Vec<u32> = self.minions.keys().copied().collect();
        for mid in ids {
            let Some(m) = self.minions.get_mut(&mid) else {
                continue;
            };
            if !m.alive || m.kind == BossMinionKind::Sporecap {
                continue;
            }
            m.attack_cooldown_s = (m.attack_cooldown_s - dt).max(0.0);
            m.special_cooldown_s = (m.special_cooldown_s - dt).max(0.0);
            let Some(target) = find_nearest_target(m.x, m.z, targets) else {
                continue;
            };
            let d = distance(m.x, m.z, target.x, target.z);
            if m.kind == BossMinionKind::Mossling && m.enraged && m.special_cooldown_s <= 0.0 {
                m.special_cooldown_s = engine_defaults::MOSSLING_WHIRLWIND_CD_S;
                whirlwinds.push((m.owner_boss_id, m.x, m.z));
                out.audio_events.push(BossAudioEvent::MosslingTornado);
            }
            if d > 2.2 {
                let (nx, nz) = move_towards(m.x, m.z, target.x, target.z, m.kind.speed() * dt);
                m.x = nx;
                m.z = nz;
            } else if m.attack_cooldown_s <= 0.0 {
                let dmg = if m.kind == BossMinionKind::GrumbleBee && m.puffy {
                    engine_defaults::GRUMBLE_BEE_PUFFY_DAMAGE
                } else {
                    m.kind.base_damage()
                };
                m.attack_cooldown_s = match m.kind {
                    BossMinionKind::Lavae => engine_defaults::LAVAE_ATTACK_PERIOD,
                    BossMinionKind::Mossling => tuning::MOSSLING_ATTACK_PERIOD as f32,
                    BossMinionKind::GrumbleBee => engine_defaults::GRUMBLE_BEE_ATTACK_PERIOD,
                    BossMinionKind::RedGemDeer | BossMinionKind::BlueGemDeer => 3.0,
                    BossMinionKind::Sporecap => 0.0,
                };
                out.add_hit(target, dmg);
            }
        }
        for (owner, wx, wz) in whirlwinds {
            self.push_hazard(
                owner,
                ExtendedBossKind::MooseGoose,
                HazardZoneKind::LightningWhirlwind,
                wx,
                wz,
                engine_defaults::MOSSLING_WHIRLWIND_RADIUS,
                engine_defaults::MOSSLING_WHIRLWIND_DURATION_S,
                0.0,
                engine_defaults::MOSSLING_WHIRLWIND_DPS,
            );
        }
    }

    fn step_telegraphs(
        &mut self,
        dt: f32,
        targets: &[BossTargetInput],
        out: &mut BossCombatOutcome,
    ) {
        let mut fired = Vec::new();
        let mut keep = Vec::with_capacity(self.telegraphs.len());
        for mut tg in self.telegraphs.drain(..) {
            tg.remaining_s -= dt;
            if tg.remaining_s <= 0.0 {
                fired.push(tg);
            } else {
                keep.push(tg);
            }
        }
        self.telegraphs = keep;

        for tg in fired {
            match tg.kind {
                TelegraphKind::FireRing { .. } => {
                    for t in targets {
                        if t.alive && distance(tg.x, tg.z, t.x, t.z) <= tg.radius {
                            out.add_hit(t, tg.damage);
                            out.status_mut(t.player_id).burn_s = out
                                .status_mut(t.player_id)
                                .burn_s
                                .max(engine_defaults::DRAGONFLY_BURN_DURATION_S);
                        }
                    }
                }
                TelegraphKind::SandSpike => {
                    for t in targets {
                        if t.alive && distance(tg.x, tg.z, t.x, t.z) <= tg.radius {
                            out.add_hit(t, tg.damage);
                            out.status_mut(t.player_id).slow_ratio = out
                                .status_mut(t.player_id)
                                .slow_ratio
                                .max(tuning::ANTLION_SLOW_DOWN as f32);
                        }
                    }
                    self.push_hazard(
                        tg.boss_id,
                        tg.boss_kind,
                        HazardZoneKind::SandSpikeTrap,
                        tg.x,
                        tg.z,
                        tg.radius,
                        3.5,
                        tuning::ANTLION_SLOW_DOWN as f32,
                        10.0,
                    );
                }
                TelegraphKind::LeapSlam => {
                    for t in targets {
                        if t.alive && distance(tg.x, tg.z, t.x, t.z) <= tg.radius {
                            out.add_hit(t, tg.damage);
                        }
                    }
                }
                TelegraphKind::ShadowTentacle => {
                    self.push_hazard(
                        tg.boss_id,
                        tg.boss_kind,
                        HazardZoneKind::ShadowTentacleField,
                        tg.x,
                        tg.z,
                        tg.radius,
                        engine_defaults::MINOTAUR_TENTACLE_DURATION_S,
                        0.0,
                        engine_defaults::MINOTAUR_TENTACLE_DPS,
                    );
                }
                TelegraphKind::GemSpellCircle { element } => {
                    let kind = match element {
                        GemElement::Fire => HazardZoneKind::FireSpellCircle,
                        GemElement::Ice => HazardZoneKind::IceSpellCircle,
                    };
                    self.push_hazard(
                        tg.boss_id,
                        tg.boss_kind,
                        kind,
                        tg.x,
                        tg.z,
                        tg.radius,
                        engine_defaults::GEM_DEER_SPELL_DURATION_S,
                        if element == GemElement::Ice { 0.35 } else { 0.0 },
                        if element == GemElement::Fire { 20.0 } else { 10.0 },
                    );
                }
                TelegraphKind::MushroomBomb => {
                    for t in targets {
                        if t.alive && distance(tg.x, tg.z, t.x, t.z) <= tg.radius {
                            out.add_hit(t, tg.damage);
                        }
                    }
                }
                TelegraphKind::SporeBomb => {
                    self.push_hazard(
                        tg.boss_id,
                        tg.boss_kind,
                        HazardZoneKind::SporeCloud,
                        tg.x,
                        tg.z,
                        tuning::TOADSTOOL_SPORECLOUD_RADIUS as f32,
                        tuning::TOADSTOOL_SPORECLOUD_LIFETIME as f32,
                        0.0,
                        tuning::TOADSTOOL_SPORECLOUD_DAMAGE as f32,
                    );
                    out.audio_events.push(BossAudioEvent::ToadstoolSporeCloud);
                }
                TelegraphKind::DisarmHonk
                | TelegraphKind::SandWallRing
                | TelegraphKind::FocusScreech
                | TelegraphKind::BullCharge { .. }
                | TelegraphKind::ChompLunge { .. }
                | TelegraphKind::ToadstoolPound => {}
            }
        }
    }

    fn step_hazards(&mut self, dt: f32, targets: &[BossTargetInput], out: &mut BossCombatOutcome) {
        let mut keep = Vec::with_capacity(self.hazard_zones.len());
        for mut hz in self.hazard_zones.drain(..) {
            hz.remaining_s -= dt;
            if hz.remaining_s <= 0.0 {
                continue;
            }
            hz.tick_timer_s -= dt;
            let apply_tick = hz.tick_timer_s <= 0.0;
            if apply_tick {
                hz.tick_timer_s = 0.5;
            }
            for t in targets {
                if !t.alive || distance(hz.x, hz.z, t.x, t.z) > hz.radius {
                    continue;
                }
                if hz.slow_ratio > 0.0 {
                    let fx = out.status_mut(t.player_id);
                    fx.slow_ratio = fx.slow_ratio.max(hz.slow_ratio);
                }
                if apply_tick && hz.dps > 0.0 {
                    out.add_hit(t, hz.dps * 0.5);
                    match hz.kind {
                        HazardZoneKind::IceSpellCircle => {
                            out.status_mut(t.player_id).freeze_delta +=
                                engine_defaults::GEM_DEER_ICE_FREEZE_DELTA * 0.25;
                        }
                        HazardZoneKind::FireSpellCircle | HazardZoneKind::MagmaPool => {
                            out.status_mut(t.player_id).burn_s = out
                                .status_mut(t.player_id)
                                .burn_s
                                .max(engine_defaults::GEM_DEER_FIRE_BURN_S);
                        }
                        _ => {}
                    }
                }
            }
            keep.push(hz);
        }
        self.hazard_zones = keep;
    }

    /// Computes a deterministic 128-bit digest via dual FNV-1a `DigestHasher`.
    pub fn world_digest(&self) -> WorldDigest {
        let mut h = DigestHasher::new();
        h.write_u64(self.seed);
        h.write_u64(self.rng.state);
        h.write_u32(self.next_id);
        h.write_u64(self.tick_count);
        h.write_u32(self.bosses.len() as u32);
        for (&id, b) in &self.bosses {
            h.write_u32(id);
            h.write_u8(b.kind as u8);
            h.write_f32(b.x);
            h.write_f32(b.z);
            h.write_f32(b.hp);
            h.write_u8(u8::from(b.alive));
            h.write_f32(b.attack_cooldown_s);
            h.write_u32(b.target_player_id.unwrap_or(0));
            match &b.state {
                BossSpecificState::Dragonfly(d) => {
                    h.write_u8(d.phase as u8);
                    h.write_f32(d.stun_window_damage);
                    h.write_f32(d.stun_cooldown_s);
                    h.write_f32(d.stun_duration_s);
                    h.write_u8(u8::from(d.scales_dropped));
                    h.write_u8(u8::from(d.enraged));
                    h.write_f32(d.enrage_timer_s);
                    h.write_u8(d.pound_hits_remaining);
                }
                BossSpecificState::MooseGoose(m) => {
                    h.write_u8(m.phase as u8);
                    h.write_f32(m.honk_cooldown_s);
                    h.write_u8(u8::from(m.egg_laid));
                    h.write_u8(u8::from(m.egg_hatched));
                    h.write_f32(m.egg_hatch_timer_s);
                    h.write_u8(u8::from(m.mosslings_enraged));
                }
                BossSpecificState::Antlion(a) => {
                    h.write_u8(a.phase as u8);
                    h.write_f32(a.rage_timer_s);
                    h.write_u32(a.failure_count);
                    h.write_u32(a.tribute_count);
                    h.write_f32(a.frozen_timer_s);
                    h.write_f32(a.wall_cooldown_s);
                    h.write_u32(a.sinkholes_triggered);
                }
                BossSpecificState::BeeQueen(q) => {
                    h.write_u8(q.phase);
                    h.write_f32(q.spawn_guards_cd_s);
                    h.write_f32(q.focus_target_cd_s);
                    h.write_f32(q.screech_windup_s);
                    h.write_u8(u8::from(q.guards_focused));
                }
                BossSpecificState::AncientGuardian(g) => {
                    h.write_u8(g.state as u8);
                    h.write_u8(g.combat_phase);
                    h.write_f32(g.charge_cooldown_s);
                    h.write_f32(g.stun_timer_s);
                    h.write_f32(g.leap_cooldown_s);
                    h.write_f32(g.tentacle_cooldown_s);
                }
                BossSpecificState::Klaus(k) => {
                    h.write_u8(k.action as u8);
                    h.write_u8(k.phase);
                    h.write_u8(u8::from(k.revived));
                    h.write_u8(u8::from(k.enraged));
                    h.write_f32(k.command_cooldown_s);
                    h.write_f32(k.chomp_cooldown_s);
                    h.write_u8(k.gem_deer_killed);
                }
                BossSpecificState::Toadstool(t) => {
                    h.write_u8(t.phase as u8);
                    h.write_u8(t.combat_phase);
                    h.write_u8(u8::from(t.is_dark));
                    h.write_u8(t.level);
                    h.write_f32(t.mushroombomb_cooldown_s);
                    h.write_f32(t.mushroomsprout_cooldown_s);
                    h.write_f32(t.sporebomb_cooldown_s);
                    h.write_f32(t.pound_cooldown_s);
                }
            }
        }
        h.write_u32(self.minions.len() as u32);
        for (&id, m) in &self.minions {
            h.write_u32(id);
            h.write_u32(m.owner_boss_id);
            h.write_u8(m.kind as u8);
            h.write_f32(m.x);
            h.write_f32(m.z);
            h.write_f32(m.hp);
            h.write_u8(u8::from(m.enraged));
            h.write_u8(u8::from(m.puffy));
            h.write_u8(u8::from(m.alive));
        }
        h.write_u32(self.telegraphs.len() as u32);
        for tg in &self.telegraphs {
            h.write_u32(tg.id);
            h.write_u32(tg.boss_id);
            h.write_f32(tg.x);
            h.write_f32(tg.z);
            h.write_f32(tg.radius);
            h.write_f32(tg.remaining_s);
        }
        h.write_u32(self.hazard_zones.len() as u32);
        for hz in &self.hazard_zones {
            h.write_u32(hz.id);
            h.write_u32(hz.boss_id);
            h.write_u8(hz.kind as u8);
            h.write_f32(hz.x);
            h.write_f32(hz.z);
            h.write_f32(hz.remaining_s);
        }
        h.write_u32(self.pillars.len() as u32);
        for p in &self.pillars {
            h.write_u32(p.id);
            h.write_u8(u8::from(p.intact));
        }
        h.finish()
    }

    /// Returns the deterministic 128-bit state digest as `u128`.
    pub fn state_digest(&self) -> u128 {
        let d = self.world_digest();
        (u128::from(d.hi) << 64) | u128::from(d.lo)
    }
}

fn beequeen_phase(hp: f32, max_hp: f32) -> u8 {
    let ratio = hp / max_hp.max(1.0);
    if ratio > 0.75 {
        1
    } else if ratio > 0.50 {
        2
    } else if ratio > 0.25 {
        3
    } else {
        4
    }
}

fn toadstool_phase(hp: f32, max_hp: f32) -> u8 {
    let ratio = hp / max_hp.max(1.0);
    if ratio > 0.70 {
        1
    } else if ratio > 0.40 {
        2
    } else {
        3
    }
}

fn toadstool_level_for_sporecaps(count: usize) -> u8 {
    if count >= 5 {
        3
    } else if count >= 3 {
        2
    } else if count >= 1 {
        1
    } else {
        0
    }
}

fn distance(x1: f32, z1: f32, x2: f32, z2: f32) -> f32 {
    let dx = x1 - x2;
    let dz = z1 - z2;
    (dx * dx + dz * dz).sqrt()
}

fn normalize(dx: f32, dz: f32) -> (f32, f32) {
    let len = (dx * dx + dz * dz).sqrt();
    if !len.is_finite() || len <= 1e-5 {
        (1.0, 0.0)
    } else {
        (dx / len, dz / len)
    }
}

fn move_towards(x: f32, z: f32, tx: f32, tz: f32, step: f32) -> (f32, f32) {
    let dx = tx - x;
    let dz = tz - z;
    let dist = (dx * dx + dz * dz).sqrt();
    if !dist.is_finite() || dist <= 1e-5 || dist <= step {
        (tx, tz)
    } else {
        let ratio = step / dist;
        (x + dx * ratio, z + dz * ratio)
    }
}

fn find_nearest_target(x: f32, z: f32, targets: &[BossTargetInput]) -> Option<&BossTargetInput> {
    targets
        .iter()
        .filter(|t| t.alive)
        .min_by(|a, b| {
            let da = distance(x, z, a.x, a.z);
            let db = distance(x, z, b.x, b.z);
            da.total_cmp(&db).then_with(|| a.player_id.cmp(&b.player_id))
        })
}

// ============================================================================
// Unit Tests & Oracle Parity Verification
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn player(id: u32, x: f32, z: f32, blocked: bool) -> BossTargetInput {
        BossTargetInput {
            player_id: id,
            x,
            z,
            alive: true,
            armor: ArmorKind::None,
            insulated_or_blocking: blocked,
        }
    }

    fn extract_json_object<'a>(src: &'a str, key: &str) -> Option<&'a str> {
        let needle = format!("\"{key}\"");
        let start = src.find(&needle)? + needle.len();
        let brace_open = src[start..].find('{')? + start;
        let mut depth = 0usize;
        for (idx, ch) in src[brace_open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(&src[brace_open..=brace_open + idx]);
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn extract_json_opt_f64(obj: &str, field: &str) -> Option<f64> {
        let needle = format!("\"{field}\":");
        let pos = obj.find(&needle)? + needle.len();
        let rest = obj[pos..].trim_start();
        if rest.starts_with("null") {
            return None;
        }
        let end = rest
            .find(|c: char| matches!(c, ',' | '}' | '\n' | '\r' | ' '))
            .unwrap_or(rest.len());
        rest[..end].parse::<f64>().ok()
    }

    #[test]
    fn oracle_parity_all_7_entries() {
        let path = std::path::Path::new(
            r"C:\Users\Administrator\.gemini\antigravity\scratch\opendst\.cache\dst_oracle\bosses_full.json",
        );
        // Always assert local constants match exact spec.
        assert_eq!(ExtendedBossKind::Dragonfly.max_health(), 27500.0);
        assert_eq!(ExtendedBossKind::MooseGoose.max_health(), 6000.0);
        assert_eq!(ExtendedBossKind::Antlion.max_health(), 6000.0);
        assert_eq!(ExtendedBossKind::BeeQueen.max_health(), 22500.0);
        assert_eq!(ExtendedBossKind::AncientGuardian.max_health(), 10000.0);
        assert_eq!(ExtendedBossKind::Klaus.max_health(), 10000.0);
        assert_eq!(ExtendedBossKind::Toadstool.max_health(), 52500.0);

        let Ok(raw) = std::fs::read_to_string(path) else {
            return;
        };
        let bosses_obj = extract_json_object(&raw, "bosses").expect("bosses object");
        for spec in oracle_specs() {
            let entry = extract_json_object(bosses_obj, spec.id)
                .unwrap_or_else(|| panic!("missing oracle boss {}", spec.id));
            assert_eq!(extract_json_opt_f64(entry, "health"), Some(spec.health), "health mismatch for {}", spec.id);
            assert_eq!(extract_json_opt_f64(entry, "damage"), spec.damage, "damage mismatch for {}", spec.id);
            assert_eq!(
                extract_json_opt_f64(entry, "attack_period"),
                Some(spec.attack_period),
                "attack_period mismatch for {}",
                spec.id
            );
            assert_eq!(
                extract_json_opt_f64(entry, "walk_speed"),
                spec.walk_speed,
                "walk_speed mismatch for {}",
                spec.id
            );
            assert_eq!(
                extract_json_opt_f64(entry, "run_speed"),
                spec.run_speed,
                "run_speed mismatch for {}",
                spec.id
            );
            assert_eq!(
                extract_json_opt_f64(entry, "attack_range"),
                spec.attack_range,
                "attack_range mismatch for {}",
                spec.id
            );
            assert_eq!(
                extract_json_opt_f64(entry, "aggro_dist"),
                spec.aggro_dist,
                "aggro_dist mismatch for {}",
                spec.id
            );
        }
    }

    #[test]
    fn dragonfly_stun_lavae_enrage_fire_immunity_and_loot() {
        let mut mgr = ExtendedBossManager::new(101);
        let id = mgr.spawn_boss(ExtendedBossKind::Dragonfly, 0.0, 0.0);
        let p = [player(1, 2.0, 0.0, false)];

        // Stun threshold: 1250 dmg in 5s drops dragon_scales and stuns for 10s
        let stun_out = mgr.damage_boss(id, 1300.0, false);
        assert!(stun_out.loot_drops.iter().any(|l| l.prefab == "dragon_scales"));
        assert!(stun_out.audio_events.contains(&BossAudioEvent::DragonflyStun));
        let BossSpecificState::Dragonfly(ref df) = mgr.bosses[&id].state else {
            panic!("expected dragonfly");
        };
        assert_eq!(df.phase, DragonflyPhase::Stunned);
        assert!((df.stun_duration_s - 10.0).abs() < 1e-4);

        // Advance out of stun and trigger lavae spawn
        for _ in 0..25 {
            mgr.step(0.5, &p);
        }
        let lavae_ids: Vec<u32> = mgr
            .living_minions_of(id)
            .into_iter()
            .filter(|m| m.kind == BossMinionKind::Lavae)
            .map(|m| m.id)
            .collect();
        assert_eq!(lavae_ids.len(), engine_defaults::LAVAE_COUNT_PER_WAVE);

        // Kill all lavae -> enrage + fire immunity + 3-hit fire ring pound
        let mut saw_enrage = false;
        for lid in lavae_ids {
            let out = mgr.damage_minion(lid, 1000.0);
            if out.audio_events.contains(&BossAudioEvent::DragonflyEnrage) {
                saw_enrage = true;
            }
        }
        assert!(saw_enrage);
        let hp_before_fire = mgr.bosses[&id].hp;
        mgr.damage_boss(id, 500.0, true);
        assert_eq!(mgr.bosses[&id].hp, hp_before_fire);

        let mut rings = 0;
        for _ in 0..20 {
            let out = mgr.step(0.2, &p);
            rings += out
                .audio_events
                .iter()
                .filter(|e| **e == BossAudioEvent::DragonflyFirePound)
                .count();
        }
        assert!(rings >= 2);

        let kill_out = mgr.damage_boss(id, 30000.0, false);
        assert!(kill_out.loot_drops.iter().any(|l| l.prefab == "dragon_scales"));
        assert!(kill_out.loot_drops.iter().any(|l| l.prefab == "redgem"));
        assert!(kill_out.loot_drops.iter().any(|l| l.prefab == "blueprint"));
        assert!(!mgr.bosses[&id].alive);
    }

    #[test]
    fn moose_goose_disarm_honk_five_mosslings_and_whirlwind() {
        let mut mgr = ExtendedBossManager::new(202);
        let id = mgr.spawn_boss(ExtendedBossKind::MooseGoose, 0.0, 0.0);
        let p = [player(1, 3.0, 0.0, false), player(2, 3.0, 0.0, true)];

        // Advance until honk fires
        let mut p1_disarmed = false;
        let mut p2_disarmed = false;
        for _ in 0..30 {
            let out = mgr.step(0.25, &p);
            if out.status_effects.get(&1).is_some_and(|s| s.disarmed) {
                p1_disarmed = true;
            }
            if out.status_effects.get(&2).is_some_and(|s| s.disarmed) {
                p2_disarmed = true;
            }
        }
        assert!(p1_disarmed);
        assert!(!p2_disarmed);

        // Hatch egg -> 5 Mosslings
        let mosslings = mgr.hatch_moose_egg_now(id);
        assert_eq!(mosslings.len(), 5);
        for mid in &mosslings {
            assert_eq!(mgr.minions[mid].max_hp, 525.0);
        }

        // Kill MooseGoose -> loot + enraged lightning whirlwinds
        let kill_out = mgr.damage_boss(id, 7000.0, false);
        assert!(kill_out.loot_drops.iter().any(|l| l.prefab == "goose_feather"));
        assert!(kill_out.loot_drops.iter().any(|l| l.prefab == "drumstick"));
        assert!(mosslings.iter().all(|mid| mgr.minions[mid].enraged));

        let mut saw_tornado = false;
        for _ in 0..20 {
            let out = mgr.step(0.2, &p);
            if out.audio_events.contains(&BossAudioEvent::MosslingTornado) {
                saw_tornado = true;
            }
        }
        assert!(saw_tornado);
        assert!(mgr
            .hazard_zones
            .iter()
            .any(|h| h.kind == HazardZoneKind::LightningWhirlwind));
    }

    #[test]
    fn antlion_tribute_freeze_sinkhole_walls_and_spikes() {
        let mut mgr = ExtendedBossManager::new(303);
        let id = mgr.spawn_boss(ExtendedBossKind::Antlion, 0.0, 0.0);
        mgr.damage_boss(id, 300.0, false);
        let hp_after_hit = mgr.bosses[&id].hp;
        let _ = mgr.give_antlion_tribute(id, AntlionTributeKind::Trinket { value_mult: 1.0 });
        assert_eq!(mgr.bosses[&id].hp, hp_after_hit + 200.0);

        // Force rage timeout -> sinkhole + cave-in
        if let Some(boss) = mgr.bosses.get_mut(&id) {
            if let BossSpecificState::Antlion(ref mut al) = boss.state {
                al.rage_timer_s = 0.2;
            }
        }
        let rage_out = mgr.step(0.5, &[]);
        assert!(rage_out.sinkhole_triggered);
        assert!(rage_out.cave_in_triggered);

        // Frozen thermal stone freezes & then aggros into walls + spikes
        let freeze_out = mgr
            .give_antlion_tribute(id, AntlionTributeKind::ThermalStoneFrozen)
            .unwrap();
        assert!(freeze_out.audio_events.contains(&BossAudioEvent::AntlionFrozen));
        let p = [player(1, 5.0, 0.0, false)];
        mgr.damage_boss(id, 50.0, false);
        let mut saw_slow = false;
        let mut saw_spike_trap = false;
        for _ in 0..20 {
            let out = mgr.step(0.25, &p);
            if out.status_effects.get(&1).is_some_and(|s| s.slow_ratio > 0.0) {
                saw_slow = true;
            }
            if mgr
                .hazard_zones
                .iter()
                .any(|h| h.kind == HazardZoneKind::SandSpikeTrap)
            {
                saw_spike_trap = true;
            }
        }
        assert!(saw_slow);
        assert!(mgr
            .hazard_zones
            .iter()
            .any(|h| h.kind == HazardZoneKind::SandCastleWall));
        assert!(saw_spike_trap);

        let kill_out = mgr.damage_boss(id, 10000.0, false);
        assert!(kill_out.loot_drops.iter().any(|l| l.prefab == "townportaltalisman"));
    }

    #[test]
    fn beequeen_four_phases_grumble_bees_honey_and_screech() {
        let mut mgr = ExtendedBossManager::new(404);
        let id = mgr.spawn_boss(ExtendedBossKind::BeeQueen, 0.0, 0.0);
        let p = [player(1, 6.0, 0.0, false)];

        // P1 spawn guards + honey trail
        for _ in 0..16 {
            mgr.step(0.2, &p);
        }
        let guards = mgr.living_minions_of(id);
        assert!((4..=8).contains(&guards.len()));
        assert_eq!(guards[0].max_hp, 180.0);
        assert!(mgr
            .hazard_zones
            .iter()
            .any(|h| h.kind == HazardZoneKind::HoneyTrail));

        // Transition P2 -> P3 -> P4
        mgr.damage_boss(id, 7000.0, false);
        let BossSpecificState::BeeQueen(ref bq) = mgr.bosses[&id].state else {
            panic!("expected bq");
        };
        assert_eq!(bq.phase, 2);

        mgr.damage_boss(id, 6000.0, false);
        let mut saw_screech = false;
        let mut saw_panic = false;
        for _ in 0..16 {
            let out = mgr.step(0.2, &p);
            if out.audio_events.contains(&BossAudioEvent::BeeQueenScreech) {
                saw_screech = true;
            }
            if out.status_effects.get(&1).is_some_and(|s| s.panic_s > 0.0) {
                saw_panic = true;
            }
        }
        assert!(saw_screech);
        assert!(saw_panic);
        assert!(mgr.living_minions_of(id).iter().all(|m| m.puffy));

        mgr.damage_boss(id, 5000.0, false);
        let BossSpecificState::BeeQueen(ref bq4) = mgr.bosses[&id].state else {
            panic!("expected bq");
        };
        assert_eq!(bq4.phase, 4);

        let kill_out = mgr.damage_boss(id, 10000.0, false);
        assert!(kill_out.loot_drops.iter().any(|l| l.prefab == "hivehat"));
        assert!(kill_out.loot_drops.iter().any(|l| l.prefab == "royal_jelly"));
        assert!(kill_out.loot_drops.iter().any(|l| l.prefab == "honeycomb"));
        assert!(kill_out.loot_drops.iter().any(|l| l.prefab == "stinger"));
    }

    #[test]
    fn ancient_guardian_charge_pillar_stun_phase2_tentacles_and_loot() {
        let mut mgr = ExtendedBossManager::new(505);
        let id = mgr.spawn_boss(ExtendedBossKind::AncientGuardian, 0.0, 0.0);
        mgr.add_pillar(18.0, 0.0, 1.5);
        let p = [player(1, 24.0, 0.0, false)];

        let mut stunned = false;
        for _ in 0..40 {
            let out = mgr.step(0.15, &p);
            if out.audio_events.contains(&BossAudioEvent::MinotaurPillarCrash) {
                stunned = true;
                break;
            }
        }
        assert!(stunned);
        let BossSpecificState::AncientGuardian(ref ag) = mgr.bosses[&id].state else {
            panic!("expected minotaur");
        };
        assert_eq!(ag.state, MinotaurPhase::Stunned);
        assert!((ag.stun_timer_s - 5.0).abs() < 1e-4);

        // Stun bonus damage window (1.5x)
        let hp_before = mgr.bosses[&id].hp;
        mgr.damage_boss(id, 1000.0, false);
        assert!((hp_before - mgr.bosses[&id].hp - 1500.0).abs() < 1e-3);

        // Phase 2 under 60% HP spawns shadow tentacles
        mgr.damage_boss(id, 4000.0, false);
        let mut saw_tentacle = false;
        for _ in 0..20 {
            let out = mgr.step(0.2, &p);
            if out.audio_events.contains(&BossAudioEvent::MinotaurShadowSummon) {
                saw_tentacle = true;
            }
        }
        assert!(saw_tentacle);
        assert!(mgr
            .hazard_zones
            .iter()
            .any(|h| h.kind == HazardZoneKind::ShadowTentacleField));

        let kill_out = mgr.damage_boss(id, 10000.0, false);
        assert!(kill_out.loot_drops.iter().any(|l| l.prefab == "minotaurhorn"));
        assert!(kill_out.loot_drops.iter().any(|l| l.prefab == "largechest"));
    }

    #[test]
    fn klaus_gem_deer_enrage_revival_chomp_and_loot() {
        let mut mgr = ExtendedBossManager::new(606);
        let id = mgr.spawn_boss(ExtendedBossKind::Klaus, 0.0, 0.0);
        let deer_ids: Vec<u32> = mgr.living_minions_of(id).iter().map(|m| m.id).collect();
        assert_eq!(deer_ids.len(), 2);

        let p = [player(1, 6.0, 0.0, false)];
        let mut saw_ice = false;
        let mut saw_fire = false;
        for _ in 0..25 {
            let out = mgr.step(0.25, &p);
            saw_ice |= out.audio_events.contains(&BossAudioEvent::KlausCastIce);
            saw_fire |= out.audio_events.contains(&BossAudioEvent::KlausCastFire);
        }
        assert!(saw_ice && saw_fire);

        // Kill one Gem Deer -> Klaus permanently enrages
        let enrage_out = mgr.damage_minion(deer_ids[0], 2000.0);
        assert!(enrage_out.audio_events.contains(&BossAudioEvent::KlausEnrage));

        // Phase 1 lethal hit -> revives with 5000 HP (Phase 2)
        let rez_out = mgr.damage_boss(id, 12000.0, false);
        assert!(rez_out.audio_events.contains(&BossAudioEvent::KlausUnchain));
        assert!(mgr.bosses[&id].alive);
        assert_eq!(mgr.bosses[&id].hp, 5000.0);

        // Phase 2 chomp lunge (keep player within 4.5..=9.0 chomp range)
        let chomp_p = [player(1, mgr.bosses[&id].x + 6.5, 0.0, false)];
        let mut saw_chomp = false;
        for _ in 0..40 {
            let out = mgr.step(0.25, &chomp_p);
            saw_chomp |= out.audio_events.contains(&BossAudioEvent::KlausChomp);
        }
        assert!(saw_chomp);

        // Phase 2 lethal hit -> dies and drops key, wax paper, krampus_sack (enraged stash)
        let kill_out = mgr.damage_boss(id, 6000.0, false);
        assert!(!mgr.bosses[&id].alive);
        assert!(kill_out.loot_drops.iter().any(|l| l.prefab == "klaussackkey"));
        assert!(kill_out.loot_drops.iter().any(|l| l.prefab == "waxpaper"));
        assert!(kill_out.loot_drops.iter().any(|l| l.prefab == "krampus_sack"));
    }

    #[test]
    fn toadstool_sporecaps_pound_sporecloud_dark_variant_and_nan_guard() {
        let mut mgr = ExtendedBossManager::new(777);
        let id = mgr.spawn_boss(ExtendedBossKind::Toadstool, 0.0, 0.0);
        assert_eq!(mgr.bosses[&id].hp, 52500.0);
        assert_eq!(mgr.bosses[&id].kind as u8, 6);

        // NaN / negative dt must be ignored safely.
        let digest_before = mgr.state_digest();
        let _ = mgr.step(f32::NAN, &[]);
        let _ = mgr.step(-1.0, &[]);
        assert_eq!(mgr.state_digest(), digest_before);

        // Far player outside aggro_dist (15.0) must not trigger roar, sporecaps, or hits.
        let far = [player(1, 30.0, 0.0, false)];
        let far_out = mgr.step(2.0, &far);
        assert!(far_out.audio_events.is_empty());
        assert!(mgr.minions.is_empty());

        // Close player triggers roar, Sporecap sprout, MushroomBomb, Pound, and SporeCloud.
        let close = [player(1, 6.0, 0.0, false)];
        let mut saw_roar = false;
        let mut saw_pound = false;
        let mut saw_cloud = false;
        for _ in 0..50 {
            let out = mgr.step(0.25, &close);
            saw_roar |= out.audio_events.contains(&BossAudioEvent::ToadstoolRoar);
            saw_pound |= out.audio_events.contains(&BossAudioEvent::ToadstoolPound);
            saw_cloud |= out
                .audio_events
                .contains(&BossAudioEvent::ToadstoolSporeCloud);
        }
        assert!(saw_roar && saw_pound && saw_cloud);
        assert!(mgr
            .hazard_zones
            .iter()
            .any(|h| h.kind == HazardZoneKind::SporeCloud && h.dps == 20.0));

        // 8 active Sporecaps => level 3 => 80% absorption on normal Toadstool.
        let hp_before = mgr.bosses[&id].hp;
        mgr.damage_boss(id, 1000.0, false);
        assert!((hp_before - mgr.bosses[&id].hp - 200.0).abs() < 1e-2);

        // Killing all Sporecaps drops absorption back to 0%.
        let cap_ids: Vec<u32> = mgr
            .minions
            .iter()
            .filter(|(_, m)| m.kind == BossMinionKind::Sporecap)
            .map(|(mid, _)| *mid)
            .collect();
        assert_eq!(cap_ids.len(), 8);
        for mid in cap_ids {
            mgr.damage_minion(mid, 20.0);
        }
        let hp_after_caps = mgr.bosses[&id].hp;
        mgr.damage_boss(id, 1000.0, false);
        assert!((hp_after_caps - mgr.bosses[&id].hp - 1000.0).abs() < 1e-2);

        // Lethal hit drops shroom_skin and mushroom caps.
        let kill_out = mgr.damage_boss(id, 60000.0, false);
        assert!(!mgr.bosses[&id].alive);
        assert!(kill_out.loot_drops.iter().any(|l| l.prefab == "shroom_skin" && l.count == 1));
        assert!(kill_out.loot_drops.iter().any(|l| l.prefab == "red_cap"));

        // Misery Toadstool (`toadstool_dark`) has 99,999 HP and drops 2 shroom_skin.
        let dark_id = mgr.spawn_toadstool_dark(10.0, 10.0);
        assert_eq!(mgr.bosses[&dark_id].hp, 99999.0);
        let dark_kill = mgr.damage_boss(dark_id, 120000.0, false);
        assert!(dark_kill.loot_drops.iter().any(|l| l.prefab == "shroom_skin" && l.count == 2));
    }

    #[test]
    fn deterministic_replay_digest_matches() {
        let run = || {
            let mut mgr = ExtendedBossManager::new(424242);
            for (i, kind) in ExtendedBossKind::ALL.iter().enumerate() {
                mgr.spawn_boss(*kind, (i as f32) * 20.0, 0.0);
            }
            mgr.add_pillar(88.0, 0.0, 1.5);
            let p = [player(1, 5.0, 2.0, false), player(2, 85.0, 0.0, false)];
            for _ in 0..40 {
                mgr.step(0.1, &p);
            }
            mgr.state_digest()
        };
        let d1 = run();
        let d2 = run();
        assert_eq!(d1, d2);
        assert_ne!(d1, 0);
    }

    #[test]
    fn r3_aggro_gates_reject_nan_clear_deaggro_and_preserve_moose_hatching() {
        let mut mgr = ExtendedBossManager::new(9001);
        let df_id = mgr.spawn_boss(ExtendedBossKind::Dragonfly, 0.0, 0.0);
        let mg_id = mgr.spawn_boss(ExtendedBossKind::MooseGoose, 100.0, 0.0);
        let bq_id = mgr.spawn_boss(ExtendedBossKind::BeeQueen, 200.0, 0.0);
        let kl_id = mgr.spawn_boss(ExtendedBossKind::Klaus, 300.0, 0.0);
        let td_id = mgr.spawn_boss(ExtendedBossKind::Toadstool, 400.0, 0.0);

        // NaN target coordinates must never trigger aggro on any boss.
        let nan_target = [player(9, f32::NAN, f32::NAN, false)];
        mgr.step(0.1, &nan_target);
        for id in [df_id, mg_id, bq_id, kl_id, td_id] {
            assert_eq!(mgr.bosses[&id].target_player_id, None);
        }

        // Dragonfly & Klaus acquire within aggro_dist and clear target_player_id once player leaves reset/deaggro leash.
        mgr.step(0.1, &[player(1, 5.0, 0.0, false), player(2, 305.0, 0.0, false)]);
        assert_eq!(mgr.bosses[&df_id].target_player_id, Some(1));
        assert_eq!(mgr.bosses[&kl_id].target_player_id, Some(2));
        mgr.step(0.1, &[player(1, 500.0, 500.0, false), player(2, 500.0, 500.0, false)]);
        assert_eq!(mgr.bosses[&df_id].target_player_id, None);
        assert_eq!(mgr.bosses[&kl_id].target_player_id, None);

        // MooseGoose egg must still hatch when timer expires even if player is far out of aggro range.
        mgr.damage_boss(mg_id, 1500.0, false);
        mgr.step(0.1, &[player(3, 105.0, 0.0, false)]);
        if let BossSpecificState::MooseGoose(ref mut mg) = mgr.bosses.get_mut(&mg_id).unwrap().state {
            assert!(mg.egg_laid);
            mg.egg_hatch_timer_s = 0.05;
        }
        mgr.step(0.2, &[player(3, 999.0, 999.0, false)]);
        if let BossSpecificState::MooseGoose(ref mg) = mgr.bosses[&mg_id].state {
            assert!(mg.egg_hatched, "Moose egg must hatch even out of aggro range");
        }
        assert_eq!(mgr.bosses[&mg_id].target_player_id, None);
    }
}
