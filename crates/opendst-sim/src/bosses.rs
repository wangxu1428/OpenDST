//! Pure-Rust deterministic Stage 4 (`v0.8`) Bosses, Hound Waves, Ghost Revival,
//! and Multi-Client Shared-Container CAS Arbitration Engine.
//!
//! Architecture guarantees:
//! - Pure Rust (zero scripting-VM dependencies, zero wall-clock timers, zero Klei assets).
//! - 100% deterministic across runs, OSes, and restarts (`BTreeMap` everywhere,
//!   explicit SplitMix64 PRNG state, SipHash-free dual FNV-1a `DigestHasher`).
//! - All 55 Stage 4 official Steam DST constants exported verbatim via
//!   `v08_tuning_entries()`, verified against `.cache/dst_oracle/tuning_evaluated.json`.

use crate::DigestHasher;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

/// Exact count of official Steam DST Stage 4 oracle constants verified in `V08_SPEC.md`.
pub const V08_ORACLE_CONSTANT_COUNT: usize = 55;

/// Official Steam DST Stage 4 tuning constants, verified verbatim against
/// `.cache/dst_oracle/tuning_evaluated.json` (`evaluated_values`).
pub mod tuning {
    // 1.1 Deerclops (9)
    pub const DEERCLOPS_HEALTH: f64 = 4000.0;
    pub const DEERCLOPS_DAMAGE: f64 = 150.0;
    pub const DEERCLOPS_DAMAGE_PLAYER_PERCENT: f64 = 0.5;
    pub const DEERCLOPS_ATTACK_PERIOD: f64 = 4.0;
    pub const DEERCLOPS_ATTACK_RANGE: f64 = 8.0;
    pub const DEERCLOPS_AOE_RANGE: f64 = 12.0;
    pub const DEERCLOPS_AOE_SCALE: f64 = 0.8;
    pub const DEERCLOPS_ATTACKS_PER_SEASON: f64 = 4.0;
    pub const DEERCLOPS_LOSE_TARGET_PERIOD: f64 = 60.0;

    // 1.2 Bearger (15)
    pub const BEARGER_HEALTH: f64 = 6000.0;
    pub const BEARGER_DAMAGE: f64 = 175.0;
    pub const BEARGER_ATTACK_PERIOD: f64 = 3.0;
    pub const BEARGER_ATTACK_RANGE: f64 = 5.0;
    pub const BEARGER_MELEE_RANGE: f64 = 6.0;
    pub const BEARGER_CALM_WALK_SPEED: f64 = 3.0;
    pub const BEARGER_ANGRY_WALK_SPEED: f64 = 6.0;
    pub const BEARGER_RUN_SPEED: f64 = 10.0;
    pub const BEARGER_NORMAL_GROUNDPOUND_COOLDOWN: f64 = 10.0;
    pub const BEARGER_YAWN_COOLDOWN: f64 = 14.0;
    pub const BEARGER_YAWN_RANGE: f64 = 25.0;
    pub const BEARGER_YAWN_SLEEPTIME: f64 = 10.0;
    pub const BEARGER_STOLEN_TARGETS_FOR_AGRO: f64 = 3.0;
    pub const BEARGER_DISGRUNTLE_TIME: f64 = 30.0;
    pub const BEARGER_MAX_CHASE_TIME: f64 = 9.5;

    // 1.3 Hound Waves (13)
    pub const HOUND_HEALTH: f64 = 150.0;
    pub const HOUND_DAMAGE: f64 = 20.0;
    pub const HOUND_ATTACK_PERIOD: f64 = 2.0;
    pub const HOUND_SPEED: f64 = 10.0;
    pub const HOUND_TARGET_DIST: f64 = 20.0;
    pub const FIREHOUND_HEALTH: f64 = 100.0;
    pub const FIREHOUND_DAMAGE: f64 = 30.0;
    pub const FIREHOUND_ATTACK_PERIOD: f64 = 2.0;
    pub const FIREHOUND_SPEED: f64 = 10.0;
    pub const ICEHOUND_HEALTH: f64 = 100.0;
    pub const ICEHOUND_DAMAGE: f64 = 30.0;
    pub const ICEHOUND_ATTACK_PERIOD: f64 = 2.0;
    pub const ICEHOUND_SPEED: f64 = 10.0;

    // 1.4 Revival, Ghost & Penalty (10)
    pub const REVIVE_HEALTH_PENALTY_AS_MULTIPLE_OF_EFFIGY: f64 = 1.0;
    pub const REVIVE_HEALTH_PENALTY: f64 = 0.25;
    pub const REVIVE_CORPSE_ACTION_TIME: f64 = 6.0;
    pub const REVIVE_OTHER_SANITY_BONUS: f64 = 80.0;
    pub const REVIVE_SHADOW_SANITY_PENALTY: f64 = -40.0;
    pub const EFFIGY_HEALTH_PENALTY: f64 = 40.0;
    pub const RESURRECT_HEALTH: f64 = 50.0;
    pub const HEART_HEALTH_PENALTY: f64 = 0.125;
    pub const MAXIMUM_HEALTH_PENALTY: f64 = 0.75;
    pub const MAXIMUM_SANITY_PENALTY: f64 = 0.9;

    // 1.5 Sanity Auras & Freeze Coupling (8)
    pub const SANITYAURA_HUGE: f64 = 6.666666666666667;
    pub const SANITYAURA_LARGE: f64 = 1.6666666666666667;
    pub const SANITYAURA_MED: f64 = 0.6666666666666666;
    pub const SANITY_AURA_SEACH_RANGE: f64 = 20.0;
    pub const SANITY_GHOST_PLAYER_DRAIN: f64 = -0.05555555555555555;
    pub const MAX_SANITY_GHOST_PLAYER_DRAIN_MULT: f64 = 3.0;
    pub const PLAYER_FREEZE_WEAR_OFF_TIME: f64 = 3.0;
    pub const FREEZING_KILL_TIME: f64 = 120.0;

    /// Returns all 55 verified Stage 4 official Steam DST constants.
    pub fn v08_tuning_entries() -> Vec<(&'static str, f64)> {
        super::v08_tuning_entries()
    }
}

/// OpenDST Stage 4 scheduler & combat parameters that live in DST Lua stategraphs
/// rather than `tuning_evaluated.json`. Kept strictly separate from oracle entries.
pub mod engine_defaults {
    pub const HOUND_SPAWN_RING_MIN: f32 = 18.0;
    pub const HOUND_SPAWN_RING_MAX: f32 = 24.0;
    pub const HOUND_BITE_RANGE: f32 = 2.5;
    pub const HOUND_SPAWN_STAGGER_S: f32 = 1.25;
    pub const HOUND_TIER1_WARNING_S: f32 = 60.0;
    pub const HOUND_TIER2_WARNING_S: f32 = 45.0;
    pub const HOUND_TIER3_WARNING_S: f32 = 30.0;
    pub const HOUND_WAVE_COOLDOWN_S: f32 = 120.0;
    pub const FIREHOUND_DEATH_BURST_RADIUS: f32 = 5.0;
    pub const FIREHOUND_DEATH_HEAT_DELTA: f32 = 18.0;
    pub const ICEHOUND_DEATH_BURST_RADIUS: f32 = 5.0;

    pub const DEERCLOPS_WALK_SPEED: f32 = 3.0;
    pub const DEERCLOPS_ENRAGED_SPEED: f32 = 4.2;
    pub const DEERCLOPS_WINDUP_PHASE1_S: f32 = 0.9;
    pub const DEERCLOPS_WINDUP_PHASE2_S: f32 = 0.65;
    pub const DEERCLOPS_STAGGER_DURATION_S: f32 = 1.2;
    pub const DEERCLOPS_STAGGER_BURST_THRESHOLD: f32 = 600.0;
    pub const DEERCLOPS_AGGRO_RANGE: f32 = 20.0;
    pub const DEERCLOPS_STRUCTURE_SMASH_RANGE: f32 = 5.5;
    pub const DEERCLOPS_FREEZE_THRESHOLD: f32 = 2.0;

    pub const BEARGER_GROUNDPOUND_WINDUP_S: f32 = 1.0;
    pub const BEARGER_GROUNDPOUND_RADIUS: f32 = 8.0;
    pub const BEARGER_FUR_SHED_INTERVAL_S: f32 = 45.0;
    pub const BEARGER_MULTISHED_CHANCE: f64 = 0.2;

    pub const REVIVE_INTERACT_RANGE: f32 = 3.0;
    pub const TELLTALE_HEART_SELF_HP_COST: f32 = 40.0;
    pub const DEFAULT_TREASURE_CHEST_SLOTS: usize = 9;
    pub const DEFAULT_WILSON_MAX_HEALTH: f32 = 150.0;
    pub const DEFAULT_WILSON_MAX_SANITY: f32 = 200.0;
}

/// Export all **55** official Steam DST Stage 4 constants verified against
/// `.cache/dst_oracle/tuning_evaluated.json`.
pub fn v08_oracle_tuning_entries() -> Vec<(&'static str, f64)> {
    v08_tuning_entries()
}

/// Export all **55** official Steam DST Stage 4 constants verified against
/// `.cache/dst_oracle/tuning_evaluated.json`.
pub fn v08_tuning_entries() -> Vec<(&'static str, f64)> {
    use tuning::*;
    vec![
        // 1.1 Deerclops (9)
        ("DEERCLOPS_HEALTH", DEERCLOPS_HEALTH),
        ("DEERCLOPS_DAMAGE", DEERCLOPS_DAMAGE),
        (
            "DEERCLOPS_DAMAGE_PLAYER_PERCENT",
            DEERCLOPS_DAMAGE_PLAYER_PERCENT,
        ),
        ("DEERCLOPS_ATTACK_PERIOD", DEERCLOPS_ATTACK_PERIOD),
        ("DEERCLOPS_ATTACK_RANGE", DEERCLOPS_ATTACK_RANGE),
        ("DEERCLOPS_AOE_RANGE", DEERCLOPS_AOE_RANGE),
        ("DEERCLOPS_AOE_SCALE", DEERCLOPS_AOE_SCALE),
        ("DEERCLOPS_ATTACKS_PER_SEASON", DEERCLOPS_ATTACKS_PER_SEASON),
        ("DEERCLOPS_LOSE_TARGET_PERIOD", DEERCLOPS_LOSE_TARGET_PERIOD),
        // 1.2 Bearger (15)
        ("BEARGER_HEALTH", BEARGER_HEALTH),
        ("BEARGER_DAMAGE", BEARGER_DAMAGE),
        ("BEARGER_ATTACK_PERIOD", BEARGER_ATTACK_PERIOD),
        ("BEARGER_ATTACK_RANGE", BEARGER_ATTACK_RANGE),
        ("BEARGER_MELEE_RANGE", BEARGER_MELEE_RANGE),
        ("BEARGER_CALM_WALK_SPEED", BEARGER_CALM_WALK_SPEED),
        ("BEARGER_ANGRY_WALK_SPEED", BEARGER_ANGRY_WALK_SPEED),
        ("BEARGER_RUN_SPEED", BEARGER_RUN_SPEED),
        (
            "BEARGER_NORMAL_GROUNDPOUND_COOLDOWN",
            BEARGER_NORMAL_GROUNDPOUND_COOLDOWN,
        ),
        ("BEARGER_YAWN_COOLDOWN", BEARGER_YAWN_COOLDOWN),
        ("BEARGER_YAWN_RANGE", BEARGER_YAWN_RANGE),
        ("BEARGER_YAWN_SLEEPTIME", BEARGER_YAWN_SLEEPTIME),
        (
            "BEARGER_STOLEN_TARGETS_FOR_AGRO",
            BEARGER_STOLEN_TARGETS_FOR_AGRO,
        ),
        ("BEARGER_DISGRUNTLE_TIME", BEARGER_DISGRUNTLE_TIME),
        ("BEARGER_MAX_CHASE_TIME", BEARGER_MAX_CHASE_TIME),
        // 1.3 Hound Waves (13)
        ("HOUND_HEALTH", HOUND_HEALTH),
        ("HOUND_DAMAGE", HOUND_DAMAGE),
        ("HOUND_ATTACK_PERIOD", HOUND_ATTACK_PERIOD),
        ("HOUND_SPEED", HOUND_SPEED),
        ("HOUND_TARGET_DIST", HOUND_TARGET_DIST),
        ("FIREHOUND_HEALTH", FIREHOUND_HEALTH),
        ("FIREHOUND_DAMAGE", FIREHOUND_DAMAGE),
        ("FIREHOUND_ATTACK_PERIOD", FIREHOUND_ATTACK_PERIOD),
        ("FIREHOUND_SPEED", FIREHOUND_SPEED),
        ("ICEHOUND_HEALTH", ICEHOUND_HEALTH),
        ("ICEHOUND_DAMAGE", ICEHOUND_DAMAGE),
        ("ICEHOUND_ATTACK_PERIOD", ICEHOUND_ATTACK_PERIOD),
        ("ICEHOUND_SPEED", ICEHOUND_SPEED),
        // 1.4 Revival, Ghost & Penalty (10)
        (
            "REVIVE_HEALTH_PENALTY_AS_MULTIPLE_OF_EFFIGY",
            REVIVE_HEALTH_PENALTY_AS_MULTIPLE_OF_EFFIGY,
        ),
        ("REVIVE_HEALTH_PENALTY", REVIVE_HEALTH_PENALTY),
        ("REVIVE_CORPSE_ACTION_TIME", REVIVE_CORPSE_ACTION_TIME),
        ("REVIVE_OTHER_SANITY_BONUS", REVIVE_OTHER_SANITY_BONUS),
        ("REVIVE_SHADOW_SANITY_PENALTY", REVIVE_SHADOW_SANITY_PENALTY),
        ("EFFIGY_HEALTH_PENALTY", EFFIGY_HEALTH_PENALTY),
        ("RESURRECT_HEALTH", RESURRECT_HEALTH),
        ("HEART_HEALTH_PENALTY", HEART_HEALTH_PENALTY),
        ("MAXIMUM_HEALTH_PENALTY", MAXIMUM_HEALTH_PENALTY),
        ("MAXIMUM_SANITY_PENALTY", MAXIMUM_SANITY_PENALTY),
        // 1.5 Sanity Auras & Freeze Coupling (8)
        ("SANITYAURA_HUGE", SANITYAURA_HUGE),
        ("SANITYAURA_LARGE", SANITYAURA_LARGE),
        ("SANITYAURA_MED", SANITYAURA_MED),
        ("SANITY_AURA_SEACH_RANGE", SANITY_AURA_SEACH_RANGE),
        ("SANITY_GHOST_PLAYER_DRAIN", SANITY_GHOST_PLAYER_DRAIN),
        (
            "MAX_SANITY_GHOST_PLAYER_DRAIN_MULT",
            MAX_SANITY_GHOST_PLAYER_DRAIN_MULT,
        ),
        ("PLAYER_FREEZE_WEAR_OFF_TIME", PLAYER_FREEZE_WEAR_OFF_TIME),
        ("FREEZING_KILL_TIME", FREEZING_KILL_TIME),
    ]
}

// ============================================================================
// Deterministic PRNG & Shared Stage 4 Domain Types
// ============================================================================

/// Self-contained deterministic SplitMix64 PRNG (zero OS entropy, fully serializable).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeterministicRng {
    pub state: u64,
}

impl DeterministicRng {
    pub const fn new(seed: u64) -> Self {
        let state = if seed == 0 {
            0x9e37_79b9_7f4a_7c15
        } else {
            seed
        };
        Self { state }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Returns a deterministic value in `[0.0, 1.0)`.
    pub fn next_f64(&mut self) -> f64 {
        let bits = self.next_u64() >> 11;
        (bits as f64) * (1.0 / ((1u64 << 53) as f64))
    }

    /// Returns a deterministic `f32` in `[min, max]`.
    pub fn range_f32(&mut self, min: f32, max: f32) -> f32 {
        min + (self.next_f64() as f32) * (max - min)
    }

    /// Returns a deterministic integer in `[min, max]` inclusive.
    pub fn range_u32_inclusive(&mut self, min: u32, max: u32) -> u32 {
        if min >= max {
            return min;
        }
        let span = u64::from(max - min) + 1;
        min + (self.next_u64() % span) as u32
    }
}

/// World season governing elemental hound variants and boss seasonality.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum SeasonKind {
    Autumn = 0,
    Winter = 1,
    Spring = 2,
    Summer = 3,
}

impl SeasonKind {
    pub const fn elemental_hound(self) -> HoundKind {
        match self {
            Self::Winter | Self::Spring => HoundKind::IceHound,
            Self::Summer | Self::Autumn => HoundKind::FireHound,
        }
    }
}

/// Armor absorption model matching OpenDST v0.6/v0.8 combat pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum ArmorKind {
    #[default]
    None = 0,
    ArmorGrass = 1,
    ArmorWood = 2,
}

impl ArmorKind {
    /// Fractional physical damage absorbed by this armor.
    pub const fn absorption_ratio(self) -> f32 {
        match self {
            Self::None => 0.0,
            Self::ArmorGrass => 0.60,
            Self::ArmorWood => 0.80,
        }
    }

    /// Splits raw physical damage into `(hp_damage, armor_absorbed)`.
    pub fn split_damage(self, raw_damage: f32) -> (f32, f32) {
        if !raw_damage.is_finite() || raw_damage <= 0.0 {
            return (0.0, 0.0);
        }
        let absorbed = raw_damage * self.absorption_ratio();
        ((raw_damage - absorbed).max(0.0), absorbed)
    }
}

/// Stage 4 raid, loot, revival, and shared-camp item kinds with official DST prefab names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u16)]
pub enum RaidItemKind {
    Spear = 1,
    ArmorGrass = 2,
    ArmorWood = 3,
    Meat = 4,
    MonsterMeat = 5,
    Houndstooth = 6,
    DeerclopsEyeball = 7,
    BeargerFur = 8,
    Reviver = 9,
    RedGem = 10,
    BlueGem = 11,
    SpiderGland = 12,
    CutGrass = 13,
    Log = 14,
    HealingSalve = 15,
}

impl RaidItemKind {
    pub const fn prefab_name(self) -> &'static str {
        match self {
            Self::Spear => "spear",
            Self::ArmorGrass => "armorgrass",
            Self::ArmorWood => "armorwood",
            Self::Meat => "meat",
            Self::MonsterMeat => "monstermeat",
            Self::Houndstooth => "houndstooth",
            Self::DeerclopsEyeball => "deerclops_eyeball",
            Self::BeargerFur => "bearger_fur",
            Self::Reviver => "reviver",
            Self::RedGem => "redgem",
            Self::BlueGem => "bluegem",
            Self::SpiderGland => "spidergland",
            Self::CutGrass => "cutgrass",
            Self::Log => "log",
            Self::HealingSalve => "healingsalve",
        }
    }

    pub const fn max_stack(self) -> u16 {
        match self {
            Self::Spear | Self::ArmorGrass | Self::ArmorWood | Self::DeerclopsEyeball | Self::Reviver => 1,
            Self::BeargerFur => 10,
            Self::Meat | Self::MonsterMeat | Self::Log => 20,
            Self::Houndstooth
            | Self::RedGem
            | Self::BlueGem
            | Self::SpiderGland
            | Self::CutGrass
            | Self::HealingSalve => 40,
        }
    }

    /// Default full durability/uses matching `crate::data` item definitions.
    pub const fn default_uses(self) -> u16 {
        match self {
            Self::Spear => 150,
            Self::ArmorGrass => 158,
            Self::ArmorWood => 315,
            _ => 0,
        }
    }

    /// Whether this raid item perishes over time and tracks `freshness_permille`.
    pub const fn is_perishable(self) -> bool {
        matches!(self, Self::Meat | Self::MonsterMeat)
    }

    /// Default freshness in permille (`1000` for perishable items, `0` otherwise).
    pub const fn default_freshness_permille(self) -> u16 {
        if self.is_perishable() { 1000 } else { 0 }
    }
}

/// Deterministic ground loot drop emitted by slain hounds, bosses, or Bearger shedding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LootDrop {
    pub item: RaidItemKind,
    pub count: u16,
    pub x: f32,
    pub z: f32,
}

/// Destructible camp structure targeted by Deerclops `StructureSmash` and Bearger `GroundPoundHit`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CampStructure {
    pub structure_id: u32,
    pub prefab: String,
    pub x: f32,
    pub z: f32,
    pub hp: f32,
    pub max_hp: f32,
    pub alive: bool,
    pub radius: f32,
}

impl CampStructure {
    pub fn new(structure_id: u32, prefab: impl Into<String>, x: f32, z: f32, max_hp: f32) -> Self {
        let sanitized_max = if max_hp.is_finite() {
            max_hp.max(1.0)
        } else {
            1.0
        };
        Self {
            structure_id,
            prefab: prefab.into(),
            x,
            z,
            hp: sanitized_max,
            max_hp: sanitized_max,
            alive: true,
            radius: 1.5,
        }
    }

    pub fn apply_damage(&mut self, amount: f32) -> bool {
        if !self.alive || !amount.is_finite() || amount <= 0.0 {
            return false;
        }
        self.hp = (self.hp - amount).max(0.0);
        if self.hp <= 0.0 {
            self.alive = false;
            return true;
        }
        false
    }
}

/// Lightweight snapshot of a player for boss/hound target queries.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetPlayerView {
    pub player_id: u32,
    pub x: f32,
    pub z: f32,
    pub alive: bool,
    pub armor: ArmorKind,
}

fn distance_sq(x1: f32, z1: f32, x2: f32, z2: f32) -> f32 {
    let dx = x1 - x2;
    let dz = z1 - z2;
    dx * dx + dz * dz
}

fn distance(x1: f32, z1: f32, x2: f32, z2: f32) -> f32 {
    distance_sq(x1, z1, x2, z2).sqrt()
}

fn move_towards(x: f32, z: f32, tx: f32, tz: f32, max_step: f32) -> (f32, f32, f32) {
    if !max_step.is_finite() || max_step < 0.0 {
        return (x, z, 0.0);
    }
    let dx = tx - x;
    let dz = tz - z;
    let dist = (dx * dx + dz * dz).sqrt();
    if !dist.is_finite() || dist <= 1e-5 {
        return (x, z, 0.0);
    }
    let facing = dz.atan2(dx);
    if dist <= max_step {
        (tx, tz, facing)
    } else {
        let ratio = max_step / dist;
        (x + dx * ratio, z + dz * ratio, facing)
    }
}

fn hash_f32_map(h: &mut DigestHasher, map: &BTreeMap<u32, f32>) {
    h.write_u32(map.len() as u32);
    for (&k, &v) in map {
        h.write_u32(k);
        h.write_f32(v);
    }
}

fn hash_f64_map(h: &mut DigestHasher, map: &BTreeMap<u32, f64>) {
    h.write_u32(map.len() as u32);
    for (&k, &v) in map {
        h.write_u32(k);
        h.write_f64(v);
    }
}

fn hash_u64_map(h: &mut DigestHasher, map: &BTreeMap<u32, u64>) {
    h.write_u32(map.len() as u32);
    for (&k, &v) in map {
        h.write_u32(k);
        h.write_u64(v);
    }
}

// ============================================================================
// 2. Deterministic Hound Wave Scheduler
// ============================================================================

/// Hound wave lifecycle state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum HoundWaveState {
    Idle = 0,
    Warning = 1,
    Spawning = 2,
    Active = 3,
    Cooldown = 4,
}

/// Hound variant with exact DST oracle combat stats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum HoundKind {
    Hound = 0,
    FireHound = 1,
    IceHound = 2,
}

impl HoundKind {
    pub const fn prefab_name(self) -> &'static str {
        match self {
            Self::Hound => "hound",
            Self::FireHound => "firehound",
            Self::IceHound => "icehound",
        }
    }

    pub const fn max_health(self) -> f32 {
        match self {
            Self::Hound => tuning::HOUND_HEALTH as f32,
            Self::FireHound => tuning::FIREHOUND_HEALTH as f32,
            Self::IceHound => tuning::ICEHOUND_HEALTH as f32,
        }
    }

    pub const fn damage(self) -> f32 {
        match self {
            Self::Hound => tuning::HOUND_DAMAGE as f32,
            Self::FireHound => tuning::FIREHOUND_DAMAGE as f32,
            Self::IceHound => tuning::ICEHOUND_DAMAGE as f32,
        }
    }

    pub const fn attack_period(self) -> f32 {
        match self {
            Self::Hound => tuning::HOUND_ATTACK_PERIOD as f32,
            Self::FireHound => tuning::FIREHOUND_ATTACK_PERIOD as f32,
            Self::IceHound => tuning::ICEHOUND_ATTACK_PERIOD as f32,
        }
    }

    pub const fn speed(self) -> f32 {
        match self {
            Self::Hound => tuning::HOUND_SPEED as f32,
            Self::FireHound => tuning::FIREHOUND_SPEED as f32,
            Self::IceHound => tuning::ICEHOUND_SPEED as f32,
        }
    }
}

/// Active hound entity tracked inside `HoundWaveScheduler`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HoundEntity {
    pub hound_id: u32,
    pub kind: HoundKind,
    pub x: f32,
    pub z: f32,
    pub hp: f32,
    pub max_hp: f32,
    pub target_player_id: Option<u32>,
    pub attack_cooldown_s: f32,
    pub alive: bool,
    pub damage_by_player: BTreeMap<u32, f32>,
}

/// Special on-death elemental burst emitted by FireHound or IceHound.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum HoundDeathEffect {
    None,
    HeatBurst {
        x: f32,
        z: f32,
        radius: f32,
        heat_delta: f32,
    },
    ChillBurst {
        x: f32,
        z: f32,
        radius: f32,
        freeze_wear_off_s: f32,
    },
}

/// Outcome returned when a hound is slain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HoundDeathOutcome {
    pub hound_id: u32,
    pub kind: HoundKind,
    pub drops: Vec<LootDrop>,
    pub death_effect: HoundDeathEffect,
    pub damage_by_player: BTreeMap<u32, f32>,
}

/// Deterministic event stream emitted while stepping `HoundWaveScheduler`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum HoundWaveEvent {
    WarningStarted {
        wave_index: u32,
        warning_s: f32,
        planned_count: usize,
        elemental_count: usize,
    },
    BarkTelegraph {
        wave_index: u32,
        bark_number: u32,
        remaining_s: f32,
    },
    HoundSpawned {
        hound_id: u32,
        kind: HoundKind,
        x: f32,
        z: f32,
        target_player_id: u32,
    },
    HoundAttack {
        hound_id: u32,
        kind: HoundKind,
        target_player_id: u32,
        raw_damage: f32,
    },
    WaveCleared {
        wave_index: u32,
    },
}

/// Deterministic day-scaled hound wave composition plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoundWavePlan {
    pub tier: u8,
    pub warning_s: u32,
    pub pack: Vec<HoundKind>,
}

/// Pure-Rust deterministic Hound Wave Scheduler (`Idle -> Warning -> Spawning -> Active -> Cooldown`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HoundWaveScheduler {
    pub state: HoundWaveState,
    pub wave_index: u32,
    pub state_timer_s: f32,
    pub bark_timer_s: f32,
    pub bark_count: u32,
    pub spawn_timer_s: f32,
    pub spawn_stagger_s: f32,
    pub next_hound_id: u32,
    pub pending_spawns: Vec<HoundKind>,
    pub active_hounds: Vec<HoundEntity>,
    pub total_waves_cleared: u32,
    pub total_hounds_killed: u32,
    pub rng: DeterministicRng,
}

impl HoundWaveScheduler {
    pub fn new(seed: u64, initial_idle_s: f32) -> Self {
        let sanitized_idle = if initial_idle_s.is_finite() {
            initial_idle_s.max(0.0)
        } else {
            0.0
        };
        Self {
            state: HoundWaveState::Idle,
            wave_index: 0,
            state_timer_s: sanitized_idle,
            bark_timer_s: 0.0,
            bark_count: 0,
            spawn_timer_s: 0.0,
            spawn_stagger_s: engine_defaults::HOUND_SPAWN_STAGGER_S,
            next_hound_id: 10_000,
            pending_spawns: Vec::new(),
            active_hounds: Vec::new(),
            total_waves_cleared: 0,
            total_hounds_killed: 0,
            rng: DeterministicRng::new(seed ^ 0x484f_554e_4457_4156),
        }
    }

    /// Computes a deterministic day-scaled pack composition matching `V08_SPEC.md` §2:
    /// - Days 1–10: 2–3 standard hounds, `warning_s = 60`.
    /// - Days 11–25: 3–5 hounds with 1 seasonal elemental hound, `warning_s = 45`.
    /// - Days 26+: 5–8 hounds with `2+` seasonal elemental hounds scaled by `min(n_players, 4)`, `warning_s = 30`.
    pub fn plan_wave(
        &mut self,
        day: u32,
        season: SeasonKind,
        living_player_count: usize,
    ) -> HoundWavePlan {
        let clamped_players = living_player_count.clamp(1, 4);
        let elemental_kind = season.elemental_hound();

        let (tier, warning_s, total_count, elemental_count) = if day <= 10 {
            let count = self.rng.range_u32_inclusive(2, 3) as usize;
            (1u8, engine_defaults::HOUND_TIER1_WARNING_S as u32, count, 0usize)
        } else if day <= 25 {
            let count = self.rng.range_u32_inclusive(3, 5) as usize;
            (2u8, engine_defaults::HOUND_TIER2_WARNING_S as u32, count, 1usize)
        } else {
            let base_min = (5 + clamped_players.saturating_sub(1).min(2)) as u32;
            let count = self.rng.range_u32_inclusive(base_min.min(8), 8) as usize;
            let elem = (2 + clamped_players.saturating_sub(1)).min(4).min(count);
            (3u8, engine_defaults::HOUND_TIER3_WARNING_S as u32, count, elem)
        };

        let mut pack = Vec::with_capacity(total_count);
        for _ in 0..(total_count - elemental_count) {
            pack.push(HoundKind::Hound);
        }
        for _ in 0..elemental_count {
            pack.push(elemental_kind);
        }
        HoundWavePlan {
            tier,
            warning_s,
            pack,
        }
    }

    /// Immediately transitions from `Idle` (or `Cooldown`) into `Warning` for the next wave.
    pub fn trigger_warning_now(
        &mut self,
        day: u32,
        season: SeasonKind,
        living_player_count: usize,
        time_scale: f32,
    ) -> HoundWaveEvent {
        let plan = self.plan_wave(day, season, living_player_count);
        let scale = if time_scale.is_finite() {
            time_scale.max(0.01)
        } else {
            1.0
        };
        let warning_s = (plan.warning_s as f32) / scale;
        let elemental_count = plan
            .pack
            .iter()
            .filter(|k| **k != HoundKind::Hound)
            .count();
        let planned_count = plan.pack.len();

        self.wave_index += 1;
        self.state = HoundWaveState::Warning;
        self.state_timer_s = warning_s;
        self.bark_count = 0;
        self.bark_timer_s = Self::next_bark_interval(warning_s);
        self.spawn_timer_s = 0.0;
        self.pending_spawns = plan.pack;

        HoundWaveEvent::WarningStarted {
            wave_index: self.wave_index,
            warning_s,
            planned_count,
            elemental_count,
        }
    }

    fn next_bark_interval(remaining_s: f32) -> f32 {
        if remaining_s > 30.0 {
            15.0
        } else if remaining_s > 12.0 {
            8.0
        } else {
            4.0
        }
    }

    /// Advances the deterministic wave scheduler and all active hound AI by `dt` seconds.
    pub fn step(
        &mut self,
        dt: f32,
        day: u32,
        season: SeasonKind,
        time_scale: f32,
        players: &[TargetPlayerView],
        blocked_circles: &[(f32, f32, f32)],
    ) -> Vec<HoundWaveEvent> {
        let mut events = Vec::new();
        if !dt.is_finite() || dt < 0.0 {
            return events;
        }
        let living_players: Vec<TargetPlayerView> =
            players.iter().copied().filter(|p| p.alive).collect();

        match self.state {
            HoundWaveState::Idle => {
                if !living_players.is_empty() {
                    self.state_timer_s = (self.state_timer_s - dt).max(0.0);
                    if self.state_timer_s <= 0.0 {
                        let ev = self.trigger_warning_now(
                            day,
                            season,
                            living_players.len(),
                            time_scale,
                        );
                        events.push(ev);
                    }
                }
            }
            HoundWaveState::Warning => {
                self.state_timer_s = (self.state_timer_s - dt).max(0.0);
                self.bark_timer_s -= dt;
                if self.bark_timer_s <= 0.0 && self.state_timer_s > 0.0 {
                    self.bark_count += 1;
                    events.push(HoundWaveEvent::BarkTelegraph {
                        wave_index: self.wave_index,
                        bark_number: self.bark_count,
                        remaining_s: self.state_timer_s,
                    });
                    self.bark_timer_s = Self::next_bark_interval(self.state_timer_s);
                }
                if self.state_timer_s <= 0.0 {
                    // Emit final urgent telegraph bark before hounds emerge.
                    self.bark_count += 1;
                    events.push(HoundWaveEvent::BarkTelegraph {
                        wave_index: self.wave_index,
                        bark_number: self.bark_count,
                        remaining_s: 0.0,
                    });
                    self.state = HoundWaveState::Spawning;
                    self.spawn_timer_s = 0.0;
                }
            }
            HoundWaveState::Spawning => {
                self.spawn_timer_s -= dt;
                if self.spawn_timer_s <= 0.0 && !self.pending_spawns.is_empty() {
                    if let Some(target) = self.pick_living_target(&living_players) {
                        let kind = self.pending_spawns.remove(0);
                        let (sx, sz) = self.sample_ring_spawn(target.x, target.z, blocked_circles);
                        let hound_id = self.next_hound_id;
                        self.next_hound_id += 1;
                        let max_hp = kind.max_health();
                        self.active_hounds.push(HoundEntity {
                            hound_id,
                            kind,
                            x: sx,
                            z: sz,
                            hp: max_hp,
                            max_hp,
                            target_player_id: Some(target.player_id),
                            attack_cooldown_s: 0.0,
                            alive: true,
                            damage_by_player: BTreeMap::new(),
                        });
                        events.push(HoundWaveEvent::HoundSpawned {
                            hound_id,
                            kind,
                            x: sx,
                            z: sz,
                            target_player_id: target.player_id,
                        });
                        self.spawn_timer_s = self.spawn_stagger_s;
                    }
                }
                if self.pending_spawns.is_empty() {
                    self.state = HoundWaveState::Active;
                }
            }
            HoundWaveState::Active => {
                if self.active_hounds.iter().all(|h| !h.alive) {
                    self.active_hounds.clear();
                    self.total_waves_cleared += 1;
                    self.state = HoundWaveState::Cooldown;
                    let scale = if time_scale.is_finite() {
                        time_scale.max(0.01)
                    } else {
                        1.0
                    };
                    self.state_timer_s = engine_defaults::HOUND_WAVE_COOLDOWN_S / scale;
                    events.push(HoundWaveEvent::WaveCleared {
                        wave_index: self.wave_index,
                    });
                }
            }
            HoundWaveState::Cooldown => {
                self.state_timer_s = (self.state_timer_s - dt).max(0.0);
                if self.state_timer_s <= 0.0 {
                    self.state = HoundWaveState::Idle;
                    self.state_timer_s = 0.0;
                }
            }
        }

        // Step active hound chasing & biting during both Spawning and Active phases.
        if !self.active_hounds.is_empty() && !living_players.is_empty() {
            let target_dist = tuning::HOUND_TARGET_DIST as f32;
            for hound in &mut self.active_hounds {
                if !hound.alive {
                    continue;
                }
                hound.attack_cooldown_s = (hound.attack_cooldown_s - dt).max(0.0);

                // Select existing living target or nearest living player within HOUND_TARGET_DIST (fallback: nearest living).
                let chosen = hound
                    .target_player_id
                    .and_then(|id| living_players.iter().copied().find(|p| p.player_id == id))
                    .or_else(|| {
                        living_players
                            .iter()
                            .copied()
                            .filter(|p| distance(hound.x, hound.z, p.x, p.z) <= target_dist)
                            .min_by(|a, b| {
                                distance_sq(hound.x, hound.z, a.x, a.z)
                                    .total_cmp(&distance_sq(hound.x, hound.z, b.x, b.z))
                                    .then_with(|| a.player_id.cmp(&b.player_id))
                            })
                    })
                    .or_else(|| {
                        living_players.iter().copied().min_by(|a, b| {
                            distance_sq(hound.x, hound.z, a.x, a.z)
                                .total_cmp(&distance_sq(hound.x, hound.z, b.x, b.z))
                                .then_with(|| a.player_id.cmp(&b.player_id))
                        })
                    });

                if let Some(target) = chosen {
                    hound.target_player_id = Some(target.player_id);
                    let dist = distance(hound.x, hound.z, target.x, target.z);
                    if dist > engine_defaults::HOUND_BITE_RANGE {
                        let (nx, nz, _) = move_towards(
                            hound.x,
                            hound.z,
                            target.x,
                            target.z,
                            hound.kind.speed() * dt,
                        );
                        hound.x = nx;
                        hound.z = nz;
                    } else if hound.attack_cooldown_s <= 0.0 {
                        hound.attack_cooldown_s = hound.kind.attack_period();
                        events.push(HoundWaveEvent::HoundAttack {
                            hound_id: hound.hound_id,
                            kind: hound.kind,
                            target_player_id: target.player_id,
                            raw_damage: hound.kind.damage(),
                        });
                    }
                }
            }
        }

        events
    }

    /// Applies player damage to a hound; returns `Some(HoundDeathOutcome)` exactly once on kill.
    pub fn apply_damage_to_hound(
        &mut self,
        hound_id: u32,
        attacker_player_id: u32,
        damage: f32,
    ) -> Option<HoundDeathOutcome> {
        if !damage.is_finite() || damage <= 0.0 {
            return None;
        }
        let hound = self
            .active_hounds
            .iter_mut()
            .find(|h| h.hound_id == hound_id && h.alive)?;
        let applied = damage.min(hound.hp);
        hound.hp = (hound.hp - applied).max(0.0);
        *hound.damage_by_player.entry(attacker_player_id).or_insert(0.0) += applied;
        hound.target_player_id = Some(attacker_player_id);

        if hound.hp > 0.0 {
            return None;
        }

        hound.alive = false;
        self.total_hounds_killed += 1;

        let (secondary_item, death_effect) = match hound.kind {
            HoundKind::Hound => (RaidItemKind::Houndstooth, HoundDeathEffect::None),
            HoundKind::FireHound => (
                RaidItemKind::RedGem,
                HoundDeathEffect::HeatBurst {
                    x: hound.x,
                    z: hound.z,
                    radius: engine_defaults::FIREHOUND_DEATH_BURST_RADIUS,
                    heat_delta: engine_defaults::FIREHOUND_DEATH_HEAT_DELTA,
                },
            ),
            HoundKind::IceHound => (
                RaidItemKind::BlueGem,
                HoundDeathEffect::ChillBurst {
                    x: hound.x,
                    z: hound.z,
                    radius: engine_defaults::ICEHOUND_DEATH_BURST_RADIUS,
                    freeze_wear_off_s: tuning::PLAYER_FREEZE_WEAR_OFF_TIME as f32,
                },
            ),
        };

        let drops = vec![
            LootDrop {
                item: RaidItemKind::MonsterMeat,
                count: 1,
                x: hound.x,
                z: hound.z,
            },
            LootDrop {
                item: secondary_item,
                count: 1,
                x: hound.x + 0.4,
                z: hound.z,
            },
        ];

        Some(HoundDeathOutcome {
            hound_id: hound.hound_id,
            kind: hound.kind,
            drops,
            death_effect,
            damage_by_player: hound.damage_by_player.clone(),
        })
    }

    pub fn alive_hound_count(&self) -> usize {
        self.active_hounds.iter().filter(|h| h.alive).count()
    }

    fn pick_living_target(&mut self, living: &[TargetPlayerView]) -> Option<TargetPlayerView> {
        if living.is_empty() {
            return None;
        }
        let idx = (self.rng.next_u64() as usize) % living.len();
        Some(living[idx])
    }

    fn sample_ring_spawn(
        &mut self,
        cx: f32,
        cz: f32,
        blocked_circles: &[(f32, f32, f32)],
    ) -> (f32, f32) {
        let base_angle = (self.rng.next_f64() as f32) * std::f32::consts::TAU;
        let radius = self.rng.range_f32(
            engine_defaults::HOUND_SPAWN_RING_MIN,
            engine_defaults::HOUND_SPAWN_RING_MAX,
        );
        for attempt in 0..16 {
            let angle = base_angle + (attempt as f32) * (std::f32::consts::TAU / 16.0);
            let sx = cx + angle.cos() * radius;
            let sz = cz + angle.sin() * radius;
            let blocked = blocked_circles
                .iter()
                .any(|&(bx, bz, br)| distance(sx, sz, bx, bz) <= br + 1.0);
            if !blocked {
                return (sx, sz);
            }
        }
        (cx + base_angle.cos() * radius, cz + base_angle.sin() * radius)
    }

    pub fn write_to_hasher(&self, h: &mut DigestHasher) {
        h.write_u8(self.state as u8);
        h.write_u32(self.wave_index);
        h.write_f32(self.state_timer_s);
        h.write_f32(self.bark_timer_s);
        h.write_u32(self.bark_count);
        h.write_f32(self.spawn_timer_s);
        h.write_f32(self.spawn_stagger_s);
        h.write_u32(self.next_hound_id);
        h.write_u32(self.pending_spawns.len() as u32);
        for &kind in &self.pending_spawns {
            h.write_u8(kind as u8);
        }
        h.write_u32(self.active_hounds.len() as u32);
        for hound in &self.active_hounds {
            h.write_u32(hound.hound_id);
            h.write_u8(hound.kind as u8);
            h.write_f32(hound.x);
            h.write_f32(hound.z);
            h.write_f32(hound.hp);
            h.write_f32(hound.max_hp);
            h.write_u32(hound.target_player_id.unwrap_or(u32::MAX));
            h.write_f32(hound.attack_cooldown_s);
            h.write_u8(u8::from(hound.alive));
            hash_f32_map(h, &hound.damage_by_player);
        }
        h.write_u32(self.total_waves_cleared);
        h.write_u32(self.total_hounds_killed);
        h.write_u64(self.rng.state);
    }
}

// ============================================================================
// 3. Seasonal Giant Boss Multi-Phase StateGraphs (Deerclops & Bearger)
// ============================================================================

/// Computes distance-clamped boss sanity aura (`-SANITYAURA_HUGE` at source, zero beyond `SANITY_AURA_SEACH_RANGE`).
pub fn giant_boss_sanity_aura_at(boss_x: f32, boss_z: f32, player_x: f32, player_z: f32, active: bool) -> f64 {
    if !active {
        return 0.0;
    }
    let dist = distance(boss_x, boss_z, player_x, player_z) as f64;
    if !dist.is_finite() || dist > tuning::SANITY_AURA_SEACH_RANGE {
        return 0.0;
    }
    let falloff = (1.0 - (dist / tuning::SANITY_AURA_SEACH_RANGE) * 0.75).clamp(0.25, 1.0);
    -tuning::SANITYAURA_HUGE * falloff
}

/// Deterministic Deerclops StateGraph states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum DeerclopsState {
    Patrol = 0,
    AggroChase = 1,
    IceSwipeWindup = 2,
    IceSwipeHit = 3,
    StructureSmash = 4,
    Stagger = 5,
    Dead = 6,
}

/// Deerclops health-threshold combat phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum DeerclopsPhase {
    Phase1Normal = 0,
    Phase2Enraged = 1,
    Dead = 2,
}

/// Events emitted while stepping `DeerclopsStateGraph`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DeerclopsEvent {
    EnteredEnragedPhase,
    Staggered,
    IceSwipeHitPlayer {
        player_id: u32,
        raw_damage: f32,
        hp_damage: f32,
        armor_absorbed: f32,
        outer_aoe: bool,
        chill_added: f32,
        frozen: bool,
    },
    StructureHit {
        structure_id: u32,
        damage: f32,
        destroyed: bool,
    },
    Slain {
        killed_by_player_id: Option<u32>,
        drops: Vec<LootDrop>,
        damage_by_player: BTreeMap<u32, f64>,
    },
}

/// Multi-phase deterministic StateGraph for Deerclops (`deerclops`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeerclopsStateGraph {
    pub entity_id: u32,
    pub x: f32,
    pub z: f32,
    pub facing_rad: f32,
    pub patrol_origin_x: f32,
    pub patrol_origin_z: f32,
    pub patrol_angle_rad: f32,
    pub hp: f32,
    pub max_hp: f32,
    pub state: DeerclopsState,
    pub phase: DeerclopsPhase,
    pub target_player_id: Option<u32>,
    pub attack_cooldown_s: f32,
    pub state_timer_s: f32,
    pub lose_target_timer_s: f32,
    pub burst_damage_accum: f32,
    pub attacks_budget_remaining: u32,
    pub loot_dropped: bool,
    pub killed_by_player_id: Option<u32>,
    pub damage_by_player: BTreeMap<u32, f64>,
    pub last_hit_tick_by_player: BTreeMap<u32, u64>,
    pub chill_stacks_by_player: BTreeMap<u32, f32>,
}

impl DeerclopsStateGraph {
    pub fn new(entity_id: u32, x: f32, z: f32) -> Self {
        let max_hp = tuning::DEERCLOPS_HEALTH as f32;
        Self {
            entity_id,
            x,
            z,
            facing_rad: 0.0,
            patrol_origin_x: x,
            patrol_origin_z: z,
            patrol_angle_rad: 0.0,
            hp: max_hp,
            max_hp,
            state: DeerclopsState::Patrol,
            phase: DeerclopsPhase::Phase1Normal,
            target_player_id: None,
            attack_cooldown_s: 0.0,
            state_timer_s: 0.0,
            lose_target_timer_s: 0.0,
            burst_damage_accum: 0.0,
            attacks_budget_remaining: tuning::DEERCLOPS_ATTACKS_PER_SEASON as u32,
            loot_dropped: false,
            killed_by_player_id: None,
            damage_by_player: BTreeMap::new(),
            last_hit_tick_by_player: BTreeMap::new(),
            chill_stacks_by_player: BTreeMap::new(),
        }
    }

    pub fn hp_ratio(&self) -> f32 {
        if self.max_hp <= 0.0 {
            0.0
        } else {
            (self.hp / self.max_hp).clamp(0.0, 1.0)
        }
    }

    /// Official DST Deerclops damage against players (`150.0 * 0.5 = 75.0`).
    pub const fn player_damage() -> f32 {
        (tuning::DEERCLOPS_DAMAGE * tuning::DEERCLOPS_DAMAGE_PLAYER_PERCENT) as f32
    }

    /// Official DST Deerclops damage against structures (`150.0`).
    pub const fn structure_damage() -> f32 {
        tuning::DEERCLOPS_DAMAGE as f32
    }

    /// Effective swing period: `4.0s` in Phase 1, `3.0s` (`0.75 * 4.0`) in Phase 2 Enraged.
    pub fn effective_attack_period(&self) -> f32 {
        let base = tuning::DEERCLOPS_ATTACK_PERIOD as f32;
        match self.phase {
            DeerclopsPhase::Phase2Enraged => base * 0.75,
            _ => base,
        }
    }

    pub fn sanity_aura_at(&self, px: f32, pz: f32) -> f64 {
        giant_boss_sanity_aura_at(self.x, self.z, px, pz, self.state != DeerclopsState::Dead)
    }

    /// Verifies that at least `min_players` distinct players contributed positive damage to a slain Deerclops.
    pub fn coop_kill_verified(&self, min_players: usize) -> bool {
        self.state == DeerclopsState::Dead
            && self.damage_by_player.values().filter(|&&d| d > 0.0).count() >= min_players
            && self.damage_by_player.values().sum::<f64>() + 1e-3 >= f64::from(self.max_hp)
    }

    /// Applies player damage, updates per-player threat/contribution, checks Phase 2 / Stagger / Death.
    pub fn apply_damage(
        &mut self,
        attacker_player_id: u32,
        damage: f32,
        tick: u64,
    ) -> Vec<DeerclopsEvent> {
        let mut events = Vec::new();
        if self.state == DeerclopsState::Dead || !damage.is_finite() || damage <= 0.0 {
            return events;
        }

        let applied = damage.min(self.hp);
        self.hp = (self.hp - applied).max(0.0);
        *self
            .damage_by_player
            .entry(attacker_player_id)
            .or_insert(0.0) += f64::from(applied);
        self.last_hit_tick_by_player
            .insert(attacker_player_id, tick);
        if self.target_player_id == Some(attacker_player_id) {
            self.lose_target_timer_s = 0.0;
        }
        self.burst_damage_accum += applied;

        if self.hp <= 0.0 {
            self.hp = 0.0;
            self.state = DeerclopsState::Dead;
            self.phase = DeerclopsPhase::Dead;
            self.target_player_id = None;
            self.killed_by_player_id = Some(attacker_player_id);
            let drops = if !self.loot_dropped {
                self.loot_dropped = true;
                vec![
                    LootDrop {
                        item: RaidItemKind::DeerclopsEyeball,
                        count: 1,
                        x: self.x,
                        z: self.z,
                    },
                    LootDrop {
                        item: RaidItemKind::Meat,
                        count: 8,
                        x: self.x + 0.5,
                        z: self.z,
                    },
                ]
            } else {
                Vec::new()
            };
            events.push(DeerclopsEvent::Slain {
                killed_by_player_id: self.killed_by_player_id,
                drops,
                damage_by_player: self.damage_by_player.clone(),
            });
            return events;
        }

        // Check Phase 2 Enraged transition at <= 50% HP.
        if self.phase == DeerclopsPhase::Phase1Normal && self.hp_ratio() <= 0.5 {
            self.phase = DeerclopsPhase::Phase2Enraged;
            self.state = DeerclopsState::Stagger;
            self.state_timer_s = engine_defaults::DEERCLOPS_STAGGER_DURATION_S;
            self.burst_damage_accum = 0.0;
            events.push(DeerclopsEvent::EnteredEnragedPhase);
            events.push(DeerclopsEvent::Staggered);
        } else if self.burst_damage_accum >= engine_defaults::DEERCLOPS_STAGGER_BURST_THRESHOLD
            && !matches!(
                self.state,
                DeerclopsState::Stagger | DeerclopsState::IceSwipeHit
            )
        {
            self.burst_damage_accum = 0.0;
            self.state = DeerclopsState::Stagger;
            self.state_timer_s = engine_defaults::DEERCLOPS_STAGGER_DURATION_S;
            events.push(DeerclopsEvent::Staggered);
        } else if self.state == DeerclopsState::Patrol {
            self.state = DeerclopsState::AggroChase;
            self.target_player_id = Some(attacker_player_id);
            self.lose_target_timer_s = 0.0;
        }

        events
    }

    fn select_living_target(
        &self,
        living: &[TargetPlayerView],
        max_range: Option<f32>,
    ) -> Option<TargetPlayerView> {
        if living.is_empty() {
            return None;
        }
        let retain_range = tuning::DEERCLOPS_AOE_RANGE as f32 * 2.0;
        let threat_range = max_range.unwrap_or(retain_range);
        // 1. Prefer highest-damage living contributor within active engagement range
        //    (preventing out-of-range kiting players from overriding in-range attackers).
        let in_range_threat = living
            .iter()
            .copied()
            .filter(|p| distance(self.x, self.z, p.x, p.z) <= threat_range)
            .filter_map(|p| {
                let dmg = self.damage_by_player.get(&p.player_id).copied().unwrap_or(0.0);
                (dmg > 0.0).then_some((p, dmg))
            })
            .max_by(|(pa, da), (pb, db)| {
                da.total_cmp(db).then_with(|| pb.player_id.cmp(&pa.player_id))
            })
            .map(|(p, _)| p);

        if in_range_threat.is_some() {
            return in_range_threat;
        }

        // 2. Next prefer nearest living player inside aggro radius (or explicit max_range).
        let fallback_range = max_range.unwrap_or(engine_defaults::DEERCLOPS_AGGRO_RANGE);
        let nearby = living
            .iter()
            .copied()
            .filter(|p| distance(self.x, self.z, p.x, p.z) <= fallback_range)
            .min_by(|a, b| {
                distance_sq(self.x, self.z, a.x, a.z)
                    .total_cmp(&distance_sq(self.x, self.z, b.x, b.z))
                    .then_with(|| a.player_id.cmp(&b.player_id))
            });

        if nearby.is_some() || max_range.is_some() {
            return nearby;
        }

        // 3. When already pursuing (max_range == None) and nobody is nearby, keep tracking
        //    the highest-threat out-of-range living contributor so lose_target_timer_s can expire cleanly.
        living
            .iter()
            .copied()
            .filter_map(|p| {
                let dmg = self.damage_by_player.get(&p.player_id).copied().unwrap_or(0.0);
                (dmg > 0.0).then_some((p, dmg))
            })
            .max_by(|(pa, da), (pb, db)| {
                da.total_cmp(db).then_with(|| pb.player_id.cmp(&pa.player_id))
            })
            .map(|(p, _)| p)
    }

    /// Advances Deerclops StateGraph deterministically by `dt` seconds.
    pub fn step(
        &mut self,
        dt: f32,
        players: &[TargetPlayerView],
        structures: &mut BTreeMap<u32, CampStructure>,
    ) -> Vec<DeerclopsEvent> {
        let mut events = Vec::new();
        if self.state == DeerclopsState::Dead || !dt.is_finite() || dt < 0.0 {
            return events;
        }

        self.attack_cooldown_s = (self.attack_cooldown_s - dt).max(0.0);
        // Passive decay of burst damage tracker so stagger triggers on sustained bursts.
        self.burst_damage_accum = (self.burst_damage_accum - 40.0 * dt).max(0.0);

        let living: Vec<TargetPlayerView> = players.iter().copied().filter(|p| p.alive).collect();

        match self.state {
            DeerclopsState::Patrol => {
                if let Some(target) = self.select_living_target(
                    &living,
                    Some(engine_defaults::DEERCLOPS_AGGRO_RANGE),
                ) {
                    self.target_player_id = Some(target.player_id);
                    self.lose_target_timer_s = 0.0;
                    self.state = DeerclopsState::AggroChase;
                } else if self.attack_cooldown_s <= 0.0
                    && self.find_nearest_structure(structures, engine_defaults::DEERCLOPS_STRUCTURE_SMASH_RANGE).is_some()
                {
                    self.state = DeerclopsState::StructureSmash;
                } else {
                    self.patrol_angle_rad =
                        (self.patrol_angle_rad + 0.35 * dt) % std::f32::consts::TAU;
                    let tx = self.patrol_origin_x + self.patrol_angle_rad.cos() * 6.0;
                    let tz = self.patrol_origin_z + self.patrol_angle_rad.sin() * 6.0;
                    let (nx, nz, facing) = move_towards(
                        self.x,
                        self.z,
                        tx,
                        tz,
                        engine_defaults::DEERCLOPS_WALK_SPEED * dt,
                    );
                    self.x = nx;
                    self.z = nz;
                    self.facing_rad = facing;
                }
            }
            DeerclopsState::AggroChase => {
                let target = self.select_living_target(&living, None);
                match target {
                    None => {
                        self.lose_target_timer_s += dt;
                        self.target_player_id = None;
                        if self.lose_target_timer_s >= tuning::DEERCLOPS_LOSE_TARGET_PERIOD as f32 {
                            self.state = DeerclopsState::Patrol;
                            self.lose_target_timer_s = 0.0;
                        }
                    }
                    Some(target) => {
                        self.target_player_id = Some(target.player_id);
                        let dist = distance(self.x, self.z, target.x, target.z);
                        if dist > tuning::DEERCLOPS_AOE_RANGE as f32 * 2.0 {
                            self.lose_target_timer_s += dt;
                            if self.lose_target_timer_s >= tuning::DEERCLOPS_LOSE_TARGET_PERIOD as f32 {
                                self.target_player_id = None;
                                self.state = DeerclopsState::Patrol;
                                self.lose_target_timer_s = 0.0;
                                return events;
                            }
                        } else {
                            self.lose_target_timer_s = 0.0;
                        }

                        if dist <= tuning::DEERCLOPS_ATTACK_RANGE as f32
                            && self.attack_cooldown_s <= 0.0
                        {
                            self.facing_rad = (target.z - self.z).atan2(target.x - self.x);
                            self.state = DeerclopsState::IceSwipeWindup;
                            self.state_timer_s = match self.phase {
                                DeerclopsPhase::Phase2Enraged => {
                                    engine_defaults::DEERCLOPS_WINDUP_PHASE2_S
                                }
                                _ => engine_defaults::DEERCLOPS_WINDUP_PHASE1_S,
                            };
                        } else if self.attack_cooldown_s <= 0.0
                            && dist > tuning::DEERCLOPS_ATTACK_RANGE as f32
                            && self
                                .find_nearest_structure(
                                    structures,
                                    engine_defaults::DEERCLOPS_STRUCTURE_SMASH_RANGE,
                                )
                                .is_some()
                        {
                            self.state = DeerclopsState::StructureSmash;
                        } else {
                            let speed = match self.phase {
                                DeerclopsPhase::Phase2Enraged => {
                                    engine_defaults::DEERCLOPS_ENRAGED_SPEED
                                }
                                _ => engine_defaults::DEERCLOPS_WALK_SPEED,
                            };
                            let (nx, nz, facing) =
                                move_towards(self.x, self.z, target.x, target.z, speed * dt);
                            self.x = nx;
                            self.z = nz;
                            self.facing_rad = facing;
                        }
                    }
                }
            }
            DeerclopsState::IceSwipeWindup => {
                self.state_timer_s = (self.state_timer_s - dt).max(0.0);
                if self.state_timer_s <= 0.0 {
                    self.state = DeerclopsState::IceSwipeHit;
                }
            }
            DeerclopsState::IceSwipeHit => {
                let attack_range = tuning::DEERCLOPS_ATTACK_RANGE as f32;
                let aoe_range = tuning::DEERCLOPS_AOE_RANGE as f32;
                let aoe_scale = tuning::DEERCLOPS_AOE_SCALE as f32;
                let base_player_dmg = Self::player_damage();
                let chill_per_hit = match self.phase {
                    DeerclopsPhase::Phase2Enraged => 1.5,
                    _ => 1.0,
                };

                for player in &living {
                    let dist = distance(self.x, self.z, player.x, player.z);
                    if dist <= aoe_range && self.in_forward_arc(player.x, player.z, dist) {
                        let outer_aoe = dist > attack_range;
                        let raw_damage = if outer_aoe {
                            base_player_dmg * aoe_scale
                        } else {
                            base_player_dmg
                        };
                        let (hp_damage, armor_absorbed) = player.armor.split_damage(raw_damage);
                        let stack = self
                            .chill_stacks_by_player
                            .entry(player.player_id)
                            .or_insert(0.0);
                        *stack += chill_per_hit;
                        let frozen = *stack >= engine_defaults::DEERCLOPS_FREEZE_THRESHOLD;
                        if frozen {
                            *stack = 0.0;
                        }
                        events.push(DeerclopsEvent::IceSwipeHitPlayer {
                            player_id: player.player_id,
                            raw_damage,
                            hp_damage,
                            armor_absorbed,
                            outer_aoe,
                            chill_added: chill_per_hit,
                            frozen,
                        });
                    }
                }

                // Also smash any living structures inside the ice-slam sector.
                let struct_dmg = Self::structure_damage();
                let mut struct_ids: Vec<u32> = structures.keys().copied().collect();
                struct_ids.sort_unstable();
                for sid in struct_ids {
                    if let Some(structure) = structures.get_mut(&sid) {
                        if !structure.alive {
                            continue;
                        }
                        let dist = distance(self.x, self.z, structure.x, structure.z);
                        if dist <= aoe_range && self.in_forward_arc(structure.x, structure.z, dist)
                        {
                            let destroyed = structure.apply_damage(struct_dmg);
                            events.push(DeerclopsEvent::StructureHit {
                                structure_id: sid,
                                damage: struct_dmg,
                                destroyed,
                            });
                        }
                    }
                }

                self.attack_cooldown_s = self.effective_attack_period();
                self.attacks_budget_remaining = self.attacks_budget_remaining.saturating_sub(1);
                self.state = DeerclopsState::AggroChase;
            }
            DeerclopsState::StructureSmash => {
                if let Some(sid) = self.find_nearest_structure(
                    structures,
                    engine_defaults::DEERCLOPS_STRUCTURE_SMASH_RANGE,
                ) {
                    if let Some(structure) = structures.get_mut(&sid) {
                        let dmg = Self::structure_damage();
                        let destroyed = structure.apply_damage(dmg);
                        events.push(DeerclopsEvent::StructureHit {
                            structure_id: sid,
                            damage: dmg,
                            destroyed,
                        });
                    }
                    self.attack_cooldown_s = self.effective_attack_period();
                }
                self.state = if self
                    .select_living_target(&living, Some(engine_defaults::DEERCLOPS_AGGRO_RANGE))
                    .is_some()
                {
                    DeerclopsState::AggroChase
                } else {
                    DeerclopsState::Patrol
                };
            }
            DeerclopsState::Stagger => {
                self.state_timer_s = (self.state_timer_s - dt).max(0.0);
                if self.state_timer_s <= 0.0 {
                    self.state = if self.select_living_target(&living, None).is_some() {
                        DeerclopsState::AggroChase
                    } else {
                        DeerclopsState::Patrol
                    };
                }
            }
            DeerclopsState::Dead => {}
        }

        events
    }

    fn in_forward_arc(&self, tx: f32, tz: f32, dist: f32) -> bool {
        // Point-blank targets within 3.0 units are always hit regardless of facing angle.
        if dist <= 3.0 {
            return true;
        }
        let fx = self.facing_rad.cos();
        let fz = self.facing_rad.sin();
        let dx = (tx - self.x) / dist;
        let dz = (tz - self.z) / dist;
        // 120-degree sector (cos 60 deg = 0.5).
        fx * dx + fz * dz >= 0.5
    }

    fn find_nearest_structure(
        &self,
        structures: &BTreeMap<u32, CampStructure>,
        max_range: f32,
    ) -> Option<u32> {
        structures
            .values()
            .filter(|s| s.alive && distance(self.x, self.z, s.x, s.z) <= max_range)
            .min_by(|a, b| {
                distance_sq(self.x, self.z, a.x, a.z)
                    .total_cmp(&distance_sq(self.x, self.z, b.x, b.z))
                    .then_with(|| a.structure_id.cmp(&b.structure_id))
            })
            .map(|s| s.structure_id)
    }

    pub fn write_to_hasher(&self, h: &mut DigestHasher) {
        h.write_u32(self.entity_id);
        h.write_f32(self.x);
        h.write_f32(self.z);
        h.write_f32(self.facing_rad);
        h.write_f32(self.patrol_origin_x);
        h.write_f32(self.patrol_origin_z);
        h.write_f32(self.patrol_angle_rad);
        h.write_f32(self.hp);
        h.write_f32(self.max_hp);
        h.write_u8(self.state as u8);
        h.write_u8(self.phase as u8);
        h.write_u32(self.target_player_id.unwrap_or(u32::MAX));
        h.write_f32(self.attack_cooldown_s);
        h.write_f32(self.state_timer_s);
        h.write_f32(self.lose_target_timer_s);
        h.write_f32(self.burst_damage_accum);
        h.write_u32(self.attacks_budget_remaining);
        h.write_u8(u8::from(self.loot_dropped));
        h.write_u32(self.killed_by_player_id.unwrap_or(u32::MAX));
        hash_f64_map(h, &self.damage_by_player);
        hash_u64_map(h, &self.last_hit_tick_by_player);
        hash_f32_map(h, &self.chill_stacks_by_player);
    }
}

/// Deterministic Bearger StateGraph states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum BeargerState {
    Forage = 0,
    Disgruntled = 1,
    SwipeAttack = 2,
    GroundPoundWindup = 3,
    GroundPoundHit = 4,
    Yawn = 5,
    Hibernate = 6,
    Dead = 7,
}

/// Events emitted while stepping `BeargerStateGraph`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum BeargerEvent {
    FurShed {
        drop: LootDrop,
    },
    BecameDisgruntled,
    SwipeHitPlayer {
        player_id: u32,
        raw_damage: f32,
        hp_damage: f32,
        armor_absorbed: f32,
    },
    GroundPoundHitPlayer {
        player_id: u32,
        raw_damage: f32,
        hp_damage: f32,
        armor_absorbed: f32,
    },
    StructureHit {
        structure_id: u32,
        damage: f32,
        destroyed: bool,
    },
    YawnSleepApplied {
        player_id: u32,
        sleep_time_s: f32,
    },
    EnteredHibernation,
    Slain {
        killed_by_player_id: Option<u32>,
        drops: Vec<LootDrop>,
        damage_by_player: BTreeMap<u32, f64>,
    },
}

/// Multi-phase deterministic StateGraph for Bearger (`bearger`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BeargerStateGraph {
    pub entity_id: u32,
    pub x: f32,
    pub z: f32,
    pub facing_rad: f32,
    pub forage_target: Option<(f32, f32)>,
    pub hp: f32,
    pub max_hp: f32,
    pub state: BeargerState,
    pub target_player_id: Option<u32>,
    pub stolen_targets_eaten: u32,
    pub attack_cooldown_s: f32,
    pub groundpound_cooldown_s: f32,
    pub yawn_cooldown_s: f32,
    pub disgruntle_timer_s: f32,
    pub chase_timer_s: f32,
    pub state_timer_s: f32,
    pub fur_shed_timer_s: f32,
    pub swipes_since_groundpound: u32,
    pub loot_dropped: bool,
    pub killed_by_player_id: Option<u32>,
    pub damage_by_player: BTreeMap<u32, f64>,
    pub last_hit_tick_by_player: BTreeMap<u32, u64>,
    pub rng: DeterministicRng,
}

impl BeargerStateGraph {
    pub fn new(entity_id: u32, x: f32, z: f32, seed: u64) -> Self {
        let max_hp = tuning::BEARGER_HEALTH as f32;
        Self {
            entity_id,
            x,
            z,
            facing_rad: 0.0,
            forage_target: None,
            hp: max_hp,
            max_hp,
            state: BeargerState::Forage,
            target_player_id: None,
            stolen_targets_eaten: 0,
            attack_cooldown_s: 0.0,
            groundpound_cooldown_s: 0.0,
            yawn_cooldown_s: 0.0,
            disgruntle_timer_s: 0.0,
            chase_timer_s: 0.0,
            state_timer_s: 0.0,
            fur_shed_timer_s: engine_defaults::BEARGER_FUR_SHED_INTERVAL_S,
            swipes_since_groundpound: 0,
            loot_dropped: false,
            killed_by_player_id: None,
            damage_by_player: BTreeMap::new(),
            last_hit_tick_by_player: BTreeMap::new(),
            rng: DeterministicRng::new(seed ^ 0x4245_4152_4745_5201),
        }
    }

    pub fn hp_ratio(&self) -> f32 {
        if self.max_hp <= 0.0 {
            0.0
        } else {
            (self.hp / self.max_hp).clamp(0.0, 1.0)
        }
    }

    pub fn sanity_aura_at(&self, px: f32, pz: f32) -> f64 {
        let active = !matches!(self.state, BeargerState::Dead | BeargerState::Hibernate);
        giant_boss_sanity_aura_at(self.x, self.z, px, pz, active)
    }

    pub fn coop_kill_verified(&self, min_players: usize) -> bool {
        self.state == BeargerState::Dead
            && self.damage_by_player.values().filter(|&&d| d > 0.0).count() >= min_players
            && self.damage_by_player.values().sum::<f64>() + 1e-3 >= f64::from(self.max_hp)
    }

    /// Records a stolen/eaten food or container target during `Forage`; triggers `Disgruntled`
    /// once `stolen_targets_eaten >= BEARGER_STOLEN_TARGETS_FOR_AGRO` (`3`).
    pub fn record_stolen_target(&mut self) -> Option<BeargerEvent> {
        if self.state == BeargerState::Dead {
            return None;
        }
        self.stolen_targets_eaten += 1;
        if self.stolen_targets_eaten >= tuning::BEARGER_STOLEN_TARGETS_FOR_AGRO as u32
            && matches!(self.state, BeargerState::Forage | BeargerState::Hibernate)
        {
            self.state = BeargerState::Disgruntled;
            self.disgruntle_timer_s = tuning::BEARGER_DISGRUNTLE_TIME as f32;
            self.chase_timer_s = 0.0;
            return Some(BeargerEvent::BecameDisgruntled);
        }
        None
    }

    /// Transitions calm Bearger into seasonal `Hibernate` (no sanity aura, zero walk speed).
    pub fn enter_hibernation(&mut self) -> Option<BeargerEvent> {
        if matches!(self.state, BeargerState::Forage) {
            self.state = BeargerState::Hibernate;
            self.target_player_id = None;
            return Some(BeargerEvent::EnteredHibernation);
        }
        None
    }

    /// Applies player damage, wakes from `Hibernate`/`Forage` into `Disgruntled`, and drops
    /// `1 BeargerFur + 8 Meat` deterministically upon death.
    pub fn apply_damage(
        &mut self,
        attacker_player_id: u32,
        damage: f32,
        tick: u64,
    ) -> Vec<BeargerEvent> {
        let mut events = Vec::new();
        if self.state == BeargerState::Dead || !damage.is_finite() || damage <= 0.0 {
            return events;
        }

        let applied = damage.min(self.hp);
        self.hp = (self.hp - applied).max(0.0);
        *self
            .damage_by_player
            .entry(attacker_player_id)
            .or_insert(0.0) += f64::from(applied);
        self.last_hit_tick_by_player
            .insert(attacker_player_id, tick);
        self.target_player_id = Some(attacker_player_id);
        self.disgruntle_timer_s = tuning::BEARGER_DISGRUNTLE_TIME as f32;
        self.chase_timer_s = 0.0;

        if self.hp <= 0.0 {
            self.hp = 0.0;
            self.state = BeargerState::Dead;
            self.target_player_id = None;
            self.killed_by_player_id = Some(attacker_player_id);
            let drops = if !self.loot_dropped {
                self.loot_dropped = true;
                vec![
                    LootDrop {
                        item: RaidItemKind::BeargerFur,
                        count: 1,
                        x: self.x,
                        z: self.z,
                    },
                    LootDrop {
                        item: RaidItemKind::Meat,
                        count: 8,
                        x: self.x + 0.5,
                        z: self.z,
                    },
                ]
            } else {
                Vec::new()
            };
            events.push(BeargerEvent::Slain {
                killed_by_player_id: self.killed_by_player_id,
                drops,
                damage_by_player: self.damage_by_player.clone(),
            });
            return events;
        }

        if matches!(self.state, BeargerState::Forage | BeargerState::Hibernate) {
            self.state = BeargerState::Disgruntled;
            events.push(BeargerEvent::BecameDisgruntled);
        }

        events
    }

    fn select_living_target(&self, living: &[TargetPlayerView]) -> Option<TargetPlayerView> {
        if living.is_empty() {
            return None;
        }
        let top_threat = living
            .iter()
            .copied()
            .filter_map(|p| {
                let dmg = self.damage_by_player.get(&p.player_id).copied().unwrap_or(0.0);
                (dmg > 0.0).then_some((p, dmg))
            })
            .max_by(|(pa, da), (pb, db)| {
                da.total_cmp(db).then_with(|| pb.player_id.cmp(&pa.player_id))
            })
            .map(|(p, _)| p);

        if top_threat.is_some() {
            return top_threat;
        }

        living.iter().copied().min_by(|a, b| {
            distance_sq(self.x, self.z, a.x, a.z)
                .total_cmp(&distance_sq(self.x, self.z, b.x, b.z))
                .then_with(|| a.player_id.cmp(&b.player_id))
        })
    }

    /// Advances Bearger StateGraph deterministically by `dt` seconds.
    pub fn step(
        &mut self,
        dt: f32,
        season: SeasonKind,
        players: &[TargetPlayerView],
        structures: &mut BTreeMap<u32, CampStructure>,
    ) -> Vec<BeargerEvent> {
        let mut events = Vec::new();
        if self.state == BeargerState::Dead || !dt.is_finite() || dt < 0.0 {
            return events;
        }

        self.attack_cooldown_s = (self.attack_cooldown_s - dt).max(0.0);
        self.groundpound_cooldown_s = (self.groundpound_cooldown_s - dt).max(0.0);
        self.yawn_cooldown_s = (self.yawn_cooldown_s - dt).max(0.0);

        let living: Vec<TargetPlayerView> = players.iter().copied().filter(|p| p.alive).collect();

        match self.state {
            BeargerState::Forage => {
                // Shed BeargerFur on deterministic 45.0s cadence (0.2 multished chance).
                self.fur_shed_timer_s -= dt;
                if self.fur_shed_timer_s <= 0.0 {
                    self.fur_shed_timer_s = engine_defaults::BEARGER_FUR_SHED_INTERVAL_S;
                    let extra = if self.rng.next_f64() < engine_defaults::BEARGER_MULTISHED_CHANCE {
                        1
                    } else {
                        0
                    };
                    events.push(BeargerEvent::FurShed {
                        drop: LootDrop {
                            item: RaidItemKind::BeargerFur,
                            count: 1 + extra,
                            x: self.x,
                            z: self.z,
                        },
                    });
                }
                if let Some((fx, fz)) = self.forage_target {
                    let (nx, nz, facing) = move_towards(
                        self.x,
                        self.z,
                        fx,
                        fz,
                        (tuning::BEARGER_CALM_WALK_SPEED as f32) * dt,
                    );
                    self.x = nx;
                    self.z = nz;
                    self.facing_rad = facing;
                    if distance(self.x, self.z, fx, fz) <= 1.0 {
                        self.forage_target = None;
                        if let Some(ev) = self.record_stolen_target() {
                            events.push(ev);
                        }
                    }
                }
            }
            BeargerState::Disgruntled => {
                self.disgruntle_timer_s = (self.disgruntle_timer_s - dt).max(0.0);
                let target = self.select_living_target(&living);

                let Some(target) = target else {
                    self.target_player_id = None;
                    if self.disgruntle_timer_s <= 0.0 {
                        self.state = if season == SeasonKind::Winter {
                            events.push(BeargerEvent::EnteredHibernation);
                            BeargerState::Hibernate
                        } else {
                            BeargerState::Forage
                        };
                    }
                    return events;
                };

                self.target_player_id = Some(target.player_id);
                let dist = distance(self.x, self.z, target.x, target.z);

                // Priority 1: Yawn AoE pulse when cooldown ready and target within BEARGER_YAWN_RANGE (25.0) & engaged.
                if self.yawn_cooldown_s <= 0.0
                    && dist <= tuning::BEARGER_YAWN_RANGE as f32
                    && (self.hp_ratio() < 0.85 || self.swipes_since_groundpound >= 2)
                {
                    self.state = BeargerState::Yawn;
                    return events;
                }

                // Priority 2: GroundPound when cooldown ready and target within melee+2 range after at least 1 swipe or enraged.
                if self.groundpound_cooldown_s <= 0.0
                    && dist <= (tuning::BEARGER_MELEE_RANGE as f32) + 2.0
                    && self.swipes_since_groundpound >= 1
                {
                    self.state = BeargerState::GroundPoundWindup;
                    self.state_timer_s = engine_defaults::BEARGER_GROUNDPOUND_WINDUP_S;
                    self.chase_timer_s = 0.0;
                    return events;
                }

                // Priority 3: Standard melee swipe within BEARGER_ATTACK_RANGE (5.0).
                if self.attack_cooldown_s <= 0.0 && dist <= tuning::BEARGER_ATTACK_RANGE as f32 {
                    self.facing_rad = (target.z - self.z).atan2(target.x - self.x);
                    self.state = BeargerState::SwipeAttack;
                    self.chase_timer_s = 0.0;
                    return events;
                }

                // Pursuit: angry walk when close, sprint at BEARGER_RUN_SPEED when chasing > melee range.
                self.chase_timer_s += dt;
                if self.chase_timer_s >= tuning::BEARGER_MAX_CHASE_TIME as f32 {
                    self.chase_timer_s = 0.0;
                    if self.disgruntle_timer_s <= 0.0 {
                        self.target_player_id = None;
                        self.state = if season == SeasonKind::Winter {
                            events.push(BeargerEvent::EnteredHibernation);
                            BeargerState::Hibernate
                        } else {
                            BeargerState::Forage
                        };
                        return events;
                    }
                }

                let speed = if dist > tuning::BEARGER_MELEE_RANGE as f32 {
                    tuning::BEARGER_RUN_SPEED as f32
                } else {
                    tuning::BEARGER_ANGRY_WALK_SPEED as f32
                };
                let (nx, nz, facing) = move_towards(self.x, self.z, target.x, target.z, speed * dt);
                self.x = nx;
                self.z = nz;
                self.facing_rad = facing;
            }
            BeargerState::SwipeAttack => {
                let raw_damage = tuning::BEARGER_DAMAGE as f32;
                let reach = tuning::BEARGER_MELEE_RANGE as f32;
                for player in &living {
                    if distance(self.x, self.z, player.x, player.z) <= reach {
                        let (hp_damage, armor_absorbed) = player.armor.split_damage(raw_damage);
                        events.push(BeargerEvent::SwipeHitPlayer {
                            player_id: player.player_id,
                            raw_damage,
                            hp_damage,
                            armor_absorbed,
                        });
                    }
                }
                self.attack_cooldown_s = tuning::BEARGER_ATTACK_PERIOD as f32;
                self.swipes_since_groundpound += 1;
                self.state = BeargerState::Disgruntled;
            }
            BeargerState::GroundPoundWindup => {
                self.state_timer_s = (self.state_timer_s - dt).max(0.0);
                if self.state_timer_s <= 0.0 {
                    self.state = BeargerState::GroundPoundHit;
                }
            }
            BeargerState::GroundPoundHit => {
                let raw_damage = tuning::BEARGER_DAMAGE as f32;
                let radius = engine_defaults::BEARGER_GROUNDPOUND_RADIUS;
                for player in &living {
                    if distance(self.x, self.z, player.x, player.z) <= radius {
                        let (hp_damage, armor_absorbed) = player.armor.split_damage(raw_damage);
                        events.push(BeargerEvent::GroundPoundHitPlayer {
                            player_id: player.player_id,
                            raw_damage,
                            hp_damage,
                            armor_absorbed,
                        });
                    }
                }
                let mut sids: Vec<u32> = structures.keys().copied().collect();
                sids.sort_unstable();
                for sid in sids {
                    if let Some(structure) = structures.get_mut(&sid) {
                        if structure.alive && distance(self.x, self.z, structure.x, structure.z) <= radius {
                            let destroyed = structure.apply_damage(raw_damage);
                            events.push(BeargerEvent::StructureHit {
                                structure_id: sid,
                                damage: raw_damage,
                                destroyed,
                            });
                        }
                    }
                }
                self.groundpound_cooldown_s = tuning::BEARGER_NORMAL_GROUNDPOUND_COOLDOWN as f32;
                self.attack_cooldown_s = tuning::BEARGER_ATTACK_PERIOD as f32;
                self.swipes_since_groundpound = 0;
                self.state = BeargerState::Disgruntled;
            }
            BeargerState::Yawn => {
                let range = tuning::BEARGER_YAWN_RANGE as f32;
                let sleep_time_s = tuning::BEARGER_YAWN_SLEEPTIME as f32;
                for player in &living {
                    if distance(self.x, self.z, player.x, player.z) <= range {
                        events.push(BeargerEvent::YawnSleepApplied {
                            player_id: player.player_id,
                            sleep_time_s,
                        });
                    }
                }
                self.yawn_cooldown_s = tuning::BEARGER_YAWN_COOLDOWN as f32;
                self.state = BeargerState::Disgruntled;
            }
            BeargerState::Hibernate => {
                // Sleeps peacefully until damaged or explicitly woken.
            }
            BeargerState::Dead => {}
        }

        events
    }

    pub fn write_to_hasher(&self, h: &mut DigestHasher) {
        h.write_u32(self.entity_id);
        h.write_f32(self.x);
        h.write_f32(self.z);
        h.write_f32(self.facing_rad);
        match self.forage_target {
            Some((fx, fz)) => {
                h.write_u8(1);
                h.write_f32(fx);
                h.write_f32(fz);
            }
            None => h.write_u8(0),
        }
        h.write_f32(self.hp);
        h.write_f32(self.max_hp);
        h.write_u8(self.state as u8);
        h.write_u32(self.target_player_id.unwrap_or(u32::MAX));
        h.write_u32(self.stolen_targets_eaten);
        h.write_f32(self.attack_cooldown_s);
        h.write_f32(self.groundpound_cooldown_s);
        h.write_f32(self.yawn_cooldown_s);
        h.write_f32(self.disgruntle_timer_s);
        h.write_f32(self.chase_timer_s);
        h.write_f32(self.state_timer_s);
        h.write_f32(self.fur_shed_timer_s);
        h.write_u32(self.swipes_since_groundpound);
        h.write_u8(u8::from(self.loot_dropped));
        h.write_u32(self.killed_by_player_id.unwrap_or(u32::MAX));
        hash_f64_map(h, &self.damage_by_player);
        hash_u64_map(h, &self.last_hit_tick_by_player);
        h.write_u64(self.rng.state);
    }
}

// ============================================================================
// 4. Player Ghost & Revival State Machine
// ============================================================================

/// Life state of a co-op player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum PlayerLifeState {
    Alive = 0,
    Ghost = 1,
}

/// Revival mechanism matching `V08_SPEC.md` §4.3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReviveSource {
    /// Co-op teammate uses `reviver` (Telltale Heart): `HEART_HEALTH_PENALTY = 0.125`,
    /// `REVIVE_CORPSE_ACTION_TIME = 6.0s`, `+REVIVE_OTHER_SANITY_BONUS = +80.0` to reviver.
    TelltaleHeart { reviver_player_id: u32 },
    /// Ghost haunts an unused `resurrectionstone`: `RESURRECT_HEALTH = 50.0`,
    /// optional `REVIVE_SHADOW_SANITY_PENALTY = -40.0` sanity delta.
    ResurrectionStone { stone_id: u32, apply_shadow_penalty: bool },
}

/// Active revival channel (`REVIVE_CORPSE_ACTION_TIME = 6.0s`) when a living teammate revives a ghost.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ReviveChannel {
    pub reviver_player_id: u32,
    pub ghost_player_id: u32,
    pub elapsed_s: f32,
    pub duration_s: f32,
}

/// Structured errors for ghost / revival / heart-crafting actions.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RevivalError {
    #[error("player {0} not found")]
    PlayerNotFound(u32),
    #[error("target player {0} is not a ghost")]
    TargetNotGhost(u32),
    #[error("reviver player {0} must be alive")]
    ReviverNotAlive(u32),
    #[error("reviver is out of interaction range")]
    OutOfRange,
    #[error("reviver does not possess a Telltale Heart (reviver)")]
    MissingReviverItem,
    #[error("resurrection stone {0} was already used by player {1}")]
    StoneAlreadyUsed(u32, u32),
    #[error("insufficient health or ingredients to craft Telltale Heart")]
    CannotCraftTelltaleHeart,
}

/// Authoritative Stage 4 raid/co-op state for a single player.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RaidPlayerState {
    pub player_id: u32,
    pub x: f32,
    pub z: f32,
    pub health: f32,
    pub base_max_health: f32,
    pub sanity: f32,
    pub base_max_sanity: f32,
    pub life_state: PlayerLifeState,
    pub health_penalty: f32,
    pub sanity_penalty: f32,
    pub armor: ArmorKind,
    pub freeze_remaining_s: f32,
    pub sleep_remaining_s: f32,
    pub used_resurrection_stones: BTreeSet<u32>,
    pub inventory: BTreeMap<RaidItemKind, u32>,
}

impl RaidPlayerState {
    pub fn new(player_id: u32, x: f32, z: f32) -> Self {
        Self {
            player_id,
            x,
            z,
            health: engine_defaults::DEFAULT_WILSON_MAX_HEALTH,
            base_max_health: engine_defaults::DEFAULT_WILSON_MAX_HEALTH,
            sanity: engine_defaults::DEFAULT_WILSON_MAX_SANITY,
            base_max_sanity: engine_defaults::DEFAULT_WILSON_MAX_SANITY,
            life_state: PlayerLifeState::Alive,
            health_penalty: 0.0,
            sanity_penalty: 0.0,
            armor: ArmorKind::None,
            freeze_remaining_s: 0.0,
            sleep_remaining_s: 0.0,
            used_resurrection_stones: BTreeSet::new(),
            inventory: BTreeMap::new(),
        }
    }

    pub fn is_alive(&self) -> bool {
        self.life_state == PlayerLifeState::Alive
    }

    pub fn is_ghost(&self) -> bool {
        self.life_state == PlayerLifeState::Ghost
    }

    /// Ghosts cannot attack, mine, craft, or mutate shared containers.
    pub fn can_perform_living_action(&self) -> bool {
        self.is_alive() && self.freeze_remaining_s <= 0.0 && self.sleep_remaining_s <= 0.0
    }

    pub fn effective_max_health(&self) -> f32 {
        let clamped_penalty = self
            .health_penalty
            .clamp(0.0, tuning::MAXIMUM_HEALTH_PENALTY as f32);
        (self.base_max_health * (1.0 - clamped_penalty)).max(1.0)
    }

    pub fn effective_max_sanity(&self) -> f32 {
        let clamped_penalty = self
            .sanity_penalty
            .clamp(0.0, tuning::MAXIMUM_SANITY_PENALTY as f32);
        (self.base_max_sanity * (1.0 - clamped_penalty)).max(1.0)
    }

    pub fn item_count(&self, item: RaidItemKind) -> u32 {
        self.inventory.get(&item).copied().unwrap_or(0)
    }

    pub fn add_item(&mut self, item: RaidItemKind, count: u32) {
        if count == 0 {
            return;
        }
        *self.inventory.entry(item).or_insert(0) += count;
    }

    pub fn remove_item(&mut self, item: RaidItemKind, count: u32) -> bool {
        if count == 0 {
            return true;
        }
        let current = self.item_count(item);
        if current < count {
            return false;
        }
        let next = current - count;
        if next == 0 {
            self.inventory.remove(&item);
        } else {
            self.inventory.insert(item, next);
        }
        true
    }

    /// Crafts a Telltale Heart (`reviver`): `1 SpiderGland + 3 CutGrass + 40.0` self HP cost when `health > 40.0`.
    pub fn craft_telltale_heart(&mut self) -> Result<(), RevivalError> {
        if !self.can_perform_living_action()
            || self.health <= engine_defaults::TELLTALE_HEART_SELF_HP_COST
            || self.item_count(RaidItemKind::SpiderGland) < 1
            || self.item_count(RaidItemKind::CutGrass) < 3
        {
            return Err(RevivalError::CannotCraftTelltaleHeart);
        }
        self.health -= engine_defaults::TELLTALE_HEART_SELF_HP_COST;
        self.remove_item(RaidItemKind::SpiderGland, 1);
        self.remove_item(RaidItemKind::CutGrass, 3);
        self.add_item(RaidItemKind::Reviver, 1);
        Ok(())
    }

    /// Applies damage (splitting physical hits through armor when `use_armor` is true);
    /// breaks yawn sleep and transitions to `PlayerLifeState::Ghost` when HP reaches `0.0`.
    pub fn apply_damage(&mut self, raw_damage: f32, use_armor: bool) -> (f32, bool) {
        if !self.is_alive() || !raw_damage.is_finite() || raw_damage <= 0.0 {
            return (0.0, false);
        }
        let hp_damage = if use_armor {
            self.armor.split_damage(raw_damage).0
        } else {
            raw_damage
        };
        // Taking damage immediately breaks Bearger yawn sleep.
        self.sleep_remaining_s = 0.0;
        self.health = (self.health - hp_damage).max(0.0);
        if self.health <= 0.0 {
            self.health = 0.0;
            self.life_state = PlayerLifeState::Ghost;
            self.freeze_remaining_s = 0.0;
            self.sleep_remaining_s = 0.0;
            return (hp_damage, true);
        }
        (hp_damage, false)
    }

    /// Applies freeze lock decaying over `PLAYER_FREEZE_WEAR_OFF_TIME` (`3.0s`).
    pub fn apply_freeze(&mut self) {
        if self.is_alive() {
            self.freeze_remaining_s = tuning::PLAYER_FREEZE_WEAR_OFF_TIME as f32;
        }
    }

    /// Applies sustained freezing damage rate (`base_max_health / FREEZING_KILL_TIME * dt`).
    pub fn apply_sustained_freezing_tick(&mut self, dt: f32) -> bool {
        if !self.is_alive() || !dt.is_finite() || dt <= 0.0 {
            return false;
        }
        let dps = self.base_max_health / (tuning::FREEZING_KILL_TIME as f32);
        self.apply_damage(dps * dt, false).1
    }

    /// Applies Bearger Yawn sleep (`BEARGER_YAWN_SLEEPTIME = 10.0s`).
    pub fn apply_yawn_sleep(&mut self, duration_s: f32) {
        if self.is_alive() && duration_s.is_finite() && duration_s > 0.0 {
            self.sleep_remaining_s = self.sleep_remaining_s.max(duration_s);
        }
    }

    /// Steps status timers (freeze thaw, yawn sleep decay).
    pub fn step_status_timers(&mut self, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        self.freeze_remaining_s = (self.freeze_remaining_s - dt).max(0.0);
        self.sleep_remaining_s = (self.sleep_remaining_s - dt).max(0.0);
    }

    /// Computes effigy-scaled revival health penalty fraction using official DST constants.
    pub fn effigy_scaled_revive_penalty(&self) -> f32 {
        let effigy_frac = (tuning::EFFIGY_HEALTH_PENALTY as f32 / self.base_max_health.max(1.0))
            * (tuning::REVIVE_HEALTH_PENALTY_AS_MULTIPLE_OF_EFFIGY as f32);
        effigy_frac.max(tuning::REVIVE_HEALTH_PENALTY as f32)
    }

    /// Applies a sanity delta clamped to `[0.0, effective_max_sanity]`.
    pub fn adjust_sanity(&mut self, delta: f32) {
        if !self.is_alive() || !delta.is_finite() {
            return;
        }
        let max_s = self.effective_max_sanity();
        self.sanity = (self.sanity + delta).clamp(0.0, max_s);
    }

    pub fn as_target_view(&self) -> TargetPlayerView {
        TargetPlayerView {
            player_id: self.player_id,
            x: self.x,
            z: self.z,
            alive: self.is_alive(),
            armor: self.armor,
        }
    }

    pub fn write_to_hasher(&self, h: &mut DigestHasher) {
        h.write_u32(self.player_id);
        h.write_f32(self.x);
        h.write_f32(self.z);
        h.write_f32(self.health);
        h.write_f32(self.base_max_health);
        h.write_f32(self.sanity);
        h.write_f32(self.base_max_sanity);
        h.write_u8(self.life_state as u8);
        h.write_f32(self.health_penalty);
        h.write_f32(self.sanity_penalty);
        h.write_u8(self.armor as u8);
        h.write_f32(self.freeze_remaining_s);
        h.write_f32(self.sleep_remaining_s);
        h.write_u32(self.used_resurrection_stones.len() as u32);
        for &sid in &self.used_resurrection_stones {
            h.write_u32(sid);
        }
        h.write_u32(self.inventory.len() as u32);
        for (&item, &count) in &self.inventory {
            h.write_u16(item as u16);
            h.write_u32(count);
        }
    }
}

/// Computes the capped sanity drain per second exerted on a living player by nearby ghost players.
/// Each ghost within `SANITY_AURA_SEACH_RANGE` (`20.0`) drains `SANITY_GHOST_PLAYER_DRAIN`
/// (`-0.05555555555555555 / s`), capped by `MAX_SANITY_GHOST_PLAYER_DRAIN_MULT` (`3.0`).
pub fn ghost_sanity_drain_rate(
    target_player_id: u32,
    players: &BTreeMap<u32, RaidPlayerState>,
) -> f64 {
    let Some(target) = players.get(&target_player_id) else {
        return 0.0;
    };
    if !target.is_alive() {
        return 0.0;
    }
    let nearby_ghosts = players
        .values()
        .filter(|p| {
            p.player_id != target_player_id
                && p.is_ghost()
                && (distance(target.x, target.z, p.x, p.z) as f64) <= tuning::SANITY_AURA_SEACH_RANGE
        })
        .count() as f64;
    let capped = nearby_ghosts.min(tuning::MAX_SANITY_GHOST_PLAYER_DRAIN_MULT);
    capped * tuning::SANITY_GHOST_PLAYER_DRAIN
}

/// Completed revival outcome record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RevivalOutcome {
    pub revived_player_id: u32,
    pub source: ReviveSource,
    pub restored_health: f32,
    pub new_health_penalty: f32,
    pub reviver_sanity_bonus: f32,
    pub target_sanity_delta: f32,
}

/// Revival orchestrator managing active `TelltaleHeart` channels and `ResurrectionStone` revivals.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RevivalManager {
    pub active_channels: BTreeMap<u32, ReviveChannel>,
}

impl RevivalManager {
    pub fn new() -> Self {
        Self {
            active_channels: BTreeMap::new(),
        }
    }

    /// Starts a `REVIVE_CORPSE_ACTION_TIME` (`6.0s`) co-op revival channel using a Telltale Heart (`reviver`).
    pub fn begin_telltale_revive(
        &mut self,
        reviver_player_id: u32,
        ghost_player_id: u32,
        players: &BTreeMap<u32, RaidPlayerState>,
    ) -> Result<(), RevivalError> {
        let reviver = players
            .get(&reviver_player_id)
            .ok_or(RevivalError::PlayerNotFound(reviver_player_id))?;
        let ghost = players
            .get(&ghost_player_id)
            .ok_or(RevivalError::PlayerNotFound(ghost_player_id))?;

        if !reviver.can_perform_living_action() {
            return Err(RevivalError::ReviverNotAlive(reviver_player_id));
        }
        if !ghost.is_ghost() {
            return Err(RevivalError::TargetNotGhost(ghost_player_id));
        }
        if distance(reviver.x, reviver.z, ghost.x, ghost.z) > engine_defaults::REVIVE_INTERACT_RANGE {
            return Err(RevivalError::OutOfRange);
        }
        if reviver.item_count(RaidItemKind::Reviver) < 1 {
            return Err(RevivalError::MissingReviverItem);
        }

        self.active_channels.insert(
            reviver_player_id,
            ReviveChannel {
                reviver_player_id,
                ghost_player_id,
                elapsed_s: 0.0,
                duration_s: tuning::REVIVE_CORPSE_ACTION_TIME as f32,
            },
        );
        Ok(())
    }

    /// Advances all active co-op Telltale Heart channels by `dt` seconds.
    /// Cancels safely (without consuming the item) if the reviver dies, moves out of range, or loses the item.
    pub fn step_channels(
        &mut self,
        dt: f32,
        players: &mut BTreeMap<u32, RaidPlayerState>,
    ) -> Vec<RevivalOutcome> {
        let mut outcomes = Vec::new();
        if !dt.is_finite() || dt < 0.0 {
            return outcomes;
        }

        let reviver_ids: Vec<u32> = self.active_channels.keys().copied().collect();
        for reviver_id in reviver_ids {
            let Some(mut channel) = self.active_channels.get(&reviver_id).copied() else {
                continue;
            };
            let valid = match (
                players.get(&channel.reviver_player_id),
                players.get(&channel.ghost_player_id),
            ) {
                (Some(rev), Some(ghost)) => {
                    rev.can_perform_living_action()
                        && ghost.is_ghost()
                        && rev.item_count(RaidItemKind::Reviver) >= 1
                        && distance(rev.x, rev.z, ghost.x, ghost.z)
                            <= engine_defaults::REVIVE_INTERACT_RANGE
                }
                _ => false,
            };

            if !valid {
                self.active_channels.remove(&reviver_id);
                continue;
            }

            channel.elapsed_s += dt;
            if channel.elapsed_s + 1e-5 >= channel.duration_s {
                self.active_channels.remove(&reviver_id);
                if let Ok(outcome) = Self::complete_revival(
                    channel.ghost_player_id,
                    ReviveSource::TelltaleHeart {
                        reviver_player_id: channel.reviver_player_id,
                    },
                    players,
                ) {
                    outcomes.push(outcome);
                }
            } else {
                self.active_channels.insert(reviver_id, channel);
            }
        }

        outcomes
    }

    /// Executes immediate Touch Stone (`resurrectionstone`) self-revival for a ghost player.
    pub fn revive_at_resurrection_stone(
        &mut self,
        ghost_player_id: u32,
        stone_id: u32,
        apply_shadow_penalty: bool,
        players: &mut BTreeMap<u32, RaidPlayerState>,
    ) -> Result<RevivalOutcome, RevivalError> {
        let outcome = Self::complete_revival(
            ghost_player_id,
            ReviveSource::ResurrectionStone {
                stone_id,
                apply_shadow_penalty,
            },
            players,
        )?;
        // Cancel any co-op revive channel that was targeting this ghost.
        self.active_channels
            .retain(|_, ch| ch.ghost_player_id != ghost_player_id);
        Ok(outcome)
    }

    fn complete_revival(
        ghost_player_id: u32,
        source: ReviveSource,
        players: &mut BTreeMap<u32, RaidPlayerState>,
    ) -> Result<RevivalOutcome, RevivalError> {
        match source {
            ReviveSource::TelltaleHeart { reviver_player_id } => {
                // Validate both players before mutating anything.
                {
                    let rev = players
                        .get(&reviver_player_id)
                        .ok_or(RevivalError::PlayerNotFound(reviver_player_id))?;
                    let ghost = players
                        .get(&ghost_player_id)
                        .ok_or(RevivalError::PlayerNotFound(ghost_player_id))?;
                    if !rev.is_alive() {
                        return Err(RevivalError::ReviverNotAlive(reviver_player_id));
                    }
                    if !ghost.is_ghost() {
                        return Err(RevivalError::TargetNotGhost(ghost_player_id));
                    }
                    if rev.item_count(RaidItemKind::Reviver) < 1 {
                        return Err(RevivalError::MissingReviverItem);
                    }
                }

                // Consume Telltale Heart and grant +REVIVE_OTHER_SANITY_BONUS (+80.0) to reviver.
                let reviver_bonus = tuning::REVIVE_OTHER_SANITY_BONUS as f32;
                if let Some(rev) = players.get_mut(&reviver_player_id) {
                    rev.remove_item(RaidItemKind::Reviver, 1);
                    rev.adjust_sanity(reviver_bonus);
                }

                // Revive ghost at RESURRECT_HEALTH (50.0) with HEART_HEALTH_PENALTY (0.125) capped by MAXIMUM_HEALTH_PENALTY (0.75).
                let ghost = players
                    .get_mut(&ghost_player_id)
                    .ok_or(RevivalError::PlayerNotFound(ghost_player_id))?;
                ghost.life_state = PlayerLifeState::Alive;
                ghost.health_penalty = (ghost.health_penalty + tuning::HEART_HEALTH_PENALTY as f32)
                    .min(tuning::MAXIMUM_HEALTH_PENALTY as f32);
                let restored_health =
                    (tuning::RESURRECT_HEALTH as f32).min(ghost.effective_max_health());
                ghost.health = restored_health;

                Ok(RevivalOutcome {
                    revived_player_id: ghost_player_id,
                    source,
                    restored_health,
                    new_health_penalty: ghost.health_penalty,
                    reviver_sanity_bonus: reviver_bonus,
                    target_sanity_delta: 0.0,
                })
            }
            ReviveSource::ResurrectionStone {
                stone_id,
                apply_shadow_penalty,
            } => {
                let ghost = players
                    .get_mut(&ghost_player_id)
                    .ok_or(RevivalError::PlayerNotFound(ghost_player_id))?;
                if !ghost.is_ghost() {
                    return Err(RevivalError::TargetNotGhost(ghost_player_id));
                }
                if ghost.used_resurrection_stones.contains(&stone_id) {
                    return Err(RevivalError::StoneAlreadyUsed(stone_id, ghost_player_id));
                }

                ghost.used_resurrection_stones.insert(stone_id);
                ghost.life_state = PlayerLifeState::Alive;
                let restored_health =
                    (tuning::RESURRECT_HEALTH as f32).min(ghost.effective_max_health());
                ghost.health = restored_health;
                let sanity_delta = if apply_shadow_penalty {
                    let delta = tuning::REVIVE_SHADOW_SANITY_PENALTY as f32;
                    ghost.adjust_sanity(delta);
                    delta
                } else {
                    0.0
                };

                Ok(RevivalOutcome {
                    revived_player_id: ghost_player_id,
                    source,
                    restored_health,
                    new_health_penalty: ghost.health_penalty,
                    reviver_sanity_bonus: 0.0,
                    target_sanity_delta: sanity_delta,
                })
            }
        }
    }

    pub fn write_to_hasher(&self, h: &mut DigestHasher) {
        h.write_u32(self.active_channels.len() as u32);
        for (&rev_id, ch) in &self.active_channels {
            h.write_u32(rev_id);
            h.write_u32(ch.ghost_player_id);
            h.write_f32(ch.elapsed_s);
            h.write_f32(ch.duration_s);
        }
    }
}

// ============================================================================
// 5. VersionedSharedChest — Monotonic CAS Conflict Arbitration
// ============================================================================

/// Single slot inside a shared `treasurechest` or `cookpot`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ContainerSlot {
    pub item: Option<RaidItemKind>,
    pub count: u16,
    /// Preserved item durability/uses (0 for non-durable or empty slots).
    #[serde(default)]
    pub uses: u16,
    /// Preserved food freshness in permille `[1..=1000]` (0 for non-perishable or empty slots).
    #[serde(default)]
    pub freshness_permille: u16,
}

impl ContainerSlot {
    pub const fn empty() -> Self {
        Self {
            item: None,
            count: 0,
            uses: 0,
            freshness_permille: 0,
        }
    }

    pub const fn new(item: RaidItemKind, count: u16) -> Self {
        if count == 0 {
            Self::empty()
        } else {
            Self {
                item: Some(item),
                count,
                uses: item.default_uses(),
                freshness_permille: item.default_freshness_permille(),
            }
        }
    }

    pub const fn with_metadata(
        item: RaidItemKind,
        count: u16,
        uses: u16,
        freshness_permille: u16,
    ) -> Self {
        if count == 0 {
            Self::empty()
        } else {
            Self {
                item: Some(item),
                count,
                uses,
                freshness_permille,
            }
        }
    }
}

/// Mutation requested against a `VersionedSharedChest`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContainerOpKind {
    Deposit { item: RaidItemKind, count: u16 },
    Withdraw { item: RaidItemKind, count: u16 },
}

/// Client-submitted CAS container operation sorted in canonical `(target_tick, player_id, client_seq)` order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerOp {
    pub target_tick: u64,
    pub player_id: u32,
    pub client_seq: u64,
    pub client_op_id: u64,
    pub container_id: u32,
    pub slot: usize,
    pub expected_version: u64,
    pub op: ContainerOpKind,
}

/// Explicit rejection reason for a losing or invalid container mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ContainerConflictReason {
    VersionMismatch = 0,
    ContainerNotFound = 1,
    InvalidSlot = 2,
    ZeroCount = 3,
    GhostCannotMutate = 4,
    InsufficientPlayerItems = 5,
    InsufficientChestItems = 6,
    SlotItemMismatch = 7,
    SlotCapacityExceeded = 8,
}

/// Rejection notice carrying refreshed authoritative state for the losing client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerConflict {
    pub container_id: u32,
    pub client_op_id: u64,
    pub player_id: u32,
    pub expected_version: u64,
    pub server_version: u64,
    pub reason: ContainerConflictReason,
    pub authoritative_slots: Vec<ContainerSlot>,
}

/// Result of applying a CAS container operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContainerOpResult {
    Committed {
        container_id: u32,
        client_op_id: u64,
        player_id: u32,
        new_version: u64,
        slot: usize,
    },
    Conflict(ContainerConflict),
}

/// Shared `treasurechest` / `cookpot` with monotonic `version: u64` CAS arbitration.
/// Guarantees strict item conservation (0 duplication, 0 silent loss) under simultaneous multi-client mutations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VersionedSharedChest {
    pub container_id: u32,
    pub version: u64,
    pub x: f32,
    pub z: f32,
    pub slots: Vec<ContainerSlot>,
}

impl VersionedSharedChest {
    pub fn new(container_id: u32, x: f32, z: f32, slot_count: usize) -> Self {
        Self {
            container_id,
            version: 0,
            x,
            z,
            slots: vec![ContainerSlot::empty(); slot_count.max(1)],
        }
    }

    /// Seeds initial worldgen/camp items into a slot, advancing `version += 1`.
    pub fn seed_slot(&mut self, slot: usize, item: RaidItemKind, count: u16) -> bool {
        if slot >= self.slots.len() || count == 0 || count > item.max_stack() {
            return false;
        }
        self.slots[slot] = ContainerSlot::new(item, count);
        self.version += 1;
        true
    }

    /// Executes a single atomic CAS deposit/withdraw against a player's inventory.
    pub fn apply_op(
        &mut self,
        op: &ContainerOp,
        player_inventory: &mut BTreeMap<RaidItemKind, u32>,
        player_alive: bool,
    ) -> ContainerOpResult {
        let make_conflict = |chest: &Self, reason: ContainerConflictReason| {
            ContainerOpResult::Conflict(ContainerConflict {
                container_id: chest.container_id,
                client_op_id: op.client_op_id,
                player_id: op.player_id,
                expected_version: op.expected_version,
                server_version: chest.version,
                reason,
                authoritative_slots: chest.slots.clone(),
            })
        };

        if op.container_id != self.container_id {
            return make_conflict(self, ContainerConflictReason::ContainerNotFound);
        }
        if !player_alive {
            return make_conflict(self, ContainerConflictReason::GhostCannotMutate);
        }
        if op.expected_version != self.version {
            return make_conflict(self, ContainerConflictReason::VersionMismatch);
        }
        if op.slot >= self.slots.len() {
            return make_conflict(self, ContainerConflictReason::InvalidSlot);
        }

        match op.op {
            ContainerOpKind::Deposit { item, count } => {
                if count == 0 {
                    return make_conflict(self, ContainerConflictReason::ZeroCount);
                }
                let owned = player_inventory.get(&item).copied().unwrap_or(0);
                if owned < u32::from(count) {
                    return make_conflict(self, ContainerConflictReason::InsufficientPlayerItems);
                }
                let slot = self.slots[op.slot];
                match slot.item {
                    Some(existing) if existing != item => {
                        return make_conflict(self, ContainerConflictReason::SlotItemMismatch);
                    }
                    Some(_) => {
                        let new_count = slot.count.saturating_add(count);
                        if new_count > item.max_stack() {
                            return make_conflict(
                                self,
                                ContainerConflictReason::SlotCapacityExceeded,
                            );
                        }
                        self.slots[op.slot].count = new_count;
                    }
                    None => {
                        if count > item.max_stack() {
                            return make_conflict(
                                self,
                                ContainerConflictReason::SlotCapacityExceeded,
                            );
                        }
                        self.slots[op.slot] = ContainerSlot::new(item, count);
                    }
                }
                let remaining = owned - u32::from(count);
                if remaining == 0 {
                    player_inventory.remove(&item);
                } else {
                    player_inventory.insert(item, remaining);
                }
                self.version += 1;
                ContainerOpResult::Committed {
                    container_id: self.container_id,
                    client_op_id: op.client_op_id,
                    player_id: op.player_id,
                    new_version: self.version,
                    slot: op.slot,
                }
            }
            ContainerOpKind::Withdraw { item, count } => {
                if count == 0 {
                    return make_conflict(self, ContainerConflictReason::ZeroCount);
                }
                let slot = self.slots[op.slot];
                match slot.item {
                    Some(existing) if existing == item => {
                        if slot.count < count {
                            return make_conflict(
                                self,
                                ContainerConflictReason::InsufficientChestItems,
                            );
                        }
                        let left = slot.count - count;
                        self.slots[op.slot] = if left == 0 {
                            ContainerSlot::empty()
                        } else {
                            ContainerSlot::with_metadata(
                                item,
                                left,
                                slot.uses,
                                slot.freshness_permille,
                            )
                        };
                        *player_inventory.entry(item).or_insert(0) += u32::from(count);
                        self.version += 1;
                        ContainerOpResult::Committed {
                            container_id: self.container_id,
                            client_op_id: op.client_op_id,
                            player_id: op.player_id,
                            new_version: self.version,
                            slot: op.slot,
                        }
                    }
                    Some(_) => make_conflict(self, ContainerConflictReason::SlotItemMismatch),
                    None => make_conflict(self, ContainerConflictReason::InsufficientChestItems),
                }
            }
        }
    }

    /// Arbitrates a simultaneous batch of multi-client operations in canonical deterministic
    /// `(target_tick, player_id, client_seq, client_op_id)` order.
    pub fn arbitrate_batch(
        &mut self,
        ops: &[ContainerOp],
        inventories: &mut BTreeMap<u32, BTreeMap<RaidItemKind, u32>>,
        alive_flags: &BTreeMap<u32, bool>,
    ) -> Vec<ContainerOpResult> {
        let mut sorted: Vec<ContainerOp> = ops.to_vec();
        sorted.sort_by_key(|o| (o.target_tick, o.player_id, o.client_seq, o.client_op_id));

        let mut results = Vec::with_capacity(sorted.len());
        for op in &sorted {
            let alive = alive_flags.get(&op.player_id).copied().unwrap_or(false);
            match inventories.get_mut(&op.player_id) {
                Some(inv) => results.push(self.apply_op(op, inv, alive)),
                None if alive => {
                    let mut staged = BTreeMap::new();
                    let res = self.apply_op(op, &mut staged, true);
                    if !staged.is_empty() {
                        inventories.insert(op.player_id, staged);
                    }
                    results.push(res);
                }
                None => {
                    let mut empty = BTreeMap::new();
                    results.push(self.apply_op(op, &mut empty, false));
                }
            }
        }
        results
    }

    /// Total items currently stored inside this chest, keyed deterministically.
    pub fn item_totals(&self) -> BTreeMap<RaidItemKind, u32> {
        let mut totals = BTreeMap::new();
        for slot in &self.slots {
            if let Some(item) = slot.item {
                if slot.count > 0 {
                    *totals.entry(item).or_insert(0) += u32::from(slot.count);
                }
            }
        }
        totals
    }

    pub fn write_to_hasher(&self, h: &mut DigestHasher) {
        h.write_u32(self.container_id);
        h.write_u64(self.version);
        h.write_f32(self.x);
        h.write_f32(self.z);
        h.write_u32(self.slots.len() as u32);
        for slot in &self.slots {
            match slot.item {
                Some(item) => {
                    h.write_u8(1);
                    h.write_u16(item as u16);
                    h.write_u16(slot.count);
                    h.write_u16(slot.uses);
                    h.write_u16(slot.freshness_permille);
                }
                None => {
                    h.write_u8(0);
                    h.write_u16(0);
                    h.write_u16(0);
                    h.write_u16(0);
                    h.write_u16(0);
                }
            }
        }
    }
}

/// Computes exact conserved item counts across all shared chests, player inventories, and ground loot.
pub fn global_item_conservation_totals(
    chests: &BTreeMap<u32, VersionedSharedChest>,
    players: &BTreeMap<u32, RaidPlayerState>,
    ground_loot: &[LootDrop],
) -> BTreeMap<RaidItemKind, u32> {
    let mut totals = BTreeMap::new();
    for chest in chests.values() {
        for (item, count) in chest.item_totals() {
            *totals.entry(item).or_insert(0) += count;
        }
    }
    for player in players.values() {
        for (&item, &count) in &player.inventory {
            if count > 0 {
                *totals.entry(item).or_insert(0) += count;
            }
        }
    }
    for drop in ground_loot {
        if drop.count > 0 {
            *totals.entry(drop.item).or_insert(0) += u32::from(drop.count);
        }
    }
    totals
}

// ============================================================================
// 6. Composite BossRaidWorld & Deterministic `boss_raid_digest()`
// ============================================================================

/// Summary of events produced during one authoritative tick of `BossRaidWorld`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BossRaidTickReport {
    pub tick: u64,
    pub hound_events: Vec<HoundWaveEvent>,
    pub deerclops_events: Vec<DeerclopsEvent>,
    pub bearger_events: Vec<BeargerEvent>,
    pub revivals: Vec<RevivalOutcome>,
    pub container_results: Vec<ContainerOpResult>,
}

/// Complete authoritative Stage 4 (`v0.8`) Boss, Raid, Revival & Shared-Container simulation world.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BossRaidWorld {
    pub seed: u64,
    pub tick: u64,
    pub day: u32,
    pub season: SeasonKind,
    pub time_scale: f32,
    pub players: BTreeMap<u32, RaidPlayerState>,
    pub hound_scheduler: HoundWaveScheduler,
    pub deerclops: Option<DeerclopsStateGraph>,
    pub bearger: Option<BeargerStateGraph>,
    pub revival_manager: RevivalManager,
    pub chests: BTreeMap<u32, VersionedSharedChest>,
    pub structures: BTreeMap<u32, CampStructure>,
    pub ground_loot: Vec<LootDrop>,
}

impl BossRaidWorld {
    pub fn new(seed: u64, day: u32, season: SeasonKind) -> Self {
        Self {
            seed,
            tick: 0,
            day,
            season,
            time_scale: 1.0,
            players: BTreeMap::new(),
            hound_scheduler: HoundWaveScheduler::new(seed, 30.0),
            deerclops: None,
            bearger: None,
            revival_manager: RevivalManager::new(),
            chests: BTreeMap::new(),
            structures: BTreeMap::new(),
            ground_loot: Vec::new(),
        }
    }

    pub fn add_player(&mut self, player: RaidPlayerState) {
        self.players.insert(player.player_id, player);
    }

    pub fn spawn_deerclops(&mut self, entity_id: u32, x: f32, z: f32) {
        self.deerclops = Some(DeerclopsStateGraph::new(entity_id, x, z));
    }

    pub fn spawn_bearger(&mut self, entity_id: u32, x: f32, z: f32) {
        self.bearger = Some(BeargerStateGraph::new(entity_id, x, z, self.seed));
    }

    pub fn add_chest(&mut self, chest: VersionedSharedChest) {
        self.chests.insert(chest.container_id, chest);
    }

    pub fn add_structure(&mut self, structure: CampStructure) {
        self.structures.insert(structure.structure_id, structure);
    }

    /// Arbitrates a simultaneous batch of multi-client container ops across all shared chests
    /// in canonical `(target_tick, player_id, client_seq, client_op_id)` order.
    pub fn arbitrate_container_ops(&mut self, ops: &[ContainerOp]) -> Vec<ContainerOpResult> {
        let mut sorted: Vec<ContainerOp> = ops.to_vec();
        sorted.sort_by_key(|o| (o.target_tick, o.player_id, o.client_seq, o.client_op_id));

        let mut results = Vec::with_capacity(sorted.len());
        for op in &sorted {
            let Some(chest) = self.chests.get_mut(&op.container_id) else {
                results.push(ContainerOpResult::Conflict(ContainerConflict {
                    container_id: op.container_id,
                    client_op_id: op.client_op_id,
                    player_id: op.player_id,
                    expected_version: op.expected_version,
                    server_version: 0,
                    reason: ContainerConflictReason::ContainerNotFound,
                    authoritative_slots: Vec::new(),
                }));
                continue;
            };
            let Some(player) = self.players.get_mut(&op.player_id) else {
                results.push(ContainerOpResult::Conflict(ContainerConflict {
                    container_id: op.container_id,
                    client_op_id: op.client_op_id,
                    player_id: op.player_id,
                    expected_version: op.expected_version,
                    server_version: chest.version,
                    reason: ContainerConflictReason::GhostCannotMutate,
                    authoritative_slots: chest.slots.clone(),
                }));
                continue;
            };
            let alive = player.is_alive();
            results.push(chest.apply_op(op, &mut player.inventory, alive));
        }
        results
    }

    /// Applies player attack damage to Deerclops and spawns its deterministic death drops into `ground_loot`.
    pub fn player_attack_deerclops(
        &mut self,
        attacker_player_id: u32,
        damage: f32,
    ) -> Vec<DeerclopsEvent> {
        let Some((px, pz)) = self
            .players
            .get(&attacker_player_id)
            .filter(|p| p.can_perform_living_action())
            .map(|p| (p.x, p.z))
        else {
            return Vec::new();
        };
        let Some(boss) = self.deerclops.as_mut() else {
            return Vec::new();
        };
        let events = boss.apply_damage(attacker_player_id, damage, self.tick);
        if boss.state != DeerclopsState::Dead
            && damage.is_finite()
            && damage > 0.0
            && distance(boss.x, boss.z, px, pz) <= tuning::DEERCLOPS_AOE_RANGE as f32 * 2.0
        {
            boss.lose_target_timer_s = 0.0;
        }
        for ev in &events {
            if let DeerclopsEvent::Slain { drops, .. } = ev {
                self.ground_loot.extend(drops.iter().cloned());
            }
        }
        events
    }

    /// Applies player attack damage to Bearger and spawns its deterministic death drops into `ground_loot`.
    pub fn player_attack_bearger(
        &mut self,
        attacker_player_id: u32,
        damage: f32,
    ) -> Vec<BeargerEvent> {
        let can_attack = self
            .players
            .get(&attacker_player_id)
            .is_some_and(|p| p.can_perform_living_action());
        if !can_attack {
            return Vec::new();
        }
        let Some(boss) = self.bearger.as_mut() else {
            return Vec::new();
        };
        let events = boss.apply_damage(attacker_player_id, damage, self.tick);
        for ev in &events {
            if let BeargerEvent::Slain { drops, .. } = ev {
                self.ground_loot.extend(drops.iter().cloned());
            }
        }
        events
    }

    /// Applies player attack damage to a hound, depositing drops into `ground_loot` and applying chill burst on IceHound death.
    pub fn player_attack_hound(
        &mut self,
        attacker_player_id: u32,
        hound_id: u32,
        damage: f32,
    ) -> Option<HoundDeathOutcome> {
        let can_attack = self
            .players
            .get(&attacker_player_id)
            .is_some_and(|p| p.can_perform_living_action());
        if !can_attack {
            return None;
        }
        let outcome =
            self.hound_scheduler
                .apply_damage_to_hound(hound_id, attacker_player_id, damage)?;
        self.ground_loot.extend(outcome.drops.iter().cloned());
        if let HoundDeathEffect::ChillBurst { x, z, radius, .. } = outcome.death_effect {
            for player in self.players.values_mut() {
                if player.is_alive() && distance(player.x, player.z, x, z) <= radius {
                    player.apply_freeze();
                }
            }
        }
        Some(outcome)
    }

    /// Advances the entire Stage 4 simulation deterministically by one tick of `dt` seconds.
    pub fn step_tick(&mut self, dt: f32, container_ops: &[ContainerOp]) -> BossRaidTickReport {
        if !dt.is_finite() || dt < 0.0 {
            return BossRaidTickReport {
                tick: self.tick,
                ..Default::default()
            };
        }
        self.tick += 1;
        let mut report = BossRaidTickReport {
            tick: self.tick,
            ..Default::default()
        };

        // 1. Shared container CAS conflict arbitration in canonical order.
        if !container_ops.is_empty() {
            report.container_results = self.arbitrate_container_ops(container_ops);
        }

        // 2. Player status timers + sanity auras (bosses + nearby ghosts).
        let player_ids: Vec<u32> = self.players.keys().copied().collect();
        let mut sanity_deltas: BTreeMap<u32, f32> = BTreeMap::new();
        for &pid in &player_ids {
            let ghost_rate = ghost_sanity_drain_rate(pid, &self.players);
            let mut total_rate = ghost_rate;
            if let Some(p) = self.players.get(&pid) {
                if p.is_alive() {
                    if let Some(dc) = &self.deerclops {
                        total_rate += dc.sanity_aura_at(p.x, p.z);
                    }
                    if let Some(bg) = &self.bearger {
                        total_rate += bg.sanity_aura_at(p.x, p.z);
                    }
                }
            }
            sanity_deltas.insert(pid, (total_rate as f32) * dt);
        }
        for (&pid, &delta) in &sanity_deltas {
            if let Some(p) = self.players.get_mut(&pid) {
                p.step_status_timers(dt);
                p.adjust_sanity(delta);
            }
        }

        // 3. Snapshot living/ghost player views & blocked structure circles.
        let views: Vec<TargetPlayerView> =
            self.players.values().map(RaidPlayerState::as_target_view).collect();
        let blocked: Vec<(f32, f32, f32)> = self
            .structures
            .values()
            .filter(|s| s.alive)
            .map(|s| (s.x, s.z, s.radius))
            .collect();

        // 4. Hound Wave Scheduler step + damage application.
        report.hound_events = self.hound_scheduler.step(
            dt,
            self.day,
            self.season,
            self.time_scale,
            &views,
            &blocked,
        );
        for ev in &report.hound_events {
            if let HoundWaveEvent::HoundAttack {
                target_player_id,
                raw_damage,
                ..
            } = *ev
            {
                if let Some(p) = self.players.get_mut(&target_player_id) {
                    p.apply_damage(raw_damage, true);
                }
            }
        }

        // 5. Deerclops StateGraph step + damage/freeze application.
        let updated_views: Vec<TargetPlayerView> =
            self.players.values().map(RaidPlayerState::as_target_view).collect();
        if let Some(dc) = self.deerclops.as_mut() {
            report.deerclops_events = dc.step(dt, &updated_views, &mut self.structures);
            for ev in &report.deerclops_events {
                if let DeerclopsEvent::IceSwipeHitPlayer {
                    player_id,
                    hp_damage,
                    frozen,
                    ..
                } = *ev
                {
                    if let Some(p) = self.players.get_mut(&player_id) {
                        p.apply_damage(hp_damage, false);
                        if frozen {
                            p.apply_freeze();
                        }
                    }
                }
            }
        }

        // 6. Bearger StateGraph step + damage/sleep/fur shed application.
        let updated_views_bg: Vec<TargetPlayerView> =
            self.players.values().map(RaidPlayerState::as_target_view).collect();
        if let Some(bg) = self.bearger.as_mut() {
            report.bearger_events =
                bg.step(dt, self.season, &updated_views_bg, &mut self.structures);
            for ev in &report.bearger_events {
                match ev {
                    BeargerEvent::FurShed { drop } => {
                        self.ground_loot.push(drop.clone());
                    }
                    BeargerEvent::SwipeHitPlayer {
                        player_id,
                        hp_damage,
                        ..
                    }
                    | BeargerEvent::GroundPoundHitPlayer {
                        player_id,
                        hp_damage,
                        ..
                    } => {
                        if let Some(p) = self.players.get_mut(player_id) {
                            p.apply_damage(*hp_damage, false);
                        }
                    }
                    BeargerEvent::YawnSleepApplied {
                        player_id,
                        sleep_time_s,
                    } => {
                        if let Some(p) = self.players.get_mut(player_id) {
                            p.apply_yawn_sleep(*sleep_time_s);
                        }
                    }
                    _ => {}
                }
            }
        }

        // 7. Co-op revival channels step.
        report.revivals = self.revival_manager.step_channels(dt, &mut self.players);

        report
    }

    pub fn conservation_totals(&self) -> BTreeMap<RaidItemKind, u32> {
        global_item_conservation_totals(&self.chests, &self.players, &self.ground_loot)
    }

    /// Computes a deterministic, SipHash-free 128-bit digest of the entire Stage 4 simulation state.
    pub fn boss_raid_digest(&self) -> [u8; 16] {
        let mut h = DigestHasher::new();
        h.write_u64(self.seed);
        h.write_u64(self.tick);
        h.write_u32(self.day);
        h.write_u8(self.season as u8);
        h.write_f32(self.time_scale);

        h.write_u32(self.players.len() as u32);
        for player in self.players.values() {
            player.write_to_hasher(&mut h);
        }

        self.hound_scheduler.write_to_hasher(&mut h);

        match &self.deerclops {
            Some(dc) => {
                h.write_u8(1);
                dc.write_to_hasher(&mut h);
            }
            None => h.write_u8(0),
        }

        match &self.bearger {
            Some(bg) => {
                h.write_u8(1);
                bg.write_to_hasher(&mut h);
            }
            None => h.write_u8(0),
        }

        self.revival_manager.write_to_hasher(&mut h);

        h.write_u32(self.chests.len() as u32);
        for chest in self.chests.values() {
            chest.write_to_hasher(&mut h);
        }

        h.write_u32(self.structures.len() as u32);
        for structure in self.structures.values() {
            h.write_u32(structure.structure_id);
            h.write_str(&structure.prefab);
            h.write_f32(structure.x);
            h.write_f32(structure.z);
            h.write_f32(structure.hp);
            h.write_f32(structure.max_hp);
            h.write_u8(u8::from(structure.alive));
            h.write_f32(structure.radius);
        }

        h.write_u32(self.ground_loot.len() as u32);
        for drop in &self.ground_loot {
            h.write_u16(drop.item as u16);
            h.write_u16(drop.count);
            h.write_f32(drop.x);
            h.write_f32(drop.z);
        }

        let d = h.finish();
        let mut bytes = [0u8; 16];
        bytes[..8].copy_from_slice(&d.lo.to_le_bytes());
        bytes[8..].copy_from_slice(&d.hi.to_le_bytes());
        bytes
    }

    pub fn boss_raid_digest_hex(&self) -> String {
        self.boss_raid_digest()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

/// Free-function helper returning the deterministic 128-bit digest of `BossRaidWorld`.
pub fn boss_raid_digest(world: &BossRaidWorld) -> [u8; 16] {
    world.boss_raid_digest()
}

// ============================================================================
// Comprehensive Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_55_stage4_oracle_constants_match_exact_dst_values() {
        let entries = v08_tuning_entries();
        assert_eq!(entries.len(), V08_ORACLE_CONSTANT_COUNT);
        assert_eq!(entries.len(), 55);
        assert_eq!(tuning::v08_tuning_entries(), entries);

        let map: BTreeMap<&'static str, f64> = entries.iter().copied().collect();
        assert_eq!(map.len(), 55, "all 55 oracle keys must be unique");

        let expected: [(&str, f64); 55] = [
            // 1.1 Deerclops (9)
            ("DEERCLOPS_HEALTH", 4000.0),
            ("DEERCLOPS_DAMAGE", 150.0),
            ("DEERCLOPS_DAMAGE_PLAYER_PERCENT", 0.5),
            ("DEERCLOPS_ATTACK_PERIOD", 4.0),
            ("DEERCLOPS_ATTACK_RANGE", 8.0),
            ("DEERCLOPS_AOE_RANGE", 12.0),
            ("DEERCLOPS_AOE_SCALE", 0.8),
            ("DEERCLOPS_ATTACKS_PER_SEASON", 4.0),
            ("DEERCLOPS_LOSE_TARGET_PERIOD", 60.0),
            // 1.2 Bearger (15)
            ("BEARGER_HEALTH", 6000.0),
            ("BEARGER_DAMAGE", 175.0),
            ("BEARGER_ATTACK_PERIOD", 3.0),
            ("BEARGER_ATTACK_RANGE", 5.0),
            ("BEARGER_MELEE_RANGE", 6.0),
            ("BEARGER_CALM_WALK_SPEED", 3.0),
            ("BEARGER_ANGRY_WALK_SPEED", 6.0),
            ("BEARGER_RUN_SPEED", 10.0),
            ("BEARGER_NORMAL_GROUNDPOUND_COOLDOWN", 10.0),
            ("BEARGER_YAWN_COOLDOWN", 14.0),
            ("BEARGER_YAWN_RANGE", 25.0),
            ("BEARGER_YAWN_SLEEPTIME", 10.0),
            ("BEARGER_STOLEN_TARGETS_FOR_AGRO", 3.0),
            ("BEARGER_DISGRUNTLE_TIME", 30.0),
            ("BEARGER_MAX_CHASE_TIME", 9.5),
            // 1.3 Hound Waves (13)
            ("HOUND_HEALTH", 150.0),
            ("HOUND_DAMAGE", 20.0),
            ("HOUND_ATTACK_PERIOD", 2.0),
            ("HOUND_SPEED", 10.0),
            ("HOUND_TARGET_DIST", 20.0),
            ("FIREHOUND_HEALTH", 100.0),
            ("FIREHOUND_DAMAGE", 30.0),
            ("FIREHOUND_ATTACK_PERIOD", 2.0),
            ("FIREHOUND_SPEED", 10.0),
            ("ICEHOUND_HEALTH", 100.0),
            ("ICEHOUND_DAMAGE", 30.0),
            ("ICEHOUND_ATTACK_PERIOD", 2.0),
            ("ICEHOUND_SPEED", 10.0),
            // 1.4 Revival, Ghost & Penalty (10)
            ("REVIVE_HEALTH_PENALTY_AS_MULTIPLE_OF_EFFIGY", 1.0),
            ("REVIVE_HEALTH_PENALTY", 0.25),
            ("REVIVE_CORPSE_ACTION_TIME", 6.0),
            ("REVIVE_OTHER_SANITY_BONUS", 80.0),
            ("REVIVE_SHADOW_SANITY_PENALTY", -40.0),
            ("EFFIGY_HEALTH_PENALTY", 40.0),
            ("RESURRECT_HEALTH", 50.0),
            ("HEART_HEALTH_PENALTY", 0.125),
            ("MAXIMUM_HEALTH_PENALTY", 0.75),
            ("MAXIMUM_SANITY_PENALTY", 0.9),
            // 1.5 Sanity Auras & Freeze Coupling (8)
            ("SANITYAURA_HUGE", 6.666666666666667),
            ("SANITYAURA_LARGE", 1.6666666666666667),
            ("SANITYAURA_MED", 0.6666666666666666),
            ("SANITY_AURA_SEACH_RANGE", 20.0),
            ("SANITY_GHOST_PLAYER_DRAIN", -0.05555555555555555),
            ("MAX_SANITY_GHOST_PLAYER_DRAIN_MULT", 3.0),
            ("PLAYER_FREEZE_WEAR_OFF_TIME", 3.0),
            ("FREEZING_KILL_TIME", 120.0),
        ];

        for (key, val) in expected {
            let got = *map.get(key).unwrap_or_else(|| panic!("missing oracle key {key}"));
            assert!(
                (got - val).abs() <= 1e-15,
                "oracle mismatch for {key}: got {got}, expected {val}"
            );
        }
        assert!((DeerclopsStateGraph::player_damage() - 75.0).abs() <= 1e-5);
        assert!((DeerclopsStateGraph::structure_damage() - 150.0).abs() <= 1e-5);
    }

    #[test]
    fn hound_wave_day_escalation_and_full_lifecycle() {
        let mut sched = HoundWaveScheduler::new(42, 1.0);
        assert_eq!(sched.state, HoundWaveState::Idle);

        // Tier 1 (Days 1-10): 2-3 standard hounds only, 60s warning.
        let tier1 = sched.plan_wave(5, SeasonKind::Autumn, 2);
        assert_eq!(tier1.tier, 1);
        assert_eq!(tier1.warning_s, 60);
        assert!((2..=3).contains(&tier1.pack.len()));
        assert!(tier1.pack.iter().all(|k| *k == HoundKind::Hound));

        // Tier 2 (Days 11-25): 3-5 hounds, 1 seasonal elemental hound, 45s warning.
        let tier2_winter = sched.plan_wave(18, SeasonKind::Winter, 2);
        assert_eq!(tier2_winter.tier, 2);
        assert_eq!(tier2_winter.warning_s, 45);
        assert!((3..=5).contains(&tier2_winter.pack.len()));
        assert_eq!(
            tier2_winter
                .pack
                .iter()
                .filter(|k| **k == HoundKind::IceHound)
                .count(),
            1
        );

        let tier2_summer = sched.plan_wave(20, SeasonKind::Summer, 2);
        assert_eq!(
            tier2_summer
                .pack
                .iter()
                .filter(|k| **k == HoundKind::FireHound)
                .count(),
            1
        );

        // Tier 3 (Days 26+): 5-8 hounds, >= 2 elemental hounds scaled by player count, 30s warning.
        let tier3 = sched.plan_wave(35, SeasonKind::Summer, 3);
        assert_eq!(tier3.tier, 3);
        assert_eq!(tier3.warning_s, 30);
        assert!((5..=8).contains(&tier3.pack.len()));
        assert!(
            tier3
                .pack
                .iter()
                .filter(|k| **k == HoundKind::FireHound)
                .count()
                >= 2
        );

        // Full lifecycle Idle -> Warning (with bark telegraphs) -> Spawning -> Active -> Cooldown -> Idle.
        let players = [
            TargetPlayerView {
                player_id: 1,
                x: 0.0,
                z: 0.0,
                alive: true,
                armor: ArmorKind::ArmorWood,
            },
            TargetPlayerView {
                player_id: 2,
                x: 2.0,
                z: 0.0,
                alive: true,
                armor: ArmorKind::ArmorGrass,
            },
        ];
        let blocked = [(0.0, 0.0, 2.0)];

        let mut barks = 0u32;
        let mut spawned = 0usize;
        // Step Idle -> Warning
        sched.step(1.0, 15, SeasonKind::Winter, 1.0, &players, &blocked);
        assert_eq!(sched.state, HoundWaveState::Warning);

        // Advance through 45s warning and collect bark telegraphs
        for _ in 0..90 {
            let evs = sched.step(0.5, 15, SeasonKind::Winter, 1.0, &players, &blocked);
            for ev in evs {
                if matches!(ev, HoundWaveEvent::BarkTelegraph { .. }) {
                    barks += 1;
                }
            }
            if sched.state == HoundWaveState::Spawning {
                break;
            }
        }
        assert_eq!(sched.state, HoundWaveState::Spawning);
        assert!(barks >= 3, "expected multiple bark telegraphs during warning, got {barks}");

        // Advance through Spawning -> Active, verifying spawn ring distance [18, 24]
        for _ in 0..40 {
            let evs = sched.step(0.5, 15, SeasonKind::Winter, 1.0, &players, &blocked);
            for ev in evs {
                if let HoundWaveEvent::HoundSpawned {
                    x,
                    z,
                    target_player_id,
                    ..
                } = ev
                {
                    spawned += 1;
                    let tp = players.iter().find(|p| p.player_id == target_player_id).unwrap();
                    let d = distance(x, z, tp.x, tp.z);
                    assert!(
                        (17.99..=24.01).contains(&d),
                        "hound spawned outside 18..24 ring: d={d}"
                    );
                }
            }
            if sched.state == HoundWaveState::Active {
                break;
            }
        }
        assert_eq!(sched.state, HoundWaveState::Active);
        assert!((3..=5).contains(&spawned));

        // Kill every hound and verify drops & elemental chill burst
        let hound_ids: Vec<(u32, HoundKind)> = sched
            .active_hounds
            .iter()
            .map(|h| (h.hound_id, h.kind))
            .collect();
        let mut saw_ice_chill = false;
        for (hid, kind) in hound_ids {
            let outcome = sched
                .apply_damage_to_hound(hid, 1, kind.max_health() + 10.0)
                .expect("hound should die");
            assert_eq!(outcome.drops.len(), 2);
            assert_eq!(outcome.drops[0].item, RaidItemKind::MonsterMeat);
            match kind {
                HoundKind::Hound => {
                    assert_eq!(outcome.drops[1].item, RaidItemKind::Houndstooth);
                    assert_eq!(outcome.death_effect, HoundDeathEffect::None);
                }
                HoundKind::IceHound => {
                    assert_eq!(outcome.drops[1].item, RaidItemKind::BlueGem);
                    assert!(matches!(
                        outcome.death_effect,
                        HoundDeathEffect::ChillBurst { freeze_wear_off_s, .. }
                            if (freeze_wear_off_s - 3.0).abs() <= 1e-5
                    ));
                    saw_ice_chill = true;
                }
                HoundKind::FireHound => {
                    assert_eq!(outcome.drops[1].item, RaidItemKind::RedGem);
                    assert!(matches!(
                        outcome.death_effect,
                        HoundDeathEffect::HeatBurst { .. }
                    ));
                }
            }
        }
        assert!(saw_ice_chill, "Winter tier-2 wave must include an IceHound");

        // Next step clears wave -> Cooldown -> Idle
        let clear_evs = sched.step(0.1, 15, SeasonKind::Winter, 1.0, &players, &blocked);
        assert!(clear_evs
            .iter()
            .any(|e| matches!(e, HoundWaveEvent::WaveCleared { wave_index: 1 })));
        assert_eq!(sched.state, HoundWaveState::Cooldown);
        assert_eq!(sched.total_waves_cleared, 1);

        sched.step(125.0, 15, SeasonKind::Winter, 1.0, &players, &blocked);
        assert_eq!(sched.state, HoundWaveState::Idle);
    }

    #[test]
    fn deerclops_multi_phase_coop_kill_loot_and_sanity_aura() {
        let mut world = BossRaidWorld::new(77, 30, SeasonKind::Winter);
        let mut p1 = RaidPlayerState::new(1, 0.0, 0.0);
        p1.armor = ArmorKind::ArmorWood; // 80% absorption
        let mut p2 = RaidPlayerState::new(2, 10.0, 0.0); // Outer AoE ring (8 < 10 <= 12)
        p2.armor = ArmorKind::None;
        world.add_player(p1);
        world.add_player(p2);

        world.add_structure(CampStructure::new(100, "firepit", 4.0, 0.0, 150.0));
        world.spawn_deerclops(500, 1.0, 0.0);
        // Freeze hound scheduler during boss duel test
        world.hound_scheduler.state_timer_s = 9999.0;

        // Verify -SANITYAURA_HUGE inside 20-unit range and 0 outside
        let dc_ref = world.deerclops.as_ref().unwrap();
        let aura_close = dc_ref.sanity_aura_at(1.0, 0.0);
        assert!((aura_close - (-tuning::SANITYAURA_HUGE)).abs() <= 1e-12);
        assert_eq!(dc_ref.sanity_aura_at(25.0, 0.0), 0.0);
        assert_eq!(dc_ref.state, DeerclopsState::Patrol);

        // Step: Patrol -> AggroChase -> IceSwipeWindup -> IceSwipeHit
        let mut saw_swipe = false;
        let mut saw_structure_destroyed = false;
        for _ in 0..40 {
            let rep = world.step_tick(0.1, &[]);
            for ev in &rep.deerclops_events {
                match ev {
                    DeerclopsEvent::IceSwipeHitPlayer {
                        player_id: 1,
                        raw_damage,
                        hp_damage,
                        armor_absorbed,
                        outer_aoe: false,
                        ..
                    } => {
                        assert!((raw_damage - 75.0).abs() <= 1e-4);
                        assert!((hp_damage - 15.0).abs() <= 1e-4);
                        assert!((armor_absorbed - 60.0).abs() <= 1e-4);
                        saw_swipe = true;
                    }
                    DeerclopsEvent::StructureHit {
                        structure_id: 100,
                        damage,
                        destroyed,
                    } => {
                        assert!((damage - 150.0).abs() <= 1e-4);
                        if *destroyed {
                            saw_structure_destroyed = true;
                        }
                    }
                    _ => {}
                }
            }
            if saw_swipe {
                break;
            }
        }
        assert!(saw_swipe, "Deerclops must execute IceSwipeWindup -> IceSwipeHit");
        assert!(saw_structure_destroyed, "Deerclops AoE must deal 150 structure damage");
        assert!(world.players[&1].sanity < 200.0, "Deerclops sanity aura must drain living player sanity");

        // Co-op 2-player DPS pushes Deerclops through Phase2Enraged + Stagger to Dead.
        // P1 deals 2050 damage -> crosses 50% HP threshold -> Phase2Enraged + Stagger!
        let p1_evs = world.player_attack_deerclops(1, 2050.0);
        assert!(p1_evs
            .iter()
            .any(|e| matches!(e, DeerclopsEvent::EnteredEnragedPhase)));
        assert!(p1_evs.iter().any(|e| matches!(e, DeerclopsEvent::Staggered)));
        assert_eq!(world.deerclops.as_ref().unwrap().state, DeerclopsState::Stagger);
        assert_eq!(
            world.deerclops.as_ref().unwrap().phase,
            DeerclopsPhase::Phase2Enraged
        );
        assert!(
            (world.deerclops.as_ref().unwrap().effective_attack_period() - 3.0).abs() <= 1e-5
        );

        // Recover from Stagger -> AggroChase
        world.step_tick(1.5, &[]);
        assert_eq!(
            world.deerclops.as_ref().unwrap().state,
            DeerclopsState::AggroChase
        );

        // P2 finishes off remaining 1950 HP -> Dead + drops 1 deerclops_eyeball + 8 meat
        let kill_evs = world.player_attack_deerclops(2, 1950.0);
        let slain = kill_evs.iter().find_map(|e| match e {
            DeerclopsEvent::Slain {
                killed_by_player_id,
                drops,
                damage_by_player,
            } => Some((*killed_by_player_id, drops.clone(), damage_by_player.clone())),
            _ => None,
        });
        let (killer, drops, dmg_map) = slain.expect("Deerclops must emit Slain event");
        assert_eq!(killer, Some(2));
        assert_eq!(dmg_map.get(&1).copied(), Some(2050.0));
        assert_eq!(dmg_map.get(&2).copied(), Some(1950.0));
        assert!(world.deerclops.as_ref().unwrap().coop_kill_verified(2));
        assert_eq!(world.deerclops.as_ref().unwrap().sanity_aura_at(1.0, 0.0), 0.0);

        assert_eq!(drops.len(), 2);
        assert_eq!(drops[0].item, RaidItemKind::DeerclopsEyeball);
        assert_eq!(drops[0].item.prefab_name(), "deerclops_eyeball");
        assert_eq!(drops[0].count, 1);
        assert_eq!(drops[1].item, RaidItemKind::Meat);
        assert_eq!(drops[1].count, 8);
        assert_eq!(world.ground_loot.len(), 2);
    }

    #[test]
    fn deerclops_structure_smash_and_ghost_target_exclusion() {
        let mut dc = DeerclopsStateGraph::new(501, 0.0, 0.0);
        let mut structures = BTreeMap::new();
        structures.insert(7, CampStructure::new(7, "researchlab", 3.0, 0.0, 300.0));

        // Ghost player must NEVER be targeted.
        let ghost_only = [TargetPlayerView {
            player_id: 1,
            x: 2.0,
            z: 0.0,
            alive: false,
            armor: ArmorKind::None,
        }];
        dc.step(0.1, &ghost_only, &mut structures);
        assert_eq!(dc.target_player_id, None);
        assert_eq!(dc.state, DeerclopsState::StructureSmash);

        let evs = dc.step(0.1, &ghost_only, &mut structures);
        assert!(evs.iter().any(|e| matches!(
            e,
            DeerclopsEvent::StructureHit {
                structure_id: 7,
                damage,
                destroyed: false
            } if (*damage - 150.0).abs() <= 1e-4
        )));
        assert!((structures[&7].hp - 150.0).abs() <= 1e-4);
    }

    #[test]
    fn bearger_full_stategraph_forage_disgruntled_swipe_groundpound_yawn_hibernate_dead() {
        let mut bg = BeargerStateGraph::new(600, 0.0, 0.0, 99);
        let mut structures = BTreeMap::new();
        structures.insert(10, CampStructure::new(10, "cookpot", 4.0, 0.0, 175.0));

        // 1. Forage + fur shed after 45s
        assert_eq!(bg.state, BeargerState::Forage);
        let shed_evs = bg.step(45.0, SeasonKind::Autumn, &[], &mut structures);
        assert!(shed_evs.iter().any(|e| matches!(
            e,
            BeargerEvent::FurShed { drop } if drop.item == RaidItemKind::BeargerFur && drop.count >= 1
        )));

        // 2. Hibernate when calm (zero sanity aura while hibernating)
        assert!(bg.enter_hibernation().is_some());
        assert_eq!(bg.state, BeargerState::Hibernate);
        assert_eq!(bg.sanity_aura_at(0.0, 0.0), 0.0);

        // 3. 3 stolen targets trigger Disgruntled (BEARGER_STOLEN_TARGETS_FOR_AGRO = 3)
        assert!(bg.record_stolen_target().is_none());
        assert!(bg.record_stolen_target().is_none());
        assert!(matches!(
            bg.record_stolen_target(),
            Some(BeargerEvent::BecameDisgruntled)
        ));
        assert_eq!(bg.state, BeargerState::Disgruntled);
        assert!(bg.sanity_aura_at(0.0, 0.0) < -6.0);

        let players = [TargetPlayerView {
            player_id: 1,
            x: 3.0,
            z: 0.0,
            alive: true,
            armor: ArmorKind::ArmorWood,
        }];

        // 4. Disgruntled -> SwipeAttack (hits player with 175 raw / 35 hp after 80% armor)
        bg.step(0.1, SeasonKind::Autumn, &players, &mut structures);
        assert_eq!(bg.state, BeargerState::SwipeAttack);
        let swipe_evs = bg.step(0.1, SeasonKind::Autumn, &players, &mut structures);
        assert!(swipe_evs.iter().any(|e| matches!(
            e,
            BeargerEvent::SwipeHitPlayer {
                player_id: 1,
                raw_damage,
                hp_damage,
                ..
            } if (*raw_damage - 175.0).abs() <= 1e-4 && (*hp_damage - 35.0).abs() <= 1e-4
        )));
        assert_eq!(bg.state, BeargerState::Disgruntled);

        // 5. Disgruntled -> GroundPoundWindup -> GroundPoundHit (destroys 175-HP structure)
        bg.step(0.1, SeasonKind::Autumn, &players, &mut structures);
        assert_eq!(bg.state, BeargerState::GroundPoundWindup);
        bg.step(1.0, SeasonKind::Autumn, &players, &mut structures);
        assert_eq!(bg.state, BeargerState::GroundPoundHit);
        let gp_evs = bg.step(0.1, SeasonKind::Autumn, &players, &mut structures);
        assert!(gp_evs
            .iter()
            .any(|e| matches!(e, BeargerEvent::GroundPoundHitPlayer { player_id: 1, .. })));
        assert!(gp_evs.iter().any(|e| matches!(
            e,
            BeargerEvent::StructureHit {
                structure_id: 10,
                destroyed: true,
                ..
            }
        )));
        assert!(!structures[&10].alive);

        // 6. Damage Bearger below 85% HP -> triggers Yawn (10s sleep inside 25-unit range)
        bg.apply_damage(1, 1200.0, 10);
        bg.step(0.1, SeasonKind::Autumn, &players, &mut structures);
        assert_eq!(bg.state, BeargerState::Yawn);
        let yawn_evs = bg.step(0.1, SeasonKind::Autumn, &players, &mut structures);
        assert!(yawn_evs.iter().any(|e| matches!(
            e,
            BeargerEvent::YawnSleepApplied {
                player_id: 1,
                sleep_time_s
            } if (*sleep_time_s - 10.0).abs() <= 1e-4
        )));

        // 7. Co-op finish Bearger (6000 HP total) -> Dead + drops 1 bearger_fur + 8 meat
        let kill_evs = bg.apply_damage(2, 4800.0, 20);
        let slain = kill_evs.iter().find_map(|e| match e {
            BeargerEvent::Slain { drops, .. } => Some(drops.clone()),
            _ => None,
        });
        let drops = slain.expect("Bearger must emit Slain event");
        assert_eq!(bg.state, BeargerState::Dead);
        assert!(bg.coop_kill_verified(2));
        assert_eq!(drops.len(), 2);
        assert_eq!(drops[0].item, RaidItemKind::BeargerFur);
        assert_eq!(drops[0].item.prefab_name(), "bearger_fur");
        assert_eq!(drops[0].count, 1);
        assert_eq!(drops[1].item, RaidItemKind::Meat);
        assert_eq!(drops[1].count, 8);
    }

    #[test]
    fn ghost_sanity_drain_telltale_heart_channel_and_resurrection_stone() {
        let mut players = BTreeMap::new();
        let mut p1 = RaidPlayerState::new(1, 0.0, 0.0);
        p1.sanity = 100.0;
        p1.add_item(RaidItemKind::SpiderGland, 1);
        p1.add_item(RaidItemKind::CutGrass, 3);
        // Craft Telltale Heart: costs 40 HP + 1 SpiderGland + 3 CutGrass
        p1.craft_telltale_heart().expect("should craft reviver");
        assert!((p1.health - 110.0).abs() <= 1e-4);
        assert_eq!(p1.item_count(RaidItemKind::Reviver), 1);

        // Create 4 ghost players near p1 to verify MAX_SANITY_GHOST_PLAYER_DRAIN_MULT (3.0) cap
        for gid in 2..=5 {
            let mut g = RaidPlayerState::new(gid, 1.5, 0.0);
            let (_, died) = g.apply_damage(200.0, false);
            assert!(died);
            assert!(g.is_ghost());
            assert!(!g.can_perform_living_action());
            players.insert(gid, g);
        }
        players.insert(1, p1);

        let drain_rate = ghost_sanity_drain_rate(1, &players);
        let expected_capped =
            tuning::MAX_SANITY_GHOST_PLAYER_DRAIN_MULT * tuning::SANITY_GHOST_PLAYER_DRAIN;
        assert!((drain_rate - expected_capped).abs() <= 1e-12);

        // Start 6.0s co-op Telltale Heart channel from p1 -> ghost p2
        let mut rev = RevivalManager::new();
        rev.begin_telltale_revive(1, 2, &players)
            .expect("channel should begin");
        assert!(rev.step_channels(3.0, &mut players).is_empty());
        assert!(players[&2].is_ghost());

        // Complete 6.0s channel
        let outcomes = rev.step_channels(3.0, &mut players);
        assert_eq!(outcomes.len(), 1);
        let out = &outcomes[0];
        assert_eq!(out.revived_player_id, 2);
        assert!((out.restored_health - 50.0).abs() <= 1e-4);
        assert!((out.new_health_penalty - 0.125).abs() <= 1e-5);
        assert!((out.reviver_sanity_bonus - 80.0).abs() <= 1e-4);

        // Verify p2 revived state and p1 heart consumed + sanity bonus (+80 -> 180)
        assert!(players[&2].is_alive());
        assert!((players[&2].health - 50.0).abs() <= 1e-4);
        assert!((players[&2].effective_max_health() - 131.25).abs() <= 1e-4);
        assert_eq!(players[&1].item_count(RaidItemKind::Reviver), 0);
        assert!((players[&1].sanity - 180.0).abs() <= 1e-4);

        // Ghost p3 self-revives at ResurrectionStone #99 with shadow sanity penalty (-40)
        let stone_out = rev
            .revive_at_resurrection_stone(3, 99, true, &mut players)
            .expect("touch stone should revive p3");
        assert!((stone_out.restored_health - 50.0).abs() <= 1e-4);
        assert!((stone_out.target_sanity_delta - (-40.0)).abs() <= 1e-4);
        assert!(players[&3].is_alive());
        assert!((players[&3].sanity - 160.0).abs() <= 1e-4);

        // If p3 dies again, reusing the SAME stone #99 must be rejected!
        players.get_mut(&3).unwrap().apply_damage(100.0, false);
        assert!(matches!(
            rev.revive_at_resurrection_stone(3, 99, true, &mut players),
            Err(RevivalError::StoneAlreadyUsed(99, 3))
        ));
    }

    #[test]
    fn shared_chest_cas_conflict_arbitration_guarantees_zero_duplication_and_zero_loss() {
        let mut world = BossRaidWorld::new(123, 1, SeasonKind::Autumn);

        let mut p1 = RaidPlayerState::new(1, 0.0, 0.0);
        p1.add_item(RaidItemKind::HealingSalve, 5);
        let mut p2 = RaidPlayerState::new(2, 1.0, 0.0);
        p2.add_item(RaidItemKind::HealingSalve, 3);
        let mut p3_ghost = RaidPlayerState::new(3, 1.5, 0.0);
        p3_ghost.apply_damage(500.0, false);

        world.add_player(p1);
        world.add_player(p2);
        world.add_player(p3_ghost);

        let mut chest =
            VersionedSharedChest::new(1, 0.5, 0.5, engine_defaults::DEFAULT_TREASURE_CHEST_SLOTS);
        assert!(chest.seed_slot(0, RaidItemKind::Spear, 1));
        assert!(chest.seed_slot(1, RaidItemKind::ArmorWood, 1));
        assert!(chest.seed_slot(2, RaidItemKind::HealingSalve, 4));
        let initial_version = chest.version;
        world.add_chest(chest);

        let totals_before = world.conservation_totals();
        assert_eq!(totals_before[&RaidItemKind::Spear], 1);
        assert_eq!(totals_before[&RaidItemKind::ArmorWood], 1);
        assert_eq!(totals_before[&RaidItemKind::HealingSalve], 12);

        // Simultaneous race: P2 and P1 both try to withdraw the SAME single Spear at `expected_version`,
        // submitted intentionally out-of-order so canonical sorting `(tick, player_id, seq)` decides!
        // Also P3 (Ghost) tries to withdraw ArmorWood and must be rejected.
        let race_ops = [
            ContainerOp {
                target_tick: 10,
                player_id: 2,
                client_seq: 1,
                client_op_id: 2001,
                container_id: 1,
                slot: 0,
                expected_version: initial_version,
                op: ContainerOpKind::Withdraw {
                    item: RaidItemKind::Spear,
                    count: 1,
                },
            },
            ContainerOp {
                target_tick: 10,
                player_id: 1,
                client_seq: 1,
                client_op_id: 1001,
                container_id: 1,
                slot: 0,
                expected_version: initial_version,
                op: ContainerOpKind::Withdraw {
                    item: RaidItemKind::Spear,
                    count: 1,
                },
            },
            ContainerOp {
                target_tick: 10,
                player_id: 3,
                client_seq: 1,
                client_op_id: 3001,
                container_id: 1,
                slot: 1,
                expected_version: initial_version + 1,
                op: ContainerOpKind::Withdraw {
                    item: RaidItemKind::ArmorWood,
                    count: 1,
                },
            },
        ];

        let results = world.arbitrate_container_ops(&race_ops);
        assert_eq!(results.len(), 3);

        // Canonical order puts player_id=1 first -> commits & increments version!
        assert_eq!(
            results[0],
            ContainerOpResult::Committed {
                container_id: 1,
                client_op_id: 1001,
                player_id: 1,
                new_version: initial_version + 1,
                slot: 0,
            }
        );

        // player_id=2 sees stale expected_version -> explicit VersionMismatch with refreshed slots!
        match &results[1] {
            ContainerOpResult::Conflict(c) => {
                assert_eq!(c.client_op_id, 2001);
                assert_eq!(c.player_id, 2);
                assert_eq!(c.reason, ContainerConflictReason::VersionMismatch);
                assert_eq!(c.server_version, initial_version + 1);
                assert_eq!(c.authoritative_slots[0], ContainerSlot::empty());
            }
            other => panic!("expected conflict for losing player 2, got {other:?}"),
        }

        // player_id=3 is a Ghost -> explicit GhostCannotMutate!
        assert!(matches!(
            results[2],
            ContainerOpResult::Conflict(ContainerConflict {
                reason: ContainerConflictReason::GhostCannotMutate,
                ..
            })
        ));

        // Simultaneous deposit & withdraw roundtrip with updated version
        let v_now = world.chests[&1].version;
        let round2 = [
            ContainerOp {
                target_tick: 11,
                player_id: 1,
                client_seq: 2,
                client_op_id: 1002,
                container_id: 1,
                slot: 2,
                expected_version: v_now,
                op: ContainerOpKind::Deposit {
                    item: RaidItemKind::HealingSalve,
                    count: 5,
                },
            },
            ContainerOp {
                target_tick: 11,
                player_id: 2,
                client_seq: 2,
                client_op_id: 2002,
                container_id: 1,
                slot: 2,
                expected_version: v_now,
                op: ContainerOpKind::Withdraw {
                    item: RaidItemKind::HealingSalve,
                    count: 4,
                },
            },
        ];
        let res2 = world.arbitrate_container_ops(&round2);
        assert!(matches!(res2[0], ContainerOpResult::Committed { .. }));
        assert!(matches!(
            res2[1],
            ContainerOpResult::Conflict(ContainerConflict {
                reason: ContainerConflictReason::VersionMismatch,
                ..
            })
        ));

        // P2 retries with authoritative version and succeeds
        let v_after = world.chests[&1].version;
        let retry = [ContainerOp {
            target_tick: 12,
            player_id: 2,
            client_seq: 3,
            client_op_id: 2003,
            container_id: 1,
            slot: 2,
            expected_version: v_after,
            op: ContainerOpKind::Withdraw {
                item: RaidItemKind::HealingSalve,
                count: 4,
            },
        }];
        let res3 = world.arbitrate_container_ops(&retry);
        assert!(matches!(res3[0], ContainerOpResult::Committed { .. }));
        assert_eq!(world.chests[&1].version, initial_version + 3);

        // HARD CONSERVATION INVARIANT: 0 duplication, 0 loss across every single item kind!
        assert_eq!(world.conservation_totals(), totals_before);
        assert_eq!(world.players[&1].item_count(RaidItemKind::Spear), 1);
        assert_eq!(world.players[&2].item_count(RaidItemKind::Spear), 0);
        assert_eq!(world.players[&2].item_count(RaidItemKind::HealingSalve), 7);
        assert_eq!(world.chests[&1].slots[2].count, 5);
    }

    #[test]
    fn boss_raid_digest_is_bit_exact_and_serde_traits_verified() {
        fn assert_serde<T: Serialize + for<'de> Deserialize<'de>>() {}
        assert_serde::<BossRaidWorld>();
        assert_serde::<HoundWaveScheduler>();
        assert_serde::<DeerclopsStateGraph>();
        assert_serde::<BeargerStateGraph>();
        assert_serde::<RaidPlayerState>();
        assert_serde::<RevivalManager>();
        assert_serde::<VersionedSharedChest>();
        assert_serde::<ContainerOp>();
        assert_serde::<ContainerOpResult>();

        let build_world = || {
            let mut w = BossRaidWorld::new(0x5eed_0008, 16, SeasonKind::Winter);
            let mut p1 = RaidPlayerState::new(1, -2.0, 0.0);
            p1.armor = ArmorKind::ArmorWood;
            p1.add_item(RaidItemKind::Reviver, 1);
            let p2 = RaidPlayerState::new(2, 2.0, 0.0);
            w.add_player(p1);
            w.add_player(p2);
            w.spawn_deerclops(500, 7.0, 0.0);
            w.spawn_bearger(600, -18.0, 5.0);
            let mut chest = VersionedSharedChest::new(1, 0.0, 3.0, 9);
            chest.seed_slot(0, RaidItemKind::Spear, 1);
            w.add_chest(chest);
            w.add_structure(CampStructure::new(1, "firepit", 0.0, 0.0, 200.0));
            w
        };

        let mut left = build_world();
        let mut right = build_world();
        assert_eq!(boss_raid_digest(&left), boss_raid_digest(&right));
        assert_eq!(left.boss_raid_digest_hex(), right.boss_raid_digest_hex());
        assert_eq!(left.boss_raid_digest_hex().len(), 32);

        let ops = [ContainerOp {
            target_tick: 1,
            player_id: 1,
            client_seq: 1,
            client_op_id: 1,
            container_id: 1,
            slot: 0,
            expected_version: 1,
            op: ContainerOpKind::Withdraw {
                item: RaidItemKind::Spear,
                count: 1,
            },
        }];

        for step in 0..40 {
            let step_ops: &[ContainerOp] = if step == 0 { &ops } else { &[] };
            left.step_tick(0.25, step_ops);
            right.step_tick(0.25, step_ops);
            if step == 5 {
                left.player_attack_deerclops(1, 250.0);
                right.player_attack_deerclops(1, 250.0);
                left.player_attack_bearger(2, 300.0);
                right.player_attack_bearger(2, 300.0);
            }
            assert_eq!(left.boss_raid_digest(), right.boss_raid_digest());
        }

        // Mutating even a single HP point changes the digest deterministically.
        let before = right.boss_raid_digest();
        right.player_attack_deerclops(1, 1.0);
        assert_ne!(before, right.boss_raid_digest());
    }

    #[test]
    fn deerclops_outer_aoe_scaling_freeze_thaw_and_deaggro_timeout() {
        let mut dc = DeerclopsStateGraph::new(502, 0.0, 0.0);
        let mut structures = BTreeMap::new();

        // P1 at (5.0, 0.0) inner range (<= 8.0), P2 at (10.5, 0.0) outer AoE (8.0 < d <= 12.0),
        // P3 at (-6.0, 0.0) behind Deerclops (outside forward 120-deg arc, > 3.0 point-blank).
        let players = [
            TargetPlayerView {
                player_id: 1,
                x: 5.0,
                z: 0.0,
                alive: true,
                armor: ArmorKind::None,
            },
            TargetPlayerView {
                player_id: 2,
                x: 10.5,
                z: 0.0,
                alive: true,
                armor: ArmorKind::ArmorGrass, // 60% absorption
            },
            TargetPlayerView {
                player_id: 3,
                x: -6.0,
                z: 0.0,
                alive: true,
                armor: ArmorKind::None,
            },
        ];

        // Patrol -> AggroChase -> IceSwipeWindup -> IceSwipeHit
        dc.step(0.1, &players, &mut structures);
        assert_eq!(dc.state, DeerclopsState::AggroChase);
        dc.step(0.1, &players, &mut structures);
        assert_eq!(dc.state, DeerclopsState::IceSwipeWindup);
        dc.step(1.0, &players, &mut structures);
        assert_eq!(dc.state, DeerclopsState::IceSwipeHit);
        let evs = dc.step(0.1, &players, &mut structures);

        // Inner hit = 75.0 raw; outer hit = 75.0 * 0.8 = 60.0 raw (24.0 hp after 60% ArmorGrass); rear P3 untouched!
        assert!(evs.iter().any(|e| matches!(
            e,
            DeerclopsEvent::IceSwipeHitPlayer {
                player_id: 1,
                raw_damage,
                outer_aoe: false,
                ..
            } if (*raw_damage - 75.0).abs() <= 1e-4
        )));
        assert!(evs.iter().any(|e| matches!(
            e,
            DeerclopsEvent::IceSwipeHitPlayer {
                player_id: 2,
                raw_damage,
                hp_damage,
                outer_aoe: true,
                ..
            } if (*raw_damage - 60.0).abs() <= 1e-4 && (*hp_damage - 24.0).abs() <= 1e-4
        )));
        assert!(!evs.iter().any(|e| matches!(
            e,
            DeerclopsEvent::IceSwipeHitPlayer { player_id: 3, .. }
        )));

        // De-aggro after DEERCLOPS_LOSE_TARGET_PERIOD (60.0s) when targets retreat beyond 24 units
        dc.apply_damage(1, 50.0, 1);
        let far_players = [TargetPlayerView {
            player_id: 1,
            x: 500.0,
            z: 0.0,
            alive: true,
            armor: ArmorKind::None,
        }];
        for _ in 0..61 {
            dc.step(1.0, &far_players, &mut structures);
        }
        assert_eq!(dc.state, DeerclopsState::Patrol);
        // Must stay in Patrol while P1 remains far away even though P1 is in damage_by_player
        dc.step(1.0, &far_players, &mut structures);
        assert_eq!(dc.state, DeerclopsState::Patrol);

        // Verify freeze wear-off (3.0s) and FREEZING_KILL_TIME (120.0s)
        let mut p = RaidPlayerState::new(10, 0.0, 0.0);
        p.apply_freeze();
        assert!(!p.can_perform_living_action());
        p.step_status_timers(2.9);
        assert!(!p.can_perform_living_action());
        p.step_status_timers(0.2);
        assert!(p.can_perform_living_action());

        let died_halfway = p.apply_sustained_freezing_tick(60.0);
        assert!(!died_halfway);
        assert!((p.health - 75.0).abs() <= 1e-4);
        let died_full = p.apply_sustained_freezing_tick(60.0);
        assert!(died_full);
        assert!(p.is_ghost());
    }

    #[test]
    fn revival_channel_cancel_penalty_cap_and_yawn_wake_on_damage() {
        let mut players = BTreeMap::new();
        let mut p1 = RaidPlayerState::new(1, 0.0, 0.0);
        p1.add_item(RaidItemKind::Reviver, 10);
        let mut p2 = RaidPlayerState::new(2, 1.0, 0.0);
        p2.apply_yawn_sleep(tuning::BEARGER_YAWN_SLEEPTIME as f32);
        assert!(!p2.can_perform_living_action());
        // Taking even 1 point of damage immediately breaks Bearger Yawn sleep
        p2.apply_damage(1.0, false);
        assert_eq!(p2.sleep_remaining_s, 0.0);
        assert!(p2.can_perform_living_action());

        p2.apply_damage(500.0, false);
        assert!(p2.is_ghost());
        assert!((p2.effigy_scaled_revive_penalty() - (40.0 / 150.0)).abs() <= 1e-5);
        players.insert(1, p1);
        players.insert(2, p2);

        // Moving out of range mid-channel cancels cleanly without losing Telltale Heart
        let mut rev = RevivalManager::new();
        rev.begin_telltale_revive(1, 2, &players).unwrap();
        rev.step_channels(3.0, &mut players);
        players.get_mut(&1).unwrap().x = 10.0;
        let out = rev.step_channels(3.0, &mut players);
        assert!(out.is_empty());
        assert!(rev.active_channels.is_empty());
        assert_eq!(players[&1].item_count(RaidItemKind::Reviver), 10);
        assert!(players[&2].is_ghost());

        // Move back in range and revive 8 times -> health_penalty MUST cap strictly at MAXIMUM_HEALTH_PENALTY (0.75)
        players.get_mut(&1).unwrap().x = 0.5;
        for _ in 0..8 {
            if players[&2].is_alive() {
                players.get_mut(&2).unwrap().apply_damage(500.0, false);
            }
            rev.begin_telltale_revive(1, 2, &players).unwrap();
            let done = rev.step_channels(6.0, &mut players);
            assert_eq!(done.len(), 1);
        }
        let p2_after = &players[&2];
        assert!((p2_after.health_penalty - 0.75).abs() <= 1e-5);
        assert!((p2_after.effective_max_health() - 37.5).abs() <= 1e-4);
        assert!((p2_after.health - 37.5).abs() <= 1e-4);
    }

    #[test]
    fn shared_chest_4_client_permutation_invariant_conservation_stress() {
        let setup = || {
            let mut chest = VersionedSharedChest::new(7, 0.0, 0.0, 9);
            chest.seed_slot(0, RaidItemKind::Spear, 1);
            chest.seed_slot(1, RaidItemKind::HealingSalve, 10);
            chest.seed_slot(2, RaidItemKind::Log, 15);
            let mut invs: BTreeMap<u32, BTreeMap<RaidItemKind, u32>> = BTreeMap::new();
            for pid in 1..=4 {
                let mut inv = BTreeMap::new();
                inv.insert(RaidItemKind::HealingSalve, 5);
                inv.insert(RaidItemKind::Log, 4);
                invs.insert(pid, inv);
            }
            let alive: BTreeMap<u32, bool> = (1..=4).map(|pid| (pid, true)).collect();
            (chest, invs, alive)
        };

        let total_items = |chest: &VersionedSharedChest,
                           invs: &BTreeMap<u32, BTreeMap<RaidItemKind, u32>>|
         -> BTreeMap<RaidItemKind, u32> {
            let mut m = chest.item_totals();
            for inv in invs.values() {
                for (&k, &v) in inv {
                    *m.entry(k).or_insert(0) += v;
                }
            }
            m
        };

        let (mut chest_a, mut invs_a, alive_a) = setup();
        let (mut chest_b, mut invs_b, alive_b) = setup();
        let baseline = total_items(&chest_a, &invs_a);

        // Run 40 rounds of 4-client concurrent contested ops; feed chest_b the EXACT reversed order!
        for round in 0..40u64 {
            let ver = chest_a.version;
            let mut ops = vec![
                ContainerOp {
                    target_tick: round,
                    player_id: 4,
                    client_seq: round,
                    client_op_id: round * 10 + 4,
                    container_id: 7,
                    slot: 1,
                    expected_version: ver,
                    op: ContainerOpKind::Withdraw {
                        item: RaidItemKind::HealingSalve,
                        count: 2,
                    },
                },
                ContainerOp {
                    target_tick: round,
                    player_id: 2,
                    client_seq: round,
                    client_op_id: round * 10 + 2,
                    container_id: 7,
                    slot: 2,
                    expected_version: ver,
                    op: ContainerOpKind::Deposit {
                        item: RaidItemKind::Log,
                        count: 1,
                    },
                },
                ContainerOp {
                    target_tick: round,
                    player_id: 1,
                    client_seq: round,
                    client_op_id: round * 10 + 1,
                    container_id: 7,
                    slot: if round % 2 == 0 { 1 } else { 2 },
                    expected_version: ver,
                    op: if round % 2 == 0 {
                        ContainerOpKind::Deposit {
                            item: RaidItemKind::HealingSalve,
                            count: 1,
                        }
                    } else {
                        ContainerOpKind::Withdraw {
                            item: RaidItemKind::Log,
                            count: 1,
                        }
                    },
                },
                ContainerOp {
                    target_tick: round,
                    player_id: 3,
                    client_seq: round,
                    client_op_id: round * 10 + 3,
                    container_id: 7,
                    slot: 0,
                    expected_version: ver,
                    op: ContainerOpKind::Withdraw {
                        item: RaidItemKind::Spear,
                        count: 1,
                    },
                },
            ];

            let res_a = chest_a.arbitrate_batch(&ops, &mut invs_a, &alive_a);
            ops.reverse();
            let res_b = chest_b.arbitrate_batch(&ops, &mut invs_b, &alive_b);

            assert_eq!(res_a, res_b, "canonical CAS arbitration must be input-order independent");
            assert_eq!(chest_a, chest_b);
            assert_eq!(invs_a, invs_b);
            assert_eq!(total_items(&chest_a, &invs_a), baseline, "strict item conservation violated at round {round}");

            // At most 1 op targeting the same expected_version can ever commit per tick!
            let commits = res_a
                .iter()
                .filter(|r| matches!(r, ContainerOpResult::Committed { .. }))
                .count();
            assert!(commits <= 1, "at most one CAS op may win per version, got {commits}");
        }
    }

    #[test]
    fn non_finite_inputs_cannot_instant_kill_or_poison_bosses_players_or_structures() {
        let bad_vals = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -10.0];

        // 1. CampStructure & ArmorKind
        let mut structure = CampStructure::new(1, "firepit", 0.0, 0.0, 200.0);
        for &v in &bad_vals {
            assert!(!structure.apply_damage(v));
            assert!(structure.alive);
            assert_eq!(structure.hp, 200.0);
            assert_eq!(ArmorKind::ArmorWood.split_damage(v), (0.0, 0.0));
        }
        let nan_struct = CampStructure::new(2, "firepit", 0.0, 0.0, f32::NAN);
        assert!(nan_struct.hp.is_finite() && nan_struct.hp >= 1.0);

        // 2. HoundWaveScheduler
        let mut sched = HoundWaveScheduler::new(42, 0.0);
        let players = [TargetPlayerView {
            player_id: 1,
            x: 0.0,
            z: 0.0,
            alive: true,
            armor: ArmorKind::None,
        }];
        sched.trigger_warning_now(10, SeasonKind::Autumn, 1, 1.0);
        sched.step(60.0, 10, SeasonKind::Autumn, 1.0, &players, &[]);
        sched.step(1.0, 10, SeasonKind::Autumn, 1.0, &players, &[]);
        let hound_id = sched.active_hounds[0].hound_id;
        let orig_hp = sched.active_hounds[0].hp;
        for &v in &bad_vals {
            assert!(sched.apply_damage_to_hound(hound_id, 1, v).is_none());
            assert!(sched.active_hounds[0].alive);
            assert_eq!(sched.active_hounds[0].hp, orig_hp);
            assert!(sched.step(v, 10, SeasonKind::Autumn, 1.0, &players, &[]).is_empty());
            assert!(sched.active_hounds[0].hp.is_finite());
        }

        // 3. DeerclopsStateGraph & BeargerStateGraph
        let mut dc = DeerclopsStateGraph::new(10, 0.0, 0.0);
        let mut bg = BeargerStateGraph::new(11, 5.0, 0.0, 99);
        let dc_hp = dc.hp;
        let bg_hp = bg.hp;
        let mut structs = BTreeMap::new();
        for &v in &bad_vals {
            assert!(dc.apply_damage(1, v, 1).is_empty());
            assert_eq!(dc.hp, dc_hp);
            assert_ne!(dc.state, DeerclopsState::Dead);
            assert!(dc.step(v, &players, &mut structs).is_empty());
            assert!(dc.x.is_finite() && dc.hp.is_finite());

            assert!(bg.apply_damage(1, v, 1).is_empty());
            assert_eq!(bg.hp, bg_hp);
            assert_ne!(bg.state, BeargerState::Dead);
            assert!(bg.step(v, SeasonKind::Autumn, &players, &mut structs).is_empty());
            assert!(bg.x.is_finite() && bg.hp.is_finite());
        }

        // 4. RaidPlayerState & BossRaidWorld::step_tick
        let mut player = RaidPlayerState::new(1, 0.0, 0.0);
        let orig_p_hp = player.health;
        let orig_p_san = player.sanity;
        for &v in &bad_vals {
            assert_eq!(player.apply_damage(v, true), (0.0, false));
            assert_eq!(player.apply_damage(v, false), (0.0, false));
            assert!(!player.apply_sustained_freezing_tick(v));
            player.apply_yawn_sleep(v);
            assert_eq!(player.sleep_remaining_s, 0.0);
            player.step_status_timers(v);
            assert!(player.freeze_remaining_s.is_finite() && player.sleep_remaining_s.is_finite());
            if !v.is_finite() {
                player.adjust_sanity(v);
                assert_eq!(player.sanity, orig_p_san);
            }
            assert!(player.is_alive());
            assert_eq!(player.health, orig_p_hp);
        }

        let mut world = BossRaidWorld::new(7, 15, SeasonKind::Winter);
        world.add_player(RaidPlayerState::new(1, 0.0, 0.0));
        world.spawn_deerclops(100, 1.0, 0.0);
        for &v in &bad_vals {
            let before_tick = world.tick;
            world.step_tick(v, &[]);
            assert_eq!(world.tick, before_tick);
            assert!(world.players[&1].health.is_finite());
            assert!(world.players[&1].sanity.is_finite());
        }
    }

    #[test]
    fn deerclops_prefers_in_range_threat_and_guards_lose_target_timer() {
        let mut dc = DeerclopsStateGraph::new(502, 0.0, 0.0);
        let mut structures = BTreeMap::new();

        // P1 deals heavy threat and kites far away (beyond retain range = 24.0).
        dc.apply_damage(1, 500.0, 1);
        assert_eq!(dc.state, DeerclopsState::AggroChase);
        assert_eq!(dc.target_player_id, Some(1));

        let kiting_p1_and_far_p2 = [
            TargetPlayerView {
                player_id: 1,
                x: 200.0,
                z: 0.0,
                alive: true,
                armor: ArmorKind::None,
            },
            TargetPlayerView {
                player_id: 2,
                x: 180.0,
                z: 0.0,
                alive: true,
                armor: ArmorKind::None,
            },
        ];

        // Advance 30s so lose_target_timer_s accumulates to 30.0.
        for _ in 0..30 {
            dc.step(1.0, &kiting_p1_and_far_p2, &mut structures);
        }
        assert!(dc.lose_target_timer_s >= 29.5);

        // Non-target P2 hitting Deerclops via raw apply_damage must NOT reset lose_target_timer_s.
        let timer_before = dc.lose_target_timer_s;
        dc.apply_damage(2, 10.0, 31);
        assert_eq!(dc.lose_target_timer_s, timer_before);

        // Active target P1 hitting Deerclops DOES reset lose_target_timer_s.
        dc.apply_damage(1, 10.0, 32);
        assert_eq!(dc.lose_target_timer_s, 0.0);

        // Now P2 (lower total threat) moves IN-RANGE (5.0 units from Deerclops) while P1 stays kiting far away.
        // Deerclops MUST prefer living in-range contributor P2 over out-of-range kiting P1.
        let p2_in_range = [
            TargetPlayerView {
                player_id: 1,
                x: dc.x + 200.0,
                z: 0.0,
                alive: true,
                armor: ArmorKind::None,
            },
            TargetPlayerView {
                player_id: 2,
                x: dc.x + 5.0,
                z: 0.0,
                alive: true,
                armor: ArmorKind::None,
            },
        ];
        dc.step(1.0, &p2_in_range, &mut structures);
        assert_eq!(dc.target_player_id, Some(2));
        assert_eq!(dc.lose_target_timer_s, 0.0);

        // Via BossRaidWorld, an in-range non-target hit also resets lose_target_timer_s.
        let mut world = BossRaidWorld::new(88, 25, SeasonKind::Winter);
        world.add_player(RaidPlayerState::new(1, 200.0, 0.0));
        world.add_player(RaidPlayerState::new(2, 5.0, 0.0));
        world.spawn_deerclops(600, 0.0, 0.0);
        world.deerclops.as_mut().unwrap().apply_damage(1, 500.0, 1);
        world.deerclops.as_mut().unwrap().lose_target_timer_s = 40.0;
        world.player_attack_deerclops(2, 20.0);
        assert_eq!(world.deerclops.as_ref().unwrap().lose_target_timer_s, 0.0);
    }

    #[test]
    fn hound_wave_cooldown_is_not_doubled() {
        let mut sched = HoundWaveScheduler::new(1234, 0.0);
        let players = [TargetPlayerView {
            player_id: 1,
            x: 0.0,
            z: 0.0,
            alive: true,
            armor: ArmorKind::None,
        }];
        let scale = 2.0;
        // Wave 1: Idle(0) -> Warning -> Spawning -> Active -> kill all hounds -> Cooldown (120/2 = 60s).
        sched.step(0.1, 5, SeasonKind::Autumn, scale, &players, &[]);
        assert_eq!(sched.state, HoundWaveState::Warning);
        sched.step(40.0, 5, SeasonKind::Autumn, scale, &players, &[]);
        assert_eq!(sched.state, HoundWaveState::Spawning);
        for _ in 0..10 {
            sched.step(2.0, 5, SeasonKind::Autumn, scale, &players, &[]);
        }
        assert_eq!(sched.state, HoundWaveState::Active);
        let ids: Vec<u32> = sched.active_hounds.iter().map(|h| h.hound_id).collect();
        for hid in ids {
            sched.apply_damage_to_hound(hid, 1, 500.0);
        }
        sched.step(0.1, 5, SeasonKind::Autumn, scale, &players, &[]);
        assert_eq!(sched.state, HoundWaveState::Cooldown);
        assert!((sched.state_timer_s - 60.0).abs() <= 1e-4);

        // After exactly 60s (120 / scale), Cooldown -> Idle with state_timer_s == 0.0.
        sched.step(60.0, 5, SeasonKind::Autumn, scale, &players, &[]);
        assert_eq!(sched.state, HoundWaveState::Idle);
        assert_eq!(sched.state_timer_s, 0.0);

        // Next tick immediately begins Wave 2 Warning without a second 60s wait!
        let evs = sched.step(0.1, 5, SeasonKind::Autumn, scale, &players, &[]);
        assert_eq!(sched.state, HoundWaveState::Warning);
        assert_eq!(sched.wave_index, 2);
        assert!(evs
            .iter()
            .any(|e| matches!(e, HoundWaveEvent::WarningStarted { wave_index: 2, .. })));
    }

    #[test]
    fn telltale_heart_revival_blocks_frozen_and_sleeping_revivers() {
        let mut players = BTreeMap::new();
        let mut reviver = RaidPlayerState::new(1, 0.0, 0.0);
        reviver.add_item(RaidItemKind::Reviver, 2);
        let mut ghost = RaidPlayerState::new(2, 1.0, 0.0);
        ghost.apply_damage(500.0, false);
        assert!(ghost.is_ghost());

        // Frozen reviver cannot start channel.
        reviver.apply_freeze();
        players.insert(1, reviver);
        players.insert(2, ghost);
        let mut mgr = RevivalManager::new();
        assert!(matches!(
            mgr.begin_telltale_revive(1, 2, &players),
            Err(RevivalError::ReviverNotAlive(1))
        ));

        // Thaw, start channel, then put reviver to sleep mid-channel -> cancels without consuming heart.
        players.get_mut(&1).unwrap().step_status_timers(5.0);
        mgr.begin_telltale_revive(1, 2, &players).unwrap();
        assert!(mgr.step_channels(3.0, &mut players).is_empty());
        players.get_mut(&1).unwrap().apply_yawn_sleep(10.0);
        assert!(mgr.step_channels(3.0, &mut players).is_empty());
        assert!(mgr.active_channels.is_empty());
        assert_eq!(players[&1].item_count(RaidItemKind::Reviver), 2);
        assert!(players[&2].is_ghost());

        // Sleeping reviver also cannot start a new channel.
        assert!(matches!(
            mgr.begin_telltale_revive(1, 2, &players),
            Err(RevivalError::ReviverNotAlive(1))
        ));
    }

    #[test]
    fn damage_by_player_f64_and_arbitrate_batch_unknown_player_no_empty_entry() {
        // Verify f64 precision on Deerclops & Bearger damage_by_player.
        let mut dc = DeerclopsStateGraph::new(700, 0.0, 0.0);
        let mut bg = BeargerStateGraph::new(701, 0.0, 0.0, 1);
        for tick in 1..=2000u64 {
            dc.apply_damage(1, 1.0, tick);
            dc.apply_damage(2, 1.0, tick);
        }
        assert!(dc.coop_kill_verified(2));
        let dc_sum: f64 = dc.damage_by_player.values().sum();
        assert!((dc_sum - 4000.0_f64).abs() <= 1e-6);

        for tick in 1..=3000u64 {
            bg.apply_damage(1, 1.0, tick);
            bg.apply_damage(2, 1.0, tick);
        }
        assert!(bg.coop_kill_verified(2));
        let bg_sum: f64 = bg.damage_by_player.values().sum();
        assert!((bg_sum - 6000.0_f64).abs() <= 1e-6);

        // Verify arbitrate_batch does NOT insert empty entries for unknown/ghost players.
        let mut chest = VersionedSharedChest::new(9, 0.0, 0.0, 4);
        chest.seed_slot(0, RaidItemKind::Spear, 1);
        let mut inventories: BTreeMap<u32, BTreeMap<RaidItemKind, u32>> = BTreeMap::new();
        let alive_flags: BTreeMap<u32, bool> = BTreeMap::new();
        let ops = [ContainerOp {
            target_tick: 1,
            player_id: 999,
            client_seq: 1,
            client_op_id: 1,
            container_id: 9,
            slot: 0,
            expected_version: 0,
            op: ContainerOpKind::Withdraw {
                item: RaidItemKind::Spear,
                count: 1,
            },
        }];
        let res = chest.arbitrate_batch(&ops, &mut inventories, &alive_flags);
        assert!(matches!(
            res[0],
            ContainerOpResult::Conflict(ContainerConflict {
                reason: ContainerConflictReason::GhostCannotMutate,
                ..
            })
        ));
        assert!(
            !inventories.contains_key(&999),
            "unknown rejected player must not insert an empty inventory map entry"
        );
    }
}
