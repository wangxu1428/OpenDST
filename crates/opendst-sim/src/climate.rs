//! Pure-Rust Stage 3 (`v0.7`) Climate, Seasons, Temperature, Wetness, Containers & Farming Engine.
//!
//! 100% deterministic, zero Lua, zero global RNG, zero wall-clock dependencies,
//! and ready for Persistence Schema v5 (`Serialize`/`Deserialize` + `climate_digest()`).

use crate::digest::{DigestHasher, WorldDigest};
use crate::survival::DayPhase;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Pure-Rust Stage 3 official Steam DST constant registry.
///
/// Every constant in [`v07_tuning_entries`] is verified verbatim against
/// `.cache/dst_oracle/tuning_evaluated.json` (`evaluated_values`).
pub mod tuning {
    /// Total count of official Stage 3 oracle constants (22 v0.5 baseline + 99 new Stage 3 keys).
    pub const V07_ORACLE_TUNING_COUNT: usize = 121;

    // -------------------------------------------------------------------------
    // 22 v0.5 baseline oracle constants
    // -------------------------------------------------------------------------
    pub const AXE_USES: f64 = 100.0;
    pub const CALORIES_SMALL: f64 = 12.5;
    pub const CALORIES_TINY: f64 = 9.375;
    pub const CAMPFIRE_FUEL_MAX: f64 = 270.0;
    pub const CAMPFIRE_FUEL_START: f64 = 135.0;
    pub const EVERGREEN_CHOPS_NORMAL: f64 = 10.0;
    pub const EVERGREEN_CHOPS_SMALL: f64 = 5.0;
    pub const EVERGREEN_CHOPS_TALL: f64 = 15.0;
    pub const HEALING_TINY: f64 = 1.0;
    pub const LARGE_FUEL: f64 = 180.0;
    pub const MED_FUEL: f64 = 45.0;
    pub const SANITY_NIGHT_DARK: f64 = -50.0 / 60.0;
    pub const SANITY_NIGHT_MID: f64 = -5.0 / 60.0;
    pub const SEG_TIME: f64 = 30.0;
    pub const SMALL_FUEL: f64 = 15.0;
    pub const STARVE_KILL_TIME: f64 = 120.0;
    pub const TOTAL_DAY_TIME: f64 = 480.0;
    pub const WILSON_HEALTH: f64 = 150.0;
    pub const WILSON_HUNGER: f64 = 150.0;
    pub const WILSON_HUNGER_RATE: f64 = 75.0 / 480.0;
    pub const WILSON_RUN_SPEED: f64 = 6.0;
    pub const WILSON_SANITY: f64 = 200.0;

    // -------------------------------------------------------------------------
    // Seasons & Day Segments (12 Stage 3 oracle constants)
    // -------------------------------------------------------------------------
    pub const AUTUMN_LENGTH: f64 = 20.0;
    pub const WINTER_LENGTH: f64 = 15.0;
    pub const SPRING_LENGTH: f64 = 20.0;
    pub const SUMMER_LENGTH: f64 = 15.0;
    pub const DAY_SEGS_DEFAULT: f64 = 10.0;
    pub const DUSK_SEGS_DEFAULT: f64 = 4.0;
    pub const NIGHT_SEGS_DEFAULT: f64 = 2.0;
    pub const SPRING_COMBAT_MOD: f64 = 1.33;
    pub const SPRING_FIRE_RANGE_MOD: f64 = 0.67;
    pub const SPRING_GROWTH_MODIFIER: f64 = 0.75;
    pub const SUMMER_RAIN_TEMP: f64 = -20.0;
    pub const DAY_HEAT: f64 = 8.0;

    // -------------------------------------------------------------------------
    // Temperature & Insulation (24 Stage 3 oracle constants)
    // -------------------------------------------------------------------------
    pub const STARTING_TEMP: f64 = 35.0;
    pub const OVERHEAT_TEMP: f64 = 70.0;
    pub const MIN_ENTITY_TEMP: f64 = -20.0;
    pub const MAX_ENTITY_TEMP: f64 = 90.0;
    pub const FREEZING_KILL_TIME: f64 = 120.0;
    pub const WILLOW_FREEZING_KILL_TIME: f64 = 60.0;
    pub const WILLOW_OVERHEAT_KILL_TIME: f64 = 180.0;
    pub const TARGET_SLEEP_TEMP: f64 = 35.0;
    pub const INSULATION_TINY: f64 = 30.0;
    pub const INSULATION_SMALL: f64 = 60.0;
    pub const INSULATION_MED: f64 = 120.0;
    pub const INSULATION_MED_LARGE: f64 = 180.0;
    pub const INSULATION_LARGE: f64 = 240.0;
    pub const DUSK_INSULATION_BONUS: f64 = 60.0;
    pub const NIGHT_INSULATION_BONUS: f64 = 120.0;
    pub const INSULATION_PER_BEARD_BIT: f64 = 15.0;
    pub const WINTERHAT_PERISHTIME: f64 = 4800.0;
    pub const BEEFALOHAT_PERISHTIME: f64 = 4800.0;
    pub const EARMUFF_PERISHTIME: f64 = 2400.0;
    pub const STRAWHAT_PERISHTIME: f64 = 2400.0;
    pub const HOT_FOOD_BONUS_TEMP: f64 = 40.0;
    pub const COLD_FOOD_BONUS_TEMP: f64 = -40.0;
    pub const HEATROCK_NUMUSES: f64 = 8.0;
    pub const HEAT_ROCK_CARRIED_BONUS_HEAT_FACTOR: f64 = 2.1;

    // -------------------------------------------------------------------------
    // Rain, Wetness, Waterproofness & Lightning (27 Stage 3 oracle constants)
    // -------------------------------------------------------------------------
    pub const MAX_WETNESS: f64 = 100.0;
    pub const MOISTURE_WET_THRESHOLD: f64 = 35.0;
    pub const MOISTURE_DRY_THRESHOLD: f64 = 15.0;
    pub const MOISTURE_TEMP_PENALTY: f64 = 30.0;
    pub const MOISTURE_SANITY_PENALTY_MAX: f64 = -1.0 / 18.0;
    pub const WATERPROOFNESS_SMALL: f64 = 0.2;
    pub const WATERPROOFNESS_SMALLMED: f64 = 0.35;
    pub const WATERPROOFNESS_MED: f64 = 0.5;
    pub const WATERPROOFNESS_LARGE: f64 = 0.7;
    pub const WATERPROOFNESS_HUGE: f64 = 0.9;
    pub const WATERPROOFNESS_ABSOLUTE: f64 = 1.0;
    pub const WET_TIME: f64 = 10.0;
    pub const DRY_TIME: f64 = 10.0;
    pub const WET_ITEM_DAPPERNESS: f64 = -0.1;
    pub const WET_EMPTY_SLOT_DAPPERNESS: f64 = -0.2;
    pub const WET_FUEL_PENALTY: f64 = 0.75;
    pub const WET_HEAT_FACTOR_PENALTY: f64 = 0.75;
    pub const CAMPFIRE_RAIN_RATE: f64 = 2.5;
    pub const FIREPIT_RAIN_RATE: f64 = 2.0;
    pub const TORCH_RAIN_RATE: f64 = 1.5;
    pub const UMBRELLA_PERISHTIME: f64 = 2880.0;
    pub const UMBRELLA_USES: f64 = 20.0;
    pub const EYEBRELLA_PERISHTIME: f64 = 4320.0;
    pub const RAINCOAT_PERISHTIME: f64 = 4800.0;
    pub const RAINHAT_PERISHTIME: f64 = 4800.0;
    pub const LIGHTNING_DAMAGE: f64 = 10.0;
    pub const LIGHTNING_STRIKE_RADIUS: f64 = 3.0;

    // -------------------------------------------------------------------------
    // Perishables, Containers, Farming & Regrowth (36 Stage 3 oracle constants)
    // -------------------------------------------------------------------------
    pub const PERISH_TWO_DAY: f64 = 960.0;
    pub const PERISH_FASTISH: f64 = 3840.0;
    pub const PERISH_SUPERSLOW: f64 = 19200.0;
    pub const PERISH_FRIDGE_MULT: f64 = 0.5;
    pub const PERISH_WINTER_MULT: f64 = 0.75;
    pub const PERISH_SUMMER_MULT: f64 = 1.25;
    pub const PERISH_GROUND_MULT: f64 = 1.5;
    pub const PERISH_GLOBAL_MULT: f64 = 1.0;
    pub const PERISH_WET_MULT: f64 = 1.3;
    pub const PERISH_SALTBOX_MULT: f64 = 0.25;
    pub const PERISH_FRESH: f64 = 0.5;
    pub const PERISH_STALE: f64 = 0.2;
    pub const STALE_FOOD_HUNGER: f64 = 0.667;
    pub const STALE_FOOD_HEALTH: f64 = 0.333;
    pub const SPOILED_HUNGER: f64 = -10.0;
    pub const SPOILED_HEALTH: f64 = -1.0;
    pub const STACK_SIZE_TINYITEM: f64 = 60.0;
    pub const CROP_RAIN_BONUS: f64 = 3.0;
    pub const CROP_DARK_WITHER_TIME: f64 = 720.0;
    pub const MIN_CROP_GROW_TEMP: f64 = 5.0;
    pub const SEEDS_GROW_TIME: f64 = 1800.0;
    pub const SOIL_MAX_MOISTURE_VALUE: f64 = 100.0;
    pub const SOIL_MOISTURE_UPDATE_TIME: f64 = 5.0;
    pub const STARTING_NUTRIENTS_MIN: f64 = 20.0;
    pub const STARTING_NUTRIENTS_MAX: f64 = 40.0;
    pub const POOP_SOILCYCLES: f64 = 10.0;
    pub const COMPOST_SOILCYCLES: f64 = 10.0;
    pub const FARM_PLANT_CONSUME_NUTRIENT_LOW: f64 = 2.0;
    pub const FARM_PLANT_CONSUME_NUTRIENT_MED: f64 = 4.0;
    pub const FARM_PLANT_CONSUME_NUTRIENT_HIGH: f64 = 8.0;
    pub const SOIL_MAX_DRYING_TEMP: f64 = 70.0;
    pub const SOIL_MAX_TEMP_DRY_RATE: f64 = -0.05;
    pub const GRASS_REGROW_TIME: f64 = 1440.0;
    pub const SAPLING_REGROW_TIME: f64 = 1920.0;
    pub const BERRY_REGROW_TIME: f64 = 1440.0;
    pub const REEDS_REGROW_TIME: f64 = 1440.0;

    /// Exact 121-key Stage 3 official DST oracle constant table.
    ///
    /// Strictly excludes derived vanilla constants such as [`super::derived::OVERHEAT_KILL_TIME`].
    pub const V07_TUNING_ARRAY: [(&'static str, f64); V07_ORACLE_TUNING_COUNT] = [
        // 22 v0.5 baseline keys
        ("AXE_USES", AXE_USES),
        ("CALORIES_SMALL", CALORIES_SMALL),
        ("CALORIES_TINY", CALORIES_TINY),
        ("CAMPFIRE_FUEL_MAX", CAMPFIRE_FUEL_MAX),
        ("CAMPFIRE_FUEL_START", CAMPFIRE_FUEL_START),
        ("EVERGREEN_CHOPS_NORMAL", EVERGREEN_CHOPS_NORMAL),
        ("EVERGREEN_CHOPS_SMALL", EVERGREEN_CHOPS_SMALL),
        ("EVERGREEN_CHOPS_TALL", EVERGREEN_CHOPS_TALL),
        ("HEALING_TINY", HEALING_TINY),
        ("LARGE_FUEL", LARGE_FUEL),
        ("MED_FUEL", MED_FUEL),
        ("SANITY_NIGHT_DARK", SANITY_NIGHT_DARK),
        ("SANITY_NIGHT_MID", SANITY_NIGHT_MID),
        ("SEG_TIME", SEG_TIME),
        ("SMALL_FUEL", SMALL_FUEL),
        ("STARVE_KILL_TIME", STARVE_KILL_TIME),
        ("TOTAL_DAY_TIME", TOTAL_DAY_TIME),
        ("WILSON_HEALTH", WILSON_HEALTH),
        ("WILSON_HUNGER", WILSON_HUNGER),
        ("WILSON_HUNGER_RATE", WILSON_HUNGER_RATE),
        ("WILSON_RUN_SPEED", WILSON_RUN_SPEED),
        ("WILSON_SANITY", WILSON_SANITY),
        // 12 Seasons & Day Segments keys
        ("AUTUMN_LENGTH", AUTUMN_LENGTH),
        ("WINTER_LENGTH", WINTER_LENGTH),
        ("SPRING_LENGTH", SPRING_LENGTH),
        ("SUMMER_LENGTH", SUMMER_LENGTH),
        ("DAY_SEGS_DEFAULT", DAY_SEGS_DEFAULT),
        ("DUSK_SEGS_DEFAULT", DUSK_SEGS_DEFAULT),
        ("NIGHT_SEGS_DEFAULT", NIGHT_SEGS_DEFAULT),
        ("SPRING_COMBAT_MOD", SPRING_COMBAT_MOD),
        ("SPRING_FIRE_RANGE_MOD", SPRING_FIRE_RANGE_MOD),
        ("SPRING_GROWTH_MODIFIER", SPRING_GROWTH_MODIFIER),
        ("SUMMER_RAIN_TEMP", SUMMER_RAIN_TEMP),
        ("DAY_HEAT", DAY_HEAT),
        // 24 Temperature & Insulation keys
        ("STARTING_TEMP", STARTING_TEMP),
        ("OVERHEAT_TEMP", OVERHEAT_TEMP),
        ("MIN_ENTITY_TEMP", MIN_ENTITY_TEMP),
        ("MAX_ENTITY_TEMP", MAX_ENTITY_TEMP),
        ("FREEZING_KILL_TIME", FREEZING_KILL_TIME),
        ("WILLOW_FREEZING_KILL_TIME", WILLOW_FREEZING_KILL_TIME),
        ("WILLOW_OVERHEAT_KILL_TIME", WILLOW_OVERHEAT_KILL_TIME),
        ("TARGET_SLEEP_TEMP", TARGET_SLEEP_TEMP),
        ("INSULATION_TINY", INSULATION_TINY),
        ("INSULATION_SMALL", INSULATION_SMALL),
        ("INSULATION_MED", INSULATION_MED),
        ("INSULATION_MED_LARGE", INSULATION_MED_LARGE),
        ("INSULATION_LARGE", INSULATION_LARGE),
        ("DUSK_INSULATION_BONUS", DUSK_INSULATION_BONUS),
        ("NIGHT_INSULATION_BONUS", NIGHT_INSULATION_BONUS),
        ("INSULATION_PER_BEARD_BIT", INSULATION_PER_BEARD_BIT),
        ("WINTERHAT_PERISHTIME", WINTERHAT_PERISHTIME),
        ("BEEFALOHAT_PERISHTIME", BEEFALOHAT_PERISHTIME),
        ("EARMUFF_PERISHTIME", EARMUFF_PERISHTIME),
        ("STRAWHAT_PERISHTIME", STRAWHAT_PERISHTIME),
        ("HOT_FOOD_BONUS_TEMP", HOT_FOOD_BONUS_TEMP),
        ("COLD_FOOD_BONUS_TEMP", COLD_FOOD_BONUS_TEMP),
        ("HEATROCK_NUMUSES", HEATROCK_NUMUSES),
        (
            "HEAT_ROCK_CARRIED_BONUS_HEAT_FACTOR",
            HEAT_ROCK_CARRIED_BONUS_HEAT_FACTOR,
        ),
        // 27 Rain, Wetness, Waterproofness & Lightning keys
        ("MAX_WETNESS", MAX_WETNESS),
        ("MOISTURE_WET_THRESHOLD", MOISTURE_WET_THRESHOLD),
        ("MOISTURE_DRY_THRESHOLD", MOISTURE_DRY_THRESHOLD),
        ("MOISTURE_TEMP_PENALTY", MOISTURE_TEMP_PENALTY),
        ("MOISTURE_SANITY_PENALTY_MAX", MOISTURE_SANITY_PENALTY_MAX),
        ("WATERPROOFNESS_SMALL", WATERPROOFNESS_SMALL),
        ("WATERPROOFNESS_SMALLMED", WATERPROOFNESS_SMALLMED),
        ("WATERPROOFNESS_MED", WATERPROOFNESS_MED),
        ("WATERPROOFNESS_LARGE", WATERPROOFNESS_LARGE),
        ("WATERPROOFNESS_HUGE", WATERPROOFNESS_HUGE),
        ("WATERPROOFNESS_ABSOLUTE", WATERPROOFNESS_ABSOLUTE),
        ("WET_TIME", WET_TIME),
        ("DRY_TIME", DRY_TIME),
        ("WET_ITEM_DAPPERNESS", WET_ITEM_DAPPERNESS),
        ("WET_EMPTY_SLOT_DAPPERNESS", WET_EMPTY_SLOT_DAPPERNESS),
        ("WET_FUEL_PENALTY", WET_FUEL_PENALTY),
        ("WET_HEAT_FACTOR_PENALTY", WET_HEAT_FACTOR_PENALTY),
        ("CAMPFIRE_RAIN_RATE", CAMPFIRE_RAIN_RATE),
        ("FIREPIT_RAIN_RATE", FIREPIT_RAIN_RATE),
        ("TORCH_RAIN_RATE", TORCH_RAIN_RATE),
        ("UMBRELLA_PERISHTIME", UMBRELLA_PERISHTIME),
        ("UMBRELLA_USES", UMBRELLA_USES),
        ("EYEBRELLA_PERISHTIME", EYEBRELLA_PERISHTIME),
        ("RAINCOAT_PERISHTIME", RAINCOAT_PERISHTIME),
        ("RAINHAT_PERISHTIME", RAINHAT_PERISHTIME),
        ("LIGHTNING_DAMAGE", LIGHTNING_DAMAGE),
        ("LIGHTNING_STRIKE_RADIUS", LIGHTNING_STRIKE_RADIUS),
        // 36 Perishables, Containers, Farming & Regrowth keys
        ("PERISH_TWO_DAY", PERISH_TWO_DAY),
        ("PERISH_FASTISH", PERISH_FASTISH),
        ("PERISH_SUPERSLOW", PERISH_SUPERSLOW),
        ("PERISH_FRIDGE_MULT", PERISH_FRIDGE_MULT),
        ("PERISH_WINTER_MULT", PERISH_WINTER_MULT),
        ("PERISH_SUMMER_MULT", PERISH_SUMMER_MULT),
        ("PERISH_GROUND_MULT", PERISH_GROUND_MULT),
        ("PERISH_GLOBAL_MULT", PERISH_GLOBAL_MULT),
        ("PERISH_WET_MULT", PERISH_WET_MULT),
        ("PERISH_SALTBOX_MULT", PERISH_SALTBOX_MULT),
        ("PERISH_FRESH", PERISH_FRESH),
        ("PERISH_STALE", PERISH_STALE),
        ("STALE_FOOD_HUNGER", STALE_FOOD_HUNGER),
        ("STALE_FOOD_HEALTH", STALE_FOOD_HEALTH),
        ("SPOILED_HUNGER", SPOILED_HUNGER),
        ("SPOILED_HEALTH", SPOILED_HEALTH),
        ("STACK_SIZE_TINYITEM", STACK_SIZE_TINYITEM),
        ("CROP_RAIN_BONUS", CROP_RAIN_BONUS),
        ("CROP_DARK_WITHER_TIME", CROP_DARK_WITHER_TIME),
        ("MIN_CROP_GROW_TEMP", MIN_CROP_GROW_TEMP),
        ("SEEDS_GROW_TIME", SEEDS_GROW_TIME),
        ("SOIL_MAX_MOISTURE_VALUE", SOIL_MAX_MOISTURE_VALUE),
        ("SOIL_MOISTURE_UPDATE_TIME", SOIL_MOISTURE_UPDATE_TIME),
        ("STARTING_NUTRIENTS_MIN", STARTING_NUTRIENTS_MIN),
        ("STARTING_NUTRIENTS_MAX", STARTING_NUTRIENTS_MAX),
        ("POOP_SOILCYCLES", POOP_SOILCYCLES),
        ("COMPOST_SOILCYCLES", COMPOST_SOILCYCLES),
        (
            "FARM_PLANT_CONSUME_NUTRIENT_LOW",
            FARM_PLANT_CONSUME_NUTRIENT_LOW,
        ),
        (
            "FARM_PLANT_CONSUME_NUTRIENT_MED",
            FARM_PLANT_CONSUME_NUTRIENT_MED,
        ),
        (
            "FARM_PLANT_CONSUME_NUTRIENT_HIGH",
            FARM_PLANT_CONSUME_NUTRIENT_HIGH,
        ),
        ("SOIL_MAX_DRYING_TEMP", SOIL_MAX_DRYING_TEMP),
        ("SOIL_MAX_TEMP_DRY_RATE", SOIL_MAX_TEMP_DRY_RATE),
        ("GRASS_REGROW_TIME", GRASS_REGROW_TIME),
        ("SAPLING_REGROW_TIME", SAPLING_REGROW_TIME),
        ("BERRY_REGROW_TIME", BERRY_REGROW_TIME),
        ("REEDS_REGROW_TIME", REEDS_REGROW_TIME),
    ];

    /// Export all 121 verified Stage 3 official Steam DST oracle tuning entries.
    pub fn v07_tuning_entries() -> Vec<(&'static str, f64)> {
        V07_TUNING_ARRAY.to_vec()
    }

    /// Alias for [`v07_tuning_entries`] exporting the strict 121 oracle-exact entries
    /// (excluding derived constants such as `OVERHEAT_KILL_TIME`).
    pub fn v07_oracle_tuning_entries() -> Vec<(&'static str, f64)> {
        V07_TUNING_ARRAY.to_vec()
    }
}

/// Derived vanilla DST gameplay constants strictly kept outside the 121-key oracle array.
pub mod derived {
    /// Vanilla DST default player overheating kill time (`120.0s`, matching `FREEZING_KILL_TIME`).
    ///
    /// Note: `.cache/dst_oracle/tuning_evaluated.json` emits `WILLOW_OVERHEAT_KILL_TIME=180.0`
    /// but omits a separate `OVERHEAT_KILL_TIME` key, so this constant is explicitly isolated here.
    pub const OVERHEAT_KILL_TIME: f64 = 120.0;
}

pub use tuning::{v07_tuning_entries, V07_ORACLE_TUNING_COUNT};

/// Canonical Stage 3 item numeric codes (preserving v0.5 `0..=7` and v0.6 `8..=32`).
pub mod item_codes {
    pub const NONE: u16 = 0;
    pub const WINTER_HAT: u16 = 33;
    pub const BEEFALO_HAT: u16 = 34;
    pub const EARMUFFS_HAT: u16 = 35;
    pub const STRAW_HAT: u16 = 36;
    pub const UMBRELLA: u16 = 37;
    pub const RAIN_HAT: u16 = 38;
    pub const RAIN_COAT: u16 = 39;
    pub const HEAT_ROCK: u16 = 40;
    pub const BACKPACK: u16 = 41;
    pub const SEEDS: u16 = 42;
    pub const POOP: u16 = 43;
    pub const CARROT: u16 = 44;
    pub const CARROT_COOKED: u16 = 45;
    pub const BEEFALO_WOOL: u16 = 46;
    pub const PIG_SKIN: u16 = 47;
    pub const CORN: u16 = 48;
    pub const DRAGONFRUIT: u16 = 49;
}

// =============================================================================
// Deterministic SplitMix64 helper (zero external RNG, zero global state)
// =============================================================================

#[inline]
fn splitmix64_next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[inline]
fn splitmix64_unit_f32(state: &mut u64) -> f32 {
    let bits = splitmix64_next(state) >> 40; // top 24 bits
    (bits as f32) / ((1u32 << 24) as f32)
}

/// Pure-arithmetic C1 smooth periodic wave in `[-1.0, 1.0]`.
/// Peaks at `+1.0` when `u = 0.5`, troughs at `-1.0` when `u = 0.0` or `1.0`.
/// Completely transcendental-free for bit-identical cross-platform determinism.
#[inline]
fn smooth_periodic_wave(u: f32) -> f32 {
    let wrapped = u.rem_euclid(1.0);
    let tent = 1.0 - (2.0 * wrapped - 1.0).abs();
    let hermite = tent * tent * (3.0 - 2.0 * tent);
    2.0 * hermite - 1.0
}

// =============================================================================
// 1. Seasons & Calendar (`SeasonKind`, `SeasonClock`)
// =============================================================================

/// Four-season calendar order (`Autumn -> Winter -> Spring -> Summer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum SeasonKind {
    Autumn = 0,
    Winter = 1,
    Spring = 2,
    Summer = 3,
}

impl SeasonKind {
    pub const ALL: [SeasonKind; 4] = [
        SeasonKind::Autumn,
        SeasonKind::Winter,
        SeasonKind::Spring,
        SeasonKind::Summer,
    ];

    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    #[inline]
    pub const fn from_u8(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Autumn),
            1 => Some(Self::Winter),
            2 => Some(Self::Spring),
            3 => Some(Self::Summer),
            _ => None,
        }
    }

    #[inline]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Autumn => "Autumn",
            Self::Winter => "Winter",
            Self::Spring => "Spring",
            Self::Summer => "Summer",
        }
    }

    #[inline]
    pub const fn next(self) -> Self {
        match self {
            Self::Autumn => Self::Winter,
            Self::Winter => Self::Spring,
            Self::Spring => Self::Summer,
            Self::Summer => Self::Autumn,
        }
    }

    /// Official default DST season length in days (`20 / 15 / 20 / 15` = 70-day year).
    #[inline]
    pub const fn default_length_days(self) -> u16 {
        match self {
            Self::Autumn => tuning::AUTUMN_LENGTH as u16,
            Self::Winter => tuning::WINTER_LENGTH as u16,
            Self::Spring => tuning::SPRING_LENGTH as u16,
            Self::Summer => tuning::SUMMER_LENGTH as u16,
        }
    }

    /// Seasonal `(day, dusk, night)` segment distribution (always sums to `16` segments = `480s`).
    ///
    /// Matches `V07_SPEC.md`:
    /// - `Autumn`: `10 / 4 / 2`
    /// - `Winter`: `6 / 4 / 6` (min day `5` at winter solstice via [`SeasonClock::segments`])
    /// - `Spring`: `10 / 4 / 2`
    /// - `Summer`: `12 / 2 / 2`
    #[inline]
    pub const fn day_segments(self) -> (u8, u8, u8) {
        match self {
            Self::Autumn => (10, 4, 2),
            Self::Winter => (6, 4, 6),
            Self::Spring => (10, 4, 2),
            Self::Summer => (12, 2, 2),
        }
    }

    /// Perish rate multiplier for the current season (`0.75` Winter, `1.25` Summer, `1.0` otherwise).
    #[inline]
    pub const fn perish_mult(self) -> f32 {
        match self {
            Self::Winter => tuning::PERISH_WINTER_MULT as f32,
            Self::Summer => tuning::PERISH_SUMMER_MULT as f32,
            Self::Autumn | Self::Spring => tuning::PERISH_GLOBAL_MULT as f32,
        }
    }

    /// Crop / flora growth rate multiplier (`1.0 / SPRING_GROWTH_MODIFIER` in Spring).
    #[inline]
    pub fn growth_rate_mult(self) -> f32 {
        match self {
            Self::Spring => (1.0 / tuning::SPRING_GROWTH_MODIFIER) as f32,
            _ => 1.0,
        }
    }

    /// Fire warmth/light range modifier (`SPRING_FIRE_RANGE_MOD = 0.67` in Spring).
    #[inline]
    pub const fn fire_range_mod(self) -> f32 {
        match self {
            Self::Spring => tuning::SPRING_FIRE_RANGE_MOD as f32,
            _ => 1.0,
        }
    }

    /// Spring combat aggression modifier (`SPRING_COMBAT_MOD = 1.33`).
    #[inline]
    pub const fn combat_mod(self) -> f32 {
        match self {
            Self::Spring => tuning::SPRING_COMBAT_MOD as f32,
            _ => 1.0,
        }
    }
}

/// Deterministic four-season world calendar and diurnal clock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeasonClock {
    /// 1-indexed monotonic world day counter.
    pub total_day: u32,
    /// 1-indexed year counter (increments when Summer wraps into Autumn).
    pub year: u32,
    /// Active season.
    pub season: SeasonKind,
    /// 1-indexed day within the active season (`1..=season_length`).
    pub season_day: u16,
    /// Elapsed seconds in the current day (`0.0..TOTAL_DAY_TIME`).
    pub time_in_day: f32,
    pub autumn_len: u16,
    pub winter_len: u16,
    pub spring_len: u16,
    pub summer_len: u16,
}

impl Default for SeasonClock {
    fn default() -> Self {
        Self::new()
    }
}

impl SeasonClock {
    pub fn new() -> Self {
        Self {
            total_day: 1,
            year: 1,
            season: SeasonKind::Autumn,
            season_day: 1,
            time_in_day: 0.0,
            autumn_len: SeasonKind::Autumn.default_length_days(),
            winter_len: SeasonKind::Winter.default_length_days(),
            spring_len: SeasonKind::Spring.default_length_days(),
            summer_len: SeasonKind::Summer.default_length_days(),
        }
    }

    /// Construct a clock with custom non-zero season lengths.
    pub fn with_season_lengths(autumn: u16, winter: u16, spring: u16, summer: u16) -> Self {
        Self {
            autumn_len: autumn.max(1),
            winter_len: winter.max(1),
            spring_len: spring.max(1),
            summer_len: summer.max(1),
            ..Self::new()
        }
    }

    #[inline]
    pub fn season_length(&self, season: SeasonKind) -> u16 {
        match season {
            SeasonKind::Autumn => self.autumn_len.max(1),
            SeasonKind::Winter => self.winter_len.max(1),
            SeasonKind::Spring => self.spring_len.max(1),
            SeasonKind::Summer => self.summer_len.max(1),
        }
    }

    #[inline]
    pub fn year_length_days(&self) -> u32 {
        u32::from(self.autumn_len.max(1))
            + u32::from(self.winter_len.max(1))
            + u32::from(self.spring_len.max(1))
            + u32::from(self.summer_len.max(1))
    }

    /// Active `(day, dusk, night)` segment counts for the current season and calendar day.
    ///
    /// In Winter, the mid-season solstice day shortens daylight to `5` segments (`5 / 5 / 6`),
    /// matching `V07_SPEC.md` (`6 / 4 / 6`, min day `5` at solstice).
    #[inline]
    pub fn segments(&self) -> (u8, u8, u8) {
        if self.season == SeasonKind::Winter {
            let len = self.season_length(SeasonKind::Winter);
            if len >= 3 && self.season_day == len.div_ceil(2) {
                return (5, 5, 6);
            }
        }
        self.season.day_segments()
    }

    /// Current diurnal phase computed from the seasonal segment table.
    pub fn phase(&self) -> DayPhase {
        let (day_segs, dusk_segs, _) = self.segments();
        let seg_time = tuning::SEG_TIME as f32;
        let dusk_start = f32::from(day_segs) * seg_time;
        let night_start = dusk_start + f32::from(dusk_segs) * seg_time;
        if self.time_in_day < dusk_start {
            DayPhase::Day
        } else if self.time_in_day < night_start {
            DayPhase::Dusk
        } else {
            DayPhase::Night
        }
    }

    /// Normalized `[0.0, 1.0]` progress within the active phase (`Day`, `Dusk`, or `Night`).
    pub fn phase_progress(&self) -> f32 {
        let (day_segs, dusk_segs, night_segs) = self.segments();
        let seg_time = tuning::SEG_TIME as f32;
        let (start, duration) = match self.phase() {
            DayPhase::Day => (0.0, f32::from(day_segs) * seg_time),
            DayPhase::Dusk => (
                f32::from(day_segs) * seg_time,
                f32::from(dusk_segs) * seg_time,
            ),
            DayPhase::Night => (
                f32::from(day_segs + dusk_segs) * seg_time,
                f32::from(night_segs) * seg_time,
            ),
        };
        if duration <= 0.0 {
            return 0.0;
        }
        ((self.time_in_day - start) / duration).clamp(0.0, 1.0)
    }

    /// Normalized `[0.0, 1.0)` progress through the current 480-second day.
    #[inline]
    pub fn day_progress(&self) -> f32 {
        (self.time_in_day / tuning::TOTAL_DAY_TIME as f32).clamp(0.0, 1.0)
    }

    /// Normalized `[0.0, 1.0)` progress through the current season.
    #[inline]
    pub fn season_progress(&self) -> f32 {
        let len = f32::from(self.season_length(self.season));
        let elapsed = f32::from(self.season_day.saturating_sub(1)) + self.day_progress();
        (elapsed / len).clamp(0.0, 0.999_999)
    }

    /// Advance the clock by `dt_secs` seconds. Returns the number of day rollovers crossed.
    pub fn advance(&mut self, dt_secs: f32) -> u32 {
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return 0;
        }
        let day_len = tuning::TOTAL_DAY_TIME as f32;
        let max_time = f32::from_bits(day_len.to_bits() - 1);
        let day_len_f64 = tuning::TOTAL_DAY_TIME;
        let total = f64::from(self.time_in_day) + f64::from(dt_secs);
        if total < day_len_f64 {
            self.time_in_day = (total as f32).clamp(0.0, max_time);
            return 0;
        }
        let days_f = (total / day_len_f64).floor();
        let days = if days_f >= f64::from(u32::MAX) {
            u32::MAX
        } else {
            days_f as u32
        };
        let rem = total.rem_euclid(day_len_f64);
        self.time_in_day = if rem.is_finite() {
            (rem as f32).clamp(0.0, max_time)
        } else {
            0.0
        };
        self.advance_days(days);
        days
    }

    /// Advance exactly `days` full calendar days with deterministic O(1) season and year rollovers.
    pub fn advance_days(&mut self, mut days: u32) {
        if days == 0 {
            return;
        }
        self.total_day = self.total_day.saturating_add(days);
        let year_len = self.year_length_days();
        if year_len > 0 {
            let full_years = days / year_len;
            if full_years > 0 {
                self.year = self.year.saturating_add(full_years);
                days %= year_len;
            }
        }
        while days > 0 {
            let len = self.season_length(self.season);
            let remaining_in_season = u32::from(len.saturating_sub(self.season_day));
            if days <= remaining_in_season {
                self.season_day = self.season_day.saturating_add(days as u16);
                days = 0;
            } else {
                days -= remaining_in_season + 1;
                if self.season == SeasonKind::Summer {
                    self.year = self.year.saturating_add(1);
                }
                self.season = self.season.next();
                self.season_day = 1;
            }
        }
    }

    /// Jump deterministically to a target `(season, season_day, time_in_day)` within the current year.
    pub fn set_season_day(&mut self, season: SeasonKind, season_day: u16, time_in_day: f32) {
        let clamped_day = season_day.clamp(1, self.season_length(season));
        let day_len = tuning::TOTAL_DAY_TIME as f32;
        let max_time = f32::from_bits(day_len.to_bits() - 1);
        let clamped_time = if time_in_day.is_finite() {
            time_in_day.clamp(0.0, max_time)
        } else {
            0.0
        };
        let year_offset = match season {
            SeasonKind::Autumn => 0,
            SeasonKind::Winter => u32::from(self.autumn_len),
            SeasonKind::Spring => u32::from(self.autumn_len) + u32::from(self.winter_len),
            SeasonKind::Summer => {
                u32::from(self.autumn_len) + u32::from(self.winter_len) + u32::from(self.spring_len)
            }
        };
        self.season = season;
        self.season_day = clamped_day;
        self.time_in_day = clamped_time;
        self.total_day = self
            .year
            .saturating_sub(1)
            .saturating_mul(self.year_length_days())
            .saturating_add(year_offset)
            .saturating_add(u32::from(clamped_day));
    }

    /// Deterministic seasonal ambient air temperature in °C.
    ///
    /// - `Autumn`: mild `15°C..25°C`, ramping cooler in the final 3 days toward Winter.
    /// - `Winter`: `-15°C..5°C` with deep sub-zero mid-winter nights and days.
    /// - `Spring`: `8°C..20°C` warming smoothly toward Summer.
    /// - `Summer`: `35°C..78°C` peaking in mid-summer afternoons (`> OVERHEAT_TEMP = 70°C`);
    ///   active summer rain applies `SUMMER_RAIN_TEMP = -20.0°C` cooling scaled by `rain_rate`.
    pub fn ambient_temp_c(&self, rain_rate: f32) -> f32 {
        let p = self.season_progress();
        let peak_curve = 4.0 * p * (1.0 - p); // 0.0 at season edges, 1.0 at mid-season solstice
        // Diurnal wave: peaks at day_progress = 0.35 (warm afternoon), troughs at 0.85 (deep night).
        let diurnal = smooth_periodic_wave(self.day_progress() + 0.15);
        let rain = rain_rate.clamp(0.0, 1.0);

        let base_plus_diurnal = match self.season {
            SeasonKind::Autumn => {
                let len = self.season_length(SeasonKind::Autumn);
                let ramp_start_day = len.saturating_sub(3);
                let base = if self.season_day <= ramp_start_day || len <= 3 {
                    21.0 - 2.0 * p
                } else {
                    let frac = f32::from(self.season_day - ramp_start_day) / 3.0;
                    19.0 - 5.0 * frac.clamp(0.0, 1.0)
                };
                base + 4.0 * diurnal
            }
            SeasonKind::Winter => {
                let base = -11.0 * peak_curve;
                base + 4.5 * diurnal
            }
            SeasonKind::Spring => {
                let base = 11.5 + 5.0 * p;
                base + 3.5 * diurnal
            }
            SeasonKind::Summer => {
                let base = 43.0 + 27.0 * peak_curve;
                base + (tuning::DAY_HEAT as f32) * diurnal
            }
        };

        let rain_cooling = match self.season {
            SeasonKind::Summer => (tuning::SUMMER_RAIN_TEMP as f32) * rain,
            SeasonKind::Autumn | SeasonKind::Spring => -5.0 * rain,
            SeasonKind::Winter => 0.0,
        };

        (base_plus_diurnal + rain_cooling).clamp(
            tuning::MIN_ENTITY_TEMP as f32,
            tuning::MAX_ENTITY_TEMP as f32,
        )
    }

    pub fn digest_into(&self, h: &mut DigestHasher) {
        h.write_u32(self.total_day);
        h.write_u32(self.year);
        h.write_u8(self.season.as_u8());
        h.write_u16(self.season_day);
        h.write_f32(self.time_in_day);
        h.write_u16(self.autumn_len);
        h.write_u16(self.winter_len);
        h.write_u16(self.spring_len);
        h.write_u16(self.summer_len);
    }
}

// =============================================================================
// 2. Thermal Gear, Heat Sources, Thermal Stone & Entity Temperature
// =============================================================================

/// Official Stage 3 climate gear items (insulation & waterproofness).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ClimateGearKind {
    None = 0,
    WinterHat = 33,
    BeefaloHat = 34,
    EarmuffsHat = 35,
    StrawHat = 36,
    Umbrella = 37,
    RainHat = 38,
    RainCoat = 39,
    Eyebrella = 50,
}

impl ClimateGearKind {
    /// Winter cold-resistance insulation (seconds) from official DST tuning.
    #[inline]
    pub const fn winter_insulation(self) -> f32 {
        match self {
            Self::WinterHat => tuning::INSULATION_MED as f32,
            Self::BeefaloHat => tuning::INSULATION_LARGE as f32,
            Self::EarmuffsHat => tuning::INSULATION_SMALL as f32,
            Self::RainCoat => tuning::INSULATION_SMALL as f32,
            Self::None | Self::StrawHat | Self::Umbrella | Self::RainHat | Self::Eyebrella => 0.0,
        }
    }

    /// Summer heat-resistance shade insulation (seconds) from official DST tuning.
    #[inline]
    pub const fn summer_insulation(self) -> f32 {
        match self {
            Self::StrawHat => tuning::INSULATION_SMALL as f32,
            Self::Umbrella => tuning::INSULATION_MED as f32,
            Self::Eyebrella => tuning::INSULATION_LARGE as f32,
            _ => 0.0,
        }
    }

    /// Waterproofness ratio in `[0.0, WATERPROOFNESS_ABSOLUTE (1.0)]`.
    #[inline]
    pub const fn waterproofness(self) -> f32 {
        match self {
            Self::StrawHat => tuning::WATERPROOFNESS_SMALL as f32,
            Self::RainHat => tuning::WATERPROOFNESS_LARGE as f32,
            Self::Umbrella => tuning::WATERPROOFNESS_HUGE as f32,
            Self::RainCoat | Self::Eyebrella => tuning::WATERPROOFNESS_ABSOLUTE as f32,
            Self::None | Self::WinterHat | Self::BeefaloHat | Self::EarmuffsHat => 0.0,
        }
    }

    /// Official perish/wear lifetime in seconds.
    #[inline]
    pub const fn perish_time_secs(self) -> f32 {
        match self {
            Self::WinterHat => tuning::WINTERHAT_PERISHTIME as f32,
            Self::BeefaloHat => tuning::BEEFALOHAT_PERISHTIME as f32,
            Self::EarmuffsHat => tuning::EARMUFF_PERISHTIME as f32,
            Self::StrawHat => tuning::STRAWHAT_PERISHTIME as f32,
            Self::Umbrella => tuning::UMBRELLA_PERISHTIME as f32,
            Self::RainHat => tuning::RAINHAT_PERISHTIME as f32,
            Self::RainCoat => tuning::RAINCOAT_PERISHTIME as f32,
            Self::Eyebrella => tuning::EYEBRELLA_PERISHTIME as f32,
            Self::None => 0.0,
        }
    }
}

/// Active player thermal clothing & waterproofness loadout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ThermalLoadout {
    pub head: ClimateGearKind,
    pub body: ClimateGearKind,
    pub hands: ClimateGearKind,
    /// Optional Wilson beard insulation bits (`INSULATION_PER_BEARD_BIT = 15.0` each).
    pub beard_bits: u8,
}

impl Default for ClimateGearKind {
    fn default() -> Self {
        Self::None
    }
}

impl ThermalLoadout {
    /// Total cold-protection insulation across head, body, hands, and beard bits.
    #[inline]
    pub fn winter_insulation(&self) -> f32 {
        self.head.winter_insulation()
            + self.body.winter_insulation()
            + self.hands.winter_insulation()
            + f32::from(self.beard_bits) * (tuning::INSULATION_PER_BEARD_BIT as f32)
    }

    /// Total heat-protection insulation across head, body, and hands.
    #[inline]
    pub fn summer_insulation(&self) -> f32 {
        self.head.summer_insulation()
            + self.body.summer_insulation()
            + self.hands.summer_insulation()
    }

    /// Combined waterproofness, taking the strongest slot protection clamped to `WATERPROOFNESS_ABSOLUTE (1.0)`.
    #[inline]
    pub fn waterproofness(&self) -> f32 {
        self.head
            .waterproofness()
            .max(self.body.waterproofness())
            .max(self.hands.waterproofness())
            .min(tuning::WATERPROOFNESS_ABSOLUTE as f32)
    }
}

/// Kind of radiant heat (or cooling) source in the world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum HeatSourceKind {
    Campfire = 1,
    Firepit = 2,
    Torch = 3,
    HeatRock = 4,
    EndothermicFire = 5,
}

/// Positional heat emitter used for radial temperature calculation.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HeatSource {
    pub x: f32,
    pub z: f32,
    pub kind: HeatSourceKind,
    pub radius: f32,
    /// Maximum temperature delta (°C) imparted at distance 0 (positive warms, negative cools).
    pub heat_delta_c: f32,
    /// True when the emitter is carried on the player (e.g., `Torch` or carried `HeatRock`).
    pub carried: bool,
}

impl HeatSource {
    pub fn campfire(x: f32, z: f32) -> Self {
        Self {
            x,
            z,
            kind: HeatSourceKind::Campfire,
            radius: 8.0,
            heat_delta_c: 55.0,
            carried: false,
        }
    }

    pub fn firepit(x: f32, z: f32) -> Self {
        Self {
            x,
            z,
            kind: HeatSourceKind::Firepit,
            radius: 10.0,
            heat_delta_c: 65.0,
            carried: false,
        }
    }

    pub fn torch(x: f32, z: f32) -> Self {
        Self {
            x,
            z,
            kind: HeatSourceKind::Torch,
            radius: 2.5,
            heat_delta_c: 15.0,
            carried: true,
        }
    }

    pub fn endothermic_fire(x: f32, z: f32) -> Self {
        Self {
            x,
            z,
            kind: HeatSourceKind::EndothermicFire,
            radius: 10.0,
            heat_delta_c: -55.0,
            carried: false,
        }
    }

    /// Effective thermal radius after applying seasonal modifiers (`SPRING_FIRE_RANGE_MOD`).
    #[inline]
    pub fn effective_radius(&self, season: SeasonKind) -> f32 {
        match self.kind {
            HeatSourceKind::Campfire | HeatSourceKind::Firepit => {
                (self.radius * season.fire_range_mod()).max(0.1)
            }
            _ => self.radius.max(0.1),
        }
    }

    /// Effective Euclidean distance to `(target_x, target_z)` (`0.0` when `self.carried` is true).
    #[inline]
    pub fn effective_distance(&self, target_x: f32, target_z: f32) -> f32 {
        if self.carried {
            0.0
        } else {
            ((target_x - self.x).powi(2) + (target_z - self.z).powi(2)).sqrt()
        }
    }

    /// Linear radial falloff factor in `[0.0, 1.0]` at `(target_x, target_z)` for `season`.
    #[inline]
    pub fn radial_falloff(&self, target_x: f32, target_z: f32, season: SeasonKind) -> f32 {
        let eff_radius = self.effective_radius(season);
        let dist = self.effective_distance(target_x, target_z);
        if dist < eff_radius {
            (1.0 - dist / eff_radius).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

/// Thermal Stone (`heatrock`) stateful thermal battery.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HeatRockState {
    pub temperature_c: f32,
    pub uses_remaining: u16,
    pub carried: bool,
}

impl Default for HeatRockState {
    fn default() -> Self {
        Self::new(true)
    }
}

impl HeatRockState {
    pub fn new(carried: bool) -> Self {
        Self {
            temperature_c: tuning::STARTING_TEMP as f32,
            uses_remaining: tuning::HEATROCK_NUMUSES as u16,
            carried,
        }
    }

    /// Heat or cool the thermal stone toward `target_temp_c` (e.g. near a firepit or inside an IceBox).
    /// Consumes 1 durability use when transitioning from neutral into hot (`>= 50°C`) or chilled (`<= 5°C`).
    pub fn step(&mut self, dt_secs: f32, target_temp_c: f32) {
        if !dt_secs.is_finite() || dt_secs <= 0.0 || self.uses_remaining == 0 {
            return;
        }
        let prev_extreme = self.temperature_c >= 50.0 || self.temperature_c <= 5.0;
        let clamped_target = target_temp_c.clamp(
            tuning::MIN_ENTITY_TEMP as f32,
            tuning::MAX_ENTITY_TEMP as f32,
        );
        // Thermal stone absorbs heat faster than it loses it, matching DST utility.
        let tau = if (clamped_target - self.temperature_c).abs() > 25.0 {
            25.0
        } else {
            90.0
        };
        let alpha = (dt_secs / tau).clamp(0.0, 1.0);
        self.temperature_c += (clamped_target - self.temperature_c) * alpha;
        let now_extreme = self.temperature_c >= 50.0 || self.temperature_c <= 5.0;
        if !prev_extreme && now_extreme {
            self.uses_remaining = self.uses_remaining.saturating_sub(1);
        }
    }

    /// Convert the thermal stone into an active [`HeatSource`] relative to `ambient_c`.
    /// Carried stones apply `HEAT_ROCK_CARRIED_BONUS_HEAT_FACTOR (2.1)`.
    pub fn as_heat_source(&self, x: f32, z: f32, ambient_c: f32) -> HeatSource {
        let base_delta = if self.uses_remaining == 0 {
            0.0
        } else {
            let diff = self.temperature_c - ambient_c;
            if self.carried {
                (diff * 0.45 * (tuning::HEAT_ROCK_CARRIED_BONUS_HEAT_FACTOR as f32))
                    .clamp(-50.0, 60.0)
            } else {
                (diff * 0.45).clamp(-35.0, 40.0)
            }
        };
        HeatSource {
            x,
            z,
            kind: HeatSourceKind::HeatRock,
            radius: if self.carried { 1.0 } else { 4.0 },
            heat_delta_c: base_delta,
            carried: self.carried,
        }
    }

    pub fn digest_into(&self, h: &mut DigestHasher) {
        h.write_f32(self.temperature_c);
        h.write_u16(self.uses_remaining);
        h.write_u8(u8::from(self.carried));
    }
}

/// Result of a single deterministic temperature update step.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TemperatureTickResult {
    pub current_c: f32,
    pub target_c: f32,
    /// Negative health delta applied when freezing (`<= 0°C`) or overheating (`>= OVERHEAT_TEMP`).
    pub health_delta: f32,
    pub is_freezing: bool,
    pub is_overheating: bool,
    /// Positive radiant heat intensity experienced from nearby fire sources (used by wetness drying).
    pub fire_radiance_c: f32,
}

/// Authoritative entity body temperature tracker (`STARTING_TEMP = 35°C`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntityTemperature {
    pub current_c: f32,
    pub target_c: f32,
    pub food_bonus_temp_c: f32,
    pub food_bonus_timer_secs: f32,
    pub freezing_kill_time: f32,
    pub overheat_kill_time: f32,
    pub max_health: f32,
}

impl Default for EntityTemperature {
    fn default() -> Self {
        Self::new()
    }
}

impl EntityTemperature {
    pub fn new() -> Self {
        Self {
            current_c: tuning::STARTING_TEMP as f32,
            target_c: tuning::STARTING_TEMP as f32,
            food_bonus_temp_c: 0.0,
            food_bonus_timer_secs: 0.0,
            freezing_kill_time: tuning::FREEZING_KILL_TIME as f32,
            overheat_kill_time: derived::OVERHEAT_KILL_TIME as f32,
            max_health: tuning::WILSON_HEALTH as f32,
        }
    }

    /// Apply a hot food thermal boost (`HOT_FOOD_BONUS_TEMP = +40.0°C`) for `duration_secs`.
    pub fn apply_hot_food(&mut self, duration_secs: f32) {
        self.food_bonus_temp_c = tuning::HOT_FOOD_BONUS_TEMP as f32;
        self.food_bonus_timer_secs = duration_secs.max(0.0);
    }

    /// Apply a cold food thermal boost (`COLD_FOOD_BONUS_TEMP = -40.0°C`) for `duration_secs`.
    pub fn apply_cold_food(&mut self, duration_secs: f32) {
        self.food_bonus_temp_c = tuning::COLD_FOOD_BONUS_TEMP as f32;
        self.food_bonus_timer_secs = duration_secs.max(0.0);
    }

    #[inline]
    pub fn is_freezing(&self) -> bool {
        self.current_c <= 0.0
    }

    #[inline]
    pub fn is_overheating(&self) -> bool {
        self.current_c >= tuning::OVERHEAT_TEMP as f32
    }

    /// Advance entity temperature deterministically by `dt_secs`.
    ///
    /// Large `dt_secs` values are internally sub-stepped in `<= 1.0s` increments so single-call
    /// jumps and per-second simulation ticks produce identical trajectories.
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        dt_secs: f32,
        entity_x: f32,
        entity_z: f32,
        ambient_c: f32,
        season: SeasonKind,
        phase: DayPhase,
        wetness: &WetnessState,
        loadout: &ThermalLoadout,
        heat_sources: &[HeatSource],
    ) -> TemperatureTickResult {
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return TemperatureTickResult {
                current_c: self.current_c,
                target_c: self.target_c,
                health_delta: 0.0,
                is_freezing: self.is_freezing(),
                is_overheating: self.is_overheating(),
                fire_radiance_c: 0.0,
            };
        }

        let wet_heat_factor = if wetness.is_wet {
            tuning::WET_HEAT_FACTOR_PENALTY as f32
        } else {
            1.0
        };

        let mut radiant_delta = 0.0_f32;
        let mut fire_radiance = 0.0_f32;
        for src in heat_sources {
            let falloff = src.radial_falloff(entity_x, entity_z, season);
            if falloff > 0.0 {
                let contribution = if src.heat_delta_c > 0.0 {
                    src.heat_delta_c * falloff * wet_heat_factor
                } else {
                    src.heat_delta_c * falloff
                };
                radiant_delta += contribution;
                if matches!(
                    src.kind,
                    HeatSourceKind::Campfire | HeatSourceKind::Firepit | HeatSourceKind::Torch
                ) && contribution > 0.0
                {
                    fire_radiance += contribution;
                }
            }
        }

        let base_winter_insul = loadout.winter_insulation();
        let phase_insul_bonus = if base_winter_insul > 0.0 {
            match phase {
                DayPhase::Day => 0.0,
                DayPhase::Dusk => tuning::DUSK_INSULATION_BONUS as f32,
                DayPhase::Night => tuning::NIGHT_INSULATION_BONUS as f32,
            }
        } else {
            0.0
        };
        let winter_insul = base_winter_insul + phase_insul_bonus;
        let summer_insul = loadout.summer_insulation();
        let moisture_penalty = wetness.temp_penalty_c();

        // Sub-step up to 4096s in exact <=1.0s f64 increments, then analytically fast-forward
        // any remaining tail so huge finite `dt_secs` (e.g. `1e9` / `f32::MAX`) always terminate
        // in O(1) bounded iterations without f32 precision stall or NaN/Inf overflow.
        const MAX_EXACT_SUBSTEPS: usize = 4096;
        let mut remaining = f64::from(dt_secs);
        let mut total_health_delta = 0.0_f64;
        let mut substeps = 0usize;

        while remaining > 0.0 && substeps < MAX_EXACT_SUBSTEPS {
            let step_dt_f64 = remaining.min(1.0);
            let step_dt = step_dt_f64 as f32;
            remaining -= step_dt_f64;
            substeps += 1;

            let food_delta = if self.food_bonus_timer_secs > 0.0 {
                self.food_bonus_timer_secs = (self.food_bonus_timer_secs - step_dt).max(0.0);
                self.food_bonus_temp_c
            } else {
                self.food_bonus_temp_c = 0.0;
                0.0
            };

            let target = (ambient_c - moisture_penalty + radiant_delta + food_delta).clamp(
                tuning::MIN_ENTITY_TEMP as f32,
                tuning::MAX_ENTITY_TEMP as f32,
            );
            self.target_c = target;

            // Choose thermal inertia time constant tau based on heating vs cooling direction.
            let tau = if target < self.current_c {
                // Cooling down: winter insulation slows heat loss unless actively cooled by endothermic fire.
                if self.current_c > tuning::STARTING_TEMP as f32 && radiant_delta < 0.0 {
                    15.0
                } else {
                    30.0 + winter_insul
                }
            } else {
                // Warming up: fire/heatrock warms quickly from cold; summer shade resists overheating above 35°C.
                if target > tuning::STARTING_TEMP as f32 && radiant_delta <= 0.0 {
                    30.0 + summer_insul
                } else {
                    15.0
                }
            };

            let alpha = (step_dt / tau).clamp(0.0, 1.0);
            self.current_c = (self.current_c + (target - self.current_c) * alpha).clamp(
                tuning::MIN_ENTITY_TEMP as f32,
                tuning::MAX_ENTITY_TEMP as f32,
            );

            if self.current_c <= 0.0 {
                let rate = f64::from(self.max_health / self.freezing_kill_time.max(1.0));
                total_health_delta -= rate * step_dt_f64;
            } else if self.current_c >= tuning::OVERHEAT_TEMP as f32 {
                let rate = f64::from(self.max_health / self.overheat_kill_time.max(1.0));
                total_health_delta -= rate * step_dt_f64;
            }
        }

        if remaining > 0.0 {
            let rem_food = (f64::from(self.food_bonus_timer_secs) - remaining).max(0.0);
            self.food_bonus_timer_secs = rem_food as f32;
            let food_delta = if self.food_bonus_timer_secs > 0.0 {
                self.food_bonus_temp_c
            } else {
                self.food_bonus_temp_c = 0.0;
                0.0
            };
            let target = (ambient_c - moisture_penalty + radiant_delta + food_delta).clamp(
                tuning::MIN_ENTITY_TEMP as f32,
                tuning::MAX_ENTITY_TEMP as f32,
            );
            self.target_c = target;
            let tau = if target < self.current_c {
                if self.current_c > tuning::STARTING_TEMP as f32 && radiant_delta < 0.0 {
                    15.0_f64
                } else {
                    f64::from(30.0 + winter_insul)
                }
            } else if target > tuning::STARTING_TEMP as f32 && radiant_delta <= 0.0 {
                f64::from(30.0 + summer_insul)
            } else {
                15.0_f64
            };
            let alpha = (1.0 - (-remaining / tau.max(1.0)).exp()).clamp(0.0, 1.0);
            self.current_c = (f64::from(self.current_c)
                + (f64::from(target) - f64::from(self.current_c)) * alpha)
                .clamp(tuning::MIN_ENTITY_TEMP, tuning::MAX_ENTITY_TEMP) as f32;

            let max_damage_cap = f64::from(f32::MAX) * 0.5;
            if self.current_c <= 0.0 {
                let rate = f64::from(self.max_health / self.freezing_kill_time.max(1.0));
                total_health_delta = (total_health_delta - (rate * remaining).min(max_damage_cap))
                    .max(-max_damage_cap);
            } else if self.current_c >= tuning::OVERHEAT_TEMP as f32 {
                let rate = f64::from(self.max_health / self.overheat_kill_time.max(1.0));
                total_health_delta = (total_health_delta - (rate * remaining).min(max_damage_cap))
                    .max(-max_damage_cap);
            }
        }

        TemperatureTickResult {
            current_c: self.current_c,
            target_c: self.target_c,
            health_delta: (total_health_delta as f32).clamp(-f32::MAX, 0.0),
            is_freezing: self.is_freezing(),
            is_overheating: self.is_overheating(),
            fire_radiance_c: fire_radiance,
        }
    }

    pub fn digest_into(&self, h: &mut DigestHasher) {
        h.write_f32(self.current_c);
        h.write_f32(self.target_c);
        h.write_f32(self.food_bonus_temp_c);
        h.write_f32(self.food_bonus_timer_secs);
        h.write_f32(self.freezing_kill_time);
        h.write_f32(self.overheat_kill_time);
        h.write_f32(self.max_health);
    }
}

// =============================================================================
// 3. Weather, Rain, Lightning & Wetness (`WeatherState`, `WetnessState`)
// =============================================================================

/// Event emitted when lightning strikes during a rainstorm.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LightningStrikeEvent {
    pub x: f32,
    pub z: f32,
    pub distance_to_target: f32,
    pub absorbed_by_rod: bool,
    pub damage: f32,
}

/// Result of a single deterministic weather step.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WeatherTickResult {
    pub is_raining: bool,
    pub is_snowing: bool,
    pub rain_rate: f32,
    pub lightning_strike: Option<LightningStrikeEvent>,
}

/// Deterministic precipitation and lightning cycle engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeatherState {
    pub rng_state: u64,
    pub is_raining: bool,
    pub is_snowing: bool,
    pub rain_rate: f32,
    pub precipitation_timer_secs: f32,
    pub lightning_cooldown_secs: f32,
    pub lightning_flash_secs: f32,
    pub total_lightning_strikes: u32,
    pub last_strike_pos: Option<(f32, f32)>,
}

impl WeatherState {
    pub fn new(seed: u64) -> Self {
        let mut rng_state = seed ^ 0x517c_c1b7_2722_0a95;
        let initial_clear = 120.0 + splitmix64_unit_f32(&mut rng_state) * 180.0;
        let initial_lightning = 18.0 + splitmix64_unit_f32(&mut rng_state) * 24.0;
        Self {
            rng_state,
            is_raining: false,
            is_snowing: false,
            rain_rate: 0.0,
            precipitation_timer_secs: initial_clear,
            lightning_cooldown_secs: initial_lightning,
            lightning_flash_secs: 0.0,
            total_lightning_strikes: 0,
            last_strike_pos: None,
        }
    }

    /// Deterministically force active rain for scenarios or unit tests.
    pub fn force_rain(&mut self, rain_rate: f32, duration_secs: f32) {
        self.is_raining = true;
        self.is_snowing = false;
        self.rain_rate = rain_rate.clamp(0.05, 1.0);
        self.precipitation_timer_secs = duration_secs.max(1.0);
    }

    /// Deterministically force clear skies.
    pub fn force_clear(&mut self, duration_secs: f32) {
        self.is_raining = false;
        self.is_snowing = false;
        self.rain_rate = 0.0;
        self.precipitation_timer_secs = duration_secs.max(1.0);
    }

    /// Official DST rain fuel burn-rate multiplier for lit fire sources.
    pub fn fire_rain_burn_multiplier(&self, kind: HeatSourceKind) -> f32 {
        if !self.is_raining || self.rain_rate <= 0.0 {
            return 1.0;
        }
        let max_rate = match kind {
            HeatSourceKind::Campfire => tuning::CAMPFIRE_RAIN_RATE as f32,
            HeatSourceKind::Firepit => tuning::FIREPIT_RAIN_RATE as f32,
            HeatSourceKind::Torch => tuning::TORCH_RAIN_RATE as f32,
            HeatSourceKind::HeatRock | HeatSourceKind::EndothermicFire => 1.0,
        };
        1.0 + (max_rate - 1.0) * self.rain_rate.clamp(0.0, 1.0)
    }

    /// Advance precipitation and storm lightning deterministically.
    pub fn step(
        &mut self,
        dt_secs: f32,
        season: SeasonKind,
        target_x: f32,
        target_z: f32,
        lightning_rod_protected: bool,
    ) -> WeatherTickResult {
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return WeatherTickResult {
                is_raining: self.is_raining,
                is_snowing: self.is_snowing,
                rain_rate: self.rain_rate,
                lightning_strike: None,
            };
        }

        if self.lightning_flash_secs > 0.0 {
            self.lightning_flash_secs = (self.lightning_flash_secs - dt_secs).max(0.0);
        }

        // Winter precipitation converts rain to snow (non-wetting).
        if season == SeasonKind::Winter && self.is_raining {
            self.is_raining = false;
            self.rain_rate = 0.0;
            self.is_snowing = true;
        } else if season != SeasonKind::Winter && self.is_snowing {
            self.is_snowing = false;
        }

        self.precipitation_timer_secs -= dt_secs;
        if self.precipitation_timer_secs <= 0.0 {
            self.transition_precipitation(season);
        }

        let mut strike = None;
        if self.is_raining && self.rain_rate >= 0.35 {
            self.lightning_cooldown_secs -= dt_secs;
            if self.lightning_cooldown_secs <= 0.0 {
                // Sample deterministic strike offset around target within ~6 world units.
                let ox = (splitmix64_unit_f32(&mut self.rng_state) * 2.0 - 1.0) * 5.0;
                let oz = (splitmix64_unit_f32(&mut self.rng_state) * 2.0 - 1.0) * 5.0;
                let sx = target_x + ox;
                let sz = target_z + oz;
                let dist = (ox * ox + oz * oz).sqrt();
                let damage = if lightning_rod_protected {
                    0.0
                } else if dist <= tuning::LIGHTNING_STRIKE_RADIUS as f32 {
                    tuning::LIGHTNING_DAMAGE as f32
                } else {
                    0.0
                };
                self.lightning_flash_secs = 0.75;
                self.total_lightning_strikes = self.total_lightning_strikes.saturating_add(1);
                self.last_strike_pos = Some((sx, sz));
                self.lightning_cooldown_secs =
                    15.0 + splitmix64_unit_f32(&mut self.rng_state) * 30.0;
                strike = Some(LightningStrikeEvent {
                    x: sx,
                    z: sz,
                    distance_to_target: dist,
                    absorbed_by_rod: lightning_rod_protected,
                    damage,
                });
            }
        }

        WeatherTickResult {
            is_raining: self.is_raining,
            is_snowing: self.is_snowing,
            rain_rate: self.rain_rate,
            lightning_strike: strike,
        }
    }

    fn transition_precipitation(&mut self, season: SeasonKind) {
        if self.is_raining || self.is_snowing {
            // Transition back to clear weather.
            self.is_raining = false;
            self.is_snowing = false;
            self.rain_rate = 0.0;
            let clear_base = match season {
                SeasonKind::Spring => 60.0,
                SeasonKind::Autumn => 180.0,
                SeasonKind::Winter => 150.0,
                SeasonKind::Summer => 210.0,
            };
            self.precipitation_timer_secs =
                clear_base + splitmix64_unit_f32(&mut self.rng_state) * 120.0;
            return;
        }

        let roll = splitmix64_unit_f32(&mut self.rng_state);
        let precip_prob = match season {
            SeasonKind::Autumn => 0.25,
            SeasonKind::Winter => 0.45,
            SeasonKind::Spring => 0.75,
            SeasonKind::Summer => 0.20,
        };

        if roll < precip_prob {
            if season == SeasonKind::Winter {
                self.is_raining = false;
                self.is_snowing = true;
                self.rain_rate = 0.0;
                self.precipitation_timer_secs =
                    90.0 + splitmix64_unit_f32(&mut self.rng_state) * 120.0;
            } else {
                self.is_raining = true;
                self.is_snowing = false;
                let min_rate = if season == SeasonKind::Spring {
                    0.50
                } else {
                    0.35
                };
                self.rain_rate =
                    min_rate + splitmix64_unit_f32(&mut self.rng_state) * (1.0 - min_rate);
                self.precipitation_timer_secs =
                    90.0 + splitmix64_unit_f32(&mut self.rng_state) * 150.0;
                self.lightning_cooldown_secs =
                    12.0 + splitmix64_unit_f32(&mut self.rng_state) * 20.0;
            }
        } else {
            self.is_raining = false;
            self.is_snowing = false;
            self.rain_rate = 0.0;
            self.precipitation_timer_secs =
                90.0 + splitmix64_unit_f32(&mut self.rng_state) * 150.0;
        }
    }

    pub fn digest_into(&self, h: &mut DigestHasher) {
        h.write_u64(self.rng_state);
        h.write_u8(u8::from(self.is_raining));
        h.write_u8(u8::from(self.is_snowing));
        h.write_f32(self.rain_rate);
        h.write_f32(self.precipitation_timer_secs);
        h.write_f32(self.lightning_cooldown_secs);
        h.write_f32(self.lightning_flash_secs);
        h.write_u32(self.total_lightning_strikes);
        match self.last_strike_pos {
            Some((x, z)) => {
                h.write_u8(1);
                h.write_f32(x);
                h.write_f32(z);
            }
            None => h.write_u8(0),
        }
    }
}

/// Result of a single deterministic wetness update step.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WetnessTickResult {
    pub moisture: f32,
    pub is_wet: bool,
    /// Negative sanity delta from wetness during this step.
    pub sanity_delta: f32,
    /// Effective temperature penalty in °C due to moisture (`0..=MOISTURE_TEMP_PENALTY`).
    pub temp_penalty_c: f32,
}

/// Authoritative entity wetness (`0.0..=MAX_WETNESS (100.0)`) with DST hysteresis.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WetnessState {
    pub moisture: f32,
    /// True once `moisture >= MOISTURE_WET_THRESHOLD (35.0)`, clears once `< MOISTURE_DRY_THRESHOLD (15.0)`.
    pub is_wet: bool,
    /// Number of soaked equipped items contributing `WET_ITEM_DAPPERNESS`.
    pub wet_item_slots: u8,
}

impl Default for WetnessState {
    fn default() -> Self {
        Self::new()
    }
}

impl WetnessState {
    pub const fn new() -> Self {
        Self {
            moisture: 0.0,
            is_wet: false,
            wet_item_slots: 0,
        }
    }

    /// Normalized `[0.0, 1.0]` wetness fraction (`moisture / MAX_WETNESS`).
    #[inline]
    pub fn wetness_ratio(&self) -> f32 {
        (self.moisture / tuning::MAX_WETNESS as f32).clamp(0.0, 1.0)
    }

    /// Temperature cooling penalty in °C (`MOISTURE_TEMP_PENALTY (30.0) * wetness_ratio`).
    #[inline]
    pub fn temp_penalty_c(&self) -> f32 {
        (tuning::MOISTURE_TEMP_PENALTY as f32) * self.wetness_ratio()
    }

    /// Perish multiplier applied to carried food when wet (`PERISH_WET_MULT = 1.3`).
    #[inline]
    pub fn perish_mult(&self) -> f32 {
        if self.is_wet {
            tuning::PERISH_WET_MULT as f32
        } else {
            1.0
        }
    }

    /// Sanity drain per second from wetness (`MOISTURE_SANITY_PENALTY_MAX` scaled by wet ratio).
    #[inline]
    pub fn sanity_drain_per_sec(&self) -> f32 {
        if !self.is_wet {
            return 0.0;
        }
        (tuning::MOISTURE_SANITY_PENALTY_MAX as f32) * self.wetness_ratio()
    }

    /// Additional per-second sanity penalty from soaked equipment slots.
    #[inline]
    pub fn soaked_items_sanity_drain_per_sec(&self) -> f32 {
        if !self.is_wet || self.wet_item_slots == 0 {
            return 0.0;
        }
        // DST dapperness values are per-minute style units scaled conservatively per second.
        f32::from(self.wet_item_slots) * (tuning::WET_ITEM_DAPPERNESS as f32) / 60.0
    }

    /// Update moisture under rain, waterproofness (`umbrella`/`rainhat`/`raincoat`), and fire warmth.
    pub fn step(
        &mut self,
        dt_secs: f32,
        rain_rate: f32,
        waterproofness: f32,
        fire_radiance_c: f32,
        ambient_temp_c: f32,
    ) -> WetnessTickResult {
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return WetnessTickResult {
                moisture: self.moisture,
                is_wet: self.is_wet,
                sanity_delta: 0.0,
                temp_penalty_c: self.temp_penalty_c(),
            };
        }

        let rain = rain_rate.clamp(0.0, 1.0);
        let wp = waterproofness.clamp(0.0, tuning::WATERPROOFNESS_ABSOLUTE as f32);

        // Full bare rain reaches MOISTURE_WET_THRESHOLD (35.0) in WET_TIME (10.0s) -> 3.5 moisture/s.
        let max_rain_gain_rate =
            (tuning::MOISTURE_WET_THRESHOLD / tuning::WET_TIME) as f32;
        let rain_gain = max_rain_gain_rate * rain * (1.0 - wp);

        // Base drying applies when clear or fully waterproofed; fire radiance always dries rapidly.
        let base_dry = if rain == 0.0 || wp >= 0.999 {
            let dry_base = ((tuning::MOISTURE_WET_THRESHOLD - tuning::MOISTURE_DRY_THRESHOLD)
                / tuning::DRY_TIME) as f32; // 2.0/s -> dries 35 -> 15 in DRY_TIME (10s)
            dry_base * (0.75 + ((ambient_temp_c - 10.0).max(0.0) * 0.025))
        } else {
            0.0
        };
        let fire_dry = fire_radiance_c.max(0.0) * 0.15;

        let net_rate = rain_gain - (base_dry + fire_dry);
        self.moisture =
            (self.moisture + net_rate * dt_secs).clamp(0.0, tuning::MAX_WETNESS as f32);

        if self.moisture >= tuning::MOISTURE_WET_THRESHOLD as f32 {
            self.is_wet = true;
        } else if self.moisture < tuning::MOISTURE_DRY_THRESHOLD as f32 {
            self.is_wet = false;
        }

        let sanity_delta = self.sanity_drain_per_sec() * dt_secs;

        WetnessTickResult {
            moisture: self.moisture,
            is_wet: self.is_wet,
            sanity_delta,
            temp_penalty_c: self.temp_penalty_c(),
        }
    }

    pub fn digest_into(&self, h: &mut DigestHasher) {
        h.write_f32(self.moisture);
        h.write_u8(u8::from(self.is_wet));
        h.write_u8(self.wet_item_slots);
    }
}

// =============================================================================
// 4. Perishables & Containers (`ContainerKind`, `ContainerSlot`, `ContainerState`)
// =============================================================================

/// Food freshness classification matching `PERISH_FRESH (0.5)` and `PERISH_STALE (0.2)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum FreshnessStage {
    Fresh = 0,
    Stale = 1,
    Spoiled = 2,
}

/// Perish multiplier for items left directly on the ground (`PERISH_GROUND_MULT = 1.5`).
pub fn ground_perish_mult(season: SeasonKind, is_wet: bool) -> f32 {
    let wet = if is_wet {
        tuning::PERISH_WET_MULT as f32
    } else {
        1.0
    };
    (tuning::PERISH_GLOBAL_MULT as f32)
        * season.perish_mult()
        * (tuning::PERISH_GROUND_MULT as f32)
        * wet
}

/// Kind of Stage 3 item container.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ContainerKind {
    /// Body-worn backpack: 8 extra slots, normal perish rate, cannot contain another backpack.
    Backpack = 1,
    /// Persistent wooden chest structure: 9 slots, normal perish rate.
    TreasureChest = 2,
    /// Refrigerated structure: 9 slots, `PERISH_FRIDGE_MULT (0.5x)` perish rate.
    IceBox = 3,
}

impl ContainerKind {
    #[inline]
    pub const fn capacity(self) -> usize {
        match self {
            Self::Backpack => 8,
            Self::TreasureChest | Self::IceBox => 9,
        }
    }

    #[inline]
    pub const fn perish_mult(self) -> f32 {
        match self {
            Self::IceBox => tuning::PERISH_FRIDGE_MULT as f32,
            Self::Backpack | Self::TreasureChest => tuning::PERISH_GLOBAL_MULT as f32,
        }
    }

    #[inline]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Backpack => "backpack",
            Self::TreasureChest => "treasurechest",
            Self::IceBox => "icebox",
        }
    }
}

/// Item stack stored inside a container (with optional perishable freshness tracking).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ContainerSlot {
    pub item_id: u16,
    pub count: u16,
    pub max_stack: u16,
    /// Normalized freshness in `[0.0, 1.0]` (`1.0` = 100% fresh; `0.0` = spoiled).
    pub freshness: f32,
    /// Base perish lifetime in seconds (`0.0` = non-perishable).
    pub perish_time_secs: f32,
}

impl Default for ContainerSlot {
    fn default() -> Self {
        Self::empty()
    }
}

impl ContainerSlot {
    pub const fn empty() -> Self {
        Self {
            item_id: item_codes::NONE,
            count: 0,
            max_stack: 0,
            freshness: 1.0,
            perish_time_secs: 0.0,
        }
    }

    pub fn non_perishable(item_id: u16, count: u16, max_stack: u16) -> Self {
        if item_id == item_codes::NONE || count == 0 {
            return Self::empty();
        }
        let max_s = max_stack.max(1);
        Self {
            item_id,
            count: count.min(max_s),
            max_stack: max_s,
            freshness: 1.0,
            perish_time_secs: 0.0,
        }
    }

    pub fn perishable(item_id: u16, count: u16, max_stack: u16, perish_time_secs: f32) -> Self {
        if item_id == item_codes::NONE || count == 0 {
            return Self::empty();
        }
        let max_s = max_stack.max(1);
        Self {
            item_id,
            count: count.min(max_s),
            max_stack: max_s,
            freshness: 1.0,
            perish_time_secs: perish_time_secs.max(0.0),
        }
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.item_id == item_codes::NONE || self.count == 0
    }

    #[inline]
    pub fn is_perishable(&self) -> bool {
        !self.is_empty() && self.perish_time_secs > 0.0
    }

    /// Classify freshness against official DST thresholds (`PERISH_FRESH=0.5`, `PERISH_STALE=0.2`).
    pub fn freshness_stage(&self) -> FreshnessStage {
        if !self.is_perishable() || self.freshness >= tuning::PERISH_FRESH as f32 {
            FreshnessStage::Fresh
        } else if self.freshness >= tuning::PERISH_STALE as f32 {
            FreshnessStage::Stale
        } else {
            FreshnessStage::Spoiled
        }
    }

    /// Compute effective `(hunger, health)` restored upon eating this food stack.
    pub fn effective_food_values(&self, base_hunger: f32, base_health: f32) -> (f32, f32) {
        match self.freshness_stage() {
            FreshnessStage::Fresh => (base_hunger, base_health),
            FreshnessStage::Stale => (
                base_hunger * (tuning::STALE_FOOD_HUNGER as f32),
                base_health * (tuning::STALE_FOOD_HEALTH as f32),
            ),
            FreshnessStage::Spoiled => {
                (tuning::SPOILED_HUNGER as f32, tuning::SPOILED_HEALTH as f32)
            }
        }
    }

    /// Advance perishable decay by `dt_secs` with `combined_mult`. Returns `true` if newly spoiled.
    pub fn tick_perish(&mut self, dt_secs: f32, combined_mult: f32) -> bool {
        if !self.is_perishable() || !dt_secs.is_finite() || dt_secs <= 0.0 || self.freshness <= 0.0
        {
            return false;
        }
        let was_alive = self.freshness > 0.0;
        let loss = (dt_secs * combined_mult.max(0.0)) / self.perish_time_secs;
        self.freshness = (self.freshness - loss).clamp(0.0, 1.0);
        was_alive && self.freshness <= 0.0
    }

    pub fn digest_into(&self, h: &mut DigestHasher) {
        h.write_u16(self.item_id);
        h.write_u16(self.count);
        h.write_u16(self.max_stack);
        h.write_f32(self.freshness);
        h.write_f32(self.perish_time_secs);
    }
}

/// Authoritative container state (`Backpack`, `TreasureChest`, or `IceBox`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContainerState {
    pub id: u32,
    pub kind: ContainerKind,
    pub x: f32,
    pub z: f32,
    pub slots: Vec<ContainerSlot>,
}

impl ContainerState {
    pub fn new(id: u32, kind: ContainerKind, x: f32, z: f32) -> Self {
        Self {
            id,
            kind,
            x,
            z,
            slots: vec![ContainerSlot::empty(); kind.capacity()],
        }
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    #[inline]
    pub fn perish_mult(&self) -> f32 {
        self.kind.perish_mult()
    }

    pub fn occupied_slots(&self) -> usize {
        self.slots.iter().filter(|s| !s.is_empty()).count()
    }

    pub fn total_items(&self) -> u32 {
        self.slots.iter().map(|s| u32::from(s.count)).sum()
    }

    /// Insert `stack` into matching slots (with count-weighted freshness merge) then empty slots.
    ///
    /// Rejects inserting a `Backpack` inside a `Backpack`.
    /// Returns `None` if all items were inserted, or `Some(remainder)` if the container filled up.
    pub fn insert(&mut self, mut stack: ContainerSlot) -> Option<ContainerSlot> {
        if stack.is_empty() {
            return None;
        }
        if self.kind == ContainerKind::Backpack && stack.item_id == item_codes::BACKPACK {
            return Some(stack);
        }

        // Pass 1: merge into partial matching stacks.
        for slot in &mut self.slots {
            if !slot.is_empty()
                && slot.item_id == stack.item_id
                && slot.count < slot.max_stack
                && (slot.perish_time_secs - stack.perish_time_secs).abs() < 1e-4
            {
                let space = slot.max_stack - slot.count;
                let moved = space.min(stack.count);
                if moved > 0 {
                    let old_c = f32::from(slot.count);
                    let add_c = f32::from(moved);
                    slot.freshness =
                        ((slot.freshness * old_c) + (stack.freshness * add_c)) / (old_c + add_c);
                    slot.count += moved;
                    stack.count -= moved;
                    if stack.count == 0 {
                        return None;
                    }
                }
            }
        }

        // Pass 2: fill empty slots.
        for slot in &mut self.slots {
            if slot.is_empty() {
                let max_s = stack.max_stack.max(1);
                let moved = stack.count.min(max_s);
                *slot = ContainerSlot {
                    item_id: stack.item_id,
                    count: moved,
                    max_stack: max_s,
                    freshness: stack.freshness,
                    perish_time_secs: stack.perish_time_secs,
                };
                stack.count -= moved;
                if stack.count == 0 {
                    return None;
                }
            }
        }

        Some(stack)
    }

    /// Atomically remove and return the full stack in `slot_idx`.
    pub fn take_slot(&mut self, slot_idx: usize) -> Option<ContainerSlot> {
        let slot = self.slots.get_mut(slot_idx)?;
        if slot.is_empty() {
            return None;
        }
        let taken = *slot;
        *slot = ContainerSlot::empty();
        Some(taken)
    }

    /// Atomically withdraw up to `count` items from `slot_idx`.
    pub fn take_count(&mut self, slot_idx: usize, count: u16) -> Option<ContainerSlot> {
        if count == 0 {
            return None;
        }
        let slot = self.slots.get_mut(slot_idx)?;
        if slot.is_empty() {
            return None;
        }
        let moved = count.min(slot.count);
        let taken = ContainerSlot {
            count: moved,
            ..*slot
        };
        slot.count -= moved;
        if slot.count == 0 {
            *slot = ContainerSlot::empty();
        }
        Some(taken)
    }

    /// Atomically transfer `slot_idx` from `self` into `target`.
    ///
    /// Guarantees strict item conservation: if `target` cannot accept all items, the unaccepted
    /// remainder is restored to `self.slots[slot_idx]` with zero loss or duplication.
    pub fn transfer_to(&mut self, slot_idx: usize, target: &mut ContainerState) -> bool {
        let Some(taken) = self.take_slot(slot_idx) else {
            return false;
        };
        let original_count = taken.count;
        match target.insert(taken) {
            None => true,
            Some(remainder) => {
                let moved_any = remainder.count < original_count;
                self.slots[slot_idx] = remainder;
                moved_any
            }
        }
    }

    /// Tick perishable decay across all slots using stacked Stage 3 multipliers:
    /// `PERISH_GLOBAL_MULT * season.perish_mult() * self.perish_mult() * wet_mult`.
    /// Returns the number of slots that newly spoiled during this step.
    pub fn tick_perish(&mut self, dt_secs: f32, season: SeasonKind, is_wet: bool) -> u32 {
        let wet_mult = if is_wet {
            tuning::PERISH_WET_MULT as f32
        } else {
            1.0
        };
        let combined =
            (tuning::PERISH_GLOBAL_MULT as f32) * season.perish_mult() * self.perish_mult() * wet_mult;
        let mut spoiled_count = 0u32;
        for slot in &mut self.slots {
            if slot.tick_perish(dt_secs, combined) {
                spoiled_count += 1;
            }
        }
        spoiled_count
    }

    pub fn digest_into(&self, h: &mut DigestHasher) {
        h.write_u32(self.id);
        h.write_u8(self.kind as u8);
        h.write_f32(self.x);
        h.write_f32(self.z);
        h.write_u32(self.slots.len() as u32);
        for slot in &self.slots {
            slot.digest_into(h);
        }
    }
}

// =============================================================================
// 5. Farming Engine (`FarmStage`, `CropKind`, `FarmPlotState`)
// =============================================================================

/// Lifecycle stage of a farm plot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum FarmStage {
    Empty = 0,
    Planted = 1,
    Growing = 2,
    Ready = 3,
    Withered = 4,
}

/// Supported Stage 3 farmable crop species.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum CropKind {
    None = 0,
    Carrot = 1,
    Corn = 2,
    Dragonfruit = 3,
}

impl CropKind {
    #[inline]
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Carrot => "carrot",
            Self::Corn => "corn",
            Self::Dragonfruit => "dragonfruit",
        }
    }

    #[inline]
    pub const fn item_code(self) -> u16 {
        match self {
            Self::None => item_codes::NONE,
            Self::Carrot => item_codes::CARROT,
            Self::Corn => item_codes::CORN,
            Self::Dragonfruit => item_codes::DRAGONFRUIT,
        }
    }

    /// Official DST nutrient consumption tier per harvest cycle (`LOW=2`, `MED=4`, `HIGH=8`).
    #[inline]
    pub const fn nutrient_cost(self) -> f32 {
        match self {
            Self::None => 0.0,
            Self::Carrot => tuning::FARM_PLANT_CONSUME_NUTRIENT_LOW as f32,
            Self::Corn => tuning::FARM_PLANT_CONSUME_NUTRIENT_MED as f32,
            Self::Dragonfruit => tuning::FARM_PLANT_CONSUME_NUTRIENT_HIGH as f32,
        }
    }

    /// Perish lifetime of the harvested crop in seconds.
    #[inline]
    pub const fn perish_time_secs(self) -> f32 {
        match self {
            Self::None => 0.0,
            Self::Carrot | Self::Corn => tuning::PERISH_FASTISH as f32,
            Self::Dragonfruit => tuning::PERISH_TWO_DAY as f32,
        }
    }
}

/// Deterministic harvest result produced when harvesting a [`FarmStage::Ready`] plot.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HarvestYield {
    pub crop: CropKind,
    pub crop_item_code: u16,
    pub crop_count: u16,
    pub seeds_count: u16,
    pub crop_slot: ContainerSlot,
}

/// Errors returned by invalid farming operations.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum FarmError {
    #[error("farm plot is not empty")]
    PlotNotEmpty,
    #[error("cannot plant CropKind::None")]
    InvalidCrop,
    #[error("farm plot crop is not ready to harvest")]
    NotReadyToHarvest,
}

/// Authoritative Stage 3 farm plot state (`FARMING_SOIL = 47`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FarmPlotState {
    pub id: u32,
    pub x: f32,
    pub z: f32,
    pub stage: FarmStage,
    pub crop: CropKind,
    /// Normalized growth progress in `[0.0, 1.0]`.
    pub growth_pct: f32,
    /// Soil moisture in `[0.0, SOIL_MAX_MOISTURE_VALUE (100.0)]`.
    pub soil_moisture: f32,
    /// Soil nutrients in `[0.0, 100.0]` (initialized inside `[STARTING_NUTRIENTS_MIN, STARTING_NUTRIENTS_MAX]`).
    pub nutrients: f32,
    /// Consecutive seconds spent in dry darkness toward `CROP_DARK_WITHER_TIME (720.0)`.
    pub dark_wither_secs: f32,
    /// Monotonic counter used to deterministically roll crop species from generic `Seeds`.
    pub plant_seed_counter: u32,
}

impl FarmPlotState {
    pub fn new(id: u32, x: f32, z: f32) -> Self {
        let mut s = u64::from(id) ^ 0x6a09_e667_f3bc_c908;
        let span = (tuning::STARTING_NUTRIENTS_MAX - tuning::STARTING_NUTRIENTS_MIN) as f32;
        let nutrients =
            (tuning::STARTING_NUTRIENTS_MIN as f32) + splitmix64_unit_f32(&mut s) * span;
        Self {
            id,
            x,
            z,
            stage: FarmStage::Empty,
            crop: CropKind::None,
            growth_pct: 0.0,
            soil_moisture: 25.0,
            nutrients,
            dark_wither_secs: 0.0,
            plant_seed_counter: 0,
        }
    }

    /// Plant a specific crop species (`Carrot`, `Corn`, or `Dragonfruit`) into an empty plot.
    pub fn plant(&mut self, crop: CropKind) -> Result<(), FarmError> {
        if self.stage != FarmStage::Empty {
            return Err(FarmError::PlotNotEmpty);
        }
        if crop == CropKind::None {
            return Err(FarmError::InvalidCrop);
        }
        self.crop = crop;
        self.stage = FarmStage::Planted;
        self.growth_pct = 0.0;
        self.dark_wither_secs = 0.0;
        self.plant_seed_counter = self.plant_seed_counter.saturating_add(1);
        Ok(())
    }

    /// Deterministically plant generic `Seeds`, selecting `Carrot`, `Corn`, or `Dragonfruit`.
    pub fn plant_generic_seeds(&mut self, world_seed: u64) -> Result<CropKind, FarmError> {
        if self.stage != FarmStage::Empty {
            return Err(FarmError::PlotNotEmpty);
        }
        let mut rng = world_seed
            ^ (u64::from(self.id).rotate_left(17))
            ^ (u64::from(self.plant_seed_counter).wrapping_mul(0x9e37_79b9));
        let crop = match splitmix64_next(&mut rng) % 3 {
            0 => CropKind::Carrot,
            1 => CropKind::Corn,
            _ => CropKind::Dragonfruit,
        };
        self.plant(crop)?;
        Ok(crop)
    }

    /// Manually water the plot, clamping to `SOIL_MAX_MOISTURE_VALUE (100.0)`.
    pub fn water(&mut self, amount: f32) {
        if !amount.is_finite() || amount <= 0.0 {
            return;
        }
        self.soil_moisture =
            (self.soil_moisture + amount).clamp(0.0, tuning::SOIL_MAX_MOISTURE_VALUE as f32);
    }

    /// Fertilize soil using manure (`POOP_SOILCYCLES = 10.0`).
    pub fn fertilize_poop(&mut self) {
        self.nutrients = (self.nutrients + tuning::POOP_SOILCYCLES as f32).clamp(0.0, 100.0);
    }

    /// Fertilize soil using compost (`COMPOST_SOILCYCLES = 10.0`).
    pub fn fertilize_compost(&mut self) {
        self.nutrients = (self.nutrients + tuning::COMPOST_SOILCYCLES as f32).clamp(0.0, 100.0);
    }

    /// Clear a withered crop back to [`FarmStage::Empty`].
    pub fn clear_withered(&mut self) -> bool {
        if self.stage != FarmStage::Withered {
            return false;
        }
        self.stage = FarmStage::Empty;
        self.crop = CropKind::None;
        self.growth_pct = 0.0;
        self.dark_wither_secs = 0.0;
        true
    }

    /// Advance soil moisture and crop growth deterministically by `dt_secs`.
    pub fn tick(
        &mut self,
        dt_secs: f32,
        season: SeasonKind,
        ambient_temp_c: f32,
        rain_rate: f32,
        is_daylight: bool,
    ) {
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return;
        }

        let rain = rain_rate.clamp(0.0, 1.0);
        // 1. Soil moisture update (rain hydrates via CROP_RAIN_BONUS; heat dries toward SOIL_MAX_DRYING_TEMP).
        if rain > 0.0 {
            let rain_gain = (tuning::CROP_RAIN_BONUS as f32)
                * rain
                * (dt_secs / (tuning::SOIL_MOISTURE_UPDATE_TIME as f32));
            self.soil_moisture = (self.soil_moisture + rain_gain)
                .clamp(0.0, tuning::SOIL_MAX_MOISTURE_VALUE as f32);
        } else if ambient_temp_c > 0.0 {
            let temp_ratio =
                (ambient_temp_c / (tuning::SOIL_MAX_DRYING_TEMP as f32)).clamp(0.0, 1.0);
            let dry_delta = (tuning::SOIL_MAX_TEMP_DRY_RATE as f32) * temp_ratio * dt_secs;
            self.soil_moisture = (self.soil_moisture + dry_delta)
                .clamp(0.0, tuning::SOIL_MAX_MOISTURE_VALUE as f32);
        }

        // 2. Active crop lifecycle update.
        if !matches!(self.stage, FarmStage::Planted | FarmStage::Growing) {
            return;
        }

        // Darkness + zero moisture stress tracks CROP_DARK_WITHER_TIME (720s).
        if !is_daylight && self.soil_moisture <= 0.0 {
            self.dark_wither_secs += dt_secs;
            if self.dark_wither_secs >= tuning::CROP_DARK_WITHER_TIME as f32 {
                self.stage = FarmStage::Withered;
                return;
            }
        } else {
            self.dark_wither_secs = 0.0;
        }

        // Growth pauses below MIN_CROP_GROW_TEMP (5.0°C), e.g. Winter frost.
        if ambient_temp_c < tuning::MIN_CROP_GROW_TEMP as f32 {
            return;
        }

        let moisture_mult = if self.soil_moisture > 0.0 {
            1.0 + 0.5 * (self.soil_moisture / (tuning::SOIL_MAX_MOISTURE_VALUE as f32))
        } else {
            0.25
        };
        let rain_mult = 1.0 + 0.5 * rain;
        let nutrient_mult = if self.nutrients >= self.crop.nutrient_cost() {
            1.25
        } else {
            0.75
        };
        let light_mult = if is_daylight { 1.0 } else { 0.2 };
        let season_mult = season.growth_rate_mult();

        let base_rate = 1.0 / (tuning::SEEDS_GROW_TIME as f32);
        let delta_growth =
            base_rate * season_mult * moisture_mult * rain_mult * nutrient_mult * light_mult * dt_secs;
        self.growth_pct = (self.growth_pct + delta_growth).clamp(0.0, 1.0);

        // Gently draw moisture as the crop grows.
        self.soil_moisture = (self.soil_moisture - 0.01 * dt_secs).max(0.0);

        if self.growth_pct >= 1.0 {
            self.stage = FarmStage::Ready;
            self.nutrients = (self.nutrients - self.crop.nutrient_cost()).max(0.0);
        } else if self.growth_pct >= 0.35 {
            self.stage = FarmStage::Growing;
        }
    }

    /// Harvest a [`FarmStage::Ready`] plot, returning `1` crop + `1` seeds and resetting to [`FarmStage::Empty`].
    pub fn harvest(&mut self) -> Result<HarvestYield, FarmError> {
        if self.stage != FarmStage::Ready || self.crop == CropKind::None {
            return Err(FarmError::NotReadyToHarvest);
        }
        let crop = self.crop;
        let crop_item_code = crop.item_code();
        let crop_slot = ContainerSlot::perishable(crop_item_code, 1, 40, crop.perish_time_secs());

        self.stage = FarmStage::Empty;
        self.crop = CropKind::None;
        self.growth_pct = 0.0;
        self.dark_wither_secs = 0.0;

        Ok(HarvestYield {
            crop,
            crop_item_code,
            crop_count: 1,
            seeds_count: 1,
            crop_slot,
        })
    }

    pub fn digest_into(&self, h: &mut DigestHasher) {
        h.write_u32(self.id);
        h.write_f32(self.x);
        h.write_f32(self.z);
        h.write_u8(self.stage as u8);
        h.write_u8(self.crop as u8);
        h.write_f32(self.growth_pct);
        h.write_f32(self.soil_moisture);
        h.write_f32(self.nutrients);
        h.write_f32(self.dark_wither_secs);
        h.write_u32(self.plant_seed_counter);
    }
}

// =============================================================================
// 6. Unified Schema-v5-Ready `ClimateWorldState` & `climate_digest()`
// =============================================================================

/// Tick summary emitted by [`ClimateWorldState::step`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ClimateTickReport {
    pub days_rolled_over: u32,
    pub ambient_temp_c: f32,
    pub weather: WeatherTickResult,
    pub temperature: TemperatureTickResult,
    pub wetness: WetnessTickResult,
    pub newly_spoiled_items: u32,
}

/// World-level tick report for decoupled multiplayer climate updates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EnvironmentTickReport {
    pub days_rolled_over: u32,
    pub season: SeasonKind,
    pub phase: DayPhase,
    pub ambient_temp_c: f32,
    pub weather: WeatherTickResult,
    pub newly_spoiled_items: u32,
}

/// Complete serializable Stage 3 climate, containers & farming world state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClimateWorldState {
    pub clock: SeasonClock,
    pub weather: WeatherState,
    pub player_temp: EntityTemperature,
    pub player_wetness: WetnessState,
    pub heat_rock: Option<HeatRockState>,
    pub backpack: Option<ContainerState>,
    pub containers: Vec<ContainerState>,
    pub farm_plots: Vec<FarmPlotState>,
}

impl ClimateWorldState {
    pub fn new(seed: u64) -> Self {
        Self {
            clock: SeasonClock::new(),
            weather: WeatherState::new(seed),
            player_temp: EntityTemperature::new(),
            player_wetness: WetnessState::new(),
            heat_rock: None,
            backpack: None,
            containers: Vec::new(),
            farm_plots: Vec::new(),
        }
    }

    /// Advance world-level climate state (clock, weather, containers, farm plots) without mutating
    /// single-player thermal/wetness fields so multiplayer callers can step each player independently.
    pub fn step_environment(
        &mut self,
        dt_secs: f32,
        lightning_target_x: f32,
        lightning_target_z: f32,
        lightning_rod_protected: bool,
    ) -> EnvironmentTickReport {
        let days_rolled_over = self.clock.advance(dt_secs);
        let season = self.clock.season;
        let phase = self.clock.phase();
        let weather = self.weather.step(
            dt_secs,
            season,
            lightning_target_x,
            lightning_target_z,
            lightning_rod_protected,
        );
        let ambient_temp_c = self.clock.ambient_temp_c(weather.rain_rate);

        let mut newly_spoiled_items = 0u32;
        let containers_wet = weather.is_raining && weather.rain_rate >= 0.35;
        for c in &mut self.containers {
            newly_spoiled_items += c.tick_perish(dt_secs, season, containers_wet);
        }

        let is_daylight = phase != DayPhase::Night;
        for plot in &mut self.farm_plots {
            plot.tick(dt_secs, season, ambient_temp_c, weather.rain_rate, is_daylight);
        }

        EnvironmentTickReport {
            days_rolled_over,
            season,
            phase,
            ambient_temp_c,
            weather,
            newly_spoiled_items,
        }
    }

    /// Advance the entire Stage 3 climate, temperature, wetness, perishable, and farming simulation.
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        dt_secs: f32,
        player_x: f32,
        player_z: f32,
        loadout: &ThermalLoadout,
        world_heat_sources: &[HeatSource],
        lightning_rod_protected: bool,
    ) -> ClimateTickReport {
        let days_rolled_over = self.clock.advance(dt_secs);
        let season = self.clock.season;
        let phase = self.clock.phase();
        let weather =
            self.weather
                .step(dt_secs, season, player_x, player_z, lightning_rod_protected);
        let ambient_temp_c = self.clock.ambient_temp_c(weather.rain_rate);

        let mut combined_sources: Vec<HeatSource> = Vec::with_capacity(world_heat_sources.len() + 1);
        combined_sources.extend_from_slice(world_heat_sources);

        if let Some(rock) = self.heat_rock.as_mut() {
            // Heat rock warms toward nearby fire (applying seasonal range & carried rules) or drifts toward ambient air.
            let mut rock_target = ambient_temp_c;
            for src in world_heat_sources {
                let falloff = src.radial_falloff(player_x, player_z, season);
                if falloff > 0.0 {
                    rock_target += src.heat_delta_c * falloff;
                }
            }
            rock.step(dt_secs, rock_target);
            combined_sources.push(rock.as_heat_source(player_x, player_z, ambient_temp_c));
        }

        let temperature = self.player_temp.step(
            dt_secs,
            player_x,
            player_z,
            ambient_temp_c,
            season,
            phase,
            &self.player_wetness,
            loadout,
            &combined_sources,
        );

        let wetness = self.player_wetness.step(
            dt_secs,
            weather.rain_rate,
            loadout.waterproofness(),
            temperature.fire_radiance_c,
            ambient_temp_c,
        );

        let mut newly_spoiled_items = 0u32;
        if let Some(bp) = self.backpack.as_mut() {
            newly_spoiled_items += bp.tick_perish(dt_secs, season, wetness.is_wet);
        }
        let containers_wet = weather.is_raining && weather.rain_rate >= 0.35;
        for c in &mut self.containers {
            newly_spoiled_items += c.tick_perish(dt_secs, season, containers_wet);
        }

        let is_daylight = phase != DayPhase::Night;
        for plot in &mut self.farm_plots {
            plot.tick(dt_secs, season, ambient_temp_c, weather.rain_rate, is_daylight);
        }

        ClimateTickReport {
            days_rolled_over,
            ambient_temp_c,
            weather,
            temperature,
            wetness,
            newly_spoiled_items,
        }
    }

    /// Compute canonical deterministic 128-bit digest of all Stage 3 climate/container/farm state.
    pub fn climate_digest(&self) -> WorldDigest {
        climate_digest(self)
    }
}

/// Compute canonical deterministic 128-bit digest of a [`ClimateWorldState`].
///
/// Containers and farm plots are digested in canonical ID order so digest output is
/// independent of insertion order or memory layout.
pub fn climate_digest(state: &ClimateWorldState) -> WorldDigest {
    let mut h = DigestHasher::new();
    h.write_str("opendst:v07:climate:v5");
    state.clock.digest_into(&mut h);
    state.weather.digest_into(&mut h);
    state.player_temp.digest_into(&mut h);
    state.player_wetness.digest_into(&mut h);

    match &state.heat_rock {
        Some(rock) => {
            h.write_u8(1);
            rock.digest_into(&mut h);
        }
        None => h.write_u8(0),
    }

    match &state.backpack {
        Some(bp) => {
            h.write_u8(1);
            bp.digest_into(&mut h);
        }
        None => h.write_u8(0),
    }

    let mut container_indices: Vec<usize> = (0..state.containers.len()).collect();
    container_indices.sort_by_key(|&i| state.containers[i].id);
    h.write_u32(container_indices.len() as u32);
    for idx in container_indices {
        state.containers[idx].digest_into(&mut h);
    }

    let mut plot_indices: Vec<usize> = (0..state.farm_plots.len()).collect();
    plot_indices.sort_by_key(|&i| state.farm_plots[i].id);
    h.write_u32(plot_indices.len() as u32);
    for idx in plot_indices {
        state.farm_plots[idx].digest_into(&mut h);
    }

    h.finish()
}

// =============================================================================
// Comprehensive Unit Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn assert_serde_bounds<T: Serialize + for<'de> Deserialize<'de>>() {}

    #[test]
    fn oracle_v07_tuning_all_121_keys_exact_and_derived_excluded() {
        let entries = v07_tuning_entries();
        assert_eq!(entries.len(), 121);
        assert_eq!(entries.len(), V07_ORACLE_TUNING_COUNT);

        let mut seen = HashSet::new();
        for &(k, _) in &entries {
            assert!(seen.insert(k), "duplicate tuning key: {k}");
            assert_ne!(
                k, "OVERHEAT_KILL_TIME",
                "derived OVERHEAT_KILL_TIME must NOT be inside the 121-key oracle array"
            );
        }

        // Verify derived constant value explicitly outside the 121-key oracle table.
        assert_eq!(derived::OVERHEAT_KILL_TIME, 120.0);

        // Full 121-entry exact verification against .cache/dst_oracle/tuning_evaluated.json.
        let expected: [(&str, f64); 121] = [
            ("AXE_USES", 100.0),
            ("CALORIES_SMALL", 12.5),
            ("CALORIES_TINY", 9.375),
            ("CAMPFIRE_FUEL_MAX", 270.0),
            ("CAMPFIRE_FUEL_START", 135.0),
            ("EVERGREEN_CHOPS_NORMAL", 10.0),
            ("EVERGREEN_CHOPS_SMALL", 5.0),
            ("EVERGREEN_CHOPS_TALL", 15.0),
            ("HEALING_TINY", 1.0),
            ("LARGE_FUEL", 180.0),
            ("MED_FUEL", 45.0),
            ("SANITY_NIGHT_DARK", -0.8333333333333334),
            ("SANITY_NIGHT_MID", -0.08333333333333333),
            ("SEG_TIME", 30.0),
            ("SMALL_FUEL", 15.0),
            ("STARVE_KILL_TIME", 120.0),
            ("TOTAL_DAY_TIME", 480.0),
            ("WILSON_HEALTH", 150.0),
            ("WILSON_HUNGER", 150.0),
            ("WILSON_HUNGER_RATE", 0.15625),
            ("WILSON_RUN_SPEED", 6.0),
            ("WILSON_SANITY", 200.0),
            ("AUTUMN_LENGTH", 20.0),
            ("WINTER_LENGTH", 15.0),
            ("SPRING_LENGTH", 20.0),
            ("SUMMER_LENGTH", 15.0),
            ("DAY_SEGS_DEFAULT", 10.0),
            ("DUSK_SEGS_DEFAULT", 4.0),
            ("NIGHT_SEGS_DEFAULT", 2.0),
            ("SPRING_COMBAT_MOD", 1.33),
            ("SPRING_FIRE_RANGE_MOD", 0.67),
            ("SPRING_GROWTH_MODIFIER", 0.75),
            ("SUMMER_RAIN_TEMP", -20.0),
            ("DAY_HEAT", 8.0),
            ("STARTING_TEMP", 35.0),
            ("OVERHEAT_TEMP", 70.0),
            ("MIN_ENTITY_TEMP", -20.0),
            ("MAX_ENTITY_TEMP", 90.0),
            ("FREEZING_KILL_TIME", 120.0),
            ("WILLOW_FREEZING_KILL_TIME", 60.0),
            ("WILLOW_OVERHEAT_KILL_TIME", 180.0),
            ("TARGET_SLEEP_TEMP", 35.0),
            ("INSULATION_TINY", 30.0),
            ("INSULATION_SMALL", 60.0),
            ("INSULATION_MED", 120.0),
            ("INSULATION_MED_LARGE", 180.0),
            ("INSULATION_LARGE", 240.0),
            ("DUSK_INSULATION_BONUS", 60.0),
            ("NIGHT_INSULATION_BONUS", 120.0),
            ("INSULATION_PER_BEARD_BIT", 15.0),
            ("WINTERHAT_PERISHTIME", 4800.0),
            ("BEEFALOHAT_PERISHTIME", 4800.0),
            ("EARMUFF_PERISHTIME", 2400.0),
            ("STRAWHAT_PERISHTIME", 2400.0),
            ("HOT_FOOD_BONUS_TEMP", 40.0),
            ("COLD_FOOD_BONUS_TEMP", -40.0),
            ("HEATROCK_NUMUSES", 8.0),
            ("HEAT_ROCK_CARRIED_BONUS_HEAT_FACTOR", 2.1),
            ("MAX_WETNESS", 100.0),
            ("MOISTURE_WET_THRESHOLD", 35.0),
            ("MOISTURE_DRY_THRESHOLD", 15.0),
            ("MOISTURE_TEMP_PENALTY", 30.0),
            ("MOISTURE_SANITY_PENALTY_MAX", -0.05555555555555555),
            ("WATERPROOFNESS_SMALL", 0.2),
            ("WATERPROOFNESS_SMALLMED", 0.35),
            ("WATERPROOFNESS_MED", 0.5),
            ("WATERPROOFNESS_LARGE", 0.7),
            ("WATERPROOFNESS_HUGE", 0.9),
            ("WATERPROOFNESS_ABSOLUTE", 1.0),
            ("WET_TIME", 10.0),
            ("DRY_TIME", 10.0),
            ("WET_ITEM_DAPPERNESS", -0.1),
            ("WET_EMPTY_SLOT_DAPPERNESS", -0.2),
            ("WET_FUEL_PENALTY", 0.75),
            ("WET_HEAT_FACTOR_PENALTY", 0.75),
            ("CAMPFIRE_RAIN_RATE", 2.5),
            ("FIREPIT_RAIN_RATE", 2.0),
            ("TORCH_RAIN_RATE", 1.5),
            ("UMBRELLA_PERISHTIME", 2880.0),
            ("UMBRELLA_USES", 20.0),
            ("EYEBRELLA_PERISHTIME", 4320.0),
            ("RAINCOAT_PERISHTIME", 4800.0),
            ("RAINHAT_PERISHTIME", 4800.0),
            ("LIGHTNING_DAMAGE", 10.0),
            ("LIGHTNING_STRIKE_RADIUS", 3.0),
            ("PERISH_TWO_DAY", 960.0),
            ("PERISH_FASTISH", 3840.0),
            ("PERISH_SUPERSLOW", 19200.0),
            ("PERISH_FRIDGE_MULT", 0.5),
            ("PERISH_WINTER_MULT", 0.75),
            ("PERISH_SUMMER_MULT", 1.25),
            ("PERISH_GROUND_MULT", 1.5),
            ("PERISH_GLOBAL_MULT", 1.0),
            ("PERISH_WET_MULT", 1.3),
            ("PERISH_SALTBOX_MULT", 0.25),
            ("PERISH_FRESH", 0.5),
            ("PERISH_STALE", 0.2),
            ("STALE_FOOD_HUNGER", 0.667),
            ("STALE_FOOD_HEALTH", 0.333),
            ("SPOILED_HUNGER", -10.0),
            ("SPOILED_HEALTH", -1.0),
            ("STACK_SIZE_TINYITEM", 60.0),
            ("CROP_RAIN_BONUS", 3.0),
            ("CROP_DARK_WITHER_TIME", 720.0),
            ("MIN_CROP_GROW_TEMP", 5.0),
            ("SEEDS_GROW_TIME", 1800.0),
            ("SOIL_MAX_MOISTURE_VALUE", 100.0),
            ("SOIL_MOISTURE_UPDATE_TIME", 5.0),
            ("STARTING_NUTRIENTS_MIN", 20.0),
            ("STARTING_NUTRIENTS_MAX", 40.0),
            ("POOP_SOILCYCLES", 10.0),
            ("COMPOST_SOILCYCLES", 10.0),
            ("FARM_PLANT_CONSUME_NUTRIENT_LOW", 2.0),
            ("FARM_PLANT_CONSUME_NUTRIENT_MED", 4.0),
            ("FARM_PLANT_CONSUME_NUTRIENT_HIGH", 8.0),
            ("SOIL_MAX_DRYING_TEMP", 70.0),
            ("SOIL_MAX_TEMP_DRY_RATE", -0.05),
            ("GRASS_REGROW_TIME", 1440.0),
            ("SAPLING_REGROW_TIME", 1920.0),
            ("BERRY_REGROW_TIME", 1440.0),
            ("REEDS_REGROW_TIME", 1440.0),
        ];

        for ((got_k, got_v), (exp_k, exp_v)) in entries.iter().zip(expected.iter()) {
            assert_eq!(got_k, exp_k);
            assert!(
                (*got_v - *exp_v).abs() <= 1e-15,
                "mismatch for {exp_k}: got {got_v}, expected {exp_v}"
            );
        }
    }

    #[test]
    fn season_clock_full_four_season_rollover_and_segment_tables() {
        assert_eq!(SeasonKind::Autumn.day_segments(), (10, 4, 2));
        assert_eq!(SeasonKind::Winter.day_segments(), (6, 4, 6));
        assert_eq!(SeasonKind::Spring.day_segments(), (10, 4, 2));
        assert_eq!(SeasonKind::Summer.day_segments(), (12, 2, 2));
        for season in SeasonKind::ALL {
            let (d, u, n) = season.day_segments();
            assert_eq!(d + u + n, 16, "season {:?} must sum to 16 segs", season);
        }

        let mut clock = SeasonClock::new();
        assert_eq!(clock.year_length_days(), 70);
        assert_eq!(clock.season, SeasonKind::Autumn);
        assert_eq!(clock.season_day, 1);
        assert_eq!(clock.total_day, 1);
        assert_eq!(clock.year, 1);

        // Advance 19 days -> Day 20 of Autumn.
        assert_eq!(clock.advance(19.0 * 480.0), 19);
        assert_eq!(clock.season, SeasonKind::Autumn);
        assert_eq!(clock.season_day, 20);
        assert_eq!(clock.total_day, 20);

        // Advance 1 more day -> Day 1 of Winter (segments 6/4/6; solstice day 8 -> min day 5).
        assert_eq!(clock.advance(480.0), 1);
        assert_eq!(clock.season, SeasonKind::Winter);
        assert_eq!(clock.season_day, 1);
        assert_eq!(clock.total_day, 21);
        assert_eq!(clock.segments(), (6, 4, 6));
        clock.time_in_day = 5.5 * 30.0;
        assert_eq!(clock.phase(), DayPhase::Day);
        clock.time_in_day = 6.5 * 30.0;
        assert_eq!(clock.phase(), DayPhase::Dusk);
        clock.time_in_day = 10.5 * 30.0;
        assert_eq!(clock.phase(), DayPhase::Night);

        // Mid-winter solstice (day 8 of 15) drops day segments to 5.
        clock.advance_days(7);
        assert_eq!(clock.season, SeasonKind::Winter);
        assert_eq!(clock.season_day, 8);
        let (sol_d, sol_u, sol_n) = clock.segments();
        assert_eq!(sol_d, 5);
        assert_eq!(sol_d + sol_u + sol_n, 16);
        clock.time_in_day = 5.5 * 30.0;
        assert_eq!(clock.phase(), DayPhase::Dusk);
        clock.time_in_day = 0.0;

        // Advance remaining 8 days of Winter -> Day 1 of Spring (segments 10/4/2).
        clock.advance_days(8);
        assert_eq!(clock.season, SeasonKind::Spring);
        assert_eq!(clock.season_day, 1);
        assert_eq!(clock.total_day, 36);
        clock.time_in_day = 9.5 * 30.0;
        assert_eq!(clock.phase(), DayPhase::Day);
        clock.time_in_day = 10.5 * 30.0;
        assert_eq!(clock.phase(), DayPhase::Dusk);
        clock.time_in_day = 14.5 * 30.0;
        assert_eq!(clock.phase(), DayPhase::Night);
        clock.time_in_day = 0.0;

        // Advance 20 days -> Day 1 of Summer (segments 12/2/2).
        clock.advance_days(20);
        assert_eq!(clock.season, SeasonKind::Summer);
        assert_eq!(clock.season_day, 1);
        assert_eq!(clock.total_day, 56);
        clock.time_in_day = 11.5 * 30.0;
        assert_eq!(clock.phase(), DayPhase::Day);
        clock.time_in_day = 12.5 * 30.0;
        assert_eq!(clock.phase(), DayPhase::Dusk);
        clock.time_in_day = 14.5 * 30.0;
        assert_eq!(clock.phase(), DayPhase::Night);
        clock.time_in_day = 0.0;

        // Advance 15 days -> Year 2 Day 1 of Autumn (total_day = 71).
        clock.advance_days(15);
        assert_eq!(clock.season, SeasonKind::Autumn);
        assert_eq!(clock.season_day, 1);
        assert_eq!(clock.year, 2);
        assert_eq!(clock.total_day, 71);
    }

    #[test]
    fn ambient_temp_curves_and_summer_rain_cooling() {
        let mut clock = SeasonClock::new();

        // Autumn mild day
        clock.set_season_day(SeasonKind::Autumn, 5, 160.0);
        let autumn_t = clock.ambient_temp_c(0.0);
        assert!((15.0..=25.5).contains(&autumn_t), "autumn_t={autumn_t}");

        // Mid-winter night deeply sub-zero
        clock.set_season_day(SeasonKind::Winter, 8, 408.0);
        let winter_night = clock.ambient_temp_c(0.0);
        assert!(winter_night < -10.0, "winter_night={winter_night}");

        // Spring mild >= MIN_CROP_GROW_TEMP
        clock.set_season_day(SeasonKind::Spring, 10, 160.0);
        let spring_t = clock.ambient_temp_c(0.0);
        assert!(spring_t >= tuning::MIN_CROP_GROW_TEMP as f32);
        assert!((8.0..=21.0).contains(&spring_t), "spring_t={spring_t}");

        // Mid-summer afternoon exceeds OVERHEAT_TEMP (70°C), and full rain cools by SUMMER_RAIN_TEMP (-20°C).
        clock.set_season_day(SeasonKind::Summer, 8, 168.0);
        let summer_dry = clock.ambient_temp_c(0.0);
        let summer_rain = clock.ambient_temp_c(1.0);
        assert!(summer_dry > tuning::OVERHEAT_TEMP as f32, "summer_dry={summer_dry}");
        assert!(
            ((summer_dry - summer_rain) - 20.0).abs() < 1e-4,
            "expected 20°C summer rain cooling: dry={summer_dry}, rain={summer_rain}"
        );
    }

    #[test]
    fn freezing_vs_winterhat_beefalohat_campfire_and_heatrock() {
        let dry = WetnessState::new();
        let ambient_winter = -12.0_f32;
        let bare = ThermalLoadout::default();
        let winterhat = ThermalLoadout {
            head: ClimateGearKind::WinterHat,
            ..Default::default()
        };
        let beefalohat = ThermalLoadout {
            head: ClimateGearKind::BeefaloHat,
            ..Default::default()
        };

        let mut bare_temp = EntityTemperature::new();
        let mut what_temp = EntityTemperature::new();
        let mut bhat_temp = EntityTemperature::new();

        // 60s in mid-winter: bare player freezes and loses health; insulated hats stay safely warm.
        let r_bare = bare_temp.step(
            60.0,
            0.0,
            0.0,
            ambient_winter,
            SeasonKind::Winter,
            DayPhase::Day,
            &dry,
            &bare,
            &[],
        );
        let r_what = what_temp.step(
            60.0,
            0.0,
            0.0,
            ambient_winter,
            SeasonKind::Winter,
            DayPhase::Day,
            &dry,
            &winterhat,
            &[],
        );
        let r_bhat = bhat_temp.step(
            60.0,
            0.0,
            0.0,
            ambient_winter,
            SeasonKind::Winter,
            DayPhase::Day,
            &dry,
            &beefalohat,
            &[],
        );

        assert!(r_bare.is_freezing, "bare temp={}", r_bare.current_c);
        assert!(r_bare.health_delta < 0.0, "freezing must drain HP");
        assert!(!r_what.is_freezing && r_what.current_c > 15.0);
        assert!(!r_bhat.is_freezing && r_bhat.current_c > r_what.current_c);

        // Verify exact Wilson freezing damage rate: -WILSON_HEALTH / FREEZING_KILL_TIME = -1.25 HP/s.
        bare_temp.current_c = -5.0;
        let r_exact = bare_temp.step(
            10.0,
            0.0,
            0.0,
            ambient_winter,
            SeasonKind::Winter,
            DayPhase::Day,
            &dry,
            &bare,
            &[],
        );
        assert!((r_exact.health_delta - (-12.5)).abs() < 1e-4);

        // Standing next to a campfire rescues a freezing player back to warmth.
        let fire = HeatSource::campfire(1.0, 0.0);
        let r_warm = bare_temp.step(
            40.0,
            0.0,
            0.0,
            ambient_winter,
            SeasonKind::Winter,
            DayPhase::Night,
            &dry,
            &bare,
            &[fire],
        );
        assert!(!r_warm.is_freezing);
        assert!(r_warm.current_c > 25.0, "campfire should warm player: {}", r_warm.current_c);
        assert!(r_warm.fire_radiance_c > 30.0);

        // Thermal stone warmed by fire carries bonus heat (HEAT_ROCK_CARRIED_BONUS_HEAT_FACTOR = 2.1).
        let mut rock = HeatRockState::new(true);
        assert_eq!(rock.uses_remaining, 8);
        rock.step(40.0, 75.0);
        assert!(rock.temperature_c >= 50.0);
        assert_eq!(rock.uses_remaining, 7);

        let carried_src = rock.as_heat_source(0.0, 0.0, ambient_winter);
        rock.carried = false;
        let ground_src = rock.as_heat_source(0.0, 0.0, ambient_winter);
        assert!(
            carried_src.heat_delta_c > ground_src.heat_delta_c,
            "carried thermal stone must radiate more heat via HEAT_ROCK_CARRIED_BONUS_HEAT_FACTOR"
        );
    }

    #[test]
    fn overheating_drain_vs_summer_shade_and_cold_food() {
        let dry = WetnessState::new();
        let hot_ambient = 78.0_f32;
        let bare = ThermalLoadout::default();
        let shaded = ThermalLoadout {
            head: ClimateGearKind::StrawHat,
            hands: ClimateGearKind::Umbrella,
            ..Default::default()
        };

        let mut bare_temp = EntityTemperature::new();
        let mut shaded_temp = EntityTemperature::new();

        let r_bare = bare_temp.step(
            65.0,
            0.0,
            0.0,
            hot_ambient,
            SeasonKind::Summer,
            DayPhase::Day,
            &dry,
            &bare,
            &[],
        );
        let r_shaded = shaded_temp.step(
            65.0,
            0.0,
            0.0,
            hot_ambient,
            SeasonKind::Summer,
            DayPhase::Day,
            &dry,
            &shaded,
            &[],
        );

        assert!(r_bare.is_overheating, "bare temp={}", r_bare.current_c);
        assert!(r_bare.health_delta < 0.0);
        assert!(!r_shaded.is_overheating && r_shaded.current_c < 60.0);

        // Exact Wilson overheat damage rate via derived::OVERHEAT_KILL_TIME = 120.0 -> -1.25 HP/s.
        bare_temp.current_c = 74.0;
        let r_exact = bare_temp.step(
            8.0,
            0.0,
            0.0,
            hot_ambient,
            SeasonKind::Summer,
            DayPhase::Day,
            &dry,
            &bare,
            &[],
        );
        assert!((r_exact.health_delta - (-10.0)).abs() < 1e-4);

        // Cold food applies COLD_FOOD_BONUS_TEMP (-40.0°C) cooling relief.
        bare_temp.apply_cold_food(30.0);
        let r_cool = bare_temp.step(
            20.0,
            0.0,
            0.0,
            hot_ambient,
            SeasonKind::Summer,
            DayPhase::Day,
            &dry,
            &bare,
            &[],
        );
        assert!(r_cool.current_c < 65.0 && !r_cool.is_overheating);
    }

    #[test]
    fn rain_wetness_umbrella_mitigation_fire_drying_and_sanity_drain() {
        let mut bare_wet = WetnessState::new();
        let mut umb_wet = WetnessState::new();
        let mut coat_wet = WetnessState::new();

        let umb_wp = ClimateGearKind::Umbrella.waterproofness(); // 0.9
        let coat_wp = ClimateGearKind::RainCoat.waterproofness(); // 1.0
        assert!((umb_wp - 0.9).abs() < 1e-6);
        assert!((coat_wp - 1.0).abs() < 1e-6);

        // 15s of full Spring rain: bare exceeds MOISTURE_WET_THRESHOLD (35), umbrella stays dry, raincoat stays 0.
        let r_bare = bare_wet.step(15.0, 1.0, 0.0, 0.0, 14.0);
        let r_umb = umb_wet.step(15.0, 1.0, umb_wp, 0.0, 14.0);
        let r_coat = coat_wet.step(15.0, 1.0, coat_wp, 0.0, 14.0);

        assert!(r_bare.is_wet && r_bare.moisture >= 35.0);
        assert!(r_bare.sanity_delta < 0.0, "wetness must drain sanity once wet");
        assert!(r_bare.temp_penalty_c > 10.0, "wetness must impose temp cooling penalty");
        assert!(!r_umb.is_wet && r_umb.moisture < 10.0);
        assert!(!r_coat.is_wet && r_coat.moisture == 0.0);

        // Standing near a lit fire rapidly dries the soaked player below MOISTURE_DRY_THRESHOLD (15.0).
        let r_dry = bare_wet.step(12.0, 0.0, 0.0, 45.0, 14.0);
        assert!(!r_dry.is_wet);
        assert!(r_dry.moisture < tuning::MOISTURE_DRY_THRESHOLD as f32);

        // Deterministic weather rain/lightning cycle & lightning rod protection.
        let mut w1 = WeatherState::new(42);
        let mut w2 = WeatherState::new(42);
        w1.force_rain(1.0, 300.0);
        w2.force_rain(1.0, 300.0);
        assert!((w1.fire_rain_burn_multiplier(HeatSourceKind::Campfire) - 2.5).abs() < 1e-5);
        assert!((w1.fire_rain_burn_multiplier(HeatSourceKind::Firepit) - 2.0).abs() < 1e-5);
        assert!((w1.fire_rain_burn_multiplier(HeatSourceKind::Torch) - 1.5).abs() < 1e-5);

        let mut strikes_unprotected = 0u32;
        let mut absorbed_by_rod = 0u32;
        for _ in 0..120 {
            let res1 = w1.step(1.0, SeasonKind::Spring, 0.0, 0.0, false);
            let res2 = w2.step(1.0, SeasonKind::Spring, 0.0, 0.0, true);
            if let Some(s1) = res1.lightning_strike {
                strikes_unprotected += 1;
                assert!(!s1.absorbed_by_rod);
                if s1.distance_to_target <= tuning::LIGHTNING_STRIKE_RADIUS as f32 {
                    assert!((s1.damage - 10.0).abs() < 1e-5);
                }
            }
            if let Some(s2) = res2.lightning_strike {
                assert!(s2.absorbed_by_rod);
                assert_eq!(s2.damage, 0.0);
                absorbed_by_rod += 1;
            }
        }
        assert!(strikes_unprotected >= 2);
        assert_eq!(strikes_unprotected, absorbed_by_rod);
    }

    #[test]
    fn containers_backpack_chest_icebox_perish_and_atomic_transfer() {
        let mut backpack = ContainerState::new(1, ContainerKind::Backpack, 0.0, 0.0);
        let mut chest = ContainerState::new(2, ContainerKind::TreasureChest, 4.0, 0.0);
        let mut icebox = ContainerState::new(3, ContainerKind::IceBox, 8.0, 0.0);

        assert_eq!(backpack.capacity(), 8);
        assert_eq!(chest.capacity(), 9);
        assert_eq!(icebox.capacity(), 9);
        assert!((icebox.perish_mult() - 0.5).abs() < 1e-6);

        // Backpack must reject placing another Backpack inside itself.
        let nested_bp = ContainerSlot::non_perishable(item_codes::BACKPACK, 1, 1);
        assert!(backpack.insert(nested_bp).is_some());
        assert_eq!(backpack.occupied_slots(), 0);

        // Insert identical fresh carrots into TreasureChest and IceBox and verify exact 0.5x perish rate.
        let carrot_a = ContainerSlot::perishable(
            item_codes::CARROT,
            5,
            40,
            tuning::PERISH_TWO_DAY as f32,
        );
        assert!(chest.insert(carrot_a).is_none());
        assert!(icebox.insert(carrot_a).is_none());

        // Advance 480s (half of PERISH_TWO_DAY = 960s) in dry Autumn:
        // TreasureChest loses 0.5 freshness (freshness = 0.5), IceBox loses 0.25 (freshness = 0.75).
        assert_eq!(chest.tick_perish(480.0, SeasonKind::Autumn, false), 0);
        assert_eq!(icebox.tick_perish(480.0, SeasonKind::Autumn, false), 0);
        assert!((chest.slots[0].freshness - 0.5).abs() < 1e-5);
        assert!((icebox.slots[0].freshness - 0.75).abs() < 1e-5);

        // Check food stage values (Fresh -> Stale -> Spoiled).
        assert_eq!(icebox.slots[0].freshness_stage(), FreshnessStage::Fresh);
        chest.slots[0].freshness = 0.35;
        assert_eq!(chest.slots[0].freshness_stage(), FreshnessStage::Stale);
        let (sh, shp) = chest.slots[0].effective_food_values(12.5, 1.0);
        assert!((sh - 12.5 * 0.667).abs() < 1e-4);
        assert!((shp - 0.333).abs() < 1e-4);
        assert_eq!(chest.tick_perish(960.0, SeasonKind::Summer, true), 1);
        assert_eq!(chest.slots[0].freshness_stage(), FreshnessStage::Spoiled);
        assert_eq!(chest.slots[0].effective_food_values(12.5, 1.0), (-10.0, -1.0));

        // Atomic transfer from IceBox -> Backpack preserves exact item count even when target is full.
        assert!(icebox.transfer_to(0, &mut backpack));
        assert_eq!(icebox.total_items(), 0);
        assert_eq!(backpack.total_items(), 5);

        // Fill remaining 7 backpack slots with non-stacking items so all 8 slots are occupied.
        for i in 1..8 {
            assert!(backpack
                .insert(ContainerSlot::non_perishable(100 + i as u16, 1, 1))
                .is_none());
        }
        assert_eq!(backpack.occupied_slots(), 8);

        // Incompatible item transfer into a completely full backpack returns false with zero loss/dup.
        assert!(chest
            .insert(ContainerSlot::non_perishable(item_codes::POOP, 4, 20))
            .is_none());
        let before_chest = chest.total_items();
        let before_bp = backpack.total_items();
        assert!(!chest.transfer_to(1, &mut backpack));
        assert_eq!(chest.total_items(), before_chest);
        assert_eq!(backpack.total_items(), before_bp);

        // Partial overflow transfer: backpack.slots[0] has 5/40 carrots; top it up to 35/40, then
        // transfer 10 carrots from icebox -> 5 move into backpack (40/40) and 5 stay safely in icebox.
        assert!(backpack
            .insert(ContainerSlot::perishable(
                item_codes::CARROT,
                30,
                40,
                tuning::PERISH_TWO_DAY as f32,
            ))
            .is_none());
        assert_eq!(backpack.slots[0].count, 35);
        assert!(icebox
            .insert(ContainerSlot::perishable(
                item_codes::CARROT,
                10,
                40,
                tuning::PERISH_TWO_DAY as f32,
            ))
            .is_none());
        let total_before = backpack.total_items() + icebox.total_items();
        assert!(icebox.transfer_to(0, &mut backpack));
        assert_eq!(backpack.slots[0].count, 40);
        assert_eq!(icebox.slots[0].count, 5);
        assert_eq!(backpack.total_items() + icebox.total_items(), total_before);
    }

    #[test]
    fn ground_perish_wet_hysteresis_beard_insulation_and_winter_snow() {
        // Verify ground perish multiplier stacking across seasons and wetness.
        assert!((ground_perish_mult(SeasonKind::Autumn, false) - 1.5).abs() < 1e-6);
        assert!((ground_perish_mult(SeasonKind::Winter, false) - (1.5 * 0.75)).abs() < 1e-6);
        assert!((ground_perish_mult(SeasonKind::Summer, true) - (1.5 * 1.25 * 1.3)).abs() < 1e-5);

        // Wetness hysteresis: stays wet while moisture is between 15 and 35, clears strictly below 15.
        let mut wet = WetnessState::new();
        wet.step(12.0, 1.0, 0.0, 0.0, 15.0);
        assert!(wet.is_wet);
        assert!((wet.perish_mult() - 1.3).abs() < 1e-6);
        wet.moisture = 20.0;
        let r_mid = wet.step(0.01, 0.0, 0.0, 0.0, 15.0);
        assert!(r_mid.is_wet, "hysteresis must keep is_wet=true between 15 and 35");
        wet.wet_item_slots = 2;
        assert!(wet.soaked_items_sanity_drain_per_sec() < 0.0);
        wet.moisture = 14.0;
        let r_clear = wet.step(0.01, 0.0, 0.0, 0.0, 15.0);
        assert!(!r_clear.is_wet);

        // Beard insulation bits + Hot food + Endothermic fire cooling.
        let beard = ThermalLoadout {
            beard_bits: 4, // 4 * 15 = 60 insulation
            ..Default::default()
        };
        assert!((beard.winter_insulation() - 60.0).abs() < 1e-5);

        let dry = WetnessState::new();
        let mut temp = EntityTemperature::new();
        temp.current_c = 5.0;
        temp.apply_hot_food(25.0);
        let r_hot = temp.step(
            15.0,
            0.0,
            0.0,
            -5.0,
            SeasonKind::Winter,
            DayPhase::Day,
            &dry,
            &beard,
            &[],
        );
        assert!(r_hot.current_c > 15.0, "hot food must warm entity: {}", r_hot.current_c);

        // Endothermic fire cools an overheating Summer player.
        temp.current_c = 75.0;
        let endo = HeatSource::endothermic_fire(1.0, 0.0);
        let r_endo = temp.step(
            25.0,
            0.0,
            0.0,
            76.0,
            SeasonKind::Summer,
            DayPhase::Day,
            &dry,
            &ThermalLoadout::default(),
            &[endo],
        );
        assert!(!r_endo.is_overheating && r_endo.current_c < 45.0);

        // Entering Winter converts active rain to non-wetting snow.
        let mut weather = WeatherState::new(7);
        weather.force_rain(0.8, 100.0);
        let res = weather.step(1.0, SeasonKind::Winter, 0.0, 0.0, false);
        assert!(!res.is_raining);
        assert!(res.is_snowing);
        assert_eq!(res.rain_rate, 0.0);
    }

    #[test]
    fn farm_plot_lifecycle_all_crops_winter_pause_watering_and_fertilize() {
        // Test explicit planting & harvesting for Carrot, Corn, and Dragonfruit.
        for crop in [CropKind::Carrot, CropKind::Corn, CropKind::Dragonfruit] {
            let mut plot = FarmPlotState::new(10 + crop as u32, 2.0, 2.0);
            assert_eq!(plot.stage, FarmStage::Empty);
            assert!(
                plot.nutrients >= tuning::STARTING_NUTRIENTS_MIN as f32
                    && plot.nutrients <= tuning::STARTING_NUTRIENTS_MAX as f32
            );

            plot.plant(crop).expect("plant into empty plot");
            assert_eq!(plot.stage, FarmStage::Planted);
            assert_eq!(plot.plant(crop), Err(FarmError::PlotNotEmpty));
            assert_eq!(plot.harvest(), Err(FarmError::NotReadyToHarvest));

            // Winter sub-5°C freezes crop growth.
            let pre_growth = plot.growth_pct;
            plot.tick(600.0, SeasonKind::Winter, -5.0, 0.0, true);
            assert_eq!(plot.growth_pct, pre_growth);
            assert_eq!(plot.stage, FarmStage::Planted);

            // Water + fertilize with poop & compost + grow in Spring rain.
            let nutrients_before_fert = plot.nutrients;
            plot.fertilize_poop();
            plot.fertilize_compost();
            assert!((plot.nutrients - (nutrients_before_fert + 20.0).min(100.0)).abs() < 1e-4);
            plot.water(50.0);
            assert!(plot.soil_moisture >= 70.0);

            // Step until Growing, then Ready.
            let mut saw_growing = false;
            for _ in 0..30 {
                plot.tick(60.0, SeasonKind::Spring, 15.0, 0.8, true);
                if plot.stage == FarmStage::Growing {
                    saw_growing = true;
                }
                if plot.stage == FarmStage::Ready {
                    break;
                }
            }
            assert!(saw_growing, "must transition through FarmStage::Growing");
            assert_eq!(plot.stage, FarmStage::Ready);

            let harvested = plot.harvest().expect("harvest ready crop");
            assert_eq!(harvested.crop, crop);
            assert_eq!(harvested.crop_item_code, crop.item_code());
            assert_eq!(harvested.crop_count, 1);
            assert_eq!(harvested.seeds_count, 1);
            assert_eq!(harvested.crop_slot.item_id, crop.item_code());
            assert_eq!(plot.stage, FarmStage::Empty);
            assert_eq!(plot.crop, CropKind::None);
        }

        // Generic seeds deterministically cover crops and dry darkness withers after 720s,
        // while watering during darkness resets the dark-wither stress timer.
        let mut p = FarmPlotState::new(99, 0.0, 0.0);
        let picked = p.plant_generic_seeds(0xdead_beef).expect("generic seed plant");
        assert_ne!(picked, CropKind::None);
        p.soil_moisture = 0.0;
        p.tick(300.0, SeasonKind::Autumn, 18.0, 0.0, false);
        assert!(p.dark_wither_secs > 0.0);
        p.water(25.0);
        p.tick(10.0, SeasonKind::Autumn, 18.0, 0.0, false);
        assert_eq!(p.dark_wither_secs, 0.0, "watering during night must reset dark_wither_secs");
        p.soil_moisture = 0.0;
        p.tick(tuning::CROP_DARK_WITHER_TIME as f32, SeasonKind::Autumn, 18.0, 0.0, false);
        assert_eq!(p.stage, FarmStage::Withered);
        assert!(p.clear_withered());
        assert_eq!(p.stage, FarmStage::Empty);
    }

    #[test]
    fn entity_temperature_huge_dt_terminates_fast_without_nan() {
        let dry = WetnessState::new();
        let bare = ThermalLoadout::default();

        for &dt in &[1e9_f32, f32::MAX] {
            let mut cold = EntityTemperature::new();
            cold.apply_hot_food(60.0);
            let res_cold = cold.step(
                dt,
                0.0,
                0.0,
                -15.0,
                SeasonKind::Winter,
                DayPhase::Night,
                &dry,
                &bare,
                &[],
            );
            assert!(res_cold.current_c.is_finite(), "current_c must be finite for dt={dt}");
            assert!(res_cold.target_c.is_finite(), "target_c must be finite for dt={dt}");
            assert!(res_cold.health_delta.is_finite(), "health_delta must be finite for dt={dt}");
            assert!(res_cold.is_freezing);
            assert!(res_cold.health_delta < 0.0);
            assert_eq!(cold.food_bonus_timer_secs, 0.0);
            assert!((res_cold.current_c - (-15.0)).abs() < 1e-3);

            let mut hot = EntityTemperature::new();
            let res_hot = hot.step(
                dt,
                0.0,
                0.0,
                80.0,
                SeasonKind::Summer,
                DayPhase::Day,
                &dry,
                &bare,
                &[],
            );
            assert!(res_hot.current_c.is_finite());
            assert!(res_hot.health_delta.is_finite());
            assert!(res_hot.is_overheating);
            assert!(res_hot.health_delta < 0.0);
        }
    }

    #[test]
    fn season_clock_huge_advance_is_o1_and_set_season_day_strictly_below_day_len() {
        let day_len = tuning::TOTAL_DAY_TIME as f32;
        let mut clock = SeasonClock::new();
        clock.set_season_day(SeasonKind::Summer, 15, day_len);
        assert!(
            clock.time_in_day < day_len,
            "set_season_day must strictly clamp time_in_day < {day_len}, got {}",
            clock.time_in_day
        );
        assert_eq!(clock.phase(), DayPhase::Night);

        // O(1) rollover for u32::MAX days finishes immediately and preserves valid calendar bounds.
        let mut c_days = SeasonClock::new();
        c_days.advance_days(u32::MAX);
        assert!(c_days.season_day >= 1 && c_days.season_day <= c_days.season_length(c_days.season));
        assert_eq!(c_days.total_day, u32::MAX);
        assert!(c_days.year > 1);

        // Verify full-year fast-forward matches exact modular calendar position.
        let mut c_mod = SeasonClock::new();
        c_mod.advance_days(70 * 1000 + 25); // 1000 full years + 25 days (20 Autumn + 5 Winter -> Winter Day 6)
        assert_eq!(c_mod.year, 1001);
        assert_eq!(c_mod.season, SeasonKind::Winter);
        assert_eq!(c_mod.season_day, 6);
        assert_eq!(c_mod.total_day, 70_026);

        // f32::MAX seconds finishes instantly without NaN or out-of-range time_in_day.
        let mut c_secs = SeasonClock::new();
        let rolled = c_secs.advance(f32::MAX);
        assert_eq!(rolled, u32::MAX);
        assert!(c_secs.time_in_day.is_finite() && c_secs.time_in_day >= 0.0 && c_secs.time_in_day < day_len);
        assert!(c_secs.season_day >= 1 && c_secs.season_day <= c_secs.season_length(c_secs.season));
    }

    #[test]
    fn heat_rock_respects_spring_fire_range_mod_and_carried_sources() {
        let loadout = ThermalLoadout::default();

        // Campfire base radius is 8.0; in Spring effective radius is 8.0 * 0.67 = 5.36.
        // At distance 6.0, Campfire should NOT warm the heat rock in Spring, whereas it DOES in Autumn.
        let campfire = HeatSource::campfire(6.0, 0.0);

        let mut spring_world = ClimateWorldState::new(7);
        spring_world.clock.set_season_day(SeasonKind::Spring, 5, 120.0);
        let mut rock_spring = HeatRockState::new(true);
        rock_spring.temperature_c = 15.0;
        spring_world.heat_rock = Some(rock_spring);

        let mut spring_no_fire = spring_world.clone();
        spring_world.step(30.0, 0.0, 0.0, &loadout, &[campfire], false);
        spring_no_fire.step(30.0, 0.0, 0.0, &loadout, &[], false);
        assert!(
            (spring_world.heat_rock.unwrap().temperature_c
                - spring_no_fire.heat_rock.unwrap().temperature_c)
                .abs()
                < 1e-5,
            "campfire outside Spring reduced range (5.36) must not warm heat rock"
        );

        let mut autumn_world = ClimateWorldState::new(7);
        autumn_world.clock.set_season_day(SeasonKind::Autumn, 5, 120.0);
        let mut rock_autumn = HeatRockState::new(true);
        rock_autumn.temperature_c = 15.0;
        autumn_world.heat_rock = Some(rock_autumn);
        let mut autumn_no_fire = autumn_world.clone();
        autumn_world.step(30.0, 0.0, 0.0, &loadout, &[campfire], false);
        autumn_no_fire.step(30.0, 0.0, 0.0, &loadout, &[], false);
        assert!(
            autumn_world.heat_rock.unwrap().temperature_c
                > autumn_no_fire.heat_rock.unwrap().temperature_c + 1.0,
            "campfire within Autumn range (8.0) must warm heat rock"
        );

        // Carried torch at distant coordinates must still apply full intensity to heat rock.
        let carried_torch = HeatSource::torch(999.0, 999.0);
        let mut torch_world = ClimateWorldState::new(7);
        torch_world.clock.set_season_day(SeasonKind::Winter, 8, 400.0);
        let mut rock_torch = HeatRockState::new(true);
        rock_torch.temperature_c = 0.0;
        torch_world.heat_rock = Some(rock_torch);
        let mut torch_none = torch_world.clone();
        torch_world.step(30.0, 0.0, 0.0, &loadout, &[carried_torch], false);
        torch_none.step(30.0, 0.0, 0.0, &loadout, &[], false);
        assert!(
            torch_world.heat_rock.unwrap().temperature_c
                > torch_none.heat_rock.unwrap().temperature_c + 1.0,
            "carried torch must warm heat rock regardless of raw (x, z)"
        );
    }

    #[test]
    fn climate_world_digest_determinism_order_independence_and_serde_bounds() {
        assert_serde_bounds::<SeasonKind>();
        assert_serde_bounds::<SeasonClock>();
        assert_serde_bounds::<ClimateGearKind>();
        assert_serde_bounds::<ThermalLoadout>();
        assert_serde_bounds::<HeatSource>();
        assert_serde_bounds::<HeatRockState>();
        assert_serde_bounds::<EntityTemperature>();
        assert_serde_bounds::<WeatherState>();
        assert_serde_bounds::<WetnessState>();
        assert_serde_bounds::<ContainerState>();
        assert_serde_bounds::<FarmPlotState>();
        assert_serde_bounds::<ClimateWorldState>();

        let loadout = ThermalLoadout {
            head: ClimateGearKind::WinterHat,
            hands: ClimateGearKind::Umbrella,
            ..Default::default()
        };
        let fire = HeatSource::firepit(2.0, 0.0);

        let build_world = |reverse_order: bool| {
            let mut w = ClimateWorldState::new(0x1234_5678_abcd_ef01);
            w.heat_rock = Some(HeatRockState::new(true));
            let mut bp = ContainerState::new(1, ContainerKind::Backpack, 0.0, 0.0);
            bp.insert(ContainerSlot::perishable(
                item_codes::CARROT,
                3,
                40,
                tuning::PERISH_FASTISH as f32,
            ));
            w.backpack = Some(bp);

            let mut c1 = ContainerState::new(10, ContainerKind::TreasureChest, 3.0, 1.0);
            c1.insert(ContainerSlot::non_perishable(item_codes::SEEDS, 12, 40));
            let mut c2 = ContainerState::new(20, ContainerKind::IceBox, 5.0, 1.0);
            c2.insert(ContainerSlot::perishable(
                item_codes::DRAGONFRUIT,
                2,
                40,
                tuning::PERISH_TWO_DAY as f32,
            ));

            let mut f1 = FarmPlotState::new(100, 1.0, 4.0);
            let _ = f1.plant(CropKind::Carrot);
            let mut f2 = FarmPlotState::new(200, 3.0, 4.0);
            let _ = f2.plant(CropKind::Corn);

            if reverse_order {
                w.containers = vec![c2, c1];
                w.farm_plots = vec![f2, f1];
            } else {
                w.containers = vec![c1, c2];
                w.farm_plots = vec![f1, f2];
            }
            w
        };

        let mut a = build_world(false);
        let mut b = build_world(true);
        assert_eq!(a.climate_digest(), b.climate_digest());

        for _ in 0..30 {
            let ra = a.step(10.0, 0.0, 0.0, &loadout, &[fire], false);
            let rb = b.step(10.0, 0.0, 0.0, &loadout, &[fire], false);
            assert_eq!(ra.ambient_temp_c, rb.ambient_temp_c);
            assert_eq!(ra.temperature.current_c, rb.temperature.current_c);
            assert_eq!(ra.wetness.moisture, rb.wetness.moisture);
        }
        assert_eq!(a.climate_digest(), b.climate_digest());

        // Any mutation must change the 128-bit digest.
        let before = a.climate_digest();
        a.player_wetness.moisture += 1.0;
        assert_ne!(before, a.climate_digest());
    }
}
