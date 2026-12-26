//! Pure-Rust deterministic Lunar Island, Enlightenment (Lunacy), Planar Combat,
//! and Endgame Bosses (`Ancient Fuelweaver` + `Celestial Champion`) module.
//!
//! Architecture guarantees:
//! - Pure Rust with zero external scripting runtimes, zero wall-clock timers, and deterministic
//!   ordering (`BTreeMap` everywhere, SplitMix64 PRNG, dual FNV-1a [`DigestHasher`]).
//! - Official tuning constants in [`tuning`] match `.cache/dst_oracle/tuning_evaluated.json`
//!   and `.cache/dst_oracle/bosses_full.json`.
//! - Non-oracle defaults are strictly isolated in [`engine_defaults`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::digest::{DigestHasher, WorldDigest};

/// Official DST Lunar, Planar, Fuelweaver, and Celestial Champion constants from oracle caches.
pub mod tuning {
    // Time & Lunacy
    pub const TOTAL_DAY_TIME: f64 = 480.0;
    pub const SEG_TIME: f64 = 30.0;
    pub const SANITY_LUNACY_DAY_GAIN: f64 = 0.010416666666666666;
    pub const SANITY_LUNACY_NIGHT_DARK: f64 = -0.16666666666666666;
    pub const WERE_FULLMOON_DRAIN_TIME_MULTIPLIER: f64 = 2.0;

    // Gestalts
    pub const GESTALT_AGGRESSIVE_RANGE: f64 = 6.0;
    pub const GESTALT_ATTACK_COOLDOWN: f64 = 4.0;
    pub const GESTALT_ATTACK_DAMAGE_GROGGINESS: f64 = 2.0;
    pub const GESTALT_ATTACK_DAMAGE_KO_TIME: f64 = 6.0;
    pub const GESTALT_ATTACK_DAMAGE_SANITY: f64 = 10.0;
    pub const GESTALT_ATTACK_RANGE: f64 = 2.5;
    pub const GESTALT_MIN_SANITY_TO_SPAWN: f64 = 0.25;
    pub const GESTALT_WALK_SPEED: f64 = 1.5;
    pub const GESTALTGUARD_HEALTH: f64 = 200.0;
    pub const GESTALTGUARD_DAMAGE: f64 = 180.0;
    pub const GESTALTGUARD_AGGRESSIVE_RANGE: f64 = 18.0;
    pub const GESTALTGUARD_ATTACK_RANGE: f64 = 3.5;
    pub const GESTALTGUARD_WALK_SPEED: f64 = 4.0;
    pub const GESTALT_EVOLVED_HEALTH: f64 = 600.0;
    pub const GESTALT_EVOLVED_CLOSE_DAMAGE: f64 = 100.0;
    pub const GESTALT_EVOLVED_CLOSE_PLANAR_DAMAGE: f64 = 10.0;
    pub const GESTALT_EVOLVED_CLOSE_COOLDOWN: f64 = 3.0;
    pub const GESTALT_EVOLVED_ATTACK_DAMAGE_KO_TIME: f64 = 1.0;

    // Hot Spring & Bath Bomb
    pub const HOTSPRING_HEALTH_PER_SECOND: f64 = 1.0;
    pub const HOTSPRING_SANITY_PER_SECOND: f64 = 1.0;
    pub const HOTSPRING_TICK_PERIOD: f64 = 1.0;
    pub const HOTSPRING_WORK: f64 = 6.0;
    pub const HERMITHOTSPRING_BATHBOMB_DURATION: f64 = 480.0;
    pub const HOTSPRING_GEM_DROP_CHANCE: f64 = 0.2;

    // Planar Alignment & Endgame Gear
    pub const WEAPONS_LUNARPLANT_VS_SHADOW_BONUS: f64 = 1.1;
    pub const WEAPONS_VOIDCLOTH_VS_LUNAR_BONUS: f64 = 1.1;
    pub const WEAPONS_NIGHTMARE_VS_LUNAR_BONUS: f64 = 1.1;
    pub const ARMOR_LUNARPLANT_ABSORPTION: f64 = 0.8;
    pub const ARMOR_LUNARPLANT_PLANAR_DEF: f64 = 10.0;
    pub const ARMOR_LUNARPLANT_LUNAR_RESIST: f64 = 0.9;
    pub const ARMOR_SKELETONHAT: f64 = 944.9999999999999;
    pub const ARMOR_SKELETONHAT_ABSORPTION: f64 = 0.7;
    pub const ARMOR_SKELETON_COOLDOWN: f64 = 5.0;
    pub const ARMOR_SKELETON_FIRST_COOLDOWN: f64 = 1.0;
    pub const ARMOR_SKELETON_SHADOW_LEVEL: f64 = 3.0;
    pub const SKELETONHAT_SHADOW_LEVEL: f64 = 3.0;
    pub const THURIBLE_AOE_RANGE: f64 = 6.0;
    pub const THURIBLE_FUEL_MAX: f64 = 540.0;
    pub const THURIBLE_SHADOW_LEVEL: f64 = 4.0;
    pub const ALTERGUARDIANHAT_GESTALT_DAMAGE: f64 = 42.5;

    // Ancient Fuelweaver (stalker_atrium)
    pub const STALKER_ATRIUM_HEALTH: f64 = 16000.0;
    pub const STALKER_ATRIUM_PHASE2_HEALTH: f64 = 10000.0;
    pub const STALKER_DAMAGE: f64 = 200.0;
    pub const STALKER_ATRIUM_ATTACK_PERIOD: f64 = 3.0;
    pub const STALKER_SPEED: f64 = 4.2;
    pub const STALKER_ATTACK_RANGE: f64 = 2.4;
    pub const STALKER_FEAST_HEALING: f64 = 400.0;
    pub const STALKER_CHANNELERS_CD: f64 = 20.0;
    pub const STALKER_CHANNELERS_COUNT: f64 = 6.0;
    pub const STALKER_MINIONS_CD: f64 = 20.0;
    pub const STALKER_MINIONS_COUNT: f64 = 20.0;
    pub const STALKER_MINIONS_LIFESPAN: f64 = 45.0;
    pub const STALKER_SNARE_CD: f64 = 10.0;
    pub const STALKER_SNARE_TIME: f64 = 6.0;
    pub const STALKER_SNARE_RANGE: f64 = 12.0;
    pub const STALKER_MAX_SNARES: f64 = 6.0;
    pub const STALKER_MINDCONTROL_CD: f64 = 15.0;
    pub const STALKER_MINDCONTROL_DURATION: f64 = 3.5;
    pub const STALKER_MINDCONTROL_RANGE: f64 = 15.0;

    // Celestial Champion Phase 1 (alterguardian_phase1)
    pub const ALTERGUARDIAN_PHASE1_HEALTH: f64 = 10000.0;
    pub const ALTERGUARDIAN_PHASE1_ROLLDAMAGE: f64 = 166.67;
    pub const ALTERGUARDIAN_PHASE1_AOEDAMAGE: f64 = 66.67;
    pub const ALTERGUARDIAN_PHASE1_AOERANGE: f64 = 4.0;
    pub const ALTERGUARDIAN_PHASE1_ATTACK_PERIOD: f64 = 7.5;
    pub const ALTERGUARDIAN_PHASE1_WALK_SPEED: f64 = 5.0;
    pub const ALTERGUARDIAN_PHASE1_TARGET_DIST: f64 = 20.0;
    pub const ALTERGUARDIAN_PHASE1_ROLLCOOLDOWN: f64 = 8.5;
    pub const ALTERGUARDIAN_PHASE1_ROLLRANGE: f64 = 2.25;
    pub const ALTERGUARDIAN_PHASE1_MINROLLCOUNT: f64 = 3.0;
    pub const ALTERGUARDIAN_PHASE1_SHIELDABSORB: f64 = 0.8;
    pub const ALTERGUARDIAN_PHASE1_SHIELDTRIGGER: f64 = 2000.0;
    pub const ALTERGUARDIAN_PHASE1_SUMMONCOOLDOWN: f64 = 20.0;

    // Celestial Champion Phase 2 (alterguardian_phase2)
    pub const ALTERGUARDIAN_PHASE2_MAXHEALTH: f64 = 20000.0;
    pub const ALTERGUARDIAN_PHASE2_STARTHEALTH: f64 = 13000.0;
    pub const ALTERGUARDIAN_PHASE2_DAMAGE: f64 = 133.33;
    pub const ALTERGUARDIAN_PHASE2_ATTACK_PERIOD: f64 = 6.0;
    pub const ALTERGUARDIAN_PHASE2_WALK_SPEED: f64 = 4.5;
    pub const ALTERGUARDIAN_PHASE2_TARGET_DIST: f64 = 30.0;
    pub const ALTERGUARDIAN_PHASE2_SPINCD: f64 = 14.25;
    pub const ALTERGUARDIAN_PHASE2_SPIN_RANGE: f64 = 18.0;
    pub const ALTERGUARDIAN_PHASE2_SPIN_SPEED: f64 = 7.6;
    pub const ALTERGUARDIAN_PHASE2_SPIKECOOLDOWN: f64 = 18.25;
    pub const ALTERGUARDIAN_PHASE2_SPIKEDAMAGE: f64 = 50.0;
    pub const ALTERGUARDIAN_PHASE2_SPIKE_LIFETIME: f64 = 30.0;
    pub const ALTERGUARDIAN_PHASE2_SPIKE_RANGE: f64 = 10.0;
    pub const ALTERGUARDIAN_PHASE2_SUMMONCOOLDOWN: f64 = 24.25;

    // Celestial Champion Phase 3 (alterguardian_phase3)
    pub const ALTERGUARDIAN_PHASE3_MAXHEALTH: f64 = 22500.0;
    pub const ALTERGUARDIAN_PHASE3_STARTHEALTH: f64 = 14000.0;
    pub const ALTERGUARDIAN_PHASE3_DAMAGE: f64 = 150.0;
    pub const ALTERGUARDIAN_PHASE3_LASERDAMAGE: f64 = 120.0;
    pub const ALTERGUARDIAN_PHASE3_ATTACK_PERIOD: f64 = 5.0;
    pub const ALTERGUARDIAN_PHASE3_ATTACK_RANGE: f64 = 14.0;
    pub const ALTERGUARDIAN_PHASE3_WALK_SPEED: f64 = 7.5;
    pub const ALTERGUARDIAN_PHASE3_TARGET_DIST: f64 = 20.0;
    pub const ALTERGUARDIAN_PHASE3_SUMMONCOOLDOWN: f64 = 45.0;
    pub const ALTERGUARDIAN_PHASE3_TRAP_CD: f64 = 40.0;
    pub const ALTERGUARDIAN_PHASE3_TRAP_AOERANGE: f64 = 3.0;
    pub const ALTERGUARDIAN_PHASE3_TRAP_LANDEDDAMAGE: f64 = 50.0;
    pub const ALTERGUARDIAN_PHASE3_TRAP_LT: f64 = 20.0;
    pub const ALTERGUARDIAN_PHASE3_TRAP_KNOCKOUTTIME: f64 = 3.0;
    pub const ALTERGUARDIAN_PHASE3_TRAP_WORKS: f64 = 3.0;
    pub const ALTERGUARDIAN_PHASE3_MAX_STUN_LOCKS: f64 = 5.0;

    // Shared Celestial Champion constants
    pub const ALTERGUARDIAN_PLAYERDAMAGEPERCENT: f64 = 0.75;
    pub const ALTERGUARDIAN_PROJECTILE_SPEED: f64 = 20.0;
    pub const ALTERGUARDIAN_SPAWN_LARGE_GESTALT_PROJECTILE_CHANCE: f64 = 0.4;
}

/// Official Lunar Island turf tile IDs verified against `.cache/dst_oracle/world_tiles.json`.
pub mod lunar_tiles {
    pub const PEBBLEBEACH: u8 = 42;
    pub const METEOR: u8 = 43;
    pub const SHELLBEACH: u8 = 44;
    pub const FUNGUSMOON: u8 = 46;
    /// Logical alias for Lunar mutated forest turf (`FUNGUSMOON`).
    pub const MUTATED_FOREST: u8 = FUNGUSMOON;

    /// Returns true if standing on a Lunar Island turf tile that activates Enlightenment mode.
    #[inline]
    pub const fn is_lunar_turf(tile_id: u8) -> bool {
        matches!(tile_id, PEBBLEBEACH | METEOR | SHELLBEACH | MUTATED_FOREST)
    }
}

/// Non-oracle simulation defaults isolated from [`tuning`].
pub mod engine_defaults {
    pub const MOON_CYCLE_DAYS: u32 = 20;
    pub const GLASS_CUTTER_DAMAGE: f64 = 68.0;
    pub const GLASS_CUTTER_DURABILITY: u32 = 100;
    pub const GLASS_CUTTER_SHADOW_WEAR_DIVISOR: f64 = 2.0;
    pub const ENLIGHTENMENT_GESTALT_SPAWN_RATIO: f64 = 0.85;
    pub const ENLIGHTENMENT_GREATER_GESTALT_RATIO: f64 = 0.95;
    pub const GESTALT_SPAWN_INTERVAL_S: f64 = 6.0;
    pub const STONE_FRUIT_REGROW_S: f64 = super::tuning::TOTAL_DAY_TIME * 3.0;
    pub const STONE_FRUIT_HARVEST_QTY: u32 = 3;
    pub const MOON_GLASS_WORK: f64 = 4.0;
    pub const WOVEN_SHADOW_FEAST_WINDOW_S: f64 = 12.0;
    pub const ALTERGUARDIAN_PHASE1_SHIELD_S: f64 = 4.0;
    pub const ALTERGUARDIAN_PHASE2_FLAME_RING_DMG: f64 = 45.0;
    pub const ALTERGUARDIAN_PHASE2_SHOCKWAVE_LUNACY: f64 = 15.0;
    pub const ALTERGUARDIAN_PHASE3_STORM_GESTALTS: u32 = 3;
}

#[derive(Debug, Error, Clone, PartialEq)]
pub enum LunarError {
    #[error("hot spring {0} not found")]
    HotSpringNotFound(u64),
    #[error("stone fruit bush {0} not found")]
    BushNotFound(u64),
    #[error("stone fruit bush {0} is not ripe")]
    BushNotRipe(u64),
    #[error("moon glass node {0} not found")]
    MoonGlassNotFound(u64),
    #[error("moon glass node {0} is already mined")]
    MoonGlassDepleted(u64),
    #[error("glass cutter is broken")]
    WeaponBroken,
    #[error("fuelweaver boss not spawned")]
    FuelweaverNotFound,
    #[error("fuelweaver boss already defeated")]
    FuelweaverDefeated,
    #[error("celestial champion not spawned")]
    ChampionNotFound,
    #[error("celestial champion already defeated")]
    ChampionDefeated,
    #[error("invalid lunar input: {0}")]
    InvalidInput(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MoonPhase {
    New,
    Waxing,
    Full,
    Waning,
}

/// Deterministic 20-day DST moon phase cycle (`New -> Waxing -> Full -> Waning`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MoonCycle {
    pub day: u32,
    pub elapsed_in_day_s: f64,
    pub rift_boss_cleared: bool,
}

impl Default for MoonCycle {
    fn default() -> Self {
        Self {
            day: 0,
            elapsed_in_day_s: 0.0,
            rift_boss_cleared: false,
        }
    }
}

impl MoonCycle {
    #[inline]
    pub const fn cycle_day(&self) -> u32 {
        self.day % engine_defaults::MOON_CYCLE_DAYS
    }

    #[inline]
    pub const fn phase(&self) -> MoonPhase {
        match self.cycle_day() {
            0 => MoonPhase::New,
            1..=9 => MoonPhase::Waxing,
            10 => MoonPhase::Full,
            _ => MoonPhase::Waning,
        }
    }

    #[inline]
    pub const fn is_full_moon(&self) -> bool {
        matches!(self.phase(), MoonPhase::Full)
    }

    #[inline]
    pub const fn pigman_becomes_werepig(&self) -> bool {
        self.is_full_moon()
    }

    #[inline]
    pub const fn glommer_statue_blooms(&self) -> bool {
        self.is_full_moon()
    }

    #[inline]
    pub const fn lunar_rift_ready(&self) -> bool {
        self.is_full_moon() && self.rift_boss_cleared
    }

    /// Advances the moon cycle clock and returns `Some(new_phase)` when a day flips phase.
    pub fn step(&mut self, dt: f64) -> Option<MoonPhase> {
        if !dt.is_finite() || dt <= 0.0 {
            return None;
        }
        let prev = self.phase();
        self.elapsed_in_day_s += dt;
        while self.elapsed_in_day_s >= tuning::TOTAL_DAY_TIME {
            self.elapsed_in_day_s -= tuning::TOTAL_DAY_TIME;
            self.day = self.day.wrapping_add(1);
        }
        let next = self.phase();
        if next != prev {
            Some(next)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Alignment {
    Neutral,
    Shadow,
    Lunar,
    Brightshade,
}

impl Alignment {
    #[inline]
    pub const fn is_opposing(self, other: Alignment) -> bool {
        matches!(
            (self, other),
            (Alignment::Shadow, Alignment::Lunar | Alignment::Brightshade)
                | (Alignment::Lunar | Alignment::Brightshade, Alignment::Shadow)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PlanarDamageSpec {
    pub physical: f64,
    pub planar: f64,
    pub attacker_alignment: Alignment,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PlanarDefenseSpec {
    /// Armor damage absorption fraction in `[0.0, 1.0]` (e.g. `0.8` absorbs 80% of physical hit).
    pub armor_absorption: f64,
    /// Flat planar defense subtracted from incoming planar damage.
    pub planar_defense: f64,
    pub defender_alignment: Alignment,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PlanarDamageResult {
    pub physical_taken: f64,
    pub planar_taken: f64,
    pub alignment_mult: f64,
    pub total_damage: f64,
}

/// Resolves post-Rift DST physical + planar damage with `1.1x` opposing alignment bonus.
///
/// Formula:
/// - `alignment_mult = 1.1` when attacker and defender hold opposing `Shadow` / `Lunar|Brightshade`
///   alignments, else `1.0`.
/// - `physical_taken = physical * alignment_mult * (1.0 - armor_absorption.clamp(0.0, 1.0))`
/// - `planar_taken = max(0.0, planar * alignment_mult - planar_defense.max(0.0))`
pub fn resolve_planar_damage(
    attack: PlanarDamageSpec,
    defense: PlanarDefenseSpec,
) -> PlanarDamageResult {
    let alignment_mult = if attack.attacker_alignment.is_opposing(defense.defender_alignment) {
        tuning::WEAPONS_LUNARPLANT_VS_SHADOW_BONUS
    } else {
        1.0
    };
    let phys_pass = 1.0 - defense.armor_absorption.clamp(0.0, 1.0);
    let physical_taken = attack.physical.max(0.0) * alignment_mult * phys_pass;
    let planar_taken =
        (attack.planar.max(0.0) * alignment_mult - defense.planar_defense.max(0.0)).max(0.0);
    PlanarDamageResult {
        physical_taken,
        planar_taken,
        alignment_mult,
        total_damage: physical_taken + planar_taken,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SanityMode {
    Sanity,
    Enlightenment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GestaltKind {
    Gestalt,
    GreaterGestalt,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GestaltEntity {
    pub id: u64,
    pub kind: GestaltKind,
    pub hp: f64,
    pub max_hp: f64,
    pub damage: f64,
    pub ko_time_s: f64,
    pub attack_cooldown_s: f64,
    pub active: bool,
}

impl GestaltEntity {
    pub fn new(id: u64, kind: GestaltKind) -> Self {
        match kind {
            GestaltKind::Gestalt => Self {
                id,
                kind,
                hp: 1.0,
                max_hp: 1.0,
                damage: tuning::GESTALT_ATTACK_DAMAGE_SANITY,
                ko_time_s: tuning::GESTALT_ATTACK_DAMAGE_KO_TIME,
                attack_cooldown_s: tuning::GESTALT_ATTACK_COOLDOWN,
                active: true,
            },
            GestaltKind::GreaterGestalt => Self {
                id,
                kind,
                hp: tuning::GESTALTGUARD_HEALTH,
                max_hp: tuning::GESTALTGUARD_HEALTH,
                damage: tuning::GESTALTGUARD_DAMAGE,
                ko_time_s: tuning::GESTALT_EVOLVED_ATTACK_DAMAGE_KO_TIME,
                attack_cooldown_s: tuning::GESTALT_EVOLVED_CLOSE_COOLDOWN,
                active: true,
            },
        }
    }
}

/// Inverted sanity / enlightenment meter on Lunar Island turfs.
///
/// In `Sanity` mode, `100` is safe and `0` is insane. Entering Lunar turf flips to
/// `Enlightenment` with `value = max_value - value`, where `0%` is safe and `>= 85%` spawns
/// hostile `Gestalt` (`>= 95%` also spawns `GreaterGestalt`) sleep/damage spirits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LunacyState {
    pub mode: SanityMode,
    pub value: f64,
    pub max_value: f64,
    pub current_tile: u8,
    pub gestalt_spawn_timer_s: f64,
    pub gestalts: BTreeMap<u64, GestaltEntity>,
    pub next_gestalt_id: u64,
}

impl Default for LunacyState {
    fn default() -> Self {
        Self {
            mode: SanityMode::Sanity,
            value: 100.0,
            max_value: 100.0,
            current_tile: 0,
            gestalt_spawn_timer_s: 0.0,
            gestalts: BTreeMap::new(),
            next_gestalt_id: 1,
        }
    }
}

impl LunacyState {
    #[inline]
    pub fn ratio(&self) -> f64 {
        if self.max_value <= 0.0 {
            0.0
        } else {
            (self.value / self.max_value).clamp(0.0, 1.0)
        }
    }

    #[inline]
    pub fn is_safe(&self) -> bool {
        match self.mode {
            SanityMode::Sanity => self.ratio() > 0.15,
            SanityMode::Enlightenment => self.ratio() < engine_defaults::ENLIGHTENMENT_GESTALT_SPAWN_RATIO,
        }
    }

    #[inline]
    pub fn should_spawn_gestalt(&self) -> bool {
        self.mode == SanityMode::Enlightenment
            && self.ratio() >= engine_defaults::ENLIGHTENMENT_GESTALT_SPAWN_RATIO
    }

    #[inline]
    pub fn should_spawn_greater_gestalt(&self) -> bool {
        self.mode == SanityMode::Enlightenment
            && self.ratio() >= engine_defaults::ENLIGHTENMENT_GREATER_GESTALT_RATIO
    }

    /// Updates current turf tile; flips Sanity <-> Enlightenment with inverted percentage.
    pub fn update_turf(&mut self, tile_id: u8) -> Option<SanityMode> {
        self.current_tile = tile_id;
        let target_mode = if lunar_tiles::is_lunar_turf(tile_id) {
            SanityMode::Enlightenment
        } else {
            SanityMode::Sanity
        };
        if target_mode != self.mode {
            self.mode = target_mode;
            self.value = (self.max_value - self.value).clamp(0.0, self.max_value);
            self.gestalt_spawn_timer_s = 0.0;
            return Some(target_mode);
        }
        None
    }

    /// Adjusts meter value deterministically within `[0, max_value]`.
    pub fn add_delta(&mut self, delta: f64) {
        if !delta.is_finite() || !self.max_value.is_finite() || self.max_value < 0.0 {
            return;
        }
        self.value = (self.value + delta).clamp(0.0, self.max_value);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HotSpringState {
    pub id: u64,
    pub x: f64,
    pub z: f64,
    pub bath_bomb_active: bool,
    pub bath_bomb_remaining_s: f64,
    pub tick_accum_s: f64,
}

impl HotSpringState {
    pub fn new(id: u64, x: f64, z: f64) -> Self {
        Self {
            id,
            x,
            z,
            bath_bomb_active: false,
            bath_bomb_remaining_s: 0.0,
            tick_accum_s: 0.0,
        }
    }

    pub fn activate_bath_bomb(&mut self) {
        self.bath_bomb_active = true;
        self.bath_bomb_remaining_s = tuning::HERMITHOTSPRING_BATHBOMB_DURATION;
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GlassCutter {
    pub damage: f64,
    pub durability: u32,
    pub max_durability: u32,
    pub alignment: Alignment,
    fractional_wear: f64,
}

impl Default for GlassCutter {
    fn default() -> Self {
        Self::new()
    }
}

impl GlassCutter {
    pub const fn new() -> Self {
        Self {
            damage: engine_defaults::GLASS_CUTTER_DAMAGE,
            durability: engine_defaults::GLASS_CUTTER_DURABILITY,
            max_durability: engine_defaults::GLASS_CUTTER_DURABILITY,
            alignment: Alignment::Lunar,
            fractional_wear: 0.0,
        }
    }

    /// Performs one strike, consuming half durability wear against `Shadow` targets.
    pub fn strike(&mut self, target_alignment: Alignment) -> Result<f64, LunarError> {
        if self.durability == 0 {
            return Err(LunarError::WeaponBroken);
        }
        let wear = if target_alignment == Alignment::Shadow {
            1.0 / engine_defaults::GLASS_CUTTER_SHADOW_WEAR_DIVISOR
        } else {
            1.0
        };
        self.fractional_wear += wear;
        while self.fractional_wear >= 1.0 && self.durability > 0 {
            self.fractional_wear -= 1.0;
            self.durability -= 1;
        }
        Ok(self.damage)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoneFruitStage {
    Bare,
    Growing,
    Ripe,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoneFruitBush {
    pub id: u64,
    pub x: f64,
    pub z: f64,
    pub stage: StoneFruitStage,
    pub growth_s: f64,
}

impl StoneFruitBush {
    pub fn new(id: u64, x: f64, z: f64, stage: StoneFruitStage) -> Self {
        Self {
            id,
            x,
            z,
            stage,
            growth_s: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MoonGlassNode {
    pub id: u64,
    pub x: f64,
    pub z: f64,
    pub work_remaining: f64,
    pub depleted: bool,
}

impl MoonGlassNode {
    pub fn new(id: u64, x: f64, z: f64) -> Self {
        Self {
            id,
            x,
            z,
            work_remaining: engine_defaults::MOON_GLASS_WORK,
            depleted: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LunarItemKind {
    MoonGlass,
    StoneFruit,
    BathBomb,
    GlassCutter,
    Thurible,
    SkeletonHat,
    ArmorSkeleton,
    AlterGuardianHat,
    AlterGuardianHatShard,
    BrightshadeHusk,
    ShadowHeart,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShadowAdd {
    pub id: u64,
    pub hp: f64,
    pub lifespan_s: f64,
    pub alive: bool,
}

/// Ancient Fuelweaver (`stalker_atrium`) Atrium shadow endgame boss.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FuelweaverBoss {
    pub id: u64,
    pub hp: f64,
    pub max_hp: f64,
    pub phase: u8,
    pub attack_cooldown_s: f64,
    pub snare_cooldown_s: f64,
    pub mindcontrol_cooldown_s: f64,
    pub channelers_cooldown_s: f64,
    pub minions_cooldown_s: f64,
    pub feast_timer_s: f64,
    pub unseen_hands: Vec<ShadowAdd>,
    pub woven_shadows: Vec<ShadowAdd>,
    pub next_add_id: u64,
    pub alignment: Alignment,
    pub defeated: bool,
    pub loot_dropped: bool,
}

impl FuelweaverBoss {
    pub fn new(id: u64) -> Self {
        Self {
            id,
            hp: tuning::STALKER_ATRIUM_HEALTH,
            max_hp: tuning::STALKER_ATRIUM_HEALTH,
            phase: 1,
            attack_cooldown_s: tuning::STALKER_ATRIUM_ATTACK_PERIOD,
            snare_cooldown_s: 5.0,
            mindcontrol_cooldown_s: 5.0,
            channelers_cooldown_s: 5.0,
            minions_cooldown_s: 5.0,
            feast_timer_s: 0.0,
            unseen_hands: Vec::new(),
            woven_shadows: Vec::new(),
            next_add_id: 1,
            alignment: Alignment::Shadow,
            defeated: false,
            loot_dropped: false,
        }
    }

    /// True while at least one Unseen Hand grants `shadow_shield` invulnerability.
    #[inline]
    pub fn shadow_shield_active(&self) -> bool {
        self.unseen_hands.iter().any(|h| h.alive)
    }

    /// Summons Unseen Hands (`STALKER_CHANNELERS_COUNT = 6`), activating shadow shield.
    pub fn summon_unseen_hands(&mut self) -> usize {
        let count = tuning::STALKER_CHANNELERS_COUNT as usize;
        for _ in 0..count {
            let id = self.next_add_id;
            self.next_add_id += 1;
            self.unseen_hands.push(ShadowAdd {
                id,
                hp: 1.0,
                lifespan_s: tuning::STALKER_MINIONS_LIFESPAN,
                alive: true,
            });
        }
        count
    }

    /// Kills an Unseen Hand; destroying the last hand drops the shadow shield.
    pub fn kill_unseen_hand(&mut self, add_id: u64) -> bool {
        if let Some(hand) = self.unseen_hands.iter_mut().find(|h| h.id == add_id && h.alive) {
            hand.alive = false;
            hand.hp = 0.0;
            return true;
        }
        false
    }

    /// Kills a Woven Shadow add before it heals Fuelweaver.
    pub fn kill_woven_shadow(&mut self, add_id: u64) -> bool {
        if let Some(w) = self.woven_shadows.iter_mut().find(|w| w.id == add_id && w.alive) {
            w.alive = false;
            w.hp = 0.0;
            return true;
        }
        false
    }

    /// Summons Woven Shadows (`shadow_heal` adds).
    pub fn summon_woven_shadows(&mut self, count: usize) {
        let cap = tuning::STALKER_MINIONS_COUNT as usize;
        let to_spawn = count.min(cap);
        for _ in 0..to_spawn {
            let id = self.next_add_id;
            self.next_add_id += 1;
            self.woven_shadows.push(ShadowAdd {
                id,
                hp: 1.0,
                lifespan_s: tuning::STALKER_MINIONS_LIFESPAN,
                alive: true,
            });
        }
        self.feast_timer_s = engine_defaults::WOVEN_SHADOW_FEAST_WINDOW_S;
    }

    /// Applies damage to Fuelweaver; blocked entirely while `shadow_shield_active()`.
    pub fn apply_damage(&mut self, damage: f64) -> (f64, Vec<LunarEvent>) {
        if self.defeated || self.shadow_shield_active() {
            return (0.0, Vec::new());
        }
        let applied = damage.max(0.0).min(self.hp);
        self.hp = (self.hp - applied).max(0.0);
        if self.hp <= tuning::STALKER_ATRIUM_PHASE2_HEALTH && self.phase < 2 {
            self.phase = 2;
        }
        let mut events = Vec::new();
        if self.hp <= 0.0 && !self.loot_dropped {
            self.defeated = true;
            self.loot_dropped = true;
            events.push(LunarEvent::FuelweaverLoot {
                item: LunarItemKind::Thurible,
                qty: 1,
            });
            events.push(LunarEvent::FuelweaverLoot {
                item: LunarItemKind::SkeletonHat,
                qty: 1,
            });
            events.push(LunarEvent::FuelweaverLoot {
                item: LunarItemKind::ArmorSkeleton,
                qty: 1,
            });
        }
        (applied, events)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChampionPhase {
    Phase1,
    Phase2,
    Phase3,
    Defeated,
}

/// Celestial Champion (`alterguardian_phase1` -> `phase2` -> `phase3`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CelestialChampionBoss {
    pub id: u64,
    pub phase: ChampionPhase,
    pub hp: f64,
    pub max_hp: f64,
    pub alignment: Alignment,
    pub shield_active: bool,
    pub shield_timer_s: f64,
    pub damage_since_shield: f64,
    pub primary_cooldown_s: f64,
    pub secondary_cooldown_s: f64,
    pub summon_cooldown_s: f64,
    pub trap_cooldown_s: f64,
    pub loot_dropped: bool,
}

impl CelestialChampionBoss {
    pub fn new(id: u64) -> Self {
        Self {
            id,
            phase: ChampionPhase::Phase1,
            hp: tuning::ALTERGUARDIAN_PHASE1_HEALTH,
            max_hp: tuning::ALTERGUARDIAN_PHASE1_HEALTH,
            alignment: Alignment::Lunar,
            shield_active: false,
            shield_timer_s: 0.0,
            damage_since_shield: 0.0,
            primary_cooldown_s: tuning::ALTERGUARDIAN_PHASE1_ROLLCOOLDOWN,
            secondary_cooldown_s: tuning::ALTERGUARDIAN_PHASE1_ATTACK_PERIOD,
            summon_cooldown_s: tuning::ALTERGUARDIAN_PHASE1_SUMMONCOOLDOWN,
            trap_cooldown_s: tuning::ALTERGUARDIAN_PHASE3_TRAP_CD,
            loot_dropped: false,
        }
    }

    /// Applies damage across the 3-phase transition chain and emits loot on Phase 3 defeat.
    pub fn apply_damage(&mut self, damage: f64) -> (f64, Vec<LunarEvent>) {
        if self.phase == ChampionPhase::Defeated {
            return (0.0, Vec::new());
        }
        let mut effective = damage.max(0.0);
        if self.phase == ChampionPhase::Phase1 && self.shield_active {
            effective *= 1.0 - tuning::ALTERGUARDIAN_PHASE1_SHIELDABSORB;
        }
        self.hp = (self.hp - effective).max(0.0);
        let mut events = Vec::new();

        if self.phase == ChampionPhase::Phase1 && self.hp > 0.0 {
            self.damage_since_shield += effective;
            if self.damage_since_shield >= tuning::ALTERGUARDIAN_PHASE1_SHIELDTRIGGER {
                self.damage_since_shield = 0.0;
                self.shield_active = true;
                self.shield_timer_s = engine_defaults::ALTERGUARDIAN_PHASE1_SHIELD_S;
            }
        }

        if self.hp <= 0.0 {
            match self.phase {
                ChampionPhase::Phase1 => {
                    self.phase = ChampionPhase::Phase2;
                    self.hp = tuning::ALTERGUARDIAN_PHASE2_STARTHEALTH;
                    self.max_hp = tuning::ALTERGUARDIAN_PHASE2_MAXHEALTH;
                    self.shield_active = false;
                    self.primary_cooldown_s = tuning::ALTERGUARDIAN_PHASE2_SPINCD;
                    self.secondary_cooldown_s = tuning::ALTERGUARDIAN_PHASE2_SPIKECOOLDOWN;
                    self.summon_cooldown_s = tuning::ALTERGUARDIAN_PHASE2_SUMMONCOOLDOWN;
                    events.push(LunarEvent::ChampionPhaseChanged {
                        phase: ChampionPhase::Phase2,
                        hp: self.hp,
                    });
                }
                ChampionPhase::Phase2 => {
                    self.phase = ChampionPhase::Phase3;
                    self.hp = tuning::ALTERGUARDIAN_PHASE3_STARTHEALTH;
                    self.max_hp = tuning::ALTERGUARDIAN_PHASE3_MAXHEALTH;
                    self.primary_cooldown_s = tuning::ALTERGUARDIAN_PHASE3_ATTACK_PERIOD;
                    self.trap_cooldown_s = tuning::ALTERGUARDIAN_PHASE3_TRAP_CD;
                    self.summon_cooldown_s = tuning::ALTERGUARDIAN_PHASE3_SUMMONCOOLDOWN;
                    events.push(LunarEvent::ChampionPhaseChanged {
                        phase: ChampionPhase::Phase3,
                        hp: self.hp,
                    });
                }
                ChampionPhase::Phase3 => {
                    self.phase = ChampionPhase::Defeated;
                    if !self.loot_dropped {
                        self.loot_dropped = true;
                        events.push(LunarEvent::ChampionLoot {
                            item: LunarItemKind::AlterGuardianHat,
                            qty: 1,
                        });
                        events.push(LunarEvent::ChampionLoot {
                            item: LunarItemKind::AlterGuardianHatShard,
                            qty: 5,
                        });
                    }
                }
                ChampionPhase::Defeated => {}
            }
        }
        (effective, events)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LunarEvent {
    MoonPhaseChanged {
        phase: MoonPhase,
        day: u32,
        werepig_trigger: bool,
        glommer_bloom: bool,
        rift_ready: bool,
    },
    SanityModeFlipped {
        mode: SanityMode,
        value: f64,
    },
    GestaltSpawned {
        id: u64,
        kind: GestaltKind,
    },
    GestaltAttack {
        id: u64,
        kind: GestaltKind,
        damage: f64,
        ko_time_s: f64,
    },
    HotSpringSoak {
        spring_id: u64,
        hp_healed: f64,
        sanity_delta: f64,
        gem_dropped: bool,
    },
    ResourceHarvested {
        node_id: u64,
        item: LunarItemKind,
        qty: u32,
    },
    FuelweaverBoneCageSnare {
        duration_s: f64,
        range: f64,
    },
    FuelweaverMindControl {
        duration_s: f64,
        range: f64,
    },
    FuelweaverHandsSummoned {
        count: usize,
    },
    FuelweaverWovenHeal {
        healed_hp: f64,
        adds_consumed: usize,
    },
    FuelweaverLoot {
        item: LunarItemKind,
        qty: u32,
    },
    ChampionPhaseChanged {
        phase: ChampionPhase,
        hp: f64,
    },
    ChampionAttack {
        phase: ChampionPhase,
        ability: &'static str,
        damage: f64,
        enlightenment_delta: f64,
        gestalts_spawned: u32,
    },
    ChampionLoot {
        item: LunarItemKind,
        qty: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LunarWorldState {
    pub sim_time_s: f64,
    pub rng_state: u64,
    pub moon: MoonCycle,
    pub lunacy: LunacyState,
    pub hot_springs: BTreeMap<u64, HotSpringState>,
    pub stone_fruit_bushes: BTreeMap<u64, StoneFruitBush>,
    pub moon_glass_nodes: BTreeMap<u64, MoonGlassNode>,
    pub fuelweaver: Option<FuelweaverBoss>,
    pub champion: Option<CelestialChampionBoss>,
}

impl LunarWorldState {
    pub fn new(seed: u64) -> Self {
        Self {
            sim_time_s: 0.0,
            rng_state: if seed == 0 { 0xd1b5_4a32_d192_ed03 } else { seed },
            moon: MoonCycle::default(),
            lunacy: LunacyState::default(),
            hot_springs: BTreeMap::new(),
            stone_fruit_bushes: BTreeMap::new(),
            moon_glass_nodes: BTreeMap::new(),
            fuelweaver: None,
            champion: None,
        }
    }

    fn next_rand_f64(&mut self) -> f64 {
        let mut z = self.rng_state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        self.rng_state = z;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        (z >> 11) as f64 / ((1u64 << 53) as f64)
    }

    pub fn step_player_turf(&mut self, tile_id: u8) -> Option<LunarEvent> {
        self.lunacy
            .update_turf(tile_id)
            .map(|mode| LunarEvent::SanityModeFlipped {
                mode,
                value: self.lunacy.value,
            })
    }

    pub fn activate_bath_bomb(&mut self, spring_id: u64) -> Result<(), LunarError> {
        let spring = self
            .hot_springs
            .get_mut(&spring_id)
            .ok_or(LunarError::HotSpringNotFound(spring_id))?;
        spring.activate_bath_bomb();
        Ok(())
    }

    pub fn soak_in_hot_spring(&mut self, spring_id: u64, dt: f64) -> Result<Vec<LunarEvent>, LunarError> {
        if !dt.is_finite() || dt <= 0.0 {
            return Err(LunarError::InvalidInput("soak dt must be finite and positive"));
        }
        if !self.hot_springs.contains_key(&spring_id) {
            return Err(LunarError::HotSpringNotFound(spring_id));
        }
        let roll = self.next_rand_f64();
        let spring = self
            .hot_springs
            .get_mut(&spring_id)
            .ok_or(LunarError::HotSpringNotFound(spring_id))?;
        spring.tick_accum_s += dt;
        let mut events = Vec::new();
        while spring.tick_accum_s >= tuning::HOTSPRING_TICK_PERIOD {
            spring.tick_accum_s -= tuning::HOTSPRING_TICK_PERIOD;
            let mult = if spring.bath_bomb_active { 2.0 } else { 1.0 };
            let hp = tuning::HOTSPRING_HEALTH_PER_SECOND * mult;
            let sanity = tuning::HOTSPRING_SANITY_PER_SECOND * mult;
            let gem_dropped = spring.bath_bomb_active && roll < tuning::HOTSPRING_GEM_DROP_CHANCE;
            events.push(LunarEvent::HotSpringSoak {
                spring_id,
                hp_healed: hp,
                sanity_delta: sanity,
                gem_dropped,
            });
        }
        Ok(events)
    }

    pub fn harvest_stone_fruit(&mut self, bush_id: u64) -> Result<LunarEvent, LunarError> {
        let bush = self
            .stone_fruit_bushes
            .get_mut(&bush_id)
            .ok_or(LunarError::BushNotFound(bush_id))?;
        if bush.stage != StoneFruitStage::Ripe {
            return Err(LunarError::BushNotRipe(bush_id));
        }
        bush.stage = StoneFruitStage::Growing;
        bush.growth_s = 0.0;
        Ok(LunarEvent::ResourceHarvested {
            node_id: bush_id,
            item: LunarItemKind::StoneFruit,
            qty: engine_defaults::STONE_FRUIT_HARVEST_QTY,
        })
    }

    pub fn mine_moon_glass(&mut self, node_id: u64, work: f64) -> Result<Option<LunarEvent>, LunarError> {
        let node = self
            .moon_glass_nodes
            .get_mut(&node_id)
            .ok_or(LunarError::MoonGlassNotFound(node_id))?;
        if node.depleted {
            return Err(LunarError::MoonGlassDepleted(node_id));
        }
        if work <= 0.0 {
            return Err(LunarError::InvalidInput("mine work must be positive"));
        }
        node.work_remaining = (node.work_remaining - work).max(0.0);
        if node.work_remaining <= 0.0 {
            node.depleted = true;
            return Ok(Some(LunarEvent::ResourceHarvested {
                node_id,
                item: LunarItemKind::MoonGlass,
                qty: 2,
            }));
        }
        Ok(None)
    }

    pub fn spawn_fuelweaver(&mut self, id: u64) {
        self.fuelweaver = Some(FuelweaverBoss::new(id));
    }

    pub fn spawn_celestial_champion(&mut self, id: u64) {
        self.champion = Some(CelestialChampionBoss::new(id));
    }

    pub fn damage_fuelweaver(&mut self, damage: f64) -> Result<(f64, Vec<LunarEvent>), LunarError> {
        let fw = self
            .fuelweaver
            .as_mut()
            .ok_or(LunarError::FuelweaverNotFound)?;
        if fw.defeated {
            return Err(LunarError::FuelweaverDefeated);
        }
        Ok(fw.apply_damage(damage))
    }

    pub fn damage_champion(&mut self, damage: f64) -> Result<(f64, Vec<LunarEvent>), LunarError> {
        let ch = self
            .champion
            .as_mut()
            .ok_or(LunarError::ChampionNotFound)?;
        if ch.phase == ChampionPhase::Defeated {
            return Err(LunarError::ChampionDefeated);
        }
        let (applied, events) = ch.apply_damage(damage);
        if ch.phase == ChampionPhase::Defeated {
            self.moon.rift_boss_cleared = true;
        }
        Ok((applied, events))
    }

    /// Steps moon cycle, enlightenment Gestalts, hot springs, bushes, Fuelweaver, and Champion.
    pub fn tick(&mut self, dt: f64) -> Vec<LunarEvent> {
        if dt <= 0.0 || !dt.is_finite() {
            return Vec::new();
        }
        self.sim_time_s += dt;
        let mut events = Vec::new();

        // 1. Moon phase cycle
        if let Some(phase) = self.moon.step(dt) {
            events.push(LunarEvent::MoonPhaseChanged {
                phase,
                day: self.moon.day,
                werepig_trigger: self.moon.pigman_becomes_werepig(),
                glommer_bloom: self.moon.glommer_statue_blooms(),
                rift_ready: self.moon.lunar_rift_ready(),
            });
        }

        // 2. Enlightenment Gestalt spawning & attacks
        if self.lunacy.should_spawn_gestalt() {
            self.lunacy.gestalt_spawn_timer_s -= dt;
            if self.lunacy.gestalt_spawn_timer_s <= 0.0 {
                self.lunacy.gestalt_spawn_timer_s = engine_defaults::GESTALT_SPAWN_INTERVAL_S;
                let kind = if self.lunacy.should_spawn_greater_gestalt() {
                    GestaltKind::GreaterGestalt
                } else {
                    GestaltKind::Gestalt
                };
                let id = self.lunacy.next_gestalt_id;
                self.lunacy.next_gestalt_id += 1;
                self.lunacy.gestalts.insert(id, GestaltEntity::new(id, kind));
                events.push(LunarEvent::GestaltSpawned { id, kind });
            }
        }
        for g in self.lunacy.gestalts.values_mut() {
            if !g.active {
                continue;
            }
            g.attack_cooldown_s -= dt;
            if g.attack_cooldown_s <= 0.0 {
                g.attack_cooldown_s = tuning::GESTALT_ATTACK_COOLDOWN;
                events.push(LunarEvent::GestaltAttack {
                    id: g.id,
                    kind: g.kind,
                    damage: g.damage,
                    ko_time_s: g.ko_time_s,
                });
            }
        }

        // 3. Hot spring bath bombs & stone fruit regrowth
        for s in self.hot_springs.values_mut() {
            if s.bath_bomb_active {
                s.bath_bomb_remaining_s = (s.bath_bomb_remaining_s - dt).max(0.0);
                if s.bath_bomb_remaining_s <= 0.0 {
                    s.bath_bomb_active = false;
                }
            }
        }
        for bush in self.stone_fruit_bushes.values_mut() {
            if bush.stage == StoneFruitStage::Growing {
                bush.growth_s += dt;
                if bush.growth_s >= engine_defaults::STONE_FRUIT_REGROW_S {
                    bush.stage = StoneFruitStage::Ripe;
                }
            }
        }

        // 4. Ancient Fuelweaver StateGraph
        if let Some(fw) = self.fuelweaver.as_mut() {
            if !fw.defeated {
                fw.snare_cooldown_s -= dt;
                fw.mindcontrol_cooldown_s -= dt;
                fw.channelers_cooldown_s -= dt;
                fw.minions_cooldown_s -= dt;

                if fw.snare_cooldown_s <= 0.0 {
                    fw.snare_cooldown_s = tuning::STALKER_SNARE_CD;
                    events.push(LunarEvent::FuelweaverBoneCageSnare {
                        duration_s: tuning::STALKER_SNARE_TIME,
                        range: tuning::STALKER_SNARE_RANGE,
                    });
                }
                if fw.phase >= 2 && fw.channelers_cooldown_s <= 0.0 && !fw.shadow_shield_active() {
                    fw.channelers_cooldown_s = tuning::STALKER_CHANNELERS_CD;
                    let count = fw.summon_unseen_hands();
                    events.push(LunarEvent::FuelweaverHandsSummoned { count });
                }
                if fw.phase >= 2 && fw.minions_cooldown_s <= 0.0 && fw.feast_timer_s <= 0.0 {
                    fw.minions_cooldown_s = tuning::STALKER_MINIONS_CD;
                    fw.summon_woven_shadows(4);
                }
                if fw.phase >= 2 && fw.mindcontrol_cooldown_s <= 0.0 {
                    fw.mindcontrol_cooldown_s = tuning::STALKER_MINDCONTROL_CD;
                    events.push(LunarEvent::FuelweaverMindControl {
                        duration_s: tuning::STALKER_MINDCONTROL_DURATION,
                        range: tuning::STALKER_MINDCONTROL_RANGE,
                    });
                }
                if fw.feast_timer_s > 0.0 {
                    fw.feast_timer_s = (fw.feast_timer_s - dt).max(0.0);
                    if fw.feast_timer_s <= 0.0 {
                        let alive = fw.woven_shadows.iter().filter(|w| w.alive).count();
                        if alive > 0 {
                            let heal = alive as f64 * tuning::STALKER_FEAST_HEALING;
                            fw.hp = (fw.hp + heal).min(fw.max_hp);
                            for w in &mut fw.woven_shadows {
                                w.alive = false;
                            }
                            events.push(LunarEvent::FuelweaverWovenHeal {
                                healed_hp: heal,
                                adds_consumed: alive,
                            });
                        }
                    }
                }
            }
        }

        // 5. Celestial Champion 3-phase StateGraph
        if let Some(ch) = self.champion.as_mut() {
            if ch.shield_active {
                ch.shield_timer_s = (ch.shield_timer_s - dt).max(0.0);
                if ch.shield_timer_s <= 0.0 {
                    ch.shield_active = false;
                }
            }
            ch.primary_cooldown_s -= dt;
            ch.secondary_cooldown_s -= dt;
            ch.summon_cooldown_s -= dt;
            ch.trap_cooldown_s -= dt;

            match ch.phase {
                ChampionPhase::Phase1 => {
                    if ch.primary_cooldown_s <= 0.0 {
                        ch.primary_cooldown_s = tuning::ALTERGUARDIAN_PHASE1_ROLLCOOLDOWN;
                        events.push(LunarEvent::ChampionAttack {
                            phase: ChampionPhase::Phase1,
                            ability: "rolling_dash",
                            damage: tuning::ALTERGUARDIAN_PHASE1_ROLLDAMAGE,
                            enlightenment_delta: 0.0,
                            gestalts_spawned: 0,
                        });
                    }
                    if ch.summon_cooldown_s <= 0.0 {
                        ch.summon_cooldown_s = tuning::ALTERGUARDIAN_PHASE1_SUMMONCOOLDOWN;
                        events.push(LunarEvent::ChampionAttack {
                            phase: ChampionPhase::Phase1,
                            ability: "gestalt_barrage",
                            damage: tuning::ALTERGUARDIAN_PHASE1_AOEDAMAGE,
                            enlightenment_delta: 10.0,
                            gestalts_spawned: 2,
                        });
                    }
                }
                ChampionPhase::Phase2 => {
                    if ch.primary_cooldown_s <= 0.0 {
                        ch.primary_cooldown_s = tuning::ALTERGUARDIAN_PHASE2_SPINCD;
                        events.push(LunarEvent::ChampionAttack {
                            phase: ChampionPhase::Phase2,
                            ability: "lunar_spin_slash",
                            damage: tuning::ALTERGUARDIAN_PHASE2_DAMAGE,
                            enlightenment_delta: 0.0,
                            gestalts_spawned: 0,
                        });
                    }
                    if ch.secondary_cooldown_s <= 0.0 {
                        ch.secondary_cooldown_s = tuning::ALTERGUARDIAN_PHASE2_SPIKECOOLDOWN;
                        events.push(LunarEvent::ChampionAttack {
                            phase: ChampionPhase::Phase2,
                            ability: "flame_ring_shockwave",
                            damage: engine_defaults::ALTERGUARDIAN_PHASE2_FLAME_RING_DMG
                                + tuning::ALTERGUARDIAN_PHASE2_SPIKEDAMAGE,
                            enlightenment_delta: engine_defaults::ALTERGUARDIAN_PHASE2_SHOCKWAVE_LUNACY,
                            gestalts_spawned: 0,
                        });
                    }
                }
                ChampionPhase::Phase3 => {
                    if ch.primary_cooldown_s <= 0.0 {
                        ch.primary_cooldown_s = tuning::ALTERGUARDIAN_PHASE3_ATTACK_PERIOD;
                        events.push(LunarEvent::ChampionAttack {
                            phase: ChampionPhase::Phase3,
                            ability: "crystal_laser_sweep",
                            damage: tuning::ALTERGUARDIAN_PHASE3_LASERDAMAGE,
                            enlightenment_delta: 0.0,
                            gestalts_spawned: 0,
                        });
                    }
                    if ch.trap_cooldown_s <= 0.0 {
                        ch.trap_cooldown_s = tuning::ALTERGUARDIAN_PHASE3_TRAP_CD;
                        events.push(LunarEvent::ChampionAttack {
                            phase: ChampionPhase::Phase3,
                            ability: "enlightenment_trap",
                            damage: tuning::ALTERGUARDIAN_PHASE3_TRAP_LANDEDDAMAGE,
                            enlightenment_delta: 20.0,
                            gestalts_spawned: 0,
                        });
                    }
                    if ch.summon_cooldown_s <= 0.0 {
                        ch.summon_cooldown_s = tuning::ALTERGUARDIAN_PHASE3_SUMMONCOOLDOWN;
                        events.push(LunarEvent::ChampionAttack {
                            phase: ChampionPhase::Phase3,
                            ability: "gestalt_storm",
                            damage: tuning::ALTERGUARDIAN_PHASE3_DAMAGE,
                            enlightenment_delta: 15.0,
                            gestalts_spawned: engine_defaults::ALTERGUARDIAN_PHASE3_STORM_GESTALTS,
                        });
                    }
                }
                ChampionPhase::Defeated => {}
            }
        }

        events
    }

    /// Computes a deterministic 128-bit dual FNV-1a digest over the lunar world state.
    pub fn state_digest(&self) -> WorldDigest {
        let mut h = DigestHasher::new();
        h.write_str("lunar_v23");
        h.write_f64(self.sim_time_s);
        h.write_u64(self.rng_state);
        h.write_u32(self.moon.day);
        h.write_f64(self.moon.elapsed_in_day_s);
        h.write_u8(self.moon.rift_boss_cleared as u8);

        h.write_u8(self.lunacy.mode as u8);
        h.write_f64(self.lunacy.value);
        h.write_f64(self.lunacy.max_value);
        h.write_u8(self.lunacy.current_tile);
        h.write_f64(self.lunacy.gestalt_spawn_timer_s);
        h.write_u32(self.lunacy.gestalts.len() as u32);
        for g in self.lunacy.gestalts.values() {
            h.write_u64(g.id);
            h.write_u8(g.kind as u8);
            h.write_f64(g.hp);
            h.write_f64(g.attack_cooldown_s);
            h.write_u8(g.active as u8);
        }

        h.write_u32(self.hot_springs.len() as u32);
        for s in self.hot_springs.values() {
            h.write_u64(s.id);
            h.write_u8(s.bath_bomb_active as u8);
            h.write_f64(s.bath_bomb_remaining_s);
        }

        h.write_u32(self.stone_fruit_bushes.len() as u32);
        for b in self.stone_fruit_bushes.values() {
            h.write_u64(b.id);
            h.write_u8(b.stage as u8);
            h.write_f64(b.growth_s);
        }

        h.write_u32(self.moon_glass_nodes.len() as u32);
        for n in self.moon_glass_nodes.values() {
            h.write_u64(n.id);
            h.write_f64(n.work_remaining);
            h.write_u8(n.depleted as u8);
        }

        match &self.fuelweaver {
            Some(fw) => {
                h.write_u8(1);
                h.write_u64(fw.id);
                h.write_f64(fw.hp);
                h.write_u8(fw.phase);
                h.write_u8(fw.defeated as u8);
                h.write_u32(fw.unseen_hands.len() as u32);
                for a in &fw.unseen_hands {
                    h.write_u64(a.id);
                    h.write_u8(a.alive as u8);
                }
                h.write_u32(fw.woven_shadows.len() as u32);
                for a in &fw.woven_shadows {
                    h.write_u64(a.id);
                    h.write_u8(a.alive as u8);
                }
            }
            None => h.write_u8(0),
        }

        match &self.champion {
            Some(ch) => {
                h.write_u8(1);
                h.write_u64(ch.id);
                h.write_u8(ch.phase as u8);
                h.write_f64(ch.hp);
                h.write_u8(ch.shield_active as u8);
                h.write_u8(ch.loot_dropped as u8);
            }
            None => h.write_u8(0),
        }

        h.finish()
    }

    pub fn state_digest_u128(&self) -> u128 {
        let d = self.state_digest();
        ((d.hi as u128) << 64) | (d.lo as u128)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extract_json_number(section: &str, key: &str) -> Option<f64> {
        let pat = format!("\"{key}\":");
        let idx = section.find(&pat)?;
        let rest = section[idx + pat.len()..].trim_start();
        let end = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == 'e' || c == 'E' || c == '+'))
            .unwrap_or(rest.len());
        rest[..end].parse::<f64>().ok()
    }

    #[test]
    fn moon_phase_20_day_cycle_and_full_moon_triggers() {
        let mut cycle = MoonCycle::default();
        assert_eq!(cycle.phase(), MoonPhase::New);
        assert!(!cycle.is_full_moon());

        cycle.step(tuning::TOTAL_DAY_TIME * 10.0);
        assert_eq!(cycle.cycle_day(), 10);
        assert_eq!(cycle.phase(), MoonPhase::Full);
        assert!(cycle.pigman_becomes_werepig());
        assert!(cycle.glommer_statue_blooms());
        assert!(!cycle.lunar_rift_ready());
        cycle.rift_boss_cleared = true;
        assert!(cycle.lunar_rift_ready());

        cycle.step(tuning::TOTAL_DAY_TIME * 10.0);
        assert_eq!(cycle.cycle_day(), 0);
        assert_eq!(cycle.phase(), MoonPhase::New);
    }

    #[test]
    fn enlightenment_inversion_gestalt_spawning_and_resources() {
        let mut world = LunarWorldState::new(9);
        world.lunacy.value = 10.0; // low sanity before landing
        let flip = world.step_player_turf(lunar_tiles::PEBBLEBEACH);
        assert!(matches!(flip, Some(LunarEvent::SanityModeFlipped { mode: SanityMode::Enlightenment, .. })));
        assert!((world.lunacy.value - 90.0).abs() < 1e-9);
        assert!(world.lunacy.should_spawn_gestalt());
        assert!(!world.lunacy.should_spawn_greater_gestalt());

        world.lunacy.add_delta(8.0);
        assert!(world.lunacy.should_spawn_greater_gestalt());
        let evs = world.tick(0.5);
        assert!(evs.iter().any(|e| matches!(e, LunarEvent::GestaltSpawned { kind: GestaltKind::GreaterGestalt, .. })));

        // Safe when enlightenment kept low
        world.lunacy.value = 15.0;
        assert!(world.lunacy.is_safe());

        // Glass cutter: 68 dmg, 100 durability, half wear vs Shadow
        let mut cutter = GlassCutter::new();
        assert_eq!(cutter.strike(Alignment::Shadow).unwrap(), 68.0);
        assert_eq!(cutter.durability, 100);
        cutter.strike(Alignment::Shadow).unwrap();
        assert_eq!(cutter.durability, 99);

        // Hot spring + bath bomb, stone fruit bush, moon glass
        world.hot_springs.insert(1, HotSpringState::new(1, 0.0, 0.0));
        world.activate_bath_bomb(1).unwrap();
        let soak = world.soak_in_hot_spring(1, 1.0).unwrap();
        assert!(matches!(soak[0], LunarEvent::HotSpringSoak { hp_healed, .. } if (hp_healed - 2.0).abs() < 1e-9));

        world.stone_fruit_bushes.insert(2, StoneFruitBush::new(2, 1.0, 0.0, StoneFruitStage::Ripe));
        assert!(matches!(world.harvest_stone_fruit(2).unwrap(), LunarEvent::ResourceHarvested { item: LunarItemKind::StoneFruit, qty: 3, .. }));
        world.moon_glass_nodes.insert(3, MoonGlassNode::new(3, 2.0, 0.0));
        assert!(world.mine_moon_glass(3, 4.0).unwrap().is_some());
    }

    #[test]
    fn planar_combat_resolver_and_alignment_bonus() {
        let atk = PlanarDamageSpec {
            physical: 100.0,
            planar: 30.0,
            attacker_alignment: Alignment::Lunar,
        };
        let def = PlanarDefenseSpec {
            armor_absorption: 0.8,
            planar_defense: 10.0,
            defender_alignment: Alignment::Shadow,
        };
        let res = resolve_planar_damage(atk, def);
        assert!((res.alignment_mult - 1.1).abs() < 1e-9);
        assert!((res.physical_taken - 22.0).abs() < 1e-9);
        assert!((res.planar_taken - 23.0).abs() < 1e-9);
        assert!((res.total_damage - 45.0).abs() < 1e-9);

        // Defense exceeding planar clamps planar damage at 0
        let blocked = resolve_planar_damage(
            PlanarDamageSpec {
                physical: 0.0,
                planar: 5.0,
                attacker_alignment: Alignment::Neutral,
            },
            PlanarDefenseSpec {
                armor_absorption: 0.0,
                planar_defense: 20.0,
                defender_alignment: Alignment::Neutral,
            },
        );
        assert_eq!(blocked.planar_taken, 0.0);
    }

    #[test]
    fn fuelweaver_shield_woven_heal_and_loot() {
        let mut world = LunarWorldState::new(31);
        world.spawn_fuelweaver(1);
        let (d1, _) = world.damage_fuelweaver(7000.0).unwrap();
        assert_eq!(d1, 7000.0);
        assert_eq!(world.fuelweaver.as_ref().unwrap().phase, 2);

        // Unseen hands activate shadow shield invulnerability
        let fw = world.fuelweaver.as_mut().unwrap();
        fw.summon_unseen_hands();
        assert!(fw.shadow_shield_active());
        let (blocked, _) = world.damage_fuelweaver(5000.0).unwrap();
        assert_eq!(blocked, 0.0);

        let hand_ids: Vec<u64> = world.fuelweaver.as_ref().unwrap().unseen_hands.iter().map(|h| h.id).collect();
        for id in hand_ids {
            assert!(world.fuelweaver.as_mut().unwrap().kill_unseen_hand(id));
        }
        assert!(!world.fuelweaver.as_ref().unwrap().shadow_shield_active());

        // Woven shadows heal if not cleared
        let hp_before_heal = world.fuelweaver.as_ref().unwrap().hp;
        world.fuelweaver.as_mut().unwrap().summon_woven_shadows(2);
        let heal_evs = world.tick(engine_defaults::WOVEN_SHADOW_FEAST_WINDOW_S + 0.1);
        assert!(heal_evs.iter().any(|e| matches!(e, LunarEvent::FuelweaverWovenHeal { healed_hp, adds_consumed: 2 } if (*healed_hp - 800.0).abs() < 1e-9)));
        assert!((world.fuelweaver.as_ref().unwrap().hp - (hp_before_heal + 800.0)).abs() < 1e-9);

        // Clear shadow shield again if phase 2 summoned hands during tick, then finish boss
        let h2: Vec<u64> = world.fuelweaver.as_ref().unwrap().unseen_hands.iter().filter(|h| h.alive).map(|h| h.id).collect();
        for id in h2 {
            world.fuelweaver.as_mut().unwrap().kill_unseen_hand(id);
        }
        assert!(heal_evs.iter().any(|e| matches!(e, LunarEvent::FuelweaverBoneCageSnare { .. })));
        assert!(heal_evs.iter().any(|e| matches!(e, LunarEvent::FuelweaverMindControl { .. })));
        let (_, loot) = world.damage_fuelweaver(20000.0).unwrap();
        assert!(loot.iter().any(|e| matches!(e, LunarEvent::FuelweaverLoot { item: LunarItemKind::Thurible, .. })));
        assert!(loot.iter().any(|e| matches!(e, LunarEvent::FuelweaverLoot { item: LunarItemKind::SkeletonHat, .. })));
        assert!(loot.iter().any(|e| matches!(e, LunarEvent::FuelweaverLoot { item: LunarItemKind::ArmorSkeleton, .. })));
    }

    #[test]
    fn champion_phase1_shield_and_serde_trait_bounds() {
        fn assert_serde<T: Serialize + for<'de> Deserialize<'de>>() {}
        assert_serde::<LunarWorldState>();

        let mut world = LunarWorldState::new(55);
        world.spawn_celestial_champion(1);
        let (first, _) = world.damage_champion(2500.0).unwrap();
        assert_eq!(first, 2500.0);
        assert!(world.champion.as_ref().unwrap().shield_active);
        let (absorbed, _) = world.damage_champion(1000.0).unwrap();
        assert!((absorbed - 200.0).abs() < 1e-9);
        world.tick(engine_defaults::ALTERGUARDIAN_PHASE1_SHIELD_S + 0.1);
        assert!(!world.champion.as_ref().unwrap().shield_active);
    }

    #[test]
    fn celestial_champion_three_phase_chain_and_oracle_parity() {
        let mut world = LunarWorldState::new(88);
        world.spawn_celestial_champion(10);
        let (_, p2_evs) = world.damage_champion(10000.0).unwrap();
        assert!(p2_evs.iter().any(|e| matches!(e, LunarEvent::ChampionPhaseChanged { phase: ChampionPhase::Phase2, hp } if (*hp - 13000.0).abs() < 1e-9)));
        let (_, p3_evs) = world.damage_champion(13000.0).unwrap();
        assert!(p3_evs.iter().any(|e| matches!(e, LunarEvent::ChampionPhaseChanged { phase: ChampionPhase::Phase3, hp } if (*hp - 14000.0).abs() < 1e-9)));
        let (_, kill_evs) = world.damage_champion(14000.0).unwrap();
        assert!(kill_evs.iter().any(|e| matches!(e, LunarEvent::ChampionLoot { item: LunarItemKind::AlterGuardianHat, .. })));
        assert!(kill_evs.iter().any(|e| matches!(e, LunarEvent::ChampionLoot { item: LunarItemKind::AlterGuardianHatShard, .. })));
        assert!(world.moon.rift_boss_cleared);

        let mut w_clone = LunarWorldState::new(88);
        w_clone.spawn_celestial_champion(10);
        w_clone.damage_champion(10000.0).unwrap();
        w_clone.damage_champion(13000.0).unwrap();
        w_clone.damage_champion(14000.0).unwrap();
        assert_eq!(world.state_digest(), w_clone.state_digest());

        let oracle_path = r"C:\Users\Administrator\.gemini\antigravity\scratch\opendst\.cache\dst_oracle\bosses_full.json";
        if let Ok(raw) = std::fs::read_to_string(oracle_path) {
            let checks = [
                ("stalker_atrium", tuning::STALKER_ATRIUM_HEALTH, tuning::STALKER_DAMAGE, tuning::STALKER_ATRIUM_ATTACK_PERIOD),
                ("alterguardian_phase1", tuning::ALTERGUARDIAN_PHASE1_HEALTH, tuning::ALTERGUARDIAN_PHASE1_ROLLDAMAGE, tuning::ALTERGUARDIAN_PHASE1_ATTACK_PERIOD),
                ("alterguardian_phase2", tuning::ALTERGUARDIAN_PHASE2_MAXHEALTH, tuning::ALTERGUARDIAN_PHASE2_DAMAGE, tuning::ALTERGUARDIAN_PHASE2_ATTACK_PERIOD),
                ("alterguardian_phase3", tuning::ALTERGUARDIAN_PHASE3_MAXHEALTH, tuning::ALTERGUARDIAN_PHASE3_DAMAGE, tuning::ALTERGUARDIAN_PHASE3_ATTACK_PERIOD),
            ];
            for (boss_id, hp, dmg, period) in checks {
                let needle = format!("\"{boss_id}\"");
                let pos = raw.find(&needle).unwrap_or_else(|| panic!("missing oracle boss {boss_id}"));
                let slice = &raw[pos..raw.len().min(pos + 2200)];
                assert_eq!(extract_json_number(slice, "health"), Some(hp), "{boss_id} health");
                assert_eq!(extract_json_number(slice, "damage"), Some(dmg), "{boss_id} damage");
                assert_eq!(extract_json_number(slice, "attack_period"), Some(period), "{boss_id} period");
            }
            if let Some(pos) = raw.find("\"alterguardian_phase2\"") {
                let slice = &raw[pos..raw.len().min(pos + 2200)];
                assert_eq!(extract_json_number(slice, "ALTERGUARDIAN_PHASE2_STARTHEALTH"), Some(tuning::ALTERGUARDIAN_PHASE2_STARTHEALTH));
            }
            if let Some(pos) = raw.find("\"alterguardian_phase3\"") {
                let slice = &raw[pos..raw.len().min(pos + 2200)];
                assert_eq!(extract_json_number(slice, "ALTERGUARDIAN_PHASE3_STARTHEALTH"), Some(tuning::ALTERGUARDIAN_PHASE3_STARTHEALTH));
            }
        }
    }

    #[test]
    fn non_finite_dt_and_missing_spring_do_not_corrupt_state_or_rng() {
        let mut world = LunarWorldState::new(42);
        world.hot_springs.insert(1, HotSpringState::new(1, 0.0, 0.0));
        let rng_before = world.rng_state;
        assert!(world.soak_in_hot_spring(1, f64::NAN).is_err());
        assert!(world.soak_in_hot_spring(1, f64::INFINITY).is_err());
        assert!(world.soak_in_hot_spring(1, 0.0).is_err());
        assert!(world.soak_in_hot_spring(1, -1.0).is_err());
        assert!(world.soak_in_hot_spring(999, 1.0).is_err());
        assert_eq!(world.rng_state, rng_before);
        assert_eq!(world.hot_springs.get(&1).unwrap().tick_accum_s, 0.0);

        let mut moon = MoonCycle {
            day: 1,
            ..MoonCycle::default()
        };
        let moon_before = moon.elapsed_in_day_s;
        assert_eq!(moon.step(f64::NAN), None);
        assert_eq!(moon.step(f64::INFINITY), None);
        assert_eq!(moon.step(-5.0), None);
        assert_eq!(moon.elapsed_in_day_s, moon_before);

        let mut lunacy = LunacyState {
            value: 50.0,
            ..LunacyState::default()
        };
        lunacy.add_delta(f64::NAN);
        lunacy.add_delta(f64::INFINITY);
        lunacy.add_delta(f64::NEG_INFINITY);
        assert_eq!(lunacy.value, 50.0);
        lunacy.max_value = -1.0;
        lunacy.add_delta(10.0);
        assert_eq!(lunacy.value, 50.0);
        lunacy.max_value = f64::NAN;
        lunacy.add_delta(10.0);
        assert_eq!(lunacy.value, 50.0);
    }
}
