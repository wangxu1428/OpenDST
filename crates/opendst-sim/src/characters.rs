//! Deterministic pure-Rust Stage 6 (`v1.0`) Multi-Character Roster & Authentic DST Perk Engine.
//!
//! Covers all 6 classic playable characters (`Wilson`, `Willow`, `Wolfgang`, `Wendy`, `Wx78`,
//! `Wickerbottom`) with constants verified verbatim against official Steam DST
//! `tuning_evaluated.json` (`evaluated_values`), zero fabricated oracle values, full
//! `Serialize`/`Deserialize` persistence support, and SipHash-free 128-bit `WorldDigest` hashing.

use crate::digest::{DigestHasher, WorldDigest};
use serde::de::{Error as DeError, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use thiserror::Error;

/// Official Steam DST character tuning constants verified verbatim against
/// `.cache/dst_oracle/tuning_evaluated.json` (`evaluated_values`).
pub mod tuning {
    // --- Wilson (8 oracle keys) ---
    pub const WILSON_HEALTH: f64 = 150.0;
    pub const WILSON_HUNGER: f64 = 150.0;
    pub const WILSON_SANITY: f64 = 200.0;
    pub const WILSON_HUNGER_RATE: f64 = 75.0 / 480.0; // 0.15625
    pub const WILSON_WALK_SPEED: f64 = 4.0;
    pub const WILSON_RUN_SPEED: f64 = 6.0;
    pub const WILSON_ATTACK_PERIOD: f64 = 0.4;
    pub const INSULATION_PER_BEARD_BIT: f64 = 15.0;

    // --- Willow (13 oracle keys) ---
    pub const WILLOW_HEALTH: f64 = 150.0;
    pub const WILLOW_HUNGER: f64 = 150.0;
    pub const WILLOW_SANITY: f64 = 120.0;
    pub const WILLOW_SANITY_MODIFIER: f64 = 1.1;
    pub const WILLOW_FIRE_DAMAGE: f64 = 0.0;
    pub const WILLOW_OVERHEAT_KILL_TIME: f64 = 180.0;
    pub const WILLOW_FREEZING_KILL_TIME: f64 = 60.0;
    pub const WILLOW_LIGHTFIRE_SANITY_THRESH: f64 = 0.5;
    pub const WILLOW_CAMPFIRE_FUEL_MULT: f64 = 1.5;
    pub const LIGHTER_FUEL: f64 = 600.0;
    pub const LIGHTER_DAMAGE: f64 = 17.0;
    pub const LIGHTER_RAIN_RATE: f64 = 1.0;
    pub const LIGHTER_ATTACK_IGNITE_PERCENT: f64 = 0.5;

    // --- Wolfgang (38 oracle keys: 22 classic + 16 rework mightiness) ---
    pub const WOLFGANG_HEALTH: f64 = 200.0;
    pub const WOLFGANG_HEALTH_MIGHTY: f64 = 300.0;
    pub const WOLFGANG_HEALTH_NORMAL: f64 = 200.0;
    pub const WOLFGANG_HEALTH_WIMPY: f64 = 150.0;
    pub const WOLFGANG_HUNGER: f64 = 200.0;
    pub const WOLFGANG_START_HUNGER: f64 = 200.0;
    pub const WOLFGANG_HUNGER_RATE_MULT_MIGHTY: f64 = 3.0;
    pub const WOLFGANG_HUNGER_RATE_MULT_NORMAL: f64 = 1.5;
    pub const WOLFGANG_HUNGER_RATE_MULT_WIMPY: f64 = 1.0;
    pub const WOLFGANG_SANITY: f64 = 200.0;
    pub const WOLFGANG_SANITY_DRAIN: f64 = 1.1;
    pub const WOLFGANG_SANITY_NIGHT_DRAIN: f64 = 1.25;
    pub const WOLFGANG_SANITY_NIGHT_DRAIN_SMALL: f64 = 1.1;
    pub const WOLFGANG_ATTACKMULT_MIGHTY_MAX: f64 = 2.0;
    pub const WOLFGANG_ATTACKMULT_MIGHTY_MIN: f64 = 1.25;
    pub const WOLFGANG_ATTACKMULT_NORMAL: f64 = 1.0;
    pub const WOLFGANG_ATTACKMULT_WIMPY_MAX: f64 = 0.75;
    pub const WOLFGANG_ATTACKMULT_WIMPY_MIN: f64 = 0.5;
    pub const WOLFGANG_START_MIGHTY_THRESH: f64 = 225.0;
    pub const WOLFGANG_END_MIGHTY_THRESH: f64 = 220.0;
    pub const WOLFGANG_START_WIMPY_THRESH: f64 = 100.0;
    pub const WOLFGANG_END_WIMPY_THRESH: f64 = 105.0;
    pub const MIGHTINESS_MAX: f64 = 100.0;
    pub const MIGHTY_THRESHOLD: f64 = 75.0;
    pub const WIMPY_THRESHOLD: f64 = 25.0;
    pub const MIGHTINESS_DRAIN_RATE: f64 = 0.2;
    pub const MIGHTINESS_DRAIN_MULT_SLOW: f64 = 0.5;
    pub const MIGHTINESS_DRAIN_MULT_NORMAL: f64 = 1.0;
    pub const MIGHTINESS_DRAIN_MULT_FAST: f64 = 2.0;
    pub const MIGHTINESS_DRAIN_MULT_FASTEST: f64 = 3.0;
    pub const MIGHTINESS_DRAIN_MULT_STARVING: f64 = 8.0;
    pub const WIMPY_HUNGER_RATE_MULT: f64 = 0.75;
    pub const MIGHTY_WORK_EFFECTIVENESS: f64 = 1.5;
    pub const WIMPY_WORK_EFFECTIVENESS: f64 = 0.75;
    pub const WOLFGANG_MIGHTINESS_DRAIN_DELAY: f64 = 4.0;
    pub const WOLFGANG_MIGHTINESS_ATTACK_GAIN_DEFAULT: f64 = 0.5;
    pub const WOLFGANG_MIGHTINESS_ATTACK_GAIN_GIANT: f64 = 1.0;
    pub const WOLFGANG_MIGHTINESS_ATTACK_GAIN_SMALLCREATURE: f64 = 0.25;

    // --- Wendy & Abigail (16 oracle keys) ---
    pub const WENDY_HEALTH: f64 = 150.0;
    pub const WENDY_HUNGER: f64 = 150.0;
    pub const WENDY_SANITY: f64 = 200.0;
    pub const WENDY_DAMAGE_MULT: f64 = 0.75;
    pub const WENDY_SANITY_MULT: f64 = 0.75;
    pub const ABIGAIL_HEALTH: f64 = 600.0;
    pub const ABIGAIL_HEALTH_LEVEL1: f64 = 150.0;
    pub const ABIGAIL_HEALTH_LEVEL2: f64 = 300.0;
    pub const ABIGAIL_HEALTH_LEVEL3: f64 = 600.0;
    pub const ABIGAIL_DAMAGE_PER_SECOND: f64 = 20.0;
    pub const ABIGAIL_DMG_PERIOD: f64 = 1.5;
    pub const ABIGAIL_SPEED: f64 = 5.0;
    pub const ABIGAIL_BOND_LEVELUP_TIME: f64 = 480.0;
    pub const ABIGAIL_MAX_STAGE: f64 = 3.0;
    pub const ABIGAIL_VEX_DAMAGE_MOD: f64 = 1.1;
    pub const ABIGAIL_VEX_DURATION: f64 = 2.0;

    // --- WX-78 (29 oracle keys: legacy + rework floor/cap + moisture + circuits + gears) ---
    pub const WX78_HEALTH: f64 = 100.0;
    pub const WX78_HUNGER: f64 = 100.0;
    pub const WX78_SANITY: f64 = 100.0;
    pub const WX78_MIN_HEALTH: f64 = 150.0;
    pub const WX78_MIN_HUNGER: f64 = 150.0;
    pub const WX78_MIN_SANITY: f64 = 150.0;
    pub const WX78_MAX_HEALTH: f64 = 400.0;
    pub const WX78_MAX_HUNGER: f64 = 200.0;
    pub const WX78_MAX_SANITY: f64 = 300.0;
    pub const WX78_RAIN_HURT_RATE: f64 = 1.0;
    pub const WX78_MINACCEPTABLEMOISTURE: f64 = 15.0;
    pub const WX78_MIN_MOISTURE_DAMAGE: f64 = -0.6;
    pub const WX78_MAX_MOISTURE_DAMAGE: f64 = -0.5;
    pub const WX78_MOISTURE_DRYING_DAMAGE: f64 = -0.3;
    pub const WX78_PERCENT_MOISTURE_DAMAGE: f64 = -1.2;
    pub const WX78_MOISTURESTEPTRIGGER: f64 = 5.0;
    pub const WX78_MOISTUREUPDATERATE: f64 = 30.0;
    pub const WX78_INITIAL_MAXCHARGELEVEL: f64 = 6.0;
    pub const WX78_MAXELECTRICCHARGE: f64 = 6.0;
    pub const WX78_CHARGE_REGENTIME: f64 = 90.0;
    pub const WX78_MAXHEALTH_BOOST: f64 = 40.0;
    pub const WX78_MAXHEALTH2_MULT: f64 = 2.5;
    pub const WX78_MAXHUNGER1_BOOST: f64 = 40.0;
    pub const WX78_MAXHUNGER_BOOST: f64 = 100.0;
    pub const WX78_MAXHUNGER_SLOWPERCENT: f64 = 0.8;
    pub const WX78_MAXSANITY1_BOOST: f64 = 40.0;
    pub const WX78_MAXSANITY_BOOST: f64 = 100.0;
    pub const WX78_MAXSANITY_DAPPERNESS: f64 = 1.0 / 30.0;
    pub const REPAIR_GEARS_HEALTH: f64 = 75.0;

    // --- Wickerbottom (14 oracle keys) ---
    pub const WICKERBOTTOM_HEALTH: f64 = 125.0;
    pub const WICKERBOTTOM_HUNGER: f64 = 150.0;
    pub const WICKERBOTTOM_SANITY: f64 = 250.0;
    pub const WICKERBOTTOM_STALE_FOOD_HEALTH: f64 = 0.0;
    pub const WICKERBOTTOM_STALE_FOOD_HUNGER: f64 = 0.333;
    pub const WICKERBOTTOM_SPOILED_FOOD_HEALTH: f64 = 0.0;
    pub const WICKERBOTTOM_SPOILED_FOOD_HUNGER: f64 = 0.167;
    pub const STALE_FOOD_HEALTH: f64 = 0.333;
    pub const STALE_FOOD_HUNGER: f64 = 0.667;
    pub const SPOILED_FOOD_HEALTH: f64 = 0.0;
    pub const SPOILED_FOOD_HUNGER: f64 = 0.5;
    pub const BOOK_USES_SMALL: f64 = 3.0;
    pub const BOOK_USES_LARGE: f64 = 5.0;
    pub const SANITY_LARGE: f64 = 33.0;

    // --- Shared environmental/sanity reference keys (7 oracle keys) ---
    pub const TOTAL_DAY_TIME: f64 = 480.0;
    pub const FREEZING_KILL_TIME: f64 = 120.0;
    pub const OVERHEAT_TEMP: f64 = 70.0;
    pub const SANITY_SMALL: f64 = 10.0;
    pub const SANITYAURA_TINY: f64 = 100.0 / (480.0 * 2.0);
    pub const SANITYAURA_SMALL: f64 = 100.0 / (30.0 * 8.0);
    pub const SANITY_NIGHT_DARK: f64 = -50.0 / 60.0;

    // --- Non-scalar prefab mechanic parameters (not in tuning_evaluated.json) ---
    /// Official Wilson beard growth stage day thresholds: Short (4), Long (8), Magnificent (16).
    pub const WILSON_BEARD_STAGE_DAYS: [u16; 3] = [4, 8, 16];
    /// Official Wilson beard bit yields per growth stage: Short (1), Long (3), Magnificent (9).
    pub const WILSON_BEARD_STAGE_BITS: [u16; 3] = [1, 3, 9];
    /// Prefab identifier yielded when Wilson shaves his beard.
    pub const WILSON_BEARD_ITEM_PREFAB: &str = "beardhair";
    /// Prefab identifier of Willow's starting handheld light source.
    pub const WILLOW_LIGHTER_PREFAB: &str = "lighter";
    /// Default emitted light radius when Willow's lighter is lit and has remaining fuel.
    pub const WILLOW_LIGHTER_LIGHT_RADIUS: f32 = 3.0;
    /// Classic maximum gear upgrade count reaching `WX78_MAX_*` stat caps.
    pub const WX78_MAX_GEARS: u16 = 15;
    /// Wickerbottom horticulture book growth acceleration radius.
    pub const WICKERBOTTOM_HORTICULTURE_RADIUS: f32 = 16.0;
    /// Wickerbottom horticulture book maximum affected plants per cast.
    pub const WICKERBOTTOM_HORTICULTURE_MAX_TARGETS: u16 = 10;

    /// Total number of oracle-verified scalar tuning keys exported by `v10_character_tuning_entries()`.
    pub const V10_CHARACTER_ORACLE_KEY_COUNT: usize = 125;

    /// Returns all 125 Stage 6 character oracle tuning constants for automated parity checking
    /// against `.cache/dst_oracle/tuning_evaluated.json` (`evaluated_values`).
    ///
    /// Every single entry maps 1:1 verbatim to an evaluated scalar key in the official DST oracle
    /// (zero fabricated keys or values).
    pub fn v10_character_tuning_entries() -> Vec<(&'static str, f64)> {
        vec![
            // Wilson (8)
            ("WILSON_HEALTH", WILSON_HEALTH),
            ("WILSON_HUNGER", WILSON_HUNGER),
            ("WILSON_SANITY", WILSON_SANITY),
            ("WILSON_HUNGER_RATE", WILSON_HUNGER_RATE),
            ("WILSON_WALK_SPEED", WILSON_WALK_SPEED),
            ("WILSON_RUN_SPEED", WILSON_RUN_SPEED),
            ("WILSON_ATTACK_PERIOD", WILSON_ATTACK_PERIOD),
            ("INSULATION_PER_BEARD_BIT", INSULATION_PER_BEARD_BIT),
            // Willow (13)
            ("WILLOW_HEALTH", WILLOW_HEALTH),
            ("WILLOW_HUNGER", WILLOW_HUNGER),
            ("WILLOW_SANITY", WILLOW_SANITY),
            ("WILLOW_SANITY_MODIFIER", WILLOW_SANITY_MODIFIER),
            ("WILLOW_FIRE_DAMAGE", WILLOW_FIRE_DAMAGE),
            ("WILLOW_OVERHEAT_KILL_TIME", WILLOW_OVERHEAT_KILL_TIME),
            ("WILLOW_FREEZING_KILL_TIME", WILLOW_FREEZING_KILL_TIME),
            ("WILLOW_LIGHTFIRE_SANITY_THRESH", WILLOW_LIGHTFIRE_SANITY_THRESH),
            ("WILLOW_CAMPFIRE_FUEL_MULT", WILLOW_CAMPFIRE_FUEL_MULT),
            ("LIGHTER_FUEL", LIGHTER_FUEL),
            ("LIGHTER_DAMAGE", LIGHTER_DAMAGE),
            ("LIGHTER_RAIN_RATE", LIGHTER_RAIN_RATE),
            ("LIGHTER_ATTACK_IGNITE_PERCENT", LIGHTER_ATTACK_IGNITE_PERCENT),
            // Wolfgang (38)
            ("WOLFGANG_HEALTH", WOLFGANG_HEALTH),
            ("WOLFGANG_HEALTH_MIGHTY", WOLFGANG_HEALTH_MIGHTY),
            ("WOLFGANG_HEALTH_NORMAL", WOLFGANG_HEALTH_NORMAL),
            ("WOLFGANG_HEALTH_WIMPY", WOLFGANG_HEALTH_WIMPY),
            ("WOLFGANG_HUNGER", WOLFGANG_HUNGER),
            ("WOLFGANG_START_HUNGER", WOLFGANG_START_HUNGER),
            ("WOLFGANG_HUNGER_RATE_MULT_MIGHTY", WOLFGANG_HUNGER_RATE_MULT_MIGHTY),
            ("WOLFGANG_HUNGER_RATE_MULT_NORMAL", WOLFGANG_HUNGER_RATE_MULT_NORMAL),
            ("WOLFGANG_HUNGER_RATE_MULT_WIMPY", WOLFGANG_HUNGER_RATE_MULT_WIMPY),
            ("WOLFGANG_SANITY", WOLFGANG_SANITY),
            ("WOLFGANG_SANITY_DRAIN", WOLFGANG_SANITY_DRAIN),
            ("WOLFGANG_SANITY_NIGHT_DRAIN", WOLFGANG_SANITY_NIGHT_DRAIN),
            ("WOLFGANG_SANITY_NIGHT_DRAIN_SMALL", WOLFGANG_SANITY_NIGHT_DRAIN_SMALL),
            ("WOLFGANG_ATTACKMULT_MIGHTY_MAX", WOLFGANG_ATTACKMULT_MIGHTY_MAX),
            ("WOLFGANG_ATTACKMULT_MIGHTY_MIN", WOLFGANG_ATTACKMULT_MIGHTY_MIN),
            ("WOLFGANG_ATTACKMULT_NORMAL", WOLFGANG_ATTACKMULT_NORMAL),
            ("WOLFGANG_ATTACKMULT_WIMPY_MAX", WOLFGANG_ATTACKMULT_WIMPY_MAX),
            ("WOLFGANG_ATTACKMULT_WIMPY_MIN", WOLFGANG_ATTACKMULT_WIMPY_MIN),
            ("WOLFGANG_START_MIGHTY_THRESH", WOLFGANG_START_MIGHTY_THRESH),
            ("WOLFGANG_END_MIGHTY_THRESH", WOLFGANG_END_MIGHTY_THRESH),
            ("WOLFGANG_START_WIMPY_THRESH", WOLFGANG_START_WIMPY_THRESH),
            ("WOLFGANG_END_WIMPY_THRESH", WOLFGANG_END_WIMPY_THRESH),
            ("MIGHTINESS_MAX", MIGHTINESS_MAX),
            ("MIGHTY_THRESHOLD", MIGHTY_THRESHOLD),
            ("WIMPY_THRESHOLD", WIMPY_THRESHOLD),
            ("MIGHTINESS_DRAIN_RATE", MIGHTINESS_DRAIN_RATE),
            ("MIGHTINESS_DRAIN_MULT_SLOW", MIGHTINESS_DRAIN_MULT_SLOW),
            ("MIGHTINESS_DRAIN_MULT_NORMAL", MIGHTINESS_DRAIN_MULT_NORMAL),
            ("MIGHTINESS_DRAIN_MULT_FAST", MIGHTINESS_DRAIN_MULT_FAST),
            ("MIGHTINESS_DRAIN_MULT_FASTEST", MIGHTINESS_DRAIN_MULT_FASTEST),
            ("MIGHTINESS_DRAIN_MULT_STARVING", MIGHTINESS_DRAIN_MULT_STARVING),
            ("WIMPY_HUNGER_RATE_MULT", WIMPY_HUNGER_RATE_MULT),
            ("MIGHTY_WORK_EFFECTIVENESS", MIGHTY_WORK_EFFECTIVENESS),
            ("WIMPY_WORK_EFFECTIVENESS", WIMPY_WORK_EFFECTIVENESS),
            ("WOLFGANG_MIGHTINESS_DRAIN_DELAY", WOLFGANG_MIGHTINESS_DRAIN_DELAY),
            ("WOLFGANG_MIGHTINESS_ATTACK_GAIN_DEFAULT", WOLFGANG_MIGHTINESS_ATTACK_GAIN_DEFAULT),
            ("WOLFGANG_MIGHTINESS_ATTACK_GAIN_GIANT", WOLFGANG_MIGHTINESS_ATTACK_GAIN_GIANT),
            ("WOLFGANG_MIGHTINESS_ATTACK_GAIN_SMALLCREATURE", WOLFGANG_MIGHTINESS_ATTACK_GAIN_SMALLCREATURE),
            // Wendy & Abigail (16)
            ("WENDY_HEALTH", WENDY_HEALTH),
            ("WENDY_HUNGER", WENDY_HUNGER),
            ("WENDY_SANITY", WENDY_SANITY),
            ("WENDY_DAMAGE_MULT", WENDY_DAMAGE_MULT),
            ("WENDY_SANITY_MULT", WENDY_SANITY_MULT),
            ("ABIGAIL_HEALTH", ABIGAIL_HEALTH),
            ("ABIGAIL_HEALTH_LEVEL1", ABIGAIL_HEALTH_LEVEL1),
            ("ABIGAIL_HEALTH_LEVEL2", ABIGAIL_HEALTH_LEVEL2),
            ("ABIGAIL_HEALTH_LEVEL3", ABIGAIL_HEALTH_LEVEL3),
            ("ABIGAIL_DAMAGE_PER_SECOND", ABIGAIL_DAMAGE_PER_SECOND),
            ("ABIGAIL_DMG_PERIOD", ABIGAIL_DMG_PERIOD),
            ("ABIGAIL_SPEED", ABIGAIL_SPEED),
            ("ABIGAIL_BOND_LEVELUP_TIME", ABIGAIL_BOND_LEVELUP_TIME),
            ("ABIGAIL_MAX_STAGE", ABIGAIL_MAX_STAGE),
            ("ABIGAIL_VEX_DAMAGE_MOD", ABIGAIL_VEX_DAMAGE_MOD),
            ("ABIGAIL_VEX_DURATION", ABIGAIL_VEX_DURATION),
            // WX-78 (29)
            ("WX78_HEALTH", WX78_HEALTH),
            ("WX78_HUNGER", WX78_HUNGER),
            ("WX78_SANITY", WX78_SANITY),
            ("WX78_MIN_HEALTH", WX78_MIN_HEALTH),
            ("WX78_MIN_HUNGER", WX78_MIN_HUNGER),
            ("WX78_MIN_SANITY", WX78_MIN_SANITY),
            ("WX78_MAX_HEALTH", WX78_MAX_HEALTH),
            ("WX78_MAX_HUNGER", WX78_MAX_HUNGER),
            ("WX78_MAX_SANITY", WX78_MAX_SANITY),
            ("WX78_RAIN_HURT_RATE", WX78_RAIN_HURT_RATE),
            ("WX78_MINACCEPTABLEMOISTURE", WX78_MINACCEPTABLEMOISTURE),
            ("WX78_MIN_MOISTURE_DAMAGE", WX78_MIN_MOISTURE_DAMAGE),
            ("WX78_MAX_MOISTURE_DAMAGE", WX78_MAX_MOISTURE_DAMAGE),
            ("WX78_MOISTURE_DRYING_DAMAGE", WX78_MOISTURE_DRYING_DAMAGE),
            ("WX78_PERCENT_MOISTURE_DAMAGE", WX78_PERCENT_MOISTURE_DAMAGE),
            ("WX78_MOISTURESTEPTRIGGER", WX78_MOISTURESTEPTRIGGER),
            ("WX78_MOISTUREUPDATERATE", WX78_MOISTUREUPDATERATE),
            ("WX78_INITIAL_MAXCHARGELEVEL", WX78_INITIAL_MAXCHARGELEVEL),
            ("WX78_MAXELECTRICCHARGE", WX78_MAXELECTRICCHARGE),
            ("WX78_CHARGE_REGENTIME", WX78_CHARGE_REGENTIME),
            ("WX78_MAXHEALTH_BOOST", WX78_MAXHEALTH_BOOST),
            ("WX78_MAXHEALTH2_MULT", WX78_MAXHEALTH2_MULT),
            ("WX78_MAXHUNGER1_BOOST", WX78_MAXHUNGER1_BOOST),
            ("WX78_MAXHUNGER_BOOST", WX78_MAXHUNGER_BOOST),
            ("WX78_MAXHUNGER_SLOWPERCENT", WX78_MAXHUNGER_SLOWPERCENT),
            ("WX78_MAXSANITY1_BOOST", WX78_MAXSANITY1_BOOST),
            ("WX78_MAXSANITY_BOOST", WX78_MAXSANITY_BOOST),
            ("WX78_MAXSANITY_DAPPERNESS", WX78_MAXSANITY_DAPPERNESS),
            ("REPAIR_GEARS_HEALTH", REPAIR_GEARS_HEALTH),
            // Wickerbottom (14)
            ("WICKERBOTTOM_HEALTH", WICKERBOTTOM_HEALTH),
            ("WICKERBOTTOM_HUNGER", WICKERBOTTOM_HUNGER),
            ("WICKERBOTTOM_SANITY", WICKERBOTTOM_SANITY),
            ("WICKERBOTTOM_STALE_FOOD_HEALTH", WICKERBOTTOM_STALE_FOOD_HEALTH),
            ("WICKERBOTTOM_STALE_FOOD_HUNGER", WICKERBOTTOM_STALE_FOOD_HUNGER),
            ("WICKERBOTTOM_SPOILED_FOOD_HEALTH", WICKERBOTTOM_SPOILED_FOOD_HEALTH),
            ("WICKERBOTTOM_SPOILED_FOOD_HUNGER", WICKERBOTTOM_SPOILED_FOOD_HUNGER),
            ("STALE_FOOD_HEALTH", STALE_FOOD_HEALTH),
            ("STALE_FOOD_HUNGER", STALE_FOOD_HUNGER),
            ("SPOILED_FOOD_HEALTH", SPOILED_FOOD_HEALTH),
            ("SPOILED_FOOD_HUNGER", SPOILED_FOOD_HUNGER),
            ("BOOK_USES_SMALL", BOOK_USES_SMALL),
            ("BOOK_USES_LARGE", BOOK_USES_LARGE),
            ("SANITY_LARGE", SANITY_LARGE),
            // Shared references (7)
            ("TOTAL_DAY_TIME", TOTAL_DAY_TIME),
            ("FREEZING_KILL_TIME", FREEZING_KILL_TIME),
            ("OVERHEAT_TEMP", OVERHEAT_TEMP),
            ("SANITY_SMALL", SANITY_SMALL),
            ("SANITYAURA_TINY", SANITYAURA_TINY),
            ("SANITYAURA_SMALL", SANITYAURA_SMALL),
            ("SANITY_NIGHT_DARK", SANITY_NIGHT_DARK),
        ]
    }
}

pub use tuning::v10_character_tuning_entries;

macro_rules! numeric_enum {
    ($name:ident { $($variant:ident = $code:expr),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[repr(u8)]
        pub enum $name {
            $($variant = $code),+
        }

        impl $name {
            pub const fn as_u8(self) -> u8 {
                self as u8
            }

            pub const fn from_u8(value: u8) -> Option<Self> {
                match value {
                    $($code => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }

        impl Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: Serializer,
            {
                serializer.serialize_u8(*self as u8)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                struct EnumVisitor;
                impl<'de> Visitor<'de> for EnumVisitor {
                    type Value = $name;

                    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                        formatter.write_str(concat!("a numeric ", stringify!($name), " code"))
                    }

                    fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E>
                    where
                        E: DeError,
                    {
                        match value {
                            $($code => Ok($name::$variant),)+
                            _ => Err(E::custom(concat!("invalid ", stringify!($name), " code"))),
                        }
                    }

                    fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E>
                    where
                        E: DeError,
                    {
                        if value < 0 {
                            return Err(E::custom(concat!("invalid ", stringify!($name), " code")));
                        }
                        self.visit_u64(value as u64)
                    }
                }
                deserializer.deserialize_u8(EnumVisitor)
            }
        }
    };
}

numeric_enum!(CharacterKind {
    Wilson = 0,
    Willow = 1,
    Wolfgang = 2,
    Wendy = 3,
    Wx78 = 4,
    Wickerbottom = 5,
});

/// Backward-compatible alias matching Stage 6 spec terminology.
pub type CharacterId = CharacterKind;

impl Default for CharacterKind {
    fn default() -> Self {
        Self::Wilson
    }
}

impl CharacterKind {
    pub const ALL: [CharacterKind; 6] = [
        Self::Wilson,
        Self::Willow,
        Self::Wolfgang,
        Self::Wendy,
        Self::Wx78,
        Self::Wickerbottom,
    ];

    pub const fn prefab_name(self) -> &'static str {
        match self {
            Self::Wilson => "wilson",
            Self::Willow => "willow",
            Self::Wolfgang => "wolfgang",
            Self::Wendy => "wendy",
            Self::Wx78 => "wx78",
            Self::Wickerbottom => "wickerbottom",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Wilson => "Wilson",
            Self::Willow => "Willow",
            Self::Wolfgang => "Wolfgang",
            Self::Wendy => "Wendy",
            Self::Wx78 => "WX-78",
            Self::Wickerbottom => "Wickerbottom",
        }
    }

    pub fn from_prefab_name(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("wilson") {
            Some(Self::Wilson)
        } else if name.eq_ignore_ascii_case("willow") {
            Some(Self::Willow)
        } else if name.eq_ignore_ascii_case("wolfgang") {
            Some(Self::Wolfgang)
        } else if name.eq_ignore_ascii_case("wendy") {
            Some(Self::Wendy)
        } else if name.eq_ignore_ascii_case("wx78") || name.eq_ignore_ascii_case("wx-78") {
            Some(Self::Wx78)
        } else if name.eq_ignore_ascii_case("wickerbottom") {
            Some(Self::Wickerbottom)
        } else {
            None
        }
    }

    pub const fn profile(self) -> CharacterProfile {
        CharacterProfile::for_kind(self)
    }

    pub const fn starting_items(self) -> &'static [&'static str] {
        match self {
            Self::Wilson => &[],
            Self::Willow => &[tuning::WILLOW_LIGHTER_PREFAB],
            Self::Wolfgang => &[],
            Self::Wendy => &["abigail_flower"],
            Self::Wx78 => &[],
            Self::Wickerbottom => &["book_horticulture"],
        }
    }
}

numeric_enum!(TechTier {
    None = 0,
    ScienceOne = 1,
    ScienceTwo = 2,
    MagicOne = 3,
});

impl Default for TechTier {
    fn default() -> Self {
        Self::None
    }
}

numeric_enum!(BeardStage {
    Clean = 0,
    Short = 1,
    Long = 2,
    Magnificent = 3,
});

impl Default for BeardStage {
    fn default() -> Self {
        Self::Clean
    }
}

impl BeardStage {
    pub const fn from_days(days: u16) -> Self {
        if days >= tuning::WILSON_BEARD_STAGE_DAYS[2] {
            Self::Magnificent
        } else if days >= tuning::WILSON_BEARD_STAGE_DAYS[1] {
            Self::Long
        } else if days >= tuning::WILSON_BEARD_STAGE_DAYS[0] {
            Self::Short
        } else {
            Self::Clean
        }
    }

    pub const fn bits(self) -> u16 {
        match self {
            Self::Clean => 0,
            Self::Short => tuning::WILSON_BEARD_STAGE_BITS[0],
            Self::Long => tuning::WILSON_BEARD_STAGE_BITS[1],
            Self::Magnificent => tuning::WILSON_BEARD_STAGE_BITS[2],
        }
    }

    pub const fn insulation(self) -> f32 {
        self.bits() as f32 * tuning::INSULATION_PER_BEARD_BIT as f32
    }
}

numeric_enum!(MightinessForm {
    Wimpy = 0,
    Normal = 1,
    Mighty = 2,
});

impl Default for MightinessForm {
    fn default() -> Self {
        Self::Normal
    }
}

numeric_enum!(AbigailStance {
    Defensive = 0,
    Aggressive = 1,
});

impl Default for AbigailStance {
    fn default() -> Self {
        Self::Defensive
    }
}

numeric_enum!(Wx78CircuitKind {
    MaxHealth = 0,
    MaxHealth2 = 1,
    MaxHunger1 = 2,
    MaxHunger = 3,
    MaxSanity1 = 4,
    MaxSanity = 5,
});

impl Wx78CircuitKind {
    pub const fn slot_cost(self) -> u8 {
        match self {
            Self::MaxHealth | Self::MaxHunger1 | Self::MaxSanity1 => 1,
            Self::MaxHealth2 | Self::MaxHunger | Self::MaxSanity => 2,
        }
    }

    pub const fn max_health_bonus(self) -> f32 {
        match self {
            Self::MaxHealth => tuning::WX78_MAXHEALTH_BOOST as f32,
            Self::MaxHealth2 => {
                (tuning::WX78_MAXHEALTH_BOOST * tuning::WX78_MAXHEALTH2_MULT) as f32
            }
            _ => 0.0,
        }
    }

    pub const fn max_hunger_bonus(self) -> f32 {
        match self {
            Self::MaxHunger1 => tuning::WX78_MAXHUNGER1_BOOST as f32,
            Self::MaxHunger => tuning::WX78_MAXHUNGER_BOOST as f32,
            _ => 0.0,
        }
    }

    pub const fn max_sanity_bonus(self) -> f32 {
        match self {
            Self::MaxSanity1 => tuning::WX78_MAXSANITY1_BOOST as f32,
            Self::MaxSanity => tuning::WX78_MAXSANITY_BOOST as f32,
            _ => 0.0,
        }
    }

    pub const fn hunger_drain_mult(self) -> f32 {
        match self {
            Self::MaxHunger => tuning::WX78_MAXHUNGER_SLOWPERCENT as f32,
            _ => 1.0,
        }
    }

    pub const fn sanity_dapperness_per_sec(self) -> f32 {
        match self {
            Self::MaxSanity => tuning::WX78_MAXSANITY_DAPPERNESS as f32,
            _ => 0.0,
        }
    }

    pub const fn prefab_name(self) -> &'static str {
        match self {
            Self::MaxHealth => "wx78module_maxhealth",
            Self::MaxHealth2 => "wx78module_maxhealth2",
            Self::MaxHunger1 => "wx78module_maxhunger1",
            Self::MaxHunger => "wx78module_maxhunger",
            Self::MaxSanity1 => "wx78module_maxsanity1",
            Self::MaxSanity => "wx78module_maxsanity",
        }
    }
}

numeric_enum!(FoodFreshness {
    Fresh = 0,
    Stale = 1,
    Spoiled = 2,
});

impl Default for FoodFreshness {
    fn default() -> Self {
        Self::Fresh
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CharacterError {
    #[error("character {kind:?} does not support action `{action}`")]
    UnsupportedCharacterAction {
        kind: CharacterKind,
        action: &'static str,
    },
    #[error("Wickerbottom suffers from insomnia and cannot sleep")]
    InsomniaCannotSleep,
    #[error("no beard growth to shave")]
    NothingToShave,
    #[error("WX-78 circuit slot budget exceeded: used {used} + needed {needed} > capacity {capacity}")]
    CircuitSlotBudgetExceeded {
        used: u8,
        needed: u8,
        capacity: u8,
    },
    #[error("Wickerbottom book has no remaining uses")]
    BookOutOfUses,
}

/// Static base attribute profile for a playable DST character.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CharacterProfile {
    pub kind: CharacterKind,
    pub max_health: f32,
    pub max_hunger: f32,
    pub max_sanity: f32,
    pub damage_mult: f32,
    pub hunger_drain_mult: f32,
    pub sanity_drain_mult: f32,
    pub fire_damage_scale: f32,
    pub science_bonus_tier: TechTier,
    pub walk_speed: f32,
    pub run_speed: f32,
    pub attack_period: f32,
    pub overheat_kill_time: f32,
    pub freezing_kill_time: f32,
    pub campfire_fuel_mult: f32,
    pub can_sleep: bool,
    pub stale_food_health_mult: f32,
    pub stale_food_hunger_mult: f32,
    pub spoiled_food_health_mult: f32,
    pub spoiled_food_hunger_mult: f32,
}

impl CharacterProfile {
    pub const fn for_kind(kind: CharacterKind) -> Self {
        match kind {
            CharacterKind::Wilson => Self {
                kind,
                max_health: tuning::WILSON_HEALTH as f32,
                max_hunger: tuning::WILSON_HUNGER as f32,
                max_sanity: tuning::WILSON_SANITY as f32,
                damage_mult: 1.0,
                hunger_drain_mult: 1.0,
                sanity_drain_mult: 1.0,
                fire_damage_scale: 1.0,
                science_bonus_tier: TechTier::None,
                walk_speed: tuning::WILSON_WALK_SPEED as f32,
                run_speed: tuning::WILSON_RUN_SPEED as f32,
                attack_period: tuning::WILSON_ATTACK_PERIOD as f32,
                overheat_kill_time: tuning::FREEZING_KILL_TIME as f32,
                freezing_kill_time: tuning::FREEZING_KILL_TIME as f32,
                campfire_fuel_mult: 1.0,
                can_sleep: true,
                stale_food_health_mult: tuning::STALE_FOOD_HEALTH as f32,
                stale_food_hunger_mult: tuning::STALE_FOOD_HUNGER as f32,
                spoiled_food_health_mult: tuning::SPOILED_FOOD_HEALTH as f32,
                spoiled_food_hunger_mult: tuning::SPOILED_FOOD_HUNGER as f32,
            },
            CharacterKind::Willow => Self {
                kind,
                max_health: tuning::WILLOW_HEALTH as f32,
                max_hunger: tuning::WILLOW_HUNGER as f32,
                max_sanity: tuning::WILLOW_SANITY as f32,
                damage_mult: 1.0,
                hunger_drain_mult: 1.0,
                sanity_drain_mult: tuning::WILLOW_SANITY_MODIFIER as f32,
                fire_damage_scale: tuning::WILLOW_FIRE_DAMAGE as f32,
                science_bonus_tier: TechTier::None,
                walk_speed: tuning::WILSON_WALK_SPEED as f32,
                run_speed: tuning::WILSON_RUN_SPEED as f32,
                attack_period: tuning::WILSON_ATTACK_PERIOD as f32,
                overheat_kill_time: tuning::WILLOW_OVERHEAT_KILL_TIME as f32,
                freezing_kill_time: tuning::WILLOW_FREEZING_KILL_TIME as f32,
                campfire_fuel_mult: tuning::WILLOW_CAMPFIRE_FUEL_MULT as f32,
                can_sleep: true,
                stale_food_health_mult: tuning::STALE_FOOD_HEALTH as f32,
                stale_food_hunger_mult: tuning::STALE_FOOD_HUNGER as f32,
                spoiled_food_health_mult: tuning::SPOILED_FOOD_HEALTH as f32,
                spoiled_food_hunger_mult: tuning::SPOILED_FOOD_HUNGER as f32,
            },
            CharacterKind::Wolfgang => Self {
                kind,
                max_health: tuning::WOLFGANG_HEALTH as f32,
                max_hunger: tuning::WOLFGANG_HUNGER as f32,
                max_sanity: tuning::WOLFGANG_SANITY as f32,
                damage_mult: tuning::WOLFGANG_ATTACKMULT_NORMAL as f32,
                hunger_drain_mult: tuning::WOLFGANG_HUNGER_RATE_MULT_NORMAL as f32,
                sanity_drain_mult: tuning::WOLFGANG_SANITY_DRAIN as f32,
                fire_damage_scale: 1.0,
                science_bonus_tier: TechTier::None,
                walk_speed: tuning::WILSON_WALK_SPEED as f32,
                run_speed: tuning::WILSON_RUN_SPEED as f32,
                attack_period: tuning::WILSON_ATTACK_PERIOD as f32,
                overheat_kill_time: tuning::FREEZING_KILL_TIME as f32,
                freezing_kill_time: tuning::FREEZING_KILL_TIME as f32,
                campfire_fuel_mult: 1.0,
                can_sleep: true,
                stale_food_health_mult: tuning::STALE_FOOD_HEALTH as f32,
                stale_food_hunger_mult: tuning::STALE_FOOD_HUNGER as f32,
                spoiled_food_health_mult: tuning::SPOILED_FOOD_HEALTH as f32,
                spoiled_food_hunger_mult: tuning::SPOILED_FOOD_HUNGER as f32,
            },
            CharacterKind::Wendy => Self {
                kind,
                max_health: tuning::WENDY_HEALTH as f32,
                max_hunger: tuning::WENDY_HUNGER as f32,
                max_sanity: tuning::WENDY_SANITY as f32,
                damage_mult: tuning::WENDY_DAMAGE_MULT as f32,
                hunger_drain_mult: 1.0,
                sanity_drain_mult: tuning::WENDY_SANITY_MULT as f32,
                fire_damage_scale: 1.0,
                science_bonus_tier: TechTier::None,
                walk_speed: tuning::WILSON_WALK_SPEED as f32,
                run_speed: tuning::WILSON_RUN_SPEED as f32,
                attack_period: tuning::WILSON_ATTACK_PERIOD as f32,
                overheat_kill_time: tuning::FREEZING_KILL_TIME as f32,
                freezing_kill_time: tuning::FREEZING_KILL_TIME as f32,
                campfire_fuel_mult: 1.0,
                can_sleep: true,
                stale_food_health_mult: tuning::STALE_FOOD_HEALTH as f32,
                stale_food_hunger_mult: tuning::STALE_FOOD_HUNGER as f32,
                spoiled_food_health_mult: tuning::SPOILED_FOOD_HEALTH as f32,
                spoiled_food_hunger_mult: tuning::SPOILED_FOOD_HUNGER as f32,
            },
            CharacterKind::Wx78 => Self {
                kind,
                max_health: tuning::WX78_MIN_HEALTH as f32,
                max_hunger: tuning::WX78_MIN_HUNGER as f32,
                max_sanity: tuning::WX78_MIN_SANITY as f32,
                damage_mult: 1.0,
                hunger_drain_mult: 1.0,
                sanity_drain_mult: 1.0,
                fire_damage_scale: 1.0,
                science_bonus_tier: TechTier::None,
                walk_speed: tuning::WILSON_WALK_SPEED as f32,
                run_speed: tuning::WILSON_RUN_SPEED as f32,
                attack_period: tuning::WILSON_ATTACK_PERIOD as f32,
                overheat_kill_time: tuning::FREEZING_KILL_TIME as f32,
                freezing_kill_time: tuning::FREEZING_KILL_TIME as f32,
                campfire_fuel_mult: 1.0,
                can_sleep: true,
                // WX-78 ignores stale and spoiled food penalties.
                stale_food_health_mult: 1.0,
                stale_food_hunger_mult: 1.0,
                spoiled_food_health_mult: 1.0,
                spoiled_food_hunger_mult: 1.0,
            },
            CharacterKind::Wickerbottom => Self {
                kind,
                max_health: tuning::WICKERBOTTOM_HEALTH as f32,
                max_hunger: tuning::WICKERBOTTOM_HUNGER as f32,
                max_sanity: tuning::WICKERBOTTOM_SANITY as f32,
                damage_mult: 1.0,
                hunger_drain_mult: 1.0,
                sanity_drain_mult: 1.0,
                fire_damage_scale: 1.0,
                science_bonus_tier: TechTier::ScienceOne,
                walk_speed: tuning::WILSON_WALK_SPEED as f32,
                run_speed: tuning::WILSON_RUN_SPEED as f32,
                attack_period: tuning::WILSON_ATTACK_PERIOD as f32,
                overheat_kill_time: tuning::FREEZING_KILL_TIME as f32,
                freezing_kill_time: tuning::FREEZING_KILL_TIME as f32,
                campfire_fuel_mult: 1.0,
                can_sleep: false,
                stale_food_health_mult: tuning::WICKERBOTTOM_STALE_FOOD_HEALTH as f32,
                stale_food_hunger_mult: tuning::WICKERBOTTOM_STALE_FOOD_HUNGER as f32,
                spoiled_food_health_mult: tuning::WICKERBOTTOM_SPOILED_FOOD_HEALTH as f32,
                spoiled_food_hunger_mult: tuning::WICKERBOTTOM_SPOILED_FOOD_HUNGER as f32,
            },
        }
    }

    pub const fn prefab_name(&self) -> &'static str {
        self.kind.prefab_name()
    }
}

/// Wilson beard growth tracker (days 4 / 8 / 16 -> 1 / 3 / 9 beard bits).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct WilsonBeardState {
    pub beard_age_seconds: f32,
}

impl WilsonBeardState {
    pub fn beard_days(&self) -> u16 {
        let day_len = tuning::TOTAL_DAY_TIME as f32;
        if !self.beard_age_seconds.is_finite() || self.beard_age_seconds <= 0.0 {
            return 0;
        }
        (self.beard_age_seconds / day_len).floor().min(u16::MAX as f32) as u16
    }

    pub fn stage(&self) -> BeardStage {
        BeardStage::from_days(self.beard_days())
    }

    pub fn beard_bits(&self) -> u16 {
        self.stage().bits()
    }

    pub fn insulation_bonus(&self) -> f32 {
        self.stage().insulation()
    }

    pub fn advance_seconds(&mut self, dt: f32) -> bool {
        if !dt.is_finite() || dt <= 0.0 {
            return false;
        }
        let prev = self.stage();
        self.beard_age_seconds += dt;
        self.stage() != prev
    }

    pub fn advance_days(&mut self, days: u16) -> bool {
        self.advance_seconds(days as f32 * tuning::TOTAL_DAY_TIME as f32)
    }

    pub fn shave(&mut self) -> Result<ShaveOutcome, CharacterError> {
        let bits = self.beard_bits();
        if bits == 0 {
            return Err(CharacterError::NothingToShave);
        }
        self.beard_age_seconds = 0.0;
        Ok(ShaveOutcome {
            item_prefab: tuning::WILSON_BEARD_ITEM_PREFAB,
            beardhair_yield: bits,
            sanity_gain: tuning::SANITY_SMALL as f32,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ShaveOutcome {
    pub item_prefab: &'static str,
    pub beardhair_yield: u16,
    pub sanity_gain: f32,
}

/// Willow's signature starting handheld lighter state.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WillowLighterState {
    pub fuel_sec: f32,
    pub lit: bool,
}

impl Default for WillowLighterState {
    fn default() -> Self {
        Self {
            fuel_sec: tuning::LIGHTER_FUEL as f32,
            lit: false,
        }
    }
}

impl WillowLighterState {
    pub const fn melee_damage(&self) -> f32 {
        tuning::LIGHTER_DAMAGE as f32
    }

    pub const fn ignite_chance(&self) -> f32 {
        tuning::LIGHTER_ATTACK_IGNITE_PERCENT as f32
    }

    pub fn light_radius(&self) -> f32 {
        if self.lit && self.fuel_sec > 0.0 {
            tuning::WILLOW_LIGHTER_LIGHT_RADIUS
        } else {
            0.0
        }
    }

    pub fn set_lit(&mut self, lit: bool) -> bool {
        if lit && self.fuel_sec > 0.0 {
            self.lit = true;
        } else {
            self.lit = false;
        }
        self.lit
    }

    pub fn refuel(&mut self, delta_sec: f32) -> f32 {
        if delta_sec.is_finite() && delta_sec > 0.0 {
            self.fuel_sec = (self.fuel_sec + delta_sec).min(tuning::LIGHTER_FUEL as f32);
        }
        self.fuel_sec
    }

    pub fn tick(&mut self, dt: f32, rain_intensity: f32) {
        if !self.lit || !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let rain = if rain_intensity.is_finite() {
            rain_intensity.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let rate = 1.0 + rain * tuning::LIGHTER_RAIN_RATE as f32;
        self.fuel_sec = (self.fuel_sec - dt * rate).max(0.0);
        if self.fuel_sec <= 0.0 {
            self.lit = false;
        }
    }
}

/// Wolfgang deterministic Mightiness state machine (`Wimpy` / `Normal` / `Mighty`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WolfgangMightinessState {
    /// Canonical rework mightiness meter in `[0.0, MIGHTINESS_MAX (100.0)]`.
    pub mightiness: f32,
    pub form: MightinessForm,
    pub drain_delay_remaining: f32,
}

impl Default for WolfgangMightinessState {
    fn default() -> Self {
        Self {
            mightiness: 50.0,
            form: MightinessForm::Normal,
            drain_delay_remaining: 0.0,
        }
    }
}

impl WolfgangMightinessState {
    pub fn recompute_form_from_mightiness(&mut self) -> bool {
        let prev = self.form;
        let clamped = if self.mightiness.is_finite() {
            self.mightiness.clamp(0.0, tuning::MIGHTINESS_MAX as f32)
        } else {
            50.0
        };
        self.mightiness = clamped;
        self.form = if clamped >= tuning::MIGHTY_THRESHOLD as f32 {
            MightinessForm::Mighty
        } else if clamped <= tuning::WIMPY_THRESHOLD as f32 {
            MightinessForm::Wimpy
        } else {
            MightinessForm::Normal
        };
        self.form != prev
    }

    pub fn add_mightiness(&mut self, delta: f32) -> bool {
        if !delta.is_finite() {
            return false;
        }
        self.mightiness = (self.mightiness + delta).clamp(0.0, tuning::MIGHTINESS_MAX as f32);
        if delta > 0.0 {
            self.drain_delay_remaining = tuning::WOLFGANG_MIGHTINESS_DRAIN_DELAY as f32;
        }
        self.recompute_form_from_mightiness()
    }

    /// Classic DST hunger-threshold hysteresis transition (`225/220` Mighty, `100/105` Wimpy)
    /// synchronized onto the canonical `mightiness` meter for Stage 6 spec parity.
    pub fn sync_from_classic_hunger(&mut self, hunger_reserve: f32) -> bool {
        if !hunger_reserve.is_finite() {
            return false;
        }
        let prev = self.form;
        let h = hunger_reserve.clamp(0.0, 300.0);
        self.form = match self.form {
            MightinessForm::Mighty => {
                if h <= tuning::WOLFGANG_START_WIMPY_THRESH as f32 {
                    MightinessForm::Wimpy
                } else if h < tuning::WOLFGANG_END_MIGHTY_THRESH as f32 {
                    MightinessForm::Normal
                } else {
                    MightinessForm::Mighty
                }
            }
            MightinessForm::Wimpy => {
                if h >= tuning::WOLFGANG_START_MIGHTY_THRESH as f32 {
                    MightinessForm::Mighty
                } else if h > tuning::WOLFGANG_END_WIMPY_THRESH as f32 {
                    MightinessForm::Normal
                } else {
                    MightinessForm::Wimpy
                }
            }
            MightinessForm::Normal => {
                if h >= tuning::WOLFGANG_START_MIGHTY_THRESH as f32 {
                    MightinessForm::Mighty
                } else if h <= tuning::WOLFGANG_START_WIMPY_THRESH as f32 {
                    MightinessForm::Wimpy
                } else {
                    MightinessForm::Normal
                }
            }
        };
        // Map hunger band deterministically into the corresponding mightiness band.
        self.mightiness = match self.form {
            MightinessForm::Mighty => {
                let end_m = tuning::WOLFGANG_END_MIGHTY_THRESH as f32;
                let t = ((h - end_m) / (300.0 - end_m)).clamp(0.0, 1.0);
                tuning::MIGHTY_THRESHOLD as f32
                    + t * (tuning::MIGHTINESS_MAX - tuning::MIGHTY_THRESHOLD) as f32
            }
            MightinessForm::Wimpy => {
                let end_w = tuning::WOLFGANG_END_WIMPY_THRESH as f32;
                let t = (h / end_w).clamp(0.0, 1.0);
                t * tuning::WIMPY_THRESHOLD as f32
            }
            MightinessForm::Normal => {
                let low = tuning::WOLFGANG_START_WIMPY_THRESH as f32;
                let high = tuning::WOLFGANG_START_MIGHTY_THRESH as f32;
                let t = ((h - low) / (high - low)).clamp(0.0, 1.0);
                let span = (tuning::MIGHTY_THRESHOLD - tuning::WIMPY_THRESHOLD) as f32;
                (tuning::WIMPY_THRESHOLD as f32 + 0.5) + t * (span - 1.0)
            }
        };
        self.form != prev
    }

    pub fn tick(&mut self, dt: f32, is_starving: bool) -> bool {
        if !dt.is_finite() || dt <= 0.0 {
            return false;
        }
        let mut active_dt = dt;
        if self.drain_delay_remaining > 0.0 {
            if active_dt <= self.drain_delay_remaining {
                self.drain_delay_remaining -= active_dt;
                return false;
            }
            active_dt -= self.drain_delay_remaining;
            self.drain_delay_remaining = 0.0;
        }
        let drain_mult = if is_starving {
            tuning::MIGHTINESS_DRAIN_MULT_STARVING as f32
        } else {
            match self.form {
                MightinessForm::Mighty => tuning::MIGHTINESS_DRAIN_MULT_FAST as f32,
                MightinessForm::Normal => tuning::MIGHTINESS_DRAIN_MULT_NORMAL as f32,
                MightinessForm::Wimpy => tuning::MIGHTINESS_DRAIN_MULT_SLOW as f32,
            }
        };
        let drain = tuning::MIGHTINESS_DRAIN_RATE as f32 * drain_mult * active_dt;
        self.mightiness = (self.mightiness - drain).max(0.0);
        self.recompute_form_from_mightiness()
    }

    pub fn damage_mult(&self) -> f32 {
        match self.form {
            MightinessForm::Wimpy => {
                let t = (self.mightiness / tuning::WIMPY_THRESHOLD as f32).clamp(0.0, 1.0);
                let min_v = tuning::WOLFGANG_ATTACKMULT_WIMPY_MIN as f32;
                let max_v = tuning::WOLFGANG_ATTACKMULT_WIMPY_MAX as f32;
                min_v + (max_v - min_v) * t
            }
            MightinessForm::Normal => tuning::WOLFGANG_ATTACKMULT_NORMAL as f32,
            MightinessForm::Mighty => {
                let min_m = tuning::MIGHTY_THRESHOLD as f32;
                let span = (tuning::MIGHTINESS_MAX - tuning::MIGHTY_THRESHOLD) as f32;
                let t = ((self.mightiness - min_m) / span).clamp(0.0, 1.0);
                let min_v = tuning::WOLFGANG_ATTACKMULT_MIGHTY_MIN as f32;
                let max_v = tuning::WOLFGANG_ATTACKMULT_MIGHTY_MAX as f32;
                min_v + (max_v - min_v) * t
            }
        }
    }

    pub const fn hunger_drain_mult(&self) -> f32 {
        match self.form {
            MightinessForm::Wimpy => tuning::WOLFGANG_HUNGER_RATE_MULT_WIMPY as f32,
            MightinessForm::Normal => tuning::WOLFGANG_HUNGER_RATE_MULT_NORMAL as f32,
            MightinessForm::Mighty => tuning::WOLFGANG_HUNGER_RATE_MULT_MIGHTY as f32,
        }
    }

    pub const fn rework_wimpy_hunger_drain_mult(&self) -> f32 {
        match self.form {
            MightinessForm::Wimpy => tuning::WIMPY_HUNGER_RATE_MULT as f32,
            MightinessForm::Normal => tuning::WOLFGANG_HUNGER_RATE_MULT_NORMAL as f32,
            MightinessForm::Mighty => tuning::WOLFGANG_HUNGER_RATE_MULT_MIGHTY as f32,
        }
    }

    pub const fn max_health(&self) -> f32 {
        match self.form {
            MightinessForm::Wimpy => tuning::WOLFGANG_HEALTH_WIMPY as f32,
            MightinessForm::Normal => tuning::WOLFGANG_HEALTH_NORMAL as f32,
            MightinessForm::Mighty => tuning::WOLFGANG_HEALTH_MIGHTY as f32,
        }
    }

    pub const fn work_effectiveness(&self) -> f32 {
        match self.form {
            MightinessForm::Wimpy => tuning::WIMPY_WORK_EFFECTIVENESS as f32,
            MightinessForm::Normal => 1.0,
            MightinessForm::Mighty => tuning::MIGHTY_WORK_EFFECTIVENESS as f32,
        }
    }
}

/// Wendy's deterministic spectral companion Abigail hook.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AbigailState {
    pub summoned: bool,
    pub stance: AbigailStance,
    pub bond_level: u8,
    pub bond_age_seconds: f32,
    pub health: f32,
    pub attack_pulse_cooldown: f32,
    pub vex_remaining_sec: f32,
}

impl Default for AbigailState {
    fn default() -> Self {
        Self {
            summoned: false,
            stance: AbigailStance::Defensive,
            bond_level: 1,
            bond_age_seconds: 0.0,
            health: tuning::ABIGAIL_HEALTH_LEVEL1 as f32,
            attack_pulse_cooldown: 0.0,
            vex_remaining_sec: 0.0,
        }
    }
}

impl AbigailState {
    pub const fn max_health_for_level(level: u8) -> f32 {
        match level {
            0 | 1 => tuning::ABIGAIL_HEALTH_LEVEL1 as f32,
            2 => tuning::ABIGAIL_HEALTH_LEVEL2 as f32,
            _ => tuning::ABIGAIL_HEALTH_LEVEL3 as f32,
        }
    }

    pub const fn max_health(&self) -> f32 {
        Self::max_health_for_level(self.bond_level)
    }

    pub const fn speed(&self) -> f32 {
        tuning::ABIGAIL_SPEED as f32
    }

    pub const fn pulse_damage(&self) -> f32 {
        (tuning::ABIGAIL_DAMAGE_PER_SECOND * tuning::ABIGAIL_DMG_PERIOD) as f32
    }

    pub fn summon(&mut self) {
        if self.summoned {
            return;
        }
        self.bond_level = self.bond_level.clamp(1, tuning::ABIGAIL_MAX_STAGE as u8);
        self.summoned = true;
        if !self.health.is_finite() || self.health <= 0.0 {
            self.health = self.max_health();
        } else {
            self.health = self.health.min(self.max_health());
        }
        if !self.attack_pulse_cooldown.is_finite() || self.attack_pulse_cooldown < 0.0 {
            self.attack_pulse_cooldown = 0.0;
        }
    }

    pub fn dismiss(&mut self) {
        self.summoned = false;
        self.vex_remaining_sec = 0.0;
    }

    pub fn apply_damage(&mut self, damage: f32) -> bool {
        if !self.summoned || !damage.is_finite() || damage <= 0.0 {
            return self.summoned;
        }
        self.health = (self.health - damage).max(0.0);
        if self.health <= 0.0 {
            self.summoned = false;
            self.bond_level = 1;
            self.bond_age_seconds = 0.0;
            self.vex_remaining_sec = 0.0;
        }
        self.summoned
    }

    /// Advances Abigail's bond progression, vex timer, and AoE attack pulse.
    /// Returns `(pulse_fired, pulse_damage)`.
    pub fn tick(&mut self, dt: f32, hostile_in_range: bool) -> (bool, f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return (false, 0.0);
        }
        if self.vex_remaining_sec > 0.0 {
            self.vex_remaining_sec = (self.vex_remaining_sec - dt).max(0.0);
        }
        if self.attack_pulse_cooldown > 0.0 {
            self.attack_pulse_cooldown = (self.attack_pulse_cooldown - dt).max(0.0);
        }
        if !self.summoned {
            return (false, 0.0);
        }

        // Advance bond level deterministically every ABIGAIL_BOND_LEVELUP_TIME (480s).
        let max_stage = tuning::ABIGAIL_MAX_STAGE as u8;
        if self.bond_level < max_stage {
            self.bond_age_seconds += dt;
            let levelup_time = tuning::ABIGAIL_BOND_LEVELUP_TIME as f32;
            let stages_gained = (self.bond_age_seconds / levelup_time)
                .floor()
                .clamp(0.0, max_stage.saturating_sub(1) as f32)
                as u8;
            let computed_level = 1u8.saturating_add(stages_gained).min(max_stage);
            if computed_level > self.bond_level {
                let prev_max = self.max_health();
                self.bond_level = computed_level;
                let new_max = self.max_health();
                self.health = (self.health + (new_max - prev_max)).min(new_max);
            }
        }

        if hostile_in_range && self.attack_pulse_cooldown <= 0.0 {
            self.attack_pulse_cooldown = tuning::ABIGAIL_DMG_PERIOD as f32;
            self.vex_remaining_sec = tuning::ABIGAIL_VEX_DURATION as f32;
            (true, self.pulse_damage())
        } else {
            (false, 0.0)
        }
    }
}

/// WX-78 deterministic moisture damage, gear upgrade, and `wx78_circuits` state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Wx78State {
    pub gears_eaten: u16,
    pub wetness: f32,
    pub rain_hurt_accumulator: f32,
    pub charge_level: u8,
    pub max_charge_level: u8,
    pub charge_regen_accumulator: f32,
    pub moisture_charge_accumulator: f32,
    pub wx78_circuits: Vec<Wx78CircuitKind>,
}

impl Default for Wx78State {
    fn default() -> Self {
        let initial_charge = tuning::WX78_INITIAL_MAXCHARGELEVEL as u8;
        Self {
            gears_eaten: 0,
            wetness: 0.0,
            rain_hurt_accumulator: 0.0,
            charge_level: initial_charge,
            max_charge_level: initial_charge,
            charge_regen_accumulator: 0.0,
            moisture_charge_accumulator: 0.0,
            wx78_circuits: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GearEatOutcome {
    pub health_restored: f32,
    pub gears_eaten: u16,
    pub new_max_health: f32,
    pub new_max_hunger: f32,
    pub new_max_sanity: f32,
}

impl Wx78State {
    pub fn used_circuit_slots(&self) -> u8 {
        self.wx78_circuits
            .iter()
            .fold(0u8, |acc, c| acc.saturating_add(c.slot_cost()))
    }

    pub fn active_circuits(&self) -> Vec<Wx78CircuitKind> {
        let mut active = Vec::with_capacity(self.wx78_circuits.len());
        let mut used = 0u8;
        for &c in &self.wx78_circuits {
            let cost = c.slot_cost();
            if used.saturating_add(cost) <= self.charge_level {
                used += cost;
                active.push(c);
            } else {
                break;
            }
        }
        active
    }

    pub fn install_circuit(&mut self, circuit: Wx78CircuitKind) -> Result<(), CharacterError> {
        let used = self.used_circuit_slots();
        let needed = circuit.slot_cost();
        if used.saturating_add(needed) > self.max_charge_level {
            return Err(CharacterError::CircuitSlotBudgetExceeded {
                used,
                needed,
                capacity: self.max_charge_level,
            });
        }
        self.wx78_circuits.push(circuit);
        Ok(())
    }

    pub fn unplug_last_circuit(&mut self) -> Option<Wx78CircuitKind> {
        self.wx78_circuits.pop()
    }

    fn gear_fraction(&self) -> f32 {
        (self.gears_eaten.min(tuning::WX78_MAX_GEARS) as f32) / (tuning::WX78_MAX_GEARS as f32)
    }

    pub fn effective_max_health(&self) -> f32 {
        let base = tuning::WX78_MIN_HEALTH as f32;
        let gear_cap = tuning::WX78_MAX_HEALTH as f32;
        let gear_scaled = base + (gear_cap - base) * self.gear_fraction();
        let circuit_bonus: f32 = self
            .active_circuits()
            .into_iter()
            .map(Wx78CircuitKind::max_health_bonus)
            .sum();
        gear_scaled + circuit_bonus
    }

    pub fn effective_max_hunger(&self) -> f32 {
        let base = tuning::WX78_MIN_HUNGER as f32;
        let gear_cap = tuning::WX78_MAX_HUNGER as f32;
        let gear_scaled = base + (gear_cap - base) * self.gear_fraction();
        let circuit_bonus: f32 = self
            .active_circuits()
            .into_iter()
            .map(Wx78CircuitKind::max_hunger_bonus)
            .sum();
        gear_scaled + circuit_bonus
    }

    pub fn effective_max_sanity(&self) -> f32 {
        let base = tuning::WX78_MIN_SANITY as f32;
        let gear_cap = tuning::WX78_MAX_SANITY as f32;
        let gear_scaled = base + (gear_cap - base) * self.gear_fraction();
        let circuit_bonus: f32 = self
            .active_circuits()
            .into_iter()
            .map(Wx78CircuitKind::max_sanity_bonus)
            .sum();
        gear_scaled + circuit_bonus
    }

    pub fn effective_hunger_drain_mult(&self) -> f32 {
        self.active_circuits()
            .into_iter()
            .fold(1.0f32, |acc, c| acc * c.hunger_drain_mult())
    }

    pub fn effective_sanity_dapperness_per_sec(&self) -> f32 {
        self.active_circuits()
            .into_iter()
            .map(Wx78CircuitKind::sanity_dapperness_per_sec)
            .sum()
    }

    pub fn eat_gear(&mut self) -> GearEatOutcome {
        self.gears_eaten = self.gears_eaten.saturating_add(1);
        GearEatOutcome {
            health_restored: tuning::REPAIR_GEARS_HEALTH as f32,
            gears_eaten: self.gears_eaten,
            new_max_health: self.effective_max_health(),
            new_max_hunger: self.effective_max_hunger(),
            new_max_sanity: self.effective_max_sanity(),
        }
    }

    /// Computes exact per-tick electrical moisture damage (negative HP delta) for current wetness.
    pub fn moisture_damage_per_tick(&self, is_raining: bool) -> f32 {
        let min_wet = tuning::WX78_MINACCEPTABLEMOISTURE as f32;
        if !is_raining && self.wetness <= min_wet {
            return 0.0;
        }
        if !is_raining && self.wetness > min_wet {
            return tuning::WX78_MOISTURE_DRYING_DAMAGE as f32;
        }
        let t = ((self.wetness - min_wet) / (100.0 - min_wet)).clamp(0.0, 1.0);
        let low_dmg = tuning::WX78_MAX_MOISTURE_DAMAGE as f32; // -0.5
        let high_dmg = tuning::WX78_MIN_MOISTURE_DAMAGE as f32; // -0.6
        low_dmg + (high_dmg - low_dmg) * t
    }

    /// Advances WX-78 rain/wetness electrical ticks and battery charge regeneration/drain.
    /// Returns `(spark_ticks, health_delta, sanity_delta)`.
    pub fn tick(&mut self, dt: f32, is_raining: bool, wetness: f32) -> (u32, f32, f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return (0, 0.0, 0.0);
        }
        self.wetness = if wetness.is_finite() {
            wetness.clamp(0.0, 100.0)
        } else {
            0.0
        };

        let sanity_delta = self.effective_sanity_dapperness_per_sec() * dt;
        let min_wet = tuning::WX78_MINACCEPTABLEMOISTURE as f32;
        let is_wet_hazard = is_raining || self.wetness > min_wet;

        if is_wet_hazard {
            self.charge_regen_accumulator = 0.0;
            self.rain_hurt_accumulator += dt;
            let hurt_rate = tuning::WX78_RAIN_HURT_RATE as f32;
            let spark_ticks = (self.rain_hurt_accumulator / hurt_rate).floor() as u32;
            let health_delta = if spark_ticks > 0 {
                self.rain_hurt_accumulator -= spark_ticks as f32 * hurt_rate;
                self.moisture_damage_per_tick(is_raining) * spark_ticks as f32
            } else {
                0.0
            };

            // Moisture drains electrical charge deterministically every WX78_MOISTUREUPDATERATE (30s).
            if self.wetness > min_wet && self.charge_level > 0 {
                self.moisture_charge_accumulator += dt;
                let update_rate = tuning::WX78_MOISTUREUPDATERATE as f32;
                let charge_loss = (self.moisture_charge_accumulator / update_rate).floor() as u32;
                if charge_loss > 0 {
                    self.moisture_charge_accumulator -= charge_loss as f32 * update_rate;
                    let loss_u8 = charge_loss.min(u8::MAX as u32) as u8;
                    self.charge_level = self.charge_level.saturating_sub(loss_u8);
                }
            } else {
                self.moisture_charge_accumulator = 0.0;
            }

            (spark_ticks, health_delta, sanity_delta)
        } else {
            self.rain_hurt_accumulator = 0.0;
            self.moisture_charge_accumulator = 0.0;
            if self.charge_level < self.max_charge_level {
                self.charge_regen_accumulator += dt;
                let regen_time = tuning::WX78_CHARGE_REGENTIME as f32;
                let gained = (self.charge_regen_accumulator / regen_time).floor() as u32;
                if gained > 0 {
                    self.charge_regen_accumulator -= gained as f32 * regen_time;
                    let gained_u8 = gained.min(u8::MAX as u32) as u8;
                    self.charge_level = self
                        .charge_level
                        .saturating_add(gained_u8)
                        .min(self.max_charge_level);
                }
            }
            (0, 0.0, sanity_delta)
        }
    }
}

/// Wickerbottom book usage tracker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WickerbottomState {
    pub horticulture_book_uses: u8,
}

impl Default for WickerbottomState {
    fn default() -> Self {
        Self {
            horticulture_book_uses: tuning::BOOK_USES_SMALL as u8,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BookReadOutcome {
    pub sanity_delta: f32,
    pub growth_radius: f32,
    pub max_targets: u16,
    pub remaining_uses: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FoodIntakeResult {
    pub health_delta: f32,
    pub hunger_delta: f32,
    pub sanity_delta: f32,
}

/// Environmental inputs for a deterministic character perk step.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct CharacterTickContext {
    pub nearby_fire_count: u8,
    pub is_raining: bool,
    pub rain_intensity: f32,
    pub wetness: f32,
    pub is_starving: bool,
    pub is_overheating: bool,
    pub is_freezing: bool,
    pub hostile_in_abigail_range: bool,
    pub current_sanity: f32,
}

/// Deterministic outputs produced by `CharacterState::step_perks`.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct CharacterTickDelta {
    pub health_delta: f32,
    pub sanity_delta: f32,
    pub wx78_electrical_damage: f32,
    pub wx78_spark_ticks: u32,
    pub abigail_aoe_damage: f32,
    pub abigail_pulse_fired: bool,
    pub light_radius: f32,
    pub stress_fire_warning: bool,
    pub beard_stage_advanced: bool,
    pub wolfgang_form_changed: bool,
}

/// Unified, serializable, deterministic per-player character state for Stage 6 (`v1.0`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CharacterState {
    pub kind: CharacterKind,
    pub wilson: WilsonBeardState,
    pub willow: WillowLighterState,
    pub wolfgang: WolfgangMightinessState,
    pub wendy: AbigailState,
    pub wx78: Wx78State,
    pub wickerbottom: WickerbottomState,
}

impl Default for CharacterState {
    fn default() -> Self {
        Self::new(CharacterKind::Wilson)
    }
}

impl CharacterState {
    pub fn new(kind: CharacterKind) -> Self {
        Self {
            kind,
            wilson: WilsonBeardState::default(),
            willow: WillowLighterState::default(),
            wolfgang: WolfgangMightinessState::default(),
            wendy: AbigailState::default(),
            wx78: Wx78State::default(),
            wickerbottom: WickerbottomState::default(),
        }
    }

    pub const fn profile(&self) -> CharacterProfile {
        CharacterProfile::for_kind(self.kind)
    }

    pub fn effective_max_health(&self) -> f32 {
        match self.kind {
            CharacterKind::Wolfgang => self.wolfgang.max_health(),
            CharacterKind::Wx78 => self.wx78.effective_max_health(),
            _ => self.profile().max_health,
        }
    }

    pub fn effective_max_hunger(&self) -> f32 {
        match self.kind {
            CharacterKind::Wx78 => self.wx78.effective_max_hunger(),
            _ => self.profile().max_hunger,
        }
    }

    pub fn effective_max_sanity(&self) -> f32 {
        match self.kind {
            CharacterKind::Wx78 => self.wx78.effective_max_sanity(),
            _ => self.profile().max_sanity,
        }
    }

    pub fn effective_damage_mult(&self) -> f32 {
        match self.kind {
            CharacterKind::Wolfgang => self.wolfgang.damage_mult(),
            CharacterKind::Wendy => {
                let base = tuning::WENDY_DAMAGE_MULT as f32;
                if self.wendy.summoned && self.wendy.vex_remaining_sec > 0.0 {
                    base * tuning::ABIGAIL_VEX_DAMAGE_MOD as f32
                } else {
                    base
                }
            }
            _ => self.profile().damage_mult,
        }
    }

    pub fn effective_hunger_drain_mult(&self) -> f32 {
        match self.kind {
            CharacterKind::Wolfgang => self.wolfgang.hunger_drain_mult(),
            CharacterKind::Wx78 => self.wx78.effective_hunger_drain_mult(),
            _ => self.profile().hunger_drain_mult,
        }
    }

    pub fn effective_hunger_drain_per_sec(&self) -> f32 {
        tuning::WILSON_HUNGER_RATE as f32 * self.effective_hunger_drain_mult()
    }

    /// Scales a negative sanity drain rate (per second or instant delta) according to authentic
    /// per-character darkness / monster / general sanity drain modifiers.
    pub fn effective_sanity_drain(
        &self,
        base_sanity_delta: f32,
        is_darkness_or_monster: bool,
        is_unlit_night: bool,
    ) -> f32 {
        if !base_sanity_delta.is_finite() || base_sanity_delta >= 0.0 {
            return base_sanity_delta;
        }
        let mult = match self.kind {
            CharacterKind::Wendy => {
                if is_darkness_or_monster {
                    tuning::WENDY_SANITY_MULT as f32
                } else {
                    1.0
                }
            }
            CharacterKind::Willow => tuning::WILLOW_SANITY_MODIFIER as f32,
            CharacterKind::Wolfgang => {
                if is_unlit_night {
                    tuning::WOLFGANG_SANITY_NIGHT_DRAIN as f32
                } else if is_darkness_or_monster {
                    tuning::WOLFGANG_SANITY_NIGHT_DRAIN_SMALL as f32
                } else {
                    tuning::WOLFGANG_SANITY_DRAIN as f32
                }
            }
            _ => self.profile().sanity_drain_mult,
        };
        base_sanity_delta * mult
    }

    pub fn effective_fire_damage(&self, raw_fire_damage: f32) -> f32 {
        if !raw_fire_damage.is_finite() || raw_fire_damage <= 0.0 {
            return 0.0;
        }
        raw_fire_damage * self.profile().fire_damage_scale
    }

    pub fn effective_overheat_damage_per_sec(&self) -> f32 {
        self.effective_max_health() / self.profile().overheat_kill_time
    }

    pub fn effective_freezing_damage_per_sec(&self) -> f32 {
        self.effective_max_health() / self.profile().freezing_kill_time
    }

    pub fn effective_winter_insulation(&self) -> f32 {
        match self.kind {
            CharacterKind::Wilson => self.wilson.insulation_bonus(),
            _ => 0.0,
        }
    }

    pub fn effective_tech_tier(&self, nearby_station_tier: TechTier) -> TechTier {
        nearby_station_tier.max(self.profile().science_bonus_tier)
    }

    pub fn effective_campfire_fuel(&self, base_fuel: f32) -> f32 {
        if !base_fuel.is_finite() || base_fuel <= 0.0 {
            return 0.0;
        }
        base_fuel * self.profile().campfire_fuel_mult
    }

    pub fn effective_work_effectiveness(&self) -> f32 {
        match self.kind {
            CharacterKind::Wolfgang => self.wolfgang.work_effectiveness(),
            _ => 1.0,
        }
    }

    pub fn starting_light_radius(&self) -> f32 {
        match self.kind {
            CharacterKind::Willow => self.willow.light_radius(),
            _ => 0.0,
        }
    }

    pub const fn can_sleep(&self) -> bool {
        self.profile().can_sleep
    }

    pub fn try_sleep(&self) -> Result<(), CharacterError> {
        if self.can_sleep() {
            Ok(())
        } else {
            Err(CharacterError::InsomniaCannotSleep)
        }
    }

    pub fn willow_stress_fire_risk(&self, current_sanity: f32) -> bool {
        if self.kind != CharacterKind::Willow || !current_sanity.is_finite() {
            return false;
        }
        let max_s = self.effective_max_sanity();
        if max_s <= 0.0 {
            return false;
        }
        (current_sanity / max_s) < tuning::WILLOW_LIGHTFIRE_SANITY_THRESH as f32
    }

    /// Evaluates stale / spoiled food intake with Wickerbottom penalties and WX-78 immunity.
    pub fn evaluate_food_intake(
        &self,
        base_health: f32,
        base_hunger: f32,
        base_sanity: f32,
        freshness: FoodFreshness,
    ) -> FoodIntakeResult {
        let bh = if base_health.is_finite() { base_health } else { 0.0 };
        let bhu = if base_hunger.is_finite() { base_hunger } else { 0.0 };
        let bs = if base_sanity.is_finite() { base_sanity } else { 0.0 };
        let profile = self.profile();

        match freshness {
            FoodFreshness::Fresh => FoodIntakeResult {
                health_delta: bh,
                hunger_delta: bhu,
                sanity_delta: bs,
            },
            FoodFreshness::Stale => {
                if self.kind == CharacterKind::Wx78 {
                    return FoodIntakeResult {
                        health_delta: bh,
                        hunger_delta: bhu,
                        sanity_delta: bs,
                    };
                }
                let health_delta = if bh > 0.0 {
                    bh * profile.stale_food_health_mult
                } else {
                    bh
                };
                let hunger_delta = if bhu > 0.0 {
                    bhu * profile.stale_food_hunger_mult
                } else {
                    bhu
                };
                let sanity_delta = if bs > 0.0 { 0.0 } else { bs };
                FoodIntakeResult {
                    health_delta,
                    hunger_delta,
                    sanity_delta,
                }
            }
            FoodFreshness::Spoiled => {
                if self.kind == CharacterKind::Wx78 {
                    return FoodIntakeResult {
                        health_delta: bh,
                        hunger_delta: bhu,
                        sanity_delta: bs,
                    };
                }
                let health_delta = if bh > 0.0 {
                    bh * profile.spoiled_food_health_mult
                } else {
                    bh
                };
                let hunger_delta = if bhu > 0.0 {
                    bhu * profile.spoiled_food_hunger_mult
                } else {
                    bhu
                };
                let sanity_delta = bs.min(-(tuning::SANITY_SMALL as f32));
                FoodIntakeResult {
                    health_delta,
                    hunger_delta,
                    sanity_delta,
                }
            }
        }
    }

    // --- Character-specific actions ---

    pub fn shave_beard(&mut self) -> Result<ShaveOutcome, CharacterError> {
        if self.kind != CharacterKind::Wilson {
            return Err(CharacterError::UnsupportedCharacterAction {
                kind: self.kind,
                action: "shave_beard",
            });
        }
        self.wilson.shave()
    }

    pub fn set_lighter_lit(&mut self, lit: bool) -> Result<bool, CharacterError> {
        if self.kind != CharacterKind::Willow {
            return Err(CharacterError::UnsupportedCharacterAction {
                kind: self.kind,
                action: "set_lighter_lit",
            });
        }
        Ok(self.willow.set_lit(lit))
    }

    pub fn refuel_lighter(&mut self, delta_sec: f32) -> Result<f32, CharacterError> {
        if self.kind != CharacterKind::Willow {
            return Err(CharacterError::UnsupportedCharacterAction {
                kind: self.kind,
                action: "refuel_lighter",
            });
        }
        Ok(self.willow.refuel(delta_sec))
    }

    pub fn add_mightiness(&mut self, delta: f32) -> Result<MightinessForm, CharacterError> {
        if self.kind != CharacterKind::Wolfgang {
            return Err(CharacterError::UnsupportedCharacterAction {
                kind: self.kind,
                action: "add_mightiness",
            });
        }
        self.wolfgang.add_mightiness(delta);
        Ok(self.wolfgang.form)
    }

    pub fn wolfgang_attack_hit(
        &mut self,
        is_giant: bool,
        is_small_creature: bool,
    ) -> Result<MightinessForm, CharacterError> {
        if self.kind != CharacterKind::Wolfgang {
            return Err(CharacterError::UnsupportedCharacterAction {
                kind: self.kind,
                action: "wolfgang_attack_hit",
            });
        }
        let gain = if is_giant {
            tuning::WOLFGANG_MIGHTINESS_ATTACK_GAIN_GIANT as f32
        } else if is_small_creature {
            tuning::WOLFGANG_MIGHTINESS_ATTACK_GAIN_SMALLCREATURE as f32
        } else {
            tuning::WOLFGANG_MIGHTINESS_ATTACK_GAIN_DEFAULT as f32
        };
        self.wolfgang.add_mightiness(gain);
        Ok(self.wolfgang.form)
    }

    pub fn sync_wolfgang_classic_hunger(
        &mut self,
        hunger_reserve: f32,
    ) -> Result<MightinessForm, CharacterError> {
        if self.kind != CharacterKind::Wolfgang {
            return Err(CharacterError::UnsupportedCharacterAction {
                kind: self.kind,
                action: "sync_wolfgang_classic_hunger",
            });
        }
        self.wolfgang.sync_from_classic_hunger(hunger_reserve);
        Ok(self.wolfgang.form)
    }

    pub fn summon_abigail(&mut self) -> Result<(), CharacterError> {
        if self.kind != CharacterKind::Wendy {
            return Err(CharacterError::UnsupportedCharacterAction {
                kind: self.kind,
                action: "summon_abigail",
            });
        }
        self.wendy.summon();
        Ok(())
    }

    pub fn dismiss_abigail(&mut self) -> Result<(), CharacterError> {
        if self.kind != CharacterKind::Wendy {
            return Err(CharacterError::UnsupportedCharacterAction {
                kind: self.kind,
                action: "dismiss_abigail",
            });
        }
        self.wendy.dismiss();
        Ok(())
    }

    pub fn set_abigail_stance(&mut self, stance: AbigailStance) -> Result<(), CharacterError> {
        if self.kind != CharacterKind::Wendy {
            return Err(CharacterError::UnsupportedCharacterAction {
                kind: self.kind,
                action: "set_abigail_stance",
            });
        }
        self.wendy.stance = stance;
        Ok(())
    }

    pub fn damage_abigail(&mut self, damage: f32) -> Result<bool, CharacterError> {
        if self.kind != CharacterKind::Wendy {
            return Err(CharacterError::UnsupportedCharacterAction {
                kind: self.kind,
                action: "damage_abigail",
            });
        }
        Ok(self.wendy.apply_damage(damage))
    }

    pub fn wx78_eat_gear(&mut self) -> Result<GearEatOutcome, CharacterError> {
        if self.kind != CharacterKind::Wx78 {
            return Err(CharacterError::UnsupportedCharacterAction {
                kind: self.kind,
                action: "wx78_eat_gear",
            });
        }
        Ok(self.wx78.eat_gear())
    }

    pub fn wx78_install_circuit(
        &mut self,
        circuit: Wx78CircuitKind,
    ) -> Result<(), CharacterError> {
        if self.kind != CharacterKind::Wx78 {
            return Err(CharacterError::UnsupportedCharacterAction {
                kind: self.kind,
                action: "wx78_install_circuit",
            });
        }
        self.wx78.install_circuit(circuit)
    }

    pub fn wx78_unplug_last_circuit(
        &mut self,
    ) -> Result<Option<Wx78CircuitKind>, CharacterError> {
        if self.kind != CharacterKind::Wx78 {
            return Err(CharacterError::UnsupportedCharacterAction {
                kind: self.kind,
                action: "wx78_unplug_last_circuit",
            });
        }
        Ok(self.wx78.unplug_last_circuit())
    }

    pub fn wx78_active_circuits(&self) -> Vec<Wx78CircuitKind> {
        if self.kind != CharacterKind::Wx78 {
            return Vec::new();
        }
        self.wx78.active_circuits()
    }

    pub fn wickerbottom_read_horticulture(&mut self) -> Result<BookReadOutcome, CharacterError> {
        if self.kind != CharacterKind::Wickerbottom {
            return Err(CharacterError::UnsupportedCharacterAction {
                kind: self.kind,
                action: "wickerbottom_read_horticulture",
            });
        }
        if self.wickerbottom.horticulture_book_uses == 0 {
            return Err(CharacterError::BookOutOfUses);
        }
        self.wickerbottom.horticulture_book_uses -= 1;
        Ok(BookReadOutcome {
            sanity_delta: -(tuning::SANITY_LARGE as f32),
            growth_radius: tuning::WICKERBOTTOM_HORTICULTURE_RADIUS,
            max_targets: tuning::WICKERBOTTOM_HORTICULTURE_MAX_TARGETS,
            remaining_uses: self.wickerbottom.horticulture_book_uses,
        })
    }

    /// Steps deterministic fixed-timestep perks for the active character.
    pub fn step_perks(&mut self, dt: f32, ctx: &CharacterTickContext) -> CharacterTickDelta {
        if !dt.is_finite() || dt <= 0.0 {
            return CharacterTickDelta::default();
        }
        let mut out = CharacterTickDelta::default();

        // Thermal damage uses character-specific overheat/freezing kill times (e.g. Willow 180s/60s).
        if ctx.is_overheating {
            out.health_delta -= self.effective_overheat_damage_per_sec() * dt;
        }
        if ctx.is_freezing {
            out.health_delta -= self.effective_freezing_damage_per_sec() * dt;
        }

        match self.kind {
            CharacterKind::Wilson => {
                out.beard_stage_advanced = self.wilson.advance_seconds(dt);
            }
            CharacterKind::Willow => {
                let rain_intensity = if ctx.is_raining {
                    ctx.rain_intensity
                } else {
                    0.0
                };
                self.willow.tick(dt, rain_intensity);
                out.light_radius = self.willow.light_radius();
                if ctx.nearby_fire_count > 0 {
                    let per_fire = tuning::SANITYAURA_TINY as f32;
                    let cap = tuning::SANITYAURA_SMALL as f32;
                    let fire_sanity_rate = (ctx.nearby_fire_count as f32 * per_fire).min(cap);
                    out.sanity_delta += fire_sanity_rate * dt;
                }
                out.stress_fire_warning = self.willow_stress_fire_risk(ctx.current_sanity);
            }
            CharacterKind::Wolfgang => {
                out.wolfgang_form_changed = self.wolfgang.tick(dt, ctx.is_starving);
            }
            CharacterKind::Wendy => {
                let (fired, dmg) = self.wendy.tick(dt, ctx.hostile_in_abigail_range);
                out.abigail_pulse_fired = fired;
                out.abigail_aoe_damage = dmg;
            }
            CharacterKind::Wx78 => {
                let (spark_ticks, elec_dmg, circuit_sanity) =
                    self.wx78.tick(dt, ctx.is_raining, ctx.wetness);
                out.wx78_spark_ticks = spark_ticks;
                out.wx78_electrical_damage = elec_dmg;
                out.health_delta += elec_dmg;
                out.sanity_delta += circuit_sanity;
            }
            CharacterKind::Wickerbottom => {}
        }

        out
    }

    pub fn digest(&self) -> WorldDigest {
        character_state_digest(self)
    }
}

/// Computes a canonical, SipHash-free 128-bit digest of `CharacterState`.
pub fn character_state_digest(state: &CharacterState) -> WorldDigest {
    let mut h = DigestHasher::new();
    h.write_str("opendst.v10.character_state.v1");
    h.write_u8(state.kind.as_u8());

    // Wilson
    h.write_f32(state.wilson.beard_age_seconds);

    // Willow
    h.write_f32(state.willow.fuel_sec);
    h.write_u8(u8::from(state.willow.lit));

    // Wolfgang
    h.write_f32(state.wolfgang.mightiness);
    h.write_u8(state.wolfgang.form.as_u8());
    h.write_f32(state.wolfgang.drain_delay_remaining);

    // Wendy & Abigail
    h.write_u8(u8::from(state.wendy.summoned));
    h.write_u8(state.wendy.stance.as_u8());
    h.write_u8(state.wendy.bond_level);
    h.write_f32(state.wendy.bond_age_seconds);
    h.write_f32(state.wendy.health);
    h.write_f32(state.wendy.attack_pulse_cooldown);
    h.write_f32(state.wendy.vex_remaining_sec);

    // WX-78
    h.write_u16(state.wx78.gears_eaten);
    h.write_f32(state.wx78.wetness);
    h.write_f32(state.wx78.rain_hurt_accumulator);
    h.write_u8(state.wx78.charge_level);
    h.write_u8(state.wx78.max_charge_level);
    h.write_f32(state.wx78.charge_regen_accumulator);
    h.write_f32(state.wx78.moisture_charge_accumulator);
    h.write_u32(state.wx78.wx78_circuits.len() as u32);
    for circuit in &state.wx78.wx78_circuits {
        h.write_u8(circuit.as_u8());
    }

    // Wickerbottom
    h.write_u8(state.wickerbottom.horticulture_book_uses);

    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn assert_approx(actual: f32, expected: f32, eps: f32) {
        assert!(
            (actual - expected).abs() <= eps,
            "expected {expected} (+/- {eps}), got {actual}"
        );
    }

    // Minimal zero-dependency in-memory serde Value for exercising real Serialize/Deserialize
    // roundtrips without adding extra crate dependencies to `opendst-sim`.
    mod serde_roundtrip {
        use serde::de::{
            self, DeserializeOwned, MapAccess, SeqAccess, Visitor,
        };
        use serde::ser::{
            self, Serialize, SerializeMap, SerializeSeq, SerializeStruct,
            SerializeStructVariant, SerializeTuple, SerializeTupleStruct,
            SerializeTupleVariant,
        };
        use std::fmt;

        #[derive(Debug, Clone, PartialEq)]
        pub enum Val {
            Bool(bool),
            U64(u64),
            I64(i64),
            F32(f32),
            F64(f64),
            Str(String),
            Seq(Vec<Val>),
            Map(Vec<(String, Val)>),
            Unit,
        }

        #[derive(Debug)]
        pub struct ErrMsg(String);

        impl fmt::Display for ErrMsg {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
        impl std::error::Error for ErrMsg {}
        impl ser::Error for ErrMsg {
            fn custom<T: fmt::Display>(msg: T) -> Self {
                Self(msg.to_string())
            }
        }
        impl de::Error for ErrMsg {
            fn custom<T: fmt::Display>(msg: T) -> Self {
                Self(msg.to_string())
            }
        }

        struct ValSer;
        struct SeqSer(Vec<Val>);
        struct MapSer {
            entries: Vec<(String, Val)>,
            key: Option<String>,
        }

        impl SerializeSeq for SeqSer {
            type Ok = Val;
            type Error = ErrMsg;
            fn serialize_element<T: ?Sized + Serialize>(&mut self, v: &T) -> Result<(), ErrMsg> {
                self.0.push(v.serialize(ValSer)?);
                Ok(())
            }
            fn end(self) -> Result<Val, ErrMsg> {
                Ok(Val::Seq(self.0))
            }
        }

        impl SerializeTuple for SeqSer {
            type Ok = Val;
            type Error = ErrMsg;
            fn serialize_element<T: ?Sized + Serialize>(&mut self, v: &T) -> Result<(), ErrMsg> {
                self.0.push(v.serialize(ValSer)?);
                Ok(())
            }
            fn end(self) -> Result<Val, ErrMsg> {
                Ok(Val::Seq(self.0))
            }
        }

        impl SerializeTupleStruct for SeqSer {
            type Ok = Val;
            type Error = ErrMsg;
            fn serialize_field<T: ?Sized + Serialize>(&mut self, v: &T) -> Result<(), ErrMsg> {
                self.0.push(v.serialize(ValSer)?);
                Ok(())
            }
            fn end(self) -> Result<Val, ErrMsg> {
                Ok(Val::Seq(self.0))
            }
        }

        impl SerializeTupleVariant for SeqSer {
            type Ok = Val;
            type Error = ErrMsg;
            fn serialize_field<T: ?Sized + Serialize>(&mut self, v: &T) -> Result<(), ErrMsg> {
                self.0.push(v.serialize(ValSer)?);
                Ok(())
            }
            fn end(self) -> Result<Val, ErrMsg> {
                Ok(Val::Seq(self.0))
            }
        }

        impl SerializeMap for MapSer {
            type Ok = Val;
            type Error = ErrMsg;
            fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), ErrMsg> {
                match key.serialize(ValSer)? {
                    Val::Str(s) => {
                        self.key = Some(s);
                        Ok(())
                    }
                    _ => Err(ErrMsg("non-string map key".into())),
                }
            }
            fn serialize_value<T: ?Sized + Serialize>(&mut self, val: &T) -> Result<(), ErrMsg> {
                let k = self.key.take().ok_or_else(|| ErrMsg("missing key".into()))?;
                self.entries.push((k, val.serialize(ValSer)?));
                Ok(())
            }
            fn end(self) -> Result<Val, ErrMsg> {
                Ok(Val::Map(self.entries))
            }
        }

        impl SerializeStruct for MapSer {
            type Ok = Val;
            type Error = ErrMsg;
            fn serialize_field<T: ?Sized + Serialize>(
                &mut self,
                key: &'static str,
                val: &T,
            ) -> Result<(), ErrMsg> {
                self.entries.push((key.to_string(), val.serialize(ValSer)?));
                Ok(())
            }
            fn end(self) -> Result<Val, ErrMsg> {
                Ok(Val::Map(self.entries))
            }
        }

        impl SerializeStructVariant for MapSer {
            type Ok = Val;
            type Error = ErrMsg;
            fn serialize_field<T: ?Sized + Serialize>(
                &mut self,
                key: &'static str,
                val: &T,
            ) -> Result<(), ErrMsg> {
                self.entries.push((key.to_string(), val.serialize(ValSer)?));
                Ok(())
            }
            fn end(self) -> Result<Val, ErrMsg> {
                Ok(Val::Map(self.entries))
            }
        }

        impl ser::Serializer for ValSer {
            type Ok = Val;
            type Error = ErrMsg;
            type SerializeSeq = SeqSer;
            type SerializeTuple = SeqSer;
            type SerializeTupleStruct = SeqSer;
            type SerializeTupleVariant = SeqSer;
            type SerializeMap = MapSer;
            type SerializeStruct = MapSer;
            type SerializeStructVariant = MapSer;

            fn serialize_bool(self, v: bool) -> Result<Val, ErrMsg> { Ok(Val::Bool(v)) }
            fn serialize_i8(self, v: i8) -> Result<Val, ErrMsg> { Ok(Val::I64(v as i64)) }
            fn serialize_i16(self, v: i16) -> Result<Val, ErrMsg> { Ok(Val::I64(v as i64)) }
            fn serialize_i32(self, v: i32) -> Result<Val, ErrMsg> { Ok(Val::I64(v as i64)) }
            fn serialize_i64(self, v: i64) -> Result<Val, ErrMsg> { Ok(Val::I64(v)) }
            fn serialize_u8(self, v: u8) -> Result<Val, ErrMsg> { Ok(Val::U64(v as u64)) }
            fn serialize_u16(self, v: u16) -> Result<Val, ErrMsg> { Ok(Val::U64(v as u64)) }
            fn serialize_u32(self, v: u32) -> Result<Val, ErrMsg> { Ok(Val::U64(v as u64)) }
            fn serialize_u64(self, v: u64) -> Result<Val, ErrMsg> { Ok(Val::U64(v)) }
            fn serialize_f32(self, v: f32) -> Result<Val, ErrMsg> { Ok(Val::F32(v)) }
            fn serialize_f64(self, v: f64) -> Result<Val, ErrMsg> { Ok(Val::F64(v)) }
            fn serialize_char(self, v: char) -> Result<Val, ErrMsg> { Ok(Val::Str(v.to_string())) }
            fn serialize_str(self, v: &str) -> Result<Val, ErrMsg> { Ok(Val::Str(v.to_string())) }
            fn serialize_bytes(self, v: &[u8]) -> Result<Val, ErrMsg> {
                Ok(Val::Seq(v.iter().map(|&b| Val::U64(b as u64)).collect()))
            }
            fn serialize_none(self) -> Result<Val, ErrMsg> { Ok(Val::Unit) }
            fn serialize_some<T: ?Sized + Serialize>(self, v: &T) -> Result<Val, ErrMsg> {
                v.serialize(self)
            }
            fn serialize_unit(self) -> Result<Val, ErrMsg> { Ok(Val::Unit) }
            fn serialize_unit_struct(self, _: &'static str) -> Result<Val, ErrMsg> { Ok(Val::Unit) }
            fn serialize_unit_variant(self, _: &'static str, _: u32, v: &'static str) -> Result<Val, ErrMsg> {
                Ok(Val::Str(v.to_string()))
            }
            fn serialize_newtype_struct<T: ?Sized + Serialize>(self, _: &'static str, v: &T) -> Result<Val, ErrMsg> {
                v.serialize(self)
            }
            fn serialize_newtype_variant<T: ?Sized + Serialize>(
                self, _: &'static str, _: u32, _: &'static str, v: &T,
            ) -> Result<Val, ErrMsg> {
                v.serialize(self)
            }
            fn serialize_seq(self, len: Option<usize>) -> Result<SeqSer, ErrMsg> {
                Ok(SeqSer(Vec::with_capacity(len.unwrap_or(0))))
            }
            fn serialize_tuple(self, len: usize) -> Result<SeqSer, ErrMsg> {
                Ok(SeqSer(Vec::with_capacity(len)))
            }
            fn serialize_tuple_struct(self, _: &'static str, len: usize) -> Result<SeqSer, ErrMsg> {
                Ok(SeqSer(Vec::with_capacity(len)))
            }
            fn serialize_tuple_variant(
                self, _: &'static str, _: u32, _: &'static str, len: usize,
            ) -> Result<SeqSer, ErrMsg> {
                Ok(SeqSer(Vec::with_capacity(len)))
            }
            fn serialize_map(self, len: Option<usize>) -> Result<MapSer, ErrMsg> {
                Ok(MapSer { entries: Vec::with_capacity(len.unwrap_or(0)), key: None })
            }
            fn serialize_struct(self, _: &'static str, len: usize) -> Result<MapSer, ErrMsg> {
                Ok(MapSer { entries: Vec::with_capacity(len), key: None })
            }
            fn serialize_struct_variant(
                self, _: &'static str, _: u32, _: &'static str, len: usize,
            ) -> Result<MapSer, ErrMsg> {
                Ok(MapSer { entries: Vec::with_capacity(len), key: None })
            }
        }

        struct ValDe(Val);

        struct SeqDe(std::vec::IntoIter<Val>);
        impl<'de> SeqAccess<'de> for SeqDe {
            type Error = ErrMsg;
            fn next_element_seed<T: de::DeserializeSeed<'de>>(
                &mut self,
                seed: T,
            ) -> Result<Option<T::Value>, ErrMsg> {
                match self.0.next() {
                    Some(v) => seed.deserialize(ValDe(v)).map(Some),
                    None => Ok(None),
                }
            }
        }

        struct MapDe {
            iter: std::vec::IntoIter<(String, Val)>,
            val: Option<Val>,
        }
        impl<'de> MapAccess<'de> for MapDe {
            type Error = ErrMsg;
            fn next_key_seed<K: de::DeserializeSeed<'de>>(
                &mut self,
                seed: K,
            ) -> Result<Option<K::Value>, ErrMsg> {
                match self.iter.next() {
                    Some((k, v)) => {
                        self.val = Some(v);
                        seed.deserialize(ValDe(Val::Str(k))).map(Some)
                    }
                    None => Ok(None),
                }
            }
            fn next_value_seed<V: de::DeserializeSeed<'de>>(
                &mut self,
                seed: V,
            ) -> Result<V::Value, ErrMsg> {
                let v = self.val.take().ok_or_else(|| ErrMsg("missing map value".into()))?;
                seed.deserialize(ValDe(v))
            }
        }

        impl<'de> de::Deserializer<'de> for ValDe {
            type Error = ErrMsg;
            fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, ErrMsg> {
                match self.0 {
                    Val::Bool(b) => visitor.visit_bool(b),
                    Val::U64(u) => visitor.visit_u64(u),
                    Val::I64(i) => visitor.visit_i64(i),
                    Val::F32(f) => visitor.visit_f32(f),
                    Val::F64(f) => visitor.visit_f64(f),
                    Val::Str(s) => visitor.visit_string(s),
                    Val::Seq(s) => visitor.visit_seq(SeqDe(s.into_iter())),
                    Val::Map(m) => visitor.visit_map(MapDe { iter: m.into_iter(), val: None }),
                    Val::Unit => visitor.visit_unit(),
                }
            }
            serde::forward_to_deserialize_any! {
                bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes byte_buf
                option unit unit_struct newtype_struct seq tuple tuple_struct map struct
                enum identifier ignored_any
            }
        }

        pub fn roundtrip<T: Serialize + DeserializeOwned>(value: &T) -> T {
            let encoded = value.serialize(ValSer).expect("serialize failed");
            T::deserialize(ValDe(encoded)).expect("deserialize failed")
        }
    }

    #[test]
    fn oracle_tuning_entries_complete_unique_and_exact() {
        let entries = v10_character_tuning_entries();
        assert_eq!(entries.len(), tuning::V10_CHARACTER_ORACLE_KEY_COUNT);
        assert_eq!(entries.len(), 125);

        let mut seen = HashSet::new();
        for &(k, v) in &entries {
            assert!(seen.insert(k), "duplicate oracle key: {k}");
            assert!(v.is_finite(), "non-finite oracle value for {k}");
        }

        let lookup = |key: &str| -> f64 {
            entries
                .iter()
                .find(|&&(k, _)| k == key)
                .unwrap_or_else(|| panic!("missing oracle key: {key}"))
                .1
        };

        // Spot-check critical oracle stats for all 6 characters.
        assert_eq!(lookup("WILSON_HEALTH"), 150.0);
        assert_eq!(lookup("WILSON_HUNGER"), 150.0);
        assert_eq!(lookup("WILSON_SANITY"), 200.0);
        assert_eq!(lookup("WILSON_HUNGER_RATE"), 0.15625);
        assert_eq!(lookup("INSULATION_PER_BEARD_BIT"), 15.0);

        assert_eq!(lookup("WILLOW_HEALTH"), 150.0);
        assert_eq!(lookup("WILLOW_HUNGER"), 150.0);
        assert_eq!(lookup("WILLOW_SANITY"), 120.0);
        assert_eq!(lookup("WILLOW_FIRE_DAMAGE"), 0.0);
        assert_eq!(lookup("WILLOW_OVERHEAT_KILL_TIME"), 180.0);
        assert_eq!(lookup("WILLOW_FREEZING_KILL_TIME"), 60.0);
        assert_eq!(lookup("LIGHTER_FUEL"), 600.0);

        assert_eq!(lookup("WOLFGANG_HEALTH"), 200.0);
        assert_eq!(lookup("WOLFGANG_HEALTH_MIGHTY"), 300.0);
        assert_eq!(lookup("WOLFGANG_HEALTH_WIMPY"), 150.0);
        assert_eq!(lookup("WOLFGANG_HUNGER"), 200.0);
        assert_eq!(lookup("WOLFGANG_SANITY"), 200.0);
        assert_eq!(lookup("MIGHTINESS_MAX"), 100.0);
        assert_eq!(lookup("MIGHTY_THRESHOLD"), 75.0);
        assert_eq!(lookup("WIMPY_THRESHOLD"), 25.0);

        assert_eq!(lookup("WENDY_HEALTH"), 150.0);
        assert_eq!(lookup("WENDY_HUNGER"), 150.0);
        assert_eq!(lookup("WENDY_SANITY"), 200.0);
        assert_eq!(lookup("WENDY_DAMAGE_MULT"), 0.75);
        assert_eq!(lookup("WENDY_SANITY_MULT"), 0.75);
        assert_eq!(lookup("ABIGAIL_HEALTH"), 600.0);
        assert_eq!(lookup("ABIGAIL_DAMAGE_PER_SECOND"), 20.0);

        assert_eq!(lookup("WX78_HEALTH"), 100.0);
        assert_eq!(lookup("WX78_MIN_HEALTH"), 150.0);
        assert_eq!(lookup("WX78_MAX_HEALTH"), 400.0);
        assert_eq!(lookup("WX78_MAX_HUNGER"), 200.0);
        assert_eq!(lookup("WX78_MAX_SANITY"), 300.0);
        assert_eq!(lookup("WX78_RAIN_HURT_RATE"), 1.0);
        assert_eq!(lookup("REPAIR_GEARS_HEALTH"), 75.0);

        assert_eq!(lookup("WICKERBOTTOM_HEALTH"), 125.0);
        assert_eq!(lookup("WICKERBOTTOM_HUNGER"), 150.0);
        assert_eq!(lookup("WICKERBOTTOM_SANITY"), 250.0);
        assert_eq!(lookup("WICKERBOTTOM_STALE_FOOD_HEALTH"), 0.0);
        assert_eq!(lookup("WICKERBOTTOM_STALE_FOOD_HUNGER"), 0.333);
        assert_eq!(lookup("WICKERBOTTOM_SPOILED_FOOD_HEALTH"), 0.0);
        assert_eq!(lookup("WICKERBOTTOM_SPOILED_FOOD_HUNGER"), 0.167);
    }

    #[test]
    fn all_six_character_profiles_and_codes_match_oracle() {
        let expected = [
            (CharacterKind::Wilson, 0u8, "wilson", 150.0, 150.0, 200.0, 1.0, 1.0, 1.0, 1.0, TechTier::None),
            (CharacterKind::Willow, 1u8, "willow", 150.0, 150.0, 120.0, 1.0, 1.0, 1.1, 0.0, TechTier::None),
            (CharacterKind::Wolfgang, 2u8, "wolfgang", 200.0, 200.0, 200.0, 1.0, 1.5, 1.1, 1.0, TechTier::None),
            (CharacterKind::Wendy, 3u8, "wendy", 150.0, 150.0, 200.0, 0.75, 1.0, 0.75, 1.0, TechTier::None),
            (CharacterKind::Wx78, 4u8, "wx78", 150.0, 150.0, 150.0, 1.0, 1.0, 1.0, 1.0, TechTier::None),
            (CharacterKind::Wickerbottom, 5u8, "wickerbottom", 125.0, 150.0, 250.0, 1.0, 1.0, 1.0, 1.0, TechTier::ScienceOne),
        ];

        for (kind, code, prefab, hp, hu, sa, dmg, hdr, sdr, fire, tech) in expected {
            assert_eq!(kind.as_u8(), code);
            assert_eq!(CharacterKind::from_u8(code), Some(kind));
            assert_eq!(kind.prefab_name(), prefab);
            assert_eq!(CharacterKind::from_prefab_name(prefab), Some(kind));

            let p = CharacterProfile::for_kind(kind);
            assert_eq!(p.kind, kind);
            assert_approx(p.max_health, hp, 1e-6);
            assert_approx(p.max_hunger, hu, 1e-6);
            assert_approx(p.max_sanity, sa, 1e-6);
            assert_approx(p.damage_mult, dmg, 1e-6);
            assert_approx(p.hunger_drain_mult, hdr, 1e-6);
            assert_approx(p.sanity_drain_mult, sdr, 1e-6);
            assert_approx(p.fire_damage_scale, fire, 1e-6);
            assert_eq!(p.science_bonus_tier, tech);
        }
        assert_eq!(CharacterKind::from_u8(6), None);
        assert_eq!(CharacterKind::from_prefab_name("wx-78"), Some(CharacterKind::Wx78));
        assert_eq!(CharacterKind::from_prefab_name("unknown"), None);
    }

    #[test]
    fn wilson_beard_growth_stages_insulation_and_shave_yield() {
        let mut wilson = CharacterState::new(CharacterKind::Wilson);
        assert_eq!(wilson.wilson.stage(), BeardStage::Clean);
        assert_approx(wilson.effective_winter_insulation(), 0.0, 1e-6);
        assert_eq!(wilson.shave_beard(), Err(CharacterError::NothingToShave));

        // Day 3: still clean
        let ctx = CharacterTickContext::default();
        let d3 = wilson.step_perks(3.0 * tuning::TOTAL_DAY_TIME as f32, &ctx);
        assert!(!d3.beard_stage_advanced);
        assert_eq!(wilson.wilson.stage(), BeardStage::Clean);

        // Day 4: Short beard -> 1 bit, 15.0 insulation
        let d4 = wilson.step_perks(1.0 * tuning::TOTAL_DAY_TIME as f32, &ctx);
        assert!(d4.beard_stage_advanced);
        assert_eq!(wilson.wilson.stage(), BeardStage::Short);
        assert_eq!(wilson.wilson.beard_bits(), 1);
        assert_approx(wilson.effective_winter_insulation(), 15.0, 1e-6);

        // Day 8: Long beard -> 3 bits, 45.0 insulation
        let d8 = wilson.step_perks(4.0 * tuning::TOTAL_DAY_TIME as f32, &ctx);
        assert!(d8.beard_stage_advanced);
        assert_eq!(wilson.wilson.stage(), BeardStage::Long);
        assert_eq!(wilson.wilson.beard_bits(), 3);
        assert_approx(wilson.effective_winter_insulation(), 45.0, 1e-6);

        // Day 16: Magnificent beard -> 9 bits, 135.0 insulation
        let d16 = wilson.step_perks(8.0 * tuning::TOTAL_DAY_TIME as f32, &ctx);
        assert!(d16.beard_stage_advanced);
        assert_eq!(wilson.wilson.stage(), BeardStage::Magnificent);
        assert_eq!(wilson.wilson.beard_bits(), 9);
        assert_approx(wilson.effective_winter_insulation(), 135.0, 1e-6);

        // Shave yields 9 beardhair + SANITY_SMALL (10.0) and resets beard
        let shaved = wilson.shave_beard().expect("magnificent beard should shave");
        assert_eq!(shaved.item_prefab, "beardhair");
        assert_eq!(shaved.beardhair_yield, 9);
        assert_approx(shaved.sanity_gain, 10.0, 1e-6);
        assert_eq!(wilson.wilson.stage(), BeardStage::Clean);
        assert_approx(wilson.effective_winter_insulation(), 0.0, 1e-6);
    }

    #[test]
    fn willow_fire_immunity_fire_sanity_overheat_and_lighter() {
        let mut willow = CharacterState::new(CharacterKind::Willow);
        let wilson = CharacterState::new(CharacterKind::Wilson);

        assert_eq!(CharacterKind::Willow.starting_items(), &["lighter"]);
        // Fire damage immunity
        assert_approx(willow.effective_fire_damage(42.0), 0.0, 1e-6);
        assert_approx(wilson.effective_fire_damage(42.0), 42.0, 1e-6);

        // Slower overheat kill time (180s vs 120s) & faster freezing kill time (60s vs 120s)
        assert_approx(willow.effective_overheat_damage_per_sec(), 150.0 / 180.0, 1e-6);
        assert!(willow.effective_overheat_damage_per_sec() < wilson.effective_overheat_damage_per_sec());
        assert_approx(willow.effective_freezing_damage_per_sec(), 150.0 / 60.0, 1e-6);

        // Campfire fuel efficiency bonus (1.5x)
        assert_approx(willow.effective_campfire_fuel(45.0), 67.5, 1e-6);

        // Lighter light source & rain fuel burn
        assert_approx(willow.starting_light_radius(), 0.0, 1e-6);
        assert!(willow.set_lighter_lit(true).unwrap());
        assert_approx(willow.starting_light_radius(), tuning::WILLOW_LIGHTER_LIGHT_RADIUS, 1e-6);

        // Standing near 2 fires gives 2 * SANITYAURA_TINY/s; 6 fires capped at SANITYAURA_SMALL/s
        let ctx_two = CharacterTickContext {
            nearby_fire_count: 2,
            is_raining: true,
            rain_intensity: 0.5,
            current_sanity: 50.0, // 50 / 120 < 0.5 -> stress warning
            ..Default::default()
        };
        let d1 = willow.step_perks(10.0, &ctx_two);
        assert_approx(d1.sanity_delta, 10.0 * 2.0 * tuning::SANITYAURA_TINY as f32, 1e-5);
        assert_approx(d1.light_radius, tuning::WILLOW_LIGHTER_LIGHT_RADIUS, 1e-6);
        assert!(d1.stress_fire_warning);
        // Lighter fuel burned 10s * (1.0 + 0.5 * 1.0) = 15s -> 585s left
        assert_approx(willow.willow.fuel_sec, 585.0, 1e-4);

        let ctx_many = CharacterTickContext {
            nearby_fire_count: 8,
            current_sanity: 100.0,
            ..Default::default()
        };
        let d2 = willow.step_perks(1.0, &ctx_many);
        assert_approx(d2.sanity_delta, tuning::SANITYAURA_SMALL as f32, 1e-5);
        assert!(!d2.stress_fire_warning);
    }

    #[test]
    fn wolfgang_mightiness_state_machine_and_classic_hysteresis() {
        let mut wolf = CharacterState::new(CharacterKind::Wolfgang);
        assert_eq!(wolf.wolfgang.form, MightinessForm::Normal);
        assert_approx(wolf.effective_damage_mult(), 1.0, 1e-6);
        assert_approx(wolf.effective_hunger_drain_mult(), 1.5, 1e-6);
        assert_approx(wolf.effective_max_health(), 200.0, 1e-6);

        // Gain mightiness -> Mighty (100.0 -> 2.0x damage, 3.0x hunger drain, 300 max HP)
        let form = wolf.add_mightiness(50.0).unwrap();
        assert_eq!(form, MightinessForm::Mighty);
        assert_approx(wolf.wolfgang.mightiness, 100.0, 1e-6);
        assert_approx(wolf.effective_damage_mult(), 2.0, 1e-6);
        assert_approx(wolf.effective_hunger_drain_mult(), 3.0, 1e-6);
        assert_approx(wolf.effective_max_health(), 300.0, 1e-6);
        assert_approx(wolf.effective_work_effectiveness(), 1.5, 1e-6);

        // At threshold 75.0 -> Mighty min damage 1.25x
        wolf.add_mightiness(-25.0).unwrap();
        assert_eq!(wolf.wolfgang.form, MightinessForm::Mighty);
        assert_approx(wolf.effective_damage_mult(), 1.25, 1e-6);

        // Drain while starving -> drops into Wimpy (0.5..=0.75x damage, 1.0x hunger drain, 150 HP)
        let ctx_starve = CharacterTickContext {
            is_starving: true,
            ..Default::default()
        };
        let d = wolf.step_perks(60.0, &ctx_starve);
        assert!(d.wolfgang_form_changed);
        assert_eq!(wolf.wolfgang.form, MightinessForm::Wimpy);
        assert_approx(wolf.wolfgang.mightiness, 0.0, 1e-6);
        assert_approx(wolf.effective_damage_mult(), 0.5, 1e-6);
        assert_approx(wolf.effective_hunger_drain_mult(), 1.0, 1e-6);
        assert_approx(wolf.effective_max_health(), 150.0, 1e-6);
        assert_approx(wolf.effective_work_effectiveness(), 0.75, 1e-6);

        // Classic hunger-threshold hysteresis checks (225 enter Mighty, 220 stay Mighty, 100 Wimpy, 105 stay Wimpy)
        assert_eq!(wolf.sync_wolfgang_classic_hunger(225.0).unwrap(), MightinessForm::Mighty);
        assert_eq!(wolf.sync_wolfgang_classic_hunger(221.0).unwrap(), MightinessForm::Mighty);
        assert_eq!(wolf.sync_wolfgang_classic_hunger(219.0).unwrap(), MightinessForm::Normal);
        assert_eq!(wolf.sync_wolfgang_classic_hunger(100.0).unwrap(), MightinessForm::Wimpy);
        assert_eq!(wolf.sync_wolfgang_classic_hunger(104.0).unwrap(), MightinessForm::Wimpy);
        assert_eq!(wolf.sync_wolfgang_classic_hunger(106.0).unwrap(), MightinessForm::Normal);

        // Attacking a giant adds WOLFGANG_MIGHTINESS_ATTACK_GAIN_GIANT (1.0) and sets drain delay
        let before = wolf.wolfgang.mightiness;
        wolf.wolfgang_attack_hit(true, false).unwrap();
        assert_approx(wolf.wolfgang.mightiness, before + 1.0, 1e-5);
        assert_approx(wolf.wolfgang.drain_delay_remaining, 4.0, 1e-5);
    }

    #[test]
    fn wendy_damage_sanity_and_abigail_companion_hook() {
        let mut wendy = CharacterState::new(CharacterKind::Wendy);
        assert_eq!(CharacterKind::Wendy.starting_items(), &["abigail_flower"]);
        assert_approx(wendy.effective_damage_mult(), 0.75, 1e-6);

        // Reduced darkness/monster sanity drain (0.75x)
        let dark_drain = tuning::SANITY_NIGHT_DARK as f32;
        assert_approx(
            wendy.effective_sanity_drain(dark_drain, true, true),
            dark_drain * 0.75,
            1e-6,
        );
        // Non-darkness/non-monster drain stays 1.0x
        assert_approx(wendy.effective_sanity_drain(-10.0, false, false), -10.0, 1e-6);

        // Summon Abigail (Level 1 = 150 HP), pulse AoE attack (20 DPS * 1.5s = 30.0 dmg), apply Vex
        wendy.summon_abigail().unwrap();
        wendy.set_abigail_stance(AbigailStance::Aggressive).unwrap();
        assert_eq!(wendy.wendy.bond_level, 1);
        assert_approx(wendy.wendy.health, 150.0, 1e-6);

        let ctx_combat = CharacterTickContext {
            hostile_in_abigail_range: true,
            ..Default::default()
        };
        let d_pulse = wendy.step_perks(0.5, &ctx_combat);
        assert!(d_pulse.abigail_pulse_fired);
        assert_approx(d_pulse.abigail_aoe_damage, 30.0, 1e-5);
        // While vexed, Wendy gains ABIGAIL_VEX_DAMAGE_MOD (1.1x)
        assert_approx(wendy.effective_damage_mult(), 0.75 * 1.1, 1e-6);

        // Next tick within 1.5s cooldown does not fire again
        let d_wait = wendy.step_perks(0.5, &ctx_combat);
        assert!(!d_wait.abigail_pulse_fired);
        assert_approx(d_wait.abigail_aoe_damage, 0.0, 1e-6);

        // Bond progression across 2 full days -> Level 3 (600 HP)
        let ctx_idle = CharacterTickContext::default();
        wendy.step_perks(2.0 * tuning::ABIGAIL_BOND_LEVELUP_TIME as f32, &ctx_idle);
        assert_eq!(wendy.wendy.bond_level, 3);
        assert_approx(wendy.wendy.max_health(), 600.0, 1e-6);
        assert_approx(wendy.wendy.health, 600.0, 1e-6);

        // Banish Abigail on fatal damage -> resets to Level 1
        assert!(!wendy.damage_abigail(700.0).unwrap());
        assert!(!wendy.wendy.summoned);
        assert_eq!(wendy.wendy.bond_level, 1);
    }

    #[test]
    fn wx78_rain_electrical_ticks_gear_upgrades_and_circuits() {
        let mut wx = CharacterState::new(CharacterKind::Wx78);
        assert_approx(wx.effective_max_health(), 150.0, 1e-6);
        assert_approx(wx.effective_max_hunger(), 150.0, 1e-6);
        assert_approx(wx.effective_max_sanity(), 150.0, 1e-6);

        // Immune to stale & spoiled food penalties
        let spoiled = wx.evaluate_food_intake(10.0, 25.0, 5.0, FoodFreshness::Spoiled);
        assert_approx(spoiled.health_delta, 10.0, 1e-6);
        assert_approx(spoiled.hunger_delta, 25.0, 1e-6);
        assert_approx(spoiled.sanity_delta, 5.0, 1e-6);

        // Rain / wetness electrical damage ticks every WX78_RAIN_HURT_RATE (1.0s)
        let ctx_rain_high = CharacterTickContext {
            is_raining: true,
            wetness: 100.0,
            ..Default::default()
        };
        let d_rain = wx.step_perks(3.0, &ctx_rain_high);
        assert_eq!(d_rain.wx78_spark_ticks, 3);
        assert_approx(d_rain.wx78_electrical_damage, 3.0 * -0.6, 1e-5);
        assert_approx(d_rain.health_delta, -1.8, 1e-5);

        // Wet while drying (> 15 moisture, not raining) uses WX78_MOISTURE_DRYING_DAMAGE (-0.3)
        let ctx_dry_wet = CharacterTickContext {
            is_raining: false,
            wetness: 40.0,
            ..Default::default()
        };
        let d_dry = wx.step_perks(2.0, &ctx_dry_wet);
        assert_eq!(d_dry.wx78_spark_ticks, 2);
        assert_approx(d_dry.wx78_electrical_damage, -0.6, 1e-5);

        // Circuits scaling (`wx78_circuits`, 6-slot charge capacity)
        wx.wx78_install_circuit(Wx78CircuitKind::MaxHealth2).unwrap(); // 2 slots, +100 HP
        wx.wx78_install_circuit(Wx78CircuitKind::MaxHunger).unwrap(); // 2 slots, +100 Hunger, 0.8x drain
        wx.wx78_install_circuit(Wx78CircuitKind::MaxSanity).unwrap(); // 2 slots, +100 Sanity, +1/30 san/s
        assert_eq!(wx.wx78.used_circuit_slots(), 6);
        assert!(matches!(
            wx.wx78_install_circuit(Wx78CircuitKind::MaxHealth),
            Err(CharacterError::CircuitSlotBudgetExceeded { used: 6, needed: 1, capacity: 6 })
        ));

        assert_approx(wx.effective_max_health(), 250.0, 1e-5);
        assert_approx(wx.effective_max_hunger(), 250.0, 1e-5);
        assert_approx(wx.effective_max_sanity(), 250.0, 1e-5);
        assert_approx(wx.effective_hunger_drain_mult(), 0.8, 1e-6);

        // MaxSanity circuit passive dapperness when dry
        let ctx_dry = CharacterTickContext::default();
        let d_circuit = wx.step_perks(30.0, &ctx_dry);
        assert_eq!(d_circuit.wx78_spark_ticks, 0);
        assert_approx(d_circuit.sanity_delta, 1.0, 1e-5);

        // Charge loss disables high-slot circuits in LIFO order
        wx.wx78.charge_level = 2;
        assert_eq!(wx.wx78_active_circuits(), vec![Wx78CircuitKind::MaxHealth2]);
        assert_approx(wx.effective_max_health(), 250.0, 1e-5);
        assert_approx(wx.effective_max_hunger(), 150.0, 1e-5);
        assert_approx(wx.effective_hunger_drain_mult(), 1.0, 1e-6);

        // Unplug all circuits and test classic 15-gear upgrade progression to WX78_MAX_* (400/200/300)
        while wx.wx78_unplug_last_circuit().unwrap().is_some() {}
        let mut last = None;
        for _ in 0..15 {
            last = Some(wx.wx78_eat_gear().unwrap());
        }
        let outcome = last.unwrap();
        assert_approx(outcome.health_restored, 75.0, 1e-6);
        assert_eq!(outcome.gears_eaten, 15);
        assert_approx(outcome.new_max_health, 400.0, 1e-5);
        assert_approx(outcome.new_max_hunger, 200.0, 1e-5);
        assert_approx(outcome.new_max_sanity, 300.0, 1e-5);
    }

    #[test]
    fn wickerbottom_science_bonus_insomnia_and_food_spoilage_penalties() {
        let mut wicker = CharacterState::new(CharacterKind::Wickerbottom);
        let wilson = CharacterState::new(CharacterKind::Wilson);

        // Built-in +1 Science tier without Science Machine
        assert_eq!(wicker.effective_tech_tier(TechTier::None), TechTier::ScienceOne);
        assert_eq!(wicker.effective_tech_tier(TechTier::ScienceTwo), TechTier::ScienceTwo);
        assert_eq!(wilson.effective_tech_tier(TechTier::None), TechTier::None);

        // Insomnia: cannot sleep
        assert!(!wicker.can_sleep());
        assert_eq!(wicker.try_sleep(), Err(CharacterError::InsomniaCannotSleep));
        assert!(wilson.can_sleep());
        assert_eq!(wilson.try_sleep(), Ok(()));

        // Stale food multipliers: 0.0 health, 0.333 hunger
        let stale = wicker.evaluate_food_intake(20.0, 30.0, 15.0, FoodFreshness::Stale);
        assert_approx(stale.health_delta, 0.0, 1e-6);
        assert_approx(stale.hunger_delta, 30.0 * 0.333, 1e-5);
        assert_approx(stale.sanity_delta, 0.0, 1e-6);

        // Spoiled food multipliers: 0.0 health, 0.167 hunger, -10.0 sanity
        let spoiled = wicker.evaluate_food_intake(20.0, 30.0, 15.0, FoodFreshness::Spoiled);
        assert_approx(spoiled.health_delta, 0.0, 1e-6);
        assert_approx(spoiled.hunger_delta, 30.0 * 0.167, 1e-5);
        assert_approx(spoiled.sanity_delta, -10.0, 1e-6);

        // Compare against Wilson standard stale/spoiled food multipliers
        let wilson_stale = wilson.evaluate_food_intake(20.0, 30.0, 15.0, FoodFreshness::Stale);
        assert_approx(wilson_stale.health_delta, 20.0 * 0.333, 1e-5);
        assert_approx(wilson_stale.hunger_delta, 30.0 * 0.667, 1e-5);

        // Book of Horticulture uses & sanity cost
        assert_eq!(CharacterKind::Wickerbottom.starting_items(), &["book_horticulture"]);
        for expected_rem in [2u8, 1, 0] {
            let book = wicker.wickerbottom_read_horticulture().unwrap();
            assert_approx(book.sanity_delta, -33.0, 1e-6);
            assert_eq!(book.max_targets, 10);
            assert_eq!(book.remaining_uses, expected_rem);
        }
        assert_eq!(
            wicker.wickerbottom_read_horticulture(),
            Err(CharacterError::BookOutOfUses)
        );
    }

    #[test]
    fn digest_determinism_and_serde_roundtrip_for_all_characters() {
        let mut digests = HashSet::new();
        for kind in CharacterKind::ALL {
            let mut st = CharacterState::new(kind);
            match kind {
                CharacterKind::Wilson => {
                    st.wilson.advance_days(9);
                }
                CharacterKind::Willow => {
                    st.set_lighter_lit(true).unwrap();
                    st.step_perks(12.5, &CharacterTickContext { nearby_fire_count: 2, ..Default::default() });
                }
                CharacterKind::Wolfgang => {
                    st.add_mightiness(40.0).unwrap();
                }
                CharacterKind::Wendy => {
                    st.summon_abigail().unwrap();
                    st.set_abigail_stance(AbigailStance::Aggressive).unwrap();
                    st.step_perks(10.0, &CharacterTickContext { hostile_in_abigail_range: true, ..Default::default() });
                }
                CharacterKind::Wx78 => {
                    st.wx78_eat_gear().unwrap();
                    st.wx78_install_circuit(Wx78CircuitKind::MaxHealth).unwrap();
                    st.wx78_install_circuit(Wx78CircuitKind::MaxSanity).unwrap();
                    st.step_perks(2.5, &CharacterTickContext { is_raining: true, wetness: 70.0, ..Default::default() });
                }
                CharacterKind::Wickerbottom => {
                    st.wickerbottom_read_horticulture().unwrap();
                }
            }

            let d1 = character_state_digest(&st);
            let d2 = st.digest();
            assert_eq!(d1, d2);
            assert!(digests.insert(d1), "digest collision for {kind:?}");

            // Full serde roundtrip preserves exact state & bit-identical digest
            let restored: CharacterState = serde_roundtrip::roundtrip(&st);
            assert_eq!(restored, st);
            assert_eq!(character_state_digest(&restored), d1);

            // Profile serde roundtrip
            let profile = st.profile();
            let restored_profile: CharacterProfile = serde_roundtrip::roundtrip(&profile);
            assert_eq!(restored_profile, profile);
        }

        // Negative zero normalization produces bit-exact digest
        let mut a = CharacterState::new(CharacterKind::Wilson);
        let mut b = CharacterState::new(CharacterKind::Wilson);
        a.wilson.beard_age_seconds = 0.0;
        b.wilson.beard_age_seconds = -0.0;
        assert_eq!(character_state_digest(&a), character_state_digest(&b));
    }

    #[test]
    fn cross_character_action_guards_and_non_finite_inputs_safe() {
        let mut wilson = CharacterState::new(CharacterKind::Wilson);
        assert!(matches!(
            wilson.set_lighter_lit(true),
            Err(CharacterError::UnsupportedCharacterAction { kind: CharacterKind::Wilson, .. })
        ));
        assert!(matches!(
            wilson.add_mightiness(10.0),
            Err(CharacterError::UnsupportedCharacterAction { kind: CharacterKind::Wilson, .. })
        ));
        assert!(matches!(
            wilson.summon_abigail(),
            Err(CharacterError::UnsupportedCharacterAction { kind: CharacterKind::Wilson, .. })
        ));
        assert!(matches!(
            wilson.wx78_eat_gear(),
            Err(CharacterError::UnsupportedCharacterAction { kind: CharacterKind::Wilson, .. })
        ));
        assert!(matches!(
            wilson.wickerbottom_read_horticulture(),
            Err(CharacterError::UnsupportedCharacterAction { kind: CharacterKind::Wilson, .. })
        ));

        let d_before = wilson.digest();
        let out_nan = wilson.step_perks(f32::NAN, &CharacterTickContext::default());
        assert_eq!(out_nan, CharacterTickDelta::default());
        assert_eq!(wilson.digest(), d_before);
    }

    #[test]
    fn willow_lighter_burnout_extinguishes_and_refuel_caps() {
        let mut willow = CharacterState::new(CharacterKind::Willow);
        assert!(willow.set_lighter_lit(true).unwrap());
        let ctx = CharacterTickContext::default();
        let d = willow.step_perks(700.0, &ctx);
        assert_approx(willow.willow.fuel_sec, 0.0, 1e-6);
        assert!(!willow.willow.lit);
        assert_approx(d.light_radius, 0.0, 1e-6);
        assert!(!willow.set_lighter_lit(true).unwrap());

        // Refuel caps at LIGHTER_FUEL (600.0) and allows relighting.
        let fuel = willow.refuel_lighter(999.0).unwrap();
        assert_approx(fuel, tuning::LIGHTER_FUEL as f32, 1e-5);
        assert!(willow.set_lighter_lit(true).unwrap());
        assert_approx(willow.starting_light_radius(), tuning::WILLOW_LIGHTER_LIGHT_RADIUS, 1e-6);
    }

    #[test]
    fn wx78_charge_moisture_drain_and_dry_regeneration() {
        let mut wx = CharacterState::new(CharacterKind::Wx78);
        assert_eq!(wx.wx78.charge_level, 6);

        // 90s wet (>15 moisture) drains 3 charge levels (1 per 30s).
        let ctx_wet = CharacterTickContext {
            is_raining: true,
            wetness: 50.0,
            ..Default::default()
        };
        wx.step_perks(90.0, &ctx_wet);
        assert_eq!(wx.wx78.charge_level, 3);

        // 180s dry regenerates 2 charge levels (1 per 90s).
        let ctx_dry = CharacterTickContext::default();
        wx.step_perks(180.0, &ctx_dry);
        assert_eq!(wx.wx78.charge_level, 5);

        // Another 270s caps cleanly at max_charge_level (6).
        wx.step_perks(270.0, &ctx_dry);
        assert_eq!(wx.wx78.charge_level, 6);
    }

    #[test]
    fn wolfgang_drain_delay_and_sanity_darkness_modifiers() {
        let mut wolf = CharacterState::new(CharacterKind::Wolfgang);
        wolf.add_mightiness(30.0).unwrap(); // 80.0 (Mighty), sets 4.0s drain delay
        assert_approx(wolf.wolfgang.drain_delay_remaining, 4.0, 1e-6);

        let ctx = CharacterTickContext::default();
        wolf.step_perks(3.0, &ctx);
        assert_approx(wolf.wolfgang.mightiness, 80.0, 1e-6);
        assert_approx(wolf.wolfgang.drain_delay_remaining, 1.0, 1e-6);

        // 6s step spends 1s remaining delay + 5s draining at 0.2 * 2.0 = 0.4/s -> -2.0 mightiness.
        wolf.step_perks(6.0, &ctx);
        assert_approx(wolf.wolfgang.mightiness, 78.0, 1e-5);

        // Sanity multipliers: 1.1 normal, 1.1 lighted dark/monster, 1.25 unlit night
        assert_approx(wolf.effective_sanity_drain(-10.0, false, false), -11.0, 1e-5);
        assert_approx(wolf.effective_sanity_drain(-10.0, true, false), -11.0, 1e-5);
        assert_approx(wolf.effective_sanity_drain(-10.0, true, true), -12.5, 1e-5);

        // Rework wimpy hunger mult check
        wolf.add_mightiness(-70.0).unwrap();
        assert_eq!(wolf.wolfgang.form, MightinessForm::Wimpy);
        assert_approx(wolf.wolfgang.rework_wimpy_hunger_drain_mult(), 0.75, 1e-6);
    }

    #[test]
    fn fixed_30hz_stepping_determinism_and_overheat_tick_parity() {
        let dt = 1.0f32 / 30.0;
        let run_sim = |kind: CharacterKind| -> (WorldDigest, f32, f32) {
            let mut st = CharacterState::new(kind);
            if kind == CharacterKind::Willow {
                st.set_lighter_lit(true).unwrap();
            } else if kind == CharacterKind::Wendy {
                st.summon_abigail().unwrap();
            } else if kind == CharacterKind::Wx78 {
                st.wx78_install_circuit(Wx78CircuitKind::MaxSanity).unwrap();
            }
            let ctx = CharacterTickContext {
                nearby_fire_count: 1,
                is_raining: true,
                rain_intensity: 0.4,
                wetness: 30.0,
                is_overheating: true,
                hostile_in_abigail_range: true,
                current_sanity: 40.0,
                ..Default::default()
            };
            let mut total_hp = 0.0f32;
            let mut total_san = 0.0f32;
            for _ in 0..90 {
                let d = st.step_perks(dt, &ctx);
                total_hp += d.health_delta;
                total_san += d.sanity_delta;
            }
            (st.digest(), total_hp, total_san)
        };

        for kind in CharacterKind::ALL {
            let r1 = run_sim(kind);
            let r2 = run_sim(kind);
            assert_eq!(r1, r2, "non-deterministic 30Hz run for {kind:?}");
        }

        // Willow loses less HP from overheating over 3s than Wilson (180s vs 120s kill time).
        let (_, wilson_hp, _) = run_sim(CharacterKind::Wilson);
        let (_, willow_hp, _) = run_sim(CharacterKind::Willow);
        assert!(willow_hp > wilson_hp);
    }

    #[test]
    fn abigail_bond_level_clamps_huge_age_without_u8_wrap() {
        let mut wendy = CharacterState::new(CharacterKind::Wendy);
        wendy.summon_abigail().unwrap();
        wendy.wendy.bond_age_seconds = 1e9;
        let ctx_idle = CharacterTickContext::default();
        wendy.step_perks(1.0, &ctx_idle);
        assert_eq!(wendy.wendy.bond_level, tuning::ABIGAIL_MAX_STAGE as u8);
        assert_approx(wendy.wendy.max_health(), 600.0, 1e-6);
        assert_approx(wendy.wendy.health, 600.0, 1e-6);

        // Exact 255 * ABIGAIL_BOND_LEVELUP_TIME wrap boundary also clamps cleanly.
        let mut wendy_edge = CharacterState::new(CharacterKind::Wendy);
        wendy_edge.summon_abigail().unwrap();
        wendy_edge.wendy.bond_age_seconds = 255.0 * tuning::ABIGAIL_BOND_LEVELUP_TIME as f32;
        wendy_edge.step_perks(1.0, &ctx_idle);
        assert_eq!(wendy_edge.wendy.bond_level, tuning::ABIGAIL_MAX_STAGE as u8);
    }

    #[test]
    fn abigail_summon_guard_preserves_and_ticks_attack_pulse_cooldown() {
        let mut wendy = CharacterState::new(CharacterKind::Wendy);
        wendy.summon_abigail().unwrap();
        let ctx_combat = CharacterTickContext {
            hostile_in_abigail_range: true,
            ..Default::default()
        };
        let d_first = wendy.step_perks(0.5, &ctx_combat);
        assert!(d_first.abigail_pulse_fired);
        assert_approx(
            wendy.wendy.attack_pulse_cooldown,
            tuning::ABIGAIL_DMG_PERIOD as f32,
            1e-6,
        );

        // Re-summoning while already summoned must not reset attack_pulse_cooldown.
        wendy.summon_abigail().unwrap();
        assert_approx(
            wendy.wendy.attack_pulse_cooldown,
            tuning::ABIGAIL_DMG_PERIOD as f32,
            1e-6,
        );
        let d_still_cd = wendy.step_perks(0.5, &ctx_combat);
        assert!(!d_still_cd.abigail_pulse_fired);
        assert_approx(wendy.wendy.attack_pulse_cooldown, 1.0, 1e-6);

        // Rapid dismiss + re-summon preserves remaining cooldown so pulsing cannot bypass ABIGAIL_DMG_PERIOD.
        wendy.dismiss_abigail().unwrap();
        wendy.summon_abigail().unwrap();
        assert_approx(wendy.wendy.attack_pulse_cooldown, 1.0, 1e-6);
        let d_after_cycle = wendy.step_perks(0.5, &ctx_combat);
        assert!(!d_after_cycle.abigail_pulse_fired);
        assert_approx(wendy.wendy.attack_pulse_cooldown, 0.5, 1e-6);

        // Cooldown continues ticking down while dismissed without firing a pulse.
        wendy.dismiss_abigail().unwrap();
        let d_dismissed = wendy.step_perks(0.5, &ctx_combat);
        assert!(!d_dismissed.abigail_pulse_fired);
        assert_approx(wendy.wendy.attack_pulse_cooldown, 0.0, 1e-6);

        // Once the full ABIGAIL_DMG_PERIOD has elapsed, re-summoning can fire again.
        wendy.summon_abigail().unwrap();
        let d_ready = wendy.step_perks(0.1, &ctx_combat);
        assert!(d_ready.abigail_pulse_fired);
        assert_approx(d_ready.abigail_aoe_damage, 30.0, 1e-5);
    }

    #[test]
    fn wolfgang_classic_hunger_mighty_to_wimpy_idempotent_at_100() {
        let mut wolf = CharacterState::new(CharacterKind::Wolfgang);
        assert_eq!(
            wolf.sync_wolfgang_classic_hunger(250.0).unwrap(),
            MightinessForm::Mighty
        );
        // Dropping directly from Mighty to exact WOLFGANG_START_WIMPY_THRESH (100.0)
        // must enter Wimpy in one transition and be strictly idempotent on repeated syncs.
        let changed_first = wolf.wolfgang.sync_from_classic_hunger(100.0);
        assert!(changed_first);
        assert_eq!(wolf.wolfgang.form, MightinessForm::Wimpy);
        let digest_after_first = wolf.digest();

        let changed_second = wolf.wolfgang.sync_from_classic_hunger(100.0);
        assert!(!changed_second);
        assert_eq!(wolf.wolfgang.form, MightinessForm::Wimpy);
        assert_eq!(wolf.digest(), digest_after_first);
    }

    #[test]
    fn wx78_active_circuits_strict_lifo_and_rain_low_wetness_resets_moisture_acc() {
        let mut wx = CharacterState::new(CharacterKind::Wx78);
        // Install [1-slot, 2-slot, 1-slot] = 4 slots total.
        wx.wx78_install_circuit(Wx78CircuitKind::MaxHealth).unwrap();
        wx.wx78_install_circuit(Wx78CircuitKind::MaxHunger).unwrap();
        wx.wx78_install_circuit(Wx78CircuitKind::MaxSanity1).unwrap();

        // At charge 2: MaxHealth (1) fits, MaxHunger (2) cannot fit -> break (true LIFO);
        // MaxSanity1 (installed later) must NOT stay active past the deactivated MaxHunger.
        wx.wx78.charge_level = 2;
        assert_eq!(wx.wx78_active_circuits(), vec![Wx78CircuitKind::MaxHealth]);

        wx.wx78.charge_level = 3;
        assert_eq!(
            wx.wx78_active_circuits(),
            vec![Wx78CircuitKind::MaxHealth, Wx78CircuitKind::MaxHunger]
        );

        wx.wx78.charge_level = 4;
        assert_eq!(
            wx.wx78_active_circuits(),
            vec![
                Wx78CircuitKind::MaxHealth,
                Wx78CircuitKind::MaxHunger,
                Wx78CircuitKind::MaxSanity1,
            ]
        );

        // Rain while wetness <= WX78_MINACCEPTABLEMOISTURE (15.0) resets moisture_charge_accumulator.
        wx.wx78.charge_level = 6;
        let ctx_wet_rain = CharacterTickContext {
            is_raining: true,
            wetness: 50.0,
            ..Default::default()
        };
        wx.step_perks(20.0, &ctx_wet_rain);
        assert_approx(wx.wx78.moisture_charge_accumulator, 20.0, 1e-6);
        assert_eq!(wx.wx78.charge_level, 6);

        let ctx_low_wet_rain = CharacterTickContext {
            is_raining: true,
            wetness: tuning::WX78_MINACCEPTABLEMOISTURE as f32,
            ..Default::default()
        };
        wx.step_perks(1.0, &ctx_low_wet_rain);
        assert_approx(wx.wx78.moisture_charge_accumulator, 0.0, 1e-6);
        assert_eq!(wx.wx78.charge_level, 6);

        // Subsequent 15s at high wetness should not drain a charge (accumulator started at 0.0).
        wx.step_perks(15.0, &ctx_wet_rain);
        assert_approx(wx.wx78.moisture_charge_accumulator, 15.0, 1e-6);
        assert_eq!(wx.wx78.charge_level, 6);
    }
}
