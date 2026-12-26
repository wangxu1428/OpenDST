//! Deterministic pure-Rust Stage 9 (`v2.1`) Full-Roster Extension (18/18 DST Playable Characters).
//!
//! Pairs Stage 6's 6 classic characters (`0..=5` in `crate::characters`) with all 12 remaining
//! official Don't Starve Together playable characters (`6..=17`), aligned verbatim against
//! `.cache/dst_oracle/characters_full.json` and `.cache/dst_oracle/tuning_evaluated.json`.
//!
//! Every state struct implements `Serialize` / `Deserialize` and participates in the
//! SipHash-free 128-bit `DigestHasher` (`digest() -> WorldDigest`, `state_digest() -> u128`).

use crate::characters::CharacterKind;
use crate::digest::{DigestHasher, WorldDigest};
use serde::de::{Error as DeError, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use thiserror::Error;

/// Official DST character tuning constants verified against
/// `.cache/dst_oracle/characters_full.json` and `.cache/dst_oracle/tuning_evaluated.json`.
pub mod tuning_ext {
    // --- Shared ---
    pub const TOTAL_DAY_TIME: f64 = 480.0;
    pub const BASE_HUNGER_RATE: f64 = 75.0 / 480.0; // 0.15625
    pub const BASE_WALK_SPEED: f64 = 4.0;
    pub const BASE_RUN_SPEED: f64 = 6.0;
    pub const BASE_UNARMED_DAMAGE: f64 = 10.0;
    pub const DAPPERNESS_LARGE: f64 = 1.0 / 9.0; // +6.67 sanity / min
    pub const INSULATION_PER_BEARD_BIT: f64 = 15.0;

    // --- Woodie (id=6) ---
    pub const WOODIE_HEALTH: f64 = 150.0;
    pub const WOODIE_HUNGER: f64 = 150.0;
    pub const WOODIE_SANITY: f64 = 200.0;
    pub const WOODIE_CHOP_DRAIN: f64 = -1.5;
    pub const WOODIE_PLANT_TREE_GAIN: f64 = 5.0;
    pub const LUCY_BITE_DAMAGE: f64 = 5.0;
    pub const LUCY_REVERT_TIME: f64 = 90.0;
    pub const BEAVER_ABSORPTION: f64 = 0.25;
    pub const BEAVER_DAMAGE: f64 = 27.200_000_000_000_003;
    pub const BEAVER_DRAIN_TIME: f64 = 15.0;
    pub const BEAVER_GNAW_GAIN: f64 = 1.0;
    pub const BEAVER_RUN_SPEED: f64 = 6.6;
    pub const BEAVER_WOOD_DAMAGE: f64 = 17.0;
    pub const WEREGOOSE_DRAIN_TIME: f64 = 15.0;
    pub const WEREGOOSE_RUN_SPEED: f64 = 8.4;
    pub const WEREMOOSE_ABSORPTION: f64 = 0.9;
    pub const WEREMOOSE_DAMAGE: f64 = 59.5;
    pub const WEREMOOSE_DRAIN_TIME: f64 = 15.0;
    pub const WEREMOOSE_RUN_SPEED: f64 = 5.4;
    pub const WEREMOOSE_TACKLE_SPEED: f64 = 12.0;
    pub const LUCY_CHOP_SPEED_MULT: f32 = 2.0;

    // --- Wes (id=7) ---
    pub const WES_HEALTH: f64 = 75.0;
    pub const WES_HUNGER: f64 = 75.0;
    pub const WES_SANITY: f64 = 75.0;
    pub const WES_DAMAGE_MULT: f64 = 0.75;
    pub const WES_WORKEFFECTIVENESS_MODIFIER: f64 = 0.75;
    pub const WES_HOUND_TARGET_MULT: f64 = 2.0;
    pub const WES_LIGHTNING_TARGET_CHANCE: f64 = 0.6;
    pub const WES_LUCK: f64 = -1.0;
    pub const BALLOON_DAMAGE: f64 = 5.0;
    pub const BALLOON_SPEED_DURATION: f64 = 120.0;
    pub const BALLOON_SANITY_COST: f32 = 5.0;
    pub const WES_HUNGER_DRAIN_MULT: f32 = 1.25;
    pub const WES_COLD_PENALTY_INSULATION: f32 = -15.0;

    // --- Maxwell / Waxwell (id=8) ---
    pub const WAXWELL_HEALTH: f64 = 75.0;
    pub const WAXWELL_HUNGER: f64 = 150.0;
    pub const WAXWELL_SANITY: f64 = 200.0;
    pub const WAXWELL_SHADOW_ITEM_RESISTANCE: f64 = 0.0;
    pub const WAXWELL_PASSIVE_SANITY_PER_SEC: f64 = DAPPERNESS_LARGE;
    pub const WAXWELL_MAX_PUPPETS: usize = 4;
    pub const SHADOW_WORKER_SANITY_RESERVE: f32 = 0.20;
    pub const SHADOW_DUELIST_SANITY_RESERVE: f32 = 0.35;

    // --- Wigfrid / Wathgrithr (id=9) ---
    pub const WATHGRITHR_HEALTH: f64 = 200.0;
    pub const WATHGRITHR_HUNGER: f64 = 120.0;
    pub const WATHGRITHR_SANITY: f64 = 120.0;
    pub const WATHGRITHR_DAMAGE_MULT: f64 = 1.25;
    pub const WATHGRITHR_ABSORPTION: f64 = 0.25;
    pub const WATHGRITHR_BATTLEBORN_BONUS: f64 = 0.25;
    pub const WATHGRITHR_SPEAR_DAMAGE: f64 = 42.5;
    pub const WATHGRITHR_SPEAR_USES: u16 = 200;
    pub const WATHGRITHR_SHIELD_DAMAGE: f64 = 51.0;
    pub const WATHGRITHR_SHIELD_ABSORPTION: f64 = 0.85;
    pub const BATTLESONG_INSTANT_COST: f64 = 16.666_666_666_666_668;
    pub const BATTLESONG_INSTANT_COST_HIGH: f64 = 83.333_333_333_333_33;
    pub const BATTLESONG_HEALTHGAIN_DELTA_SINGER: f64 = 0.5;
    pub const BATTLESONG_SANITYGAIN_DELTA: f64 = 1.0;
    pub const BATTLESONG_NEG_SANITY_AURA_MOD: f64 = 0.5;
    pub const WATHGRITHR_SONG_THRESHOLDS: [f32; 3] = [16.666_666, 50.0, 83.333_336];

    // --- Webber (id=10) ---
    pub const WEBBER_HEALTH: f64 = 175.0;
    pub const WEBBER_HUNGER: f64 = 175.0;
    pub const WEBBER_SANITY: f64 = 100.0;
    pub const WEBBER_BEARD_INSULATION_FACTOR: f64 = 0.75;
    pub const WEBBER_BEARD_STAGE_DAYS: [u16; 3] = [3, 6, 9];
    pub const WEBBER_BEARD_STAGE_SILK: [u16; 3] = [1, 3, 6];

    // --- Winona (id=11) ---
    pub const WINONA_HEALTH: f64 = 150.0;
    pub const WINONA_HUNGER: f64 = 150.0;
    pub const WINONA_SANITY: f64 = 200.0;
    pub const WINONA_FAST_CRAFT_SEC: f32 = 0.5;
    pub const WINONA_CATAPULT_DAMAGE: f64 = 42.5;
    pub const WINONA_CATAPULT_DAMAGETYPE_MULT: f64 = 1.1;
    pub const WINONA_CATAPULT_HEALTH: f64 = 400.0;
    pub const WINONA_CATAPULT_HEALTH_REGEN: f64 = 8.333_333_333_333_334;
    pub const WINONA_BATTERY_LOW_MAX_FUEL_TIME: f64 = 180.0;
    pub const WINONA_BATTERY_HIGH_MAX_FUEL_TIME: f64 = 2880.0;
    pub const WINONA_BATTERY_LOW_FUEL_RATE_MULT: f64 = 0.375;

    // --- Warly (id=12) ---
    pub const WARLY_HEALTH: f64 = 150.0;
    pub const WARLY_HUNGER: f64 = 250.0;
    pub const WARLY_SANITY: f64 = 200.0;
    pub const WARLY_HUNGER_RATE_MODIFIER: f64 = 1.2;
    pub const WARLY_SAME_OLD_COOLDOWN: f64 = 960.0; // 2 DST days
    pub const SPICE_CHILI_DAMAGE_MULT: f32 = 1.20;
    pub const SPICE_GARLIC_DAMAGE_TAKEN_MULT: f32 = 0.67;
    pub const SPICE_SUGAR_WORK_MULT: f32 = 2.0;
    pub const SPICE_SALT_HEAL_MULT: f32 = 1.25;

    // --- Wortox (id=13) ---
    pub const WORTOX_HEALTH: f64 = 200.0;
    pub const WORTOX_HUNGER: f64 = 175.0;
    pub const WORTOX_SANITY: f64 = 150.0;
    pub const WORTOX_FOOD_MULT: f64 = 0.5;
    pub const WORTOX_MAX_SOULS: u8 = 20;
    pub const WORTOX_SANITY_AURA_MULT: f64 = 0.5;
    pub const WORTOX_SOULHEAL_MINIMUM_HEAL: f64 = 5.0;
    pub const WORTOX_SOULHEAL_BASE_HEAL: f32 = 20.0;
    pub const WORTOX_SOULHEAL_LOSS_PER_PLAYER: f64 = 2.0;
    pub const WORTOX_FREEHOP_HOPSPERSOUL: u8 = 2;
    pub const WORTOX_FREEHOP_TIMELIMIT: f64 = 5.0;
    pub const WORTOX_EAT_SOUL_HUNGER: f32 = 18.75;
    pub const WORTOX_EAT_SOUL_SANITY: f32 = -5.0;
    pub const WORTOX_OVERLOAD_SANITY_PENALTY: f32 = -5.0;

    // --- Wormwood (id=14) ---
    pub const WORMWOOD_HEALTH: f64 = 150.0;
    pub const WORMWOOD_HUNGER: f64 = 150.0;
    pub const WORMWOOD_SANITY: f64 = 200.0;
    pub const WORMWOOD_FIRE_DAMAGE: f64 = 1.25;
    pub const WORMWOOD_COMPOST_HEALOVERTIME_HEALTH: f64 = 2.0;
    pub const WORMWOOD_COMPOST_HEALOVERTIME_TICK: f64 = 2.0;
    pub const WORMWOOD_COMPOST_WRAP_DURATION_SEC: f32 = 16.0;
    pub const WORMWOOD_BLOOM_STAGE_DURATION: f64 = 480.0;
    pub const WORMWOOD_BLOOM_FULL_DURATION: f64 = 1440.0;
    pub const WORMWOOD_FULL_BLOOM_SPEED_MULT: f32 = 1.20;
    pub const WORMWOOD_PLANT_SEED_SANITY: f32 = 10.0;
    pub const WORMWOOD_CHOP_TREE_SANITY: f32 = -5.0;

    // --- Wurt (id=15) ---
    pub const WURT_HEALTH: f64 = 150.0;
    pub const WURT_HUNGER: f64 = 200.0;
    pub const WURT_SANITY: f64 = 150.0;
    pub const WURT_HEALTH_KINGBONUS: f64 = 250.0;
    pub const WURT_HUNGER_KINGBONUS: f64 = 250.0;
    pub const WURT_SANITY_KINGBONUS: f64 = 200.0;
    pub const WURT_VEGGIE_HUNGER_MULT: f32 = 4.0 / 3.0; // +33%
    pub const WURT_MARSH_SPEED_MULT: f32 = 1.30;

    // --- Walter (id=16) ---
    pub const WALTER_HEALTH: f64 = 130.0;
    pub const WALTER_HUNGER: f64 = 110.0;
    pub const WALTER_SANITY: f64 = 200.0;
    pub const WALTER_SANITY_DAMAGE_RATE: f64 = 2.0;
    pub const WALTER_SANITY_DAMAGE_OVERTIME_RATE: f64 = 1.0;
    pub const WALTER_SANITY_HEALTH_DRAIN: f64 = 0.2;
    pub const WALTERHAT_SANITY_DAMAGE_PROTECTION: f64 = 0.5;
    pub const WOBY_SMALL_HUNGER: f64 = 50.0;
    pub const WOBY_BIG_HUNGER: f64 = 50.0;
    pub const WOBY_BIG_HUNGER_RATE: f64 = 0.041_666_666_666_666_664;
    pub const WOBY_FORCE_TRANSFORM_HUNGER: f64 = 5.0;
    pub const SLINGSHOT_AMMO_DAMAGE_ROCKS: f64 = 17.0;
    pub const SLINGSHOT_AMMO_DAMAGE_GOLD: f64 = 34.0;
    pub const SLINGSHOT_AMMO_DAMAGE_MARBLE: f64 = 51.0;
    pub const SLINGSHOT_AMMO_DAMAGE_SLOW: f64 = 17.0;
    pub const SLINGSHOT_AMMO_FREEZE_COLDNESS: f64 = 2.0;

    // --- Wanda (id=17) ---
    pub const WANDA_OLDAGER: f64 = 60.0;
    pub const WANDA_HUNGER: f64 = 175.0;
    pub const WANDA_SANITY: f64 = 200.0;
    pub const WANDA_MIN_YEARS_OLD: f64 = 20.0;
    pub const WANDA_MAX_YEARS_OLD: f64 = 80.0;
    pub const WANDA_AGE_THRESHOLD_YOUNG: f64 = 0.75;
    pub const WANDA_AGE_THRESHOLD_OLD: f64 = 0.25;
    pub const WANDA_REGULAR_DAMAGE_YOUNG: f64 = 1.0;
    pub const WANDA_REGULAR_DAMAGE_NORMAL: f64 = 1.0;
    pub const WANDA_REGULAR_DAMAGE_OLD: f64 = 0.5;
    pub const WANDA_SHADOW_DAMAGE_YOUNG: f64 = 1.0;
    pub const WANDA_SHADOW_DAMAGE_NORMAL: f64 = 1.2;
    pub const WANDA_SHADOW_DAMAGE_OLD: f64 = 1.75;
    pub const WANDA_WARP_DIST_YOUNG: f64 = 8.0;
    pub const WANDA_WARP_DIST_NORMAL: f64 = 4.0;
    pub const WANDA_WARP_DIST_OLD: f64 = 2.0;
    pub const OLDAGE_HEALTH_SCALE: f64 = 0.4;
    pub const POCKETWATCH_HEAL_COOLDOWN: f64 = 120.0;
    pub const POCKETWATCH_HEAL_HEALING: f64 = 20.0;
    pub const POCKETWATCH_WARP_COOLDOWN: f64 = 2.0;
    pub const POCKETWATCH_RECALL_COOLDOWN: f64 = 480.0;
    pub const POCKETWATCH_SHADOW_DAMAGE: f64 = 81.6;
}

macro_rules! ext_numeric_enum {
    ($name:ident { $($variant:ident = $val:expr),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[repr(u8)]
        pub enum $name {
            $($variant = $val),+
        }

        impl $name {
            pub const fn as_u8(self) -> u8 {
                self as u8
            }

            pub const fn from_u8(v: u8) -> Option<Self> {
                match v {
                    $($val => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_u8(self.as_u8())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct NumVisitor;
                impl<'de> Visitor<'de> for NumVisitor {
                    type Value = $name;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        write!(f, "valid u8 discriminant for {}", stringify!($name))
                    }
                    fn visit_u64<E: DeError>(self, v: u64) -> Result<Self::Value, E> {
                        let byte = u8::try_from(v)
                            .map_err(|_| DeError::custom(format!("{} out of range: {v}", stringify!($name))))?;
                        $name::from_u8(byte)
                            .ok_or_else(|| DeError::custom(format!("unknown {} value: {byte}", stringify!($name))))
                    }
                }
                d.deserialize_u8(NumVisitor)
            }
        }
    };
}

ext_numeric_enum!(FullRosterId {
    Wilson = 0,
    Willow = 1,
    Wolfgang = 2,
    Wendy = 3,
    Wx78 = 4,
    Wickerbottom = 5,
    Woodie = 6,
    Wes = 7,
    Maxwell = 8,
    Wigfrid = 9,
    Webber = 10,
    Winona = 11,
    Warly = 12,
    Wortox = 13,
    Wormwood = 14,
    Wurt = 15,
    Walter = 16,
    Wanda = 17,
});

impl Default for FullRosterId {
    fn default() -> Self {
        Self::Wilson
    }
}

impl FullRosterId {
    /// Complete 18/18 official DST playable roster.
    pub const ALL: [FullRosterId; 18] = [
        Self::Wilson,
        Self::Willow,
        Self::Wolfgang,
        Self::Wendy,
        Self::Wx78,
        Self::Wickerbottom,
        Self::Woodie,
        Self::Wes,
        Self::Maxwell,
        Self::Wigfrid,
        Self::Webber,
        Self::Winona,
        Self::Warly,
        Self::Wortox,
        Self::Wormwood,
        Self::Wurt,
        Self::Walter,
        Self::Wanda,
    ];

    /// The 12 characters added in Stage 9 (`v2.1`).
    pub const EXTENDED_ALL: [FullRosterId; 12] = [
        Self::Woodie,
        Self::Wes,
        Self::Maxwell,
        Self::Wigfrid,
        Self::Webber,
        Self::Winona,
        Self::Warly,
        Self::Wortox,
        Self::Wormwood,
        Self::Wurt,
        Self::Walter,
        Self::Wanda,
    ];

    pub const fn prefab_name(self) -> &'static str {
        match self {
            Self::Wilson => "wilson",
            Self::Willow => "willow",
            Self::Wolfgang => "wolfgang",
            Self::Wendy => "wendy",
            Self::Wx78 => "wx78",
            Self::Wickerbottom => "wickerbottom",
            Self::Woodie => "woodie",
            Self::Wes => "wes",
            Self::Maxwell => "waxwell",
            Self::Wigfrid => "wathgrithr",
            Self::Webber => "webber",
            Self::Winona => "winona",
            Self::Warly => "warly",
            Self::Wortox => "wortox",
            Self::Wormwood => "wormwood",
            Self::Wurt => "wurt",
            Self::Walter => "walter",
            Self::Wanda => "wanda",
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
            Self::Woodie => "Woodie",
            Self::Wes => "Wes",
            Self::Maxwell => "Maxwell",
            Self::Wigfrid => "Wigfrid",
            Self::Webber => "Webber",
            Self::Winona => "Winona",
            Self::Warly => "Warly",
            Self::Wortox => "Wortox",
            Self::Wormwood => "Wormwood",
            Self::Wurt => "Wurt",
            Self::Walter => "Walter",
            Self::Wanda => "Wanda",
        }
    }

    pub fn from_prefab_name(name: &str) -> Option<Self> {
        let lower = name.to_ascii_lowercase();
        match lower.as_str() {
            "wilson" => Some(Self::Wilson),
            "willow" => Some(Self::Willow),
            "wolfgang" => Some(Self::Wolfgang),
            "wendy" => Some(Self::Wendy),
            "wx78" | "wx-78" => Some(Self::Wx78),
            "wickerbottom" => Some(Self::Wickerbottom),
            "woodie" => Some(Self::Woodie),
            "wes" => Some(Self::Wes),
            "waxwell" | "maxwell" => Some(Self::Maxwell),
            "wathgrithr" | "wigfrid" => Some(Self::Wigfrid),
            "webber" => Some(Self::Webber),
            "winona" => Some(Self::Winona),
            "warly" => Some(Self::Warly),
            "wortox" => Some(Self::Wortox),
            "wormwood" => Some(Self::Wormwood),
            "wurt" => Some(Self::Wurt),
            "walter" => Some(Self::Walter),
            "wanda" => Some(Self::Wanda),
            _ => None,
        }
    }

    pub const fn is_stage6(self) -> bool {
        self.as_u8() <= 5
    }

    pub const fn is_extended(self) -> bool {
        self.as_u8() >= 6
    }

    pub const fn to_stage6_kind(self) -> Option<CharacterKind> {
        match self {
            Self::Wilson => Some(CharacterKind::Wilson),
            Self::Willow => Some(CharacterKind::Willow),
            Self::Wolfgang => Some(CharacterKind::Wolfgang),
            Self::Wendy => Some(CharacterKind::Wendy),
            Self::Wx78 => Some(CharacterKind::Wx78),
            Self::Wickerbottom => Some(CharacterKind::Wickerbottom),
            _ => None,
        }
    }

    pub const fn from_stage6_kind(kind: CharacterKind) -> Self {
        match kind {
            CharacterKind::Wilson => Self::Wilson,
            CharacterKind::Willow => Self::Willow,
            CharacterKind::Wolfgang => Self::Wolfgang,
            CharacterKind::Wendy => Self::Wendy,
            CharacterKind::Wx78 => Self::Wx78,
            CharacterKind::Wickerbottom => Self::Wickerbottom,
        }
    }
}

/// Oracle-verified base specification mirroring `characters_full.json`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterOracleSpec {
    pub id: FullRosterId,
    pub prefab_id: &'static str,
    pub prefab_path: &'static str,
    pub health: f64,
    pub hunger: f64,
    pub sanity: f64,
    pub hunger_rate: f64,
    pub damage_mult: f64,
    pub base_unarmed_damage: f64,
    pub walk_speed: f64,
    pub run_speed: f64,
}

const fn make_spec(
    id: FullRosterId,
    prefab_id: &'static str,
    prefab_path: &'static str,
    health: f64,
    hunger: f64,
    sanity: f64,
    damage_mult: f64,
) -> CharacterOracleSpec {
    CharacterOracleSpec {
        id,
        prefab_id,
        prefab_path,
        health,
        hunger,
        sanity,
        hunger_rate: tuning_ext::BASE_HUNGER_RATE,
        damage_mult,
        base_unarmed_damage: tuning_ext::BASE_UNARMED_DAMAGE,
        walk_speed: tuning_ext::BASE_WALK_SPEED,
        run_speed: tuning_ext::BASE_RUN_SPEED,
    }
}

pub const ALL_ORACLE_SPECS: [CharacterOracleSpec; 18] = [
    make_spec(FullRosterId::Wilson, "wilson", "scripts/prefabs/wilson.lua", 150.0, 150.0, 200.0, 1.0),
    make_spec(FullRosterId::Willow, "willow", "scripts/prefabs/willow.lua", 150.0, 150.0, 120.0, 1.0),
    make_spec(FullRosterId::Wolfgang, "wolfgang", "scripts/prefabs/wolfgang.lua", 200.0, 200.0, 200.0, 1.0),
    make_spec(FullRosterId::Wendy, "wendy", "scripts/prefabs/wendy.lua", 150.0, 150.0, 200.0, 0.75),
    make_spec(FullRosterId::Wx78, "wx78", "scripts/prefabs/wx78.lua", 100.0, 100.0, 100.0, 1.0),
    make_spec(FullRosterId::Wickerbottom, "wickerbottom", "scripts/prefabs/wickerbottom.lua", 125.0, 150.0, 250.0, 1.0),
    make_spec(FullRosterId::Woodie, "woodie", "scripts/prefabs/woodie.lua", 150.0, 150.0, 200.0, 1.0),
    make_spec(FullRosterId::Wes, "wes", "scripts/prefabs/wes.lua", 75.0, 75.0, 75.0, 0.75),
    make_spec(FullRosterId::Maxwell, "waxwell", "scripts/prefabs/waxwell.lua", 75.0, 150.0, 200.0, 1.0),
    make_spec(FullRosterId::Wigfrid, "wathgrithr", "scripts/prefabs/wathgrithr.lua", 200.0, 120.0, 120.0, 1.25),
    make_spec(FullRosterId::Webber, "webber", "scripts/prefabs/webber.lua", 175.0, 175.0, 100.0, 1.0),
    make_spec(FullRosterId::Winona, "winona", "scripts/prefabs/winona.lua", 150.0, 150.0, 200.0, 1.0),
    make_spec(FullRosterId::Warly, "warly", "scripts/prefabs/warly.lua", 150.0, 250.0, 200.0, 1.0),
    make_spec(FullRosterId::Wortox, "wortox", "scripts/prefabs/wortox.lua", 200.0, 175.0, 150.0, 1.0),
    make_spec(FullRosterId::Wormwood, "wormwood", "scripts/prefabs/wormwood.lua", 150.0, 150.0, 200.0, 1.0),
    make_spec(FullRosterId::Wurt, "wurt", "scripts/prefabs/wurt.lua", 150.0, 200.0, 150.0, 1.0),
    make_spec(FullRosterId::Walter, "walter", "scripts/prefabs/walter.lua", 130.0, 110.0, 200.0, 1.0),
    make_spec(FullRosterId::Wanda, "wanda", "scripts/prefabs/wanda.lua", 60.0, 175.0, 200.0, 1.0),
];

/// Returns the oracle-aligned base vital & speed spec for any of the 18 DST characters.
pub const fn oracle_spec(id: FullRosterId) -> CharacterOracleSpec {
    ALL_ORACLE_SPECS[id.as_u8() as usize]
}

#[derive(Debug, Clone, PartialEq, Error)]
pub enum ExtCharacterError {
    #[error("character mismatch: expected {expected:?}, got {actual:?}")]
    WrongCharacter {
        expected: FullRosterId,
        actual: FullRosterId,
    },
    #[error("invalid argument: {0}")]
    InvalidArgument(&'static str),
    #[error("insufficient resource: {0}")]
    InsufficientResource(&'static str),
    #[error("action {action} on cooldown ({remaining_sec:.2}s left)")]
    OnCooldown {
        action: &'static str,
        remaining_sec: f32,
    },
    #[error("{character:?} dietary restriction: {reason}")]
    DietaryViolation {
        character: FullRosterId,
        reason: &'static str,
    },
    #[error("winona power grid is offline")]
    PowerOffline,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FoodEvalResult {
    pub health_delta: f32,
    pub hunger_delta: f32,
    pub sanity_delta: f32,
    pub memory_multiplier: f32,
}

// =========================================================================
// 1. Woodie (id=6)
// =========================================================================

ext_numeric_enum!(WoodieForm {
    Normal = 0,
    Werebeaver = 1,
    Weregoose = 2,
    Weremoose = 3,
});

impl Default for WoodieForm {
    fn default() -> Self {
        Self::Normal
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WoodieState {
    pub form: WoodieForm,
    pub weremeter: f32,
    pub lucy_equipped: bool,
    pub can_walk_water: bool,
    pub night_vision: bool,
    pub transformations: u32,
    pub trees_chopped: u32,
    pub trees_planted: u32,
}

impl Default for WoodieState {
    fn default() -> Self {
        Self {
            form: WoodieForm::Normal,
            weremeter: 100.0,
            lucy_equipped: true,
            can_walk_water: false,
            night_vision: false,
            transformations: 0,
            trees_chopped: 0,
            trees_planted: 0,
        }
    }
}

impl WoodieState {
    pub fn transform_idol(&mut self, form: WoodieForm) -> Result<(), ExtCharacterError> {
        if form == WoodieForm::Normal {
            self.revert_to_human();
            return Ok(());
        }
        self.form = form;
        self.weremeter = 100.0;
        self.can_walk_water = form == WoodieForm::Weregoose;
        self.night_vision = form == WoodieForm::Werebeaver;
        self.transformations = self.transformations.saturating_add(1);
        Ok(())
    }

    pub fn revert_to_human(&mut self) {
        self.form = WoodieForm::Normal;
        self.weremeter = 100.0;
        self.can_walk_water = false;
        self.night_vision = false;
    }

    /// Returns `(chopping_speed_mult, sanity_delta, weremeter_delta)`.
    pub fn chop_tree(&mut self) -> (f32, f32, f32) {
        self.trees_chopped = self.trees_chopped.saturating_add(1);
        match self.form {
            WoodieForm::Normal => {
                let speed = if self.lucy_equipped {
                    tuning_ext::LUCY_CHOP_SPEED_MULT
                } else {
                    1.0
                };
                (speed, tuning_ext::WOODIE_CHOP_DRAIN as f32, 0.0)
            }
            WoodieForm::Werebeaver => {
                let gain = tuning_ext::BEAVER_GNAW_GAIN as f32;
                self.weremeter = (self.weremeter + gain).clamp(0.0, 100.0);
                (3.0, 0.0, gain)
            }
            _ => (1.0, 0.0, 0.0),
        }
    }

    pub fn plant_tree(&mut self) -> f32 {
        self.trees_planted = self.trees_planted.saturating_add(1);
        tuning_ext::WOODIE_PLANT_TREE_GAIN as f32
    }

    pub const fn incoming_damage_mult(&self) -> f32 {
        match self.form {
            WoodieForm::Normal | WoodieForm::Weregoose => 1.0,
            WoodieForm::Werebeaver => 1.0 - tuning_ext::BEAVER_ABSORPTION as f32,
            WoodieForm::Weremoose => 1.0 - tuning_ext::WEREMOOSE_ABSORPTION as f32,
        }
    }

    pub const fn run_speed(&self) -> f32 {
        match self.form {
            WoodieForm::Normal => tuning_ext::BASE_RUN_SPEED as f32,
            WoodieForm::Werebeaver => tuning_ext::BEAVER_RUN_SPEED as f32,
            WoodieForm::Weregoose => tuning_ext::WEREGOOSE_RUN_SPEED as f32,
            WoodieForm::Weremoose => tuning_ext::WEREMOOSE_RUN_SPEED as f32,
        }
    }

    pub const fn attack_damage(&self) -> f32 {
        match self.form {
            WoodieForm::Normal => tuning_ext::BASE_UNARMED_DAMAGE as f32,
            WoodieForm::Werebeaver => tuning_ext::BEAVER_DAMAGE as f32,
            WoodieForm::Weregoose => tuning_ext::BASE_UNARMED_DAMAGE as f32,
            WoodieForm::Weremoose => tuning_ext::WEREMOOSE_DAMAGE as f32,
        }
    }
}

// =========================================================================
// 2. Wes (id=7)
// =========================================================================

ext_numeric_enum!(BalloonKind {
    Party = 0,
    Taunt = 1,
    Speed = 2,
});

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WesState {
    pub balloons_crafted: u32,
    pub active_balloons: u32,
    pub taunt_balloons: u32,
    pub speed_balloons: u32,
    pub speed_buff_remaining_sec: f32,
}

impl Default for WesState {
    fn default() -> Self {
        Self {
            balloons_crafted: 0,
            active_balloons: 0,
            taunt_balloons: 0,
            speed_balloons: 0,
            speed_buff_remaining_sec: 0.0,
        }
    }
}

impl WesState {
    pub fn craft_balloon(
        &mut self,
        kind: BalloonKind,
        current_sanity: f32,
    ) -> Result<f32, ExtCharacterError> {
        if current_sanity < tuning_ext::BALLOON_SANITY_COST {
            return Err(ExtCharacterError::InsufficientResource("sanity for balloon"));
        }
        self.balloons_crafted = self.balloons_crafted.saturating_add(1);
        self.active_balloons = self.active_balloons.saturating_add(1);
        match kind {
            BalloonKind::Party => {}
            BalloonKind::Taunt => self.taunt_balloons = self.taunt_balloons.saturating_add(1),
            BalloonKind::Speed => {
                self.speed_balloons = self.speed_balloons.saturating_add(1);
                self.speed_buff_remaining_sec = tuning_ext::BALLOON_SPEED_DURATION as f32;
            }
        }
        Ok(-tuning_ext::BALLOON_SANITY_COST)
    }

    pub fn pop_balloon(&mut self, kind: BalloonKind) -> Result<f32, ExtCharacterError> {
        if self.active_balloons == 0 {
            return Err(ExtCharacterError::InsufficientResource("active balloon"));
        }
        self.active_balloons -= 1;
        match kind {
            BalloonKind::Party => {}
            BalloonKind::Taunt => self.taunt_balloons = self.taunt_balloons.saturating_sub(1),
            BalloonKind::Speed => self.speed_balloons = self.speed_balloons.saturating_sub(1),
        }
        Ok(tuning_ext::BALLOON_DAMAGE as f32)
    }

    pub const fn damage_mult(&self) -> f32 {
        tuning_ext::WES_DAMAGE_MULT as f32
    }

    pub const fn hunger_drain_mult(&self) -> f32 {
        tuning_ext::WES_HUNGER_DRAIN_MULT
    }

    pub const fn cold_insulation_penalty(&self) -> f32 {
        tuning_ext::WES_COLD_PENALTY_INSULATION
    }

    pub const fn work_effectiveness(&self) -> f32 {
        tuning_ext::WES_WORKEFFECTIVENESS_MODIFIER as f32
    }
}

// =========================================================================
// 3. Maxwell / Waxwell (id=8)
// =========================================================================

ext_numeric_enum!(ShadowPuppetKind {
    ShadowLogger = 0,
    ShadowMiner = 1,
    ShadowDuelist = 2,
});

impl ShadowPuppetKind {
    pub const fn sanity_reserve_fraction(self) -> f32 {
        match self {
            Self::ShadowLogger | Self::ShadowMiner => tuning_ext::SHADOW_WORKER_SANITY_RESERVE,
            Self::ShadowDuelist => tuning_ext::SHADOW_DUELIST_SANITY_RESERVE,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MaxwellState {
    pub puppets: Vec<ShadowPuppetKind>,
    pub codex_casts: u32,
}

impl MaxwellState {
    pub fn reserved_sanity_fraction(&self) -> f32 {
        let sum: f32 = self.puppets.iter().map(|p| p.sanity_reserve_fraction()).sum();
        sum.clamp(0.0, 0.95)
    }

    pub fn effective_max_sanity(&self, base_max_sanity: f32) -> f32 {
        (base_max_sanity * (1.0 - self.reserved_sanity_fraction())).max(0.0)
    }

    pub fn summon_puppet(&mut self, kind: ShadowPuppetKind) -> Result<f32, ExtCharacterError> {
        if self.puppets.len() >= tuning_ext::WAXWELL_MAX_PUPPETS {
            return Err(ExtCharacterError::InsufficientResource("shadow puppet cap"));
        }
        let next_reserve = self.reserved_sanity_fraction() + kind.sanity_reserve_fraction();
        if next_reserve > 0.95 + 1e-5 {
            return Err(ExtCharacterError::InsufficientResource("max sanity capacity"));
        }
        self.puppets.push(kind);
        self.codex_casts = self.codex_casts.saturating_add(1);
        Ok(self.reserved_sanity_fraction())
    }

    pub fn dismiss_puppet(&mut self, kind: ShadowPuppetKind) -> bool {
        if let Some(idx) = self.puppets.iter().position(|&p| p == kind) {
            self.puppets.remove(idx);
            true
        } else {
            false
        }
    }

    pub fn dismiss_all_puppets(&mut self) -> usize {
        let n = self.puppets.len();
        self.puppets.clear();
        n
    }

    pub const fn passive_sanity_regen_per_min(&self) -> f32 {
        (tuning_ext::WAXWELL_PASSIVE_SANITY_PER_SEC * 60.0) as f32
    }
}

// =========================================================================
// 4. Wigfrid / Wathgrithr (id=9)
// =========================================================================

ext_numeric_enum!(InspirationSong {
    HeartrendingBallad = 0,
    ClearmindedCadenza = 1,
    BelCantoOfCourage = 2,
});

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WigfridState {
    pub inspiration: f32,
    pub active_songs: [Option<InspirationSong>; 3],
    pub battle_spear_uses: u16,
    pub battle_helm_durability: f32,
    pub leech_total_health: f32,
    pub leech_total_sanity: f32,
}

impl Default for WigfridState {
    fn default() -> Self {
        Self {
            inspiration: 0.0,
            active_songs: [None, None, None],
            battle_spear_uses: tuning_ext::WATHGRITHR_SPEAR_USES,
            battle_helm_durability: 1.0,
            leech_total_health: 0.0,
            leech_total_sanity: 0.0,
        }
    }
}

impl WigfridState {
    pub const fn can_eat(&self, is_meat: bool) -> bool {
        is_meat
    }

    pub fn validate_diet(&self, is_meat: bool) -> Result<(), ExtCharacterError> {
        if is_meat {
            Ok(())
        } else {
            Err(ExtCharacterError::DietaryViolation {
                character: FullRosterId::Wigfrid,
                reason: "carnivore only",
            })
        }
    }

    /// Battle leech on hit: returns `(health_leech, sanity_leech, inspiration_gain)`.
    pub fn on_attack_hit(&mut self, damage_dealt: f32, target_max_hp: f32) -> (f32, f32, f32) {
        let clamped_dmg = damage_dealt.max(0.0);
        let ratio = if target_max_hp > 0.0 {
            (clamped_dmg / target_max_hp).min(1.0)
        } else {
            0.0
        };
        let bonus = tuning_ext::WATHGRITHR_BATTLEBORN_BONUS as f32;
        let hp_leech = clamped_dmg * bonus * 0.25;
        let sanity_leech = hp_leech;
        let inspiration_gain = (ratio * 12.0).max(1.5);
        self.leech_total_health += hp_leech;
        self.leech_total_sanity += sanity_leech;
        self.inspiration = (self.inspiration + inspiration_gain).clamp(0.0, 100.0);
        if self.battle_spear_uses > 0 {
            self.battle_spear_uses -= 1;
        }
        (hp_leech, sanity_leech, inspiration_gain)
    }

    pub fn set_song_slot(
        &mut self,
        slot: usize,
        song: Option<InspirationSong>,
    ) -> Result<(), ExtCharacterError> {
        if slot >= 3 {
            return Err(ExtCharacterError::InvalidArgument("song slot must be 0..3"));
        }
        if song.is_some() && self.inspiration + 1e-4 < tuning_ext::WATHGRITHR_SONG_THRESHOLDS[slot] {
            return Err(ExtCharacterError::InsufficientResource("inspiration for song slot"));
        }
        self.active_songs[slot] = song;
        Ok(())
    }

    pub fn active_song_count(&self) -> usize {
        self.active_songs.iter().filter(|s| s.is_some()).count()
    }

    pub const fn incoming_damage_mult(&self) -> f32 {
        1.0 - tuning_ext::WATHGRITHR_ABSORPTION as f32
    }

    pub const fn attack_damage_mult(&self) -> f32 {
        tuning_ext::WATHGRITHR_DAMAGE_MULT as f32
    }
}

// =========================================================================
// 5. Webber (id=10)
// =========================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WebberState {
    pub silk_beard_age_seconds: f32,
    pub befriended_spiders: u16,
    pub spider_neutral: bool,
    pub monster_meat_eaten: u32,
}

impl Default for WebberState {
    fn default() -> Self {
        Self {
            silk_beard_age_seconds: 0.0,
            befriended_spiders: 0,
            spider_neutral: true,
            monster_meat_eaten: 0,
        }
    }
}

impl WebberState {
    pub fn beard_stage(&self) -> u8 {
        let days = (self.silk_beard_age_seconds / tuning_ext::TOTAL_DAY_TIME as f32).floor() as u16;
        if days >= tuning_ext::WEBBER_BEARD_STAGE_DAYS[2] {
            3
        } else if days >= tuning_ext::WEBBER_BEARD_STAGE_DAYS[1] {
            2
        } else if days >= tuning_ext::WEBBER_BEARD_STAGE_DAYS[0] {
            1
        } else {
            0
        }
    }

    pub fn beard_insulation(&self) -> f32 {
        let stage = self.beard_stage();
        let bits = match stage {
            1 => 1.0,
            2 => 3.0,
            3 => 9.0,
            _ => 0.0,
        };
        bits * (tuning_ext::INSULATION_PER_BEARD_BIT * tuning_ext::WEBBER_BEARD_INSULATION_FACTOR)
            as f32
    }

    pub fn shave_beard(&mut self) -> Result<u16, ExtCharacterError> {
        let stage = self.beard_stage();
        if stage == 0 {
            return Err(ExtCharacterError::InsufficientResource("silk beard not grown"));
        }
        let silk = tuning_ext::WEBBER_BEARD_STAGE_SILK[(stage - 1) as usize];
        self.silk_beard_age_seconds = 0.0;
        Ok(silk)
    }

    pub fn befriend_spider(&mut self, count: u16) {
        self.befriended_spiders = self.befriended_spiders.saturating_add(count);
    }

    pub fn evaluate_food(
        &mut self,
        is_monster_meat: bool,
        base_hp: f32,
        base_hunger: f32,
        base_sanity: f32,
    ) -> FoodEvalResult {
        if is_monster_meat {
            self.monster_meat_eaten = self.monster_meat_eaten.saturating_add(1);
            FoodEvalResult {
                health_delta: base_hp.max(0.0),
                hunger_delta: base_hunger.max(0.0),
                sanity_delta: base_sanity.max(0.0),
                memory_multiplier: 1.0,
            }
        } else {
            FoodEvalResult {
                health_delta: base_hp,
                hunger_delta: base_hunger,
                sanity_delta: base_sanity,
                memory_multiplier: 1.0,
            }
        }
    }
}

// =========================================================================
// 6. Winona (id=11)
// =========================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WinonaState {
    pub charlie_first_hit_shield: bool,
    pub charlie_shield_blocked_count: u32,
    pub tape_repairs: u32,
    pub catapult_count: u16,
    pub catapult_hp: f32,
    pub generator_online: bool,
    pub generator_high_tier: bool,
    pub generator_fuel_sec: f32,
}

impl Default for WinonaState {
    fn default() -> Self {
        Self {
            charlie_first_hit_shield: true,
            charlie_shield_blocked_count: 0,
            tape_repairs: 0,
            catapult_count: 0,
            catapult_hp: tuning_ext::WINONA_CATAPULT_HEALTH as f32,
            generator_online: false,
            generator_high_tier: false,
            generator_fuel_sec: 0.0,
        }
    }
}

impl WinonaState {
    pub const fn fast_craft_time_sec(&self) -> f32 {
        tuning_ext::WINONA_FAST_CRAFT_SEC
    }

    pub fn try_block_charlie_hit(&mut self) -> bool {
        if self.charlie_first_hit_shield {
            self.charlie_first_hit_shield = false;
            self.charlie_shield_blocked_count = self.charlie_shield_blocked_count.saturating_add(1);
            true
        } else {
            false
        }
    }

    pub fn repair_with_tape(&mut self, current_durability: f32, restore: f32) -> f32 {
        self.tape_repairs = self.tape_repairs.saturating_add(1);
        (current_durability + restore.max(0.0)).clamp(0.0, 1.0)
    }

    pub fn deploy_catapult(&mut self) {
        self.catapult_count = self.catapult_count.saturating_add(1);
    }

    pub fn refuel_generator(&mut self, fuel_sec: f32, high_tier: bool) {
        self.generator_high_tier = high_tier;
        let max_fuel = if high_tier {
            tuning_ext::WINONA_BATTERY_HIGH_MAX_FUEL_TIME as f32
        } else {
            tuning_ext::WINONA_BATTERY_LOW_MAX_FUEL_TIME as f32
        };
        self.generator_fuel_sec = (self.generator_fuel_sec + fuel_sec.max(0.0)).clamp(0.0, max_fuel);
        self.generator_online = self.generator_fuel_sec > 0.0;
    }

    pub fn catapult_volley_damage(&self) -> Result<f32, ExtCharacterError> {
        if !self.generator_online || self.generator_fuel_sec <= 0.0 || self.catapult_count == 0 {
            return Err(ExtCharacterError::PowerOffline);
        }
        Ok((tuning_ext::WINONA_CATAPULT_DAMAGE * tuning_ext::WINONA_CATAPULT_DAMAGETYPE_MULT) as f32)
    }
}

// =========================================================================
// 7. Warly (id=12)
// =========================================================================

ext_numeric_enum!(SpiceKind {
    None = 0,
    Chili = 1,
    Garlic = 2,
    Sugar = 3,
    Salt = 4,
});

impl Default for SpiceKind {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FoodMemoryEntry {
    pub dish_id: u16,
    pub age_sec: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WarlyState {
    pub food_memory: Vec<FoodMemoryEntry>,
    pub active_spice: SpiceKind,
    pub spice_remaining_sec: f32,
    pub portable_crockpot_deployed: bool,
    pub crockpot_dishes_cooked: u32,
}

impl Default for WarlyState {
    fn default() -> Self {
        Self {
            food_memory: Vec::new(),
            active_spice: SpiceKind::None,
            spice_remaining_sec: 0.0,
            portable_crockpot_deployed: false,
            crockpot_dishes_cooked: 0,
        }
    }
}

impl WarlyState {
    pub fn eat_dish(
        &mut self,
        dish_id: u16,
        is_crockpot_dish: bool,
        base_hp: f32,
        base_hunger: f32,
        base_sanity: f32,
    ) -> Result<FoodEvalResult, ExtCharacterError> {
        if !is_crockpot_dish {
            return Err(ExtCharacterError::DietaryViolation {
                character: FullRosterId::Warly,
                reason: "crockpot dishes only",
            });
        }
        let repeats = self
            .food_memory
            .iter()
            .filter(|e| e.dish_id == dish_id && e.age_sec < tuning_ext::WARLY_SAME_OLD_COOLDOWN as f32)
            .count();
        let mult = match repeats {
            0 => 1.0,
            1 => 0.9,
            2 => 0.8,
            3 => 0.65,
            _ => 0.5,
        };
        self.food_memory.push(FoodMemoryEntry { dish_id, age_sec: 0.0 });
        self.crockpot_dishes_cooked = self.crockpot_dishes_cooked.saturating_add(1);
        let heal_mult = if self.active_spice == SpiceKind::Salt && base_hp > 0.0 {
            tuning_ext::SPICE_SALT_HEAL_MULT
        } else {
            1.0
        };
        Ok(FoodEvalResult {
            health_delta: base_hp * mult * heal_mult,
            hunger_delta: base_hunger * mult,
            sanity_delta: base_sanity * mult,
            memory_multiplier: mult,
        })
    }

    pub fn apply_spice(&mut self, spice: SpiceKind, duration_sec: f32) {
        self.active_spice = spice;
        self.spice_remaining_sec = duration_sec.max(0.0);
    }

    pub fn spice_damage_mult(&self) -> f32 {
        if self.active_spice == SpiceKind::Chili && self.spice_remaining_sec > 0.0 {
            tuning_ext::SPICE_CHILI_DAMAGE_MULT
        } else {
            1.0
        }
    }

    pub fn spice_damage_taken_mult(&self) -> f32 {
        if self.active_spice == SpiceKind::Garlic && self.spice_remaining_sec > 0.0 {
            tuning_ext::SPICE_GARLIC_DAMAGE_TAKEN_MULT
        } else {
            1.0
        }
    }

    pub fn spice_work_mult(&self) -> f32 {
        if self.active_spice == SpiceKind::Sugar && self.spice_remaining_sec > 0.0 {
            tuning_ext::SPICE_SUGAR_WORK_MULT
        } else {
            1.0
        }
    }

    pub fn spice_heal_mult(&self) -> f32 {
        if self.active_spice == SpiceKind::Salt && self.spice_remaining_sec > 0.0 {
            tuning_ext::SPICE_SALT_HEAL_MULT
        } else {
            1.0
        }
    }
}

// =========================================================================
// 8. Wortox (id=13)
// =========================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct WortoxState {
    pub souls: u8,
    pub overload_drops: u32,
    pub total_souls_eaten: u32,
    pub total_soul_hops: u32,
    pub total_soul_releases: u32,
    pub free_hops_remaining: u8,
    pub free_hop_timer_sec: f32,
}

impl WortoxState {
    /// Gains souls capped at `20`. Returns `(kept, overload_dropped, sanity_delta)`.
    pub fn gain_souls(&mut self, count: u8) -> (u8, u8, f32) {
        let cap = tuning_ext::WORTOX_MAX_SOULS;
        let room = cap.saturating_sub(self.souls);
        let kept = count.min(room);
        let dropped = count.saturating_sub(kept);
        self.souls = self.souls.saturating_add(kept);
        self.overload_drops = self.overload_drops.saturating_add(u32::from(dropped));
        let sanity_delta = if dropped > 0 {
            tuning_ext::WORTOX_OVERLOAD_SANITY_PENALTY * f32::from(dropped)
        } else {
            0.0
        };
        (kept, dropped, sanity_delta)
    }

    pub fn soul_hop(&mut self) -> Result<u8, ExtCharacterError> {
        if self.free_hops_remaining > 0 && self.free_hop_timer_sec > 0.0 {
            self.free_hops_remaining -= 1;
            self.total_soul_hops = self.total_soul_hops.saturating_add(1);
            return Ok(self.souls);
        }
        if self.souls == 0 {
            return Err(ExtCharacterError::InsufficientResource("soul for hop"));
        }
        self.souls -= 1;
        self.free_hops_remaining = tuning_ext::WORTOX_FREEHOP_HOPSPERSOUL.saturating_sub(1);
        self.free_hop_timer_sec = tuning_ext::WORTOX_FREEHOP_TIMELIMIT as f32;
        self.total_soul_hops = self.total_soul_hops.saturating_add(1);
        Ok(self.souls)
    }

    pub fn soul_release_heal(&mut self, nearby_players: u16) -> Result<f32, ExtCharacterError> {
        if self.souls == 0 {
            return Err(ExtCharacterError::InsufficientResource("soul for release heal"));
        }
        self.souls -= 1;
        self.total_soul_releases = self.total_soul_releases.saturating_add(1);
        let heal = (tuning_ext::WORTOX_SOULHEAL_BASE_HEAL
            - f32::from(nearby_players) * tuning_ext::WORTOX_SOULHEAL_LOSS_PER_PLAYER as f32)
            .max(tuning_ext::WORTOX_SOULHEAL_MINIMUM_HEAL as f32);
        Ok(heal)
    }

    pub fn eat_soul(&mut self) -> Result<(f32, f32), ExtCharacterError> {
        if self.souls == 0 {
            return Err(ExtCharacterError::InsufficientResource("soul to eat"));
        }
        self.souls -= 1;
        self.total_souls_eaten = self.total_souls_eaten.saturating_add(1);
        Ok((
            tuning_ext::WORTOX_EAT_SOUL_HUNGER,
            tuning_ext::WORTOX_EAT_SOUL_SANITY,
        ))
    }

    pub fn evaluate_normal_food(
        &self,
        base_hp: f32,
        base_hunger: f32,
        base_sanity: f32,
    ) -> FoodEvalResult {
        let m = tuning_ext::WORTOX_FOOD_MULT as f32;
        FoodEvalResult {
            health_delta: base_hp * m,
            hunger_delta: base_hunger * m,
            sanity_delta: base_sanity * m,
            memory_multiplier: m,
        }
    }
}

// =========================================================================
// 9. Wormwood (id=14)
// =========================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WormwoodState {
    pub bloom_stage: u8,
    pub bloom_progress_sec: f32,
    pub bloom_full_remaining_sec: f32,
    pub compost_heal_remaining_sec: f32,
    pub compost_heal_tick_accum: f32,
    pub seeds_planted: u32,
    pub trees_chopped: u32,
}

impl Default for WormwoodState {
    fn default() -> Self {
        Self {
            bloom_stage: 0,
            bloom_progress_sec: 0.0,
            bloom_full_remaining_sec: 0.0,
            compost_heal_remaining_sec: 0.0,
            compost_heal_tick_accum: 0.0,
            seeds_planted: 0,
            trees_chopped: 0,
        }
    }
}

impl WormwoodState {
    pub fn evaluate_food(
        &self,
        _base_hp: f32,
        base_hunger: f32,
        base_sanity: f32,
    ) -> FoodEvalResult {
        FoodEvalResult {
            health_delta: 0.0,
            hunger_delta: base_hunger,
            sanity_delta: base_sanity,
            memory_multiplier: 1.0,
        }
    }

    pub fn apply_compost_wrap(&mut self) {
        self.compost_heal_remaining_sec = tuning_ext::WORMWOOD_COMPOST_WRAP_DURATION_SEC;
        self.compost_heal_tick_accum = 0.0;
    }

    pub fn plant_seed(&mut self) -> f32 {
        self.seeds_planted = self.seeds_planted.saturating_add(1);
        tuning_ext::WORMWOOD_PLANT_SEED_SANITY
    }

    pub fn chop_tree(&mut self) -> f32 {
        self.trees_chopped = self.trees_chopped.saturating_add(1);
        tuning_ext::WORMWOOD_CHOP_TREE_SANITY
    }

    pub const fn speed_mult(&self) -> f32 {
        if self.bloom_stage >= 3 {
            tuning_ext::WORMWOOD_FULL_BLOOM_SPEED_MULT
        } else {
            1.0
        }
    }

    pub const fn hunger_rate_mult(&self) -> f32 {
        match self.bloom_stage {
            0 => 1.0,
            1 => 1.2,
            2 => 1.4,
            _ => 1.6,
        }
    }

    pub const fn fire_damage_mult(&self) -> f32 {
        tuning_ext::WORMWOOD_FIRE_DAMAGE as f32
    }
}

// =========================================================================
// 10. Wurt (id=15)
// =========================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WurtState {
    pub merm_king_alive: bool,
    pub on_marsh_turf: bool,
    pub wetness: f32,
    pub merm_neutral: bool,
    pub veggie_meals_eaten: u32,
}

impl Default for WurtState {
    fn default() -> Self {
        Self {
            merm_king_alive: false,
            on_marsh_turf: false,
            wetness: 0.0,
            merm_neutral: true,
            veggie_meals_eaten: 0,
        }
    }
}

impl WurtState {
    pub const fn effective_caps(&self) -> (f32, f32, f32) {
        if self.merm_king_alive {
            (
                tuning_ext::WURT_HEALTH_KINGBONUS as f32,
                tuning_ext::WURT_HUNGER_KINGBONUS as f32,
                tuning_ext::WURT_SANITY_KINGBONUS as f32,
            )
        } else {
            (
                tuning_ext::WURT_HEALTH as f32,
                tuning_ext::WURT_HUNGER as f32,
                tuning_ext::WURT_SANITY as f32,
            )
        }
    }

    pub fn evaluate_food(
        &mut self,
        is_meat: bool,
        is_veggie: bool,
        base_hp: f32,
        base_hunger: f32,
        base_sanity: f32,
    ) -> Result<FoodEvalResult, ExtCharacterError> {
        if is_meat {
            return Err(ExtCharacterError::DietaryViolation {
                character: FullRosterId::Wurt,
                reason: "vegetarian only",
            });
        }
        let mult = if is_veggie {
            self.veggie_meals_eaten = self.veggie_meals_eaten.saturating_add(1);
            tuning_ext::WURT_VEGGIE_HUNGER_MULT
        } else {
            1.0
        };
        Ok(FoodEvalResult {
            health_delta: base_hp,
            hunger_delta: base_hunger * mult,
            sanity_delta: base_sanity,
            memory_multiplier: mult,
        })
    }

    pub const fn wetness_sanity_drain(&self) -> f32 {
        0.0
    }

    pub const fn slip_penalty(&self) -> f32 {
        0.0
    }

    pub const fn speed_mult(&self) -> f32 {
        if self.on_marsh_turf {
            tuning_ext::WURT_MARSH_SPEED_MULT
        } else {
            1.0
        }
    }
}

// =========================================================================
// 11. Walter (id=16)
// =========================================================================

ext_numeric_enum!(WobyForm {
    Small = 0,
    Big = 1,
});

impl Default for WobyForm {
    fn default() -> Self {
        Self::Small
    }
}

ext_numeric_enum!(SlingshotAmmo {
    Pebble = 0,
    Gold = 1,
    Marble = 2,
    Freeze = 3,
    Slow = 4,
});

impl Default for SlingshotAmmo {
    fn default() -> Self {
        Self::Pebble
    }
}

impl SlingshotAmmo {
    pub const fn damage(self) -> f32 {
        match self {
            Self::Pebble => tuning_ext::SLINGSHOT_AMMO_DAMAGE_ROCKS as f32,
            Self::Gold => tuning_ext::SLINGSHOT_AMMO_DAMAGE_GOLD as f32,
            Self::Marble => tuning_ext::SLINGSHOT_AMMO_DAMAGE_MARBLE as f32,
            Self::Freeze => 0.0,
            Self::Slow => tuning_ext::SLINGSHOT_AMMO_DAMAGE_SLOW as f32,
        }
    }

    pub const fn coldness(self) -> f32 {
        match self {
            Self::Freeze => tuning_ext::SLINGSHOT_AMMO_FREEZE_COLDNESS as f32,
            _ => 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlingshotShot {
    pub ammo: SlingshotAmmo,
    pub damage: f32,
    pub coldness: f32,
    pub slows_target: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WalterState {
    pub woby_form: WobyForm,
    pub woby_mounted: bool,
    pub woby_hunger: f32,
    pub woby_storage_slots: u8,
    pub equipped_ammo: SlingshotAmmo,
    pub ammo_count: u16,
    pub shots_fired: u32,
    pub walter_hat_equipped: bool,
}

impl Default for WalterState {
    fn default() -> Self {
        Self {
            woby_form: WobyForm::Small,
            woby_mounted: false,
            woby_hunger: tuning_ext::WOBY_SMALL_HUNGER as f32 * 0.5,
            woby_storage_slots: 9,
            equipped_ammo: SlingshotAmmo::Pebble,
            ammo_count: 10,
            shots_fired: 0,
            walter_hat_equipped: true,
        }
    }
}

impl WalterState {
    pub const fn fearless_sanity_drain(&self, _darkness_or_monster_drain: f32) -> f32 {
        0.0
    }

    pub fn sanity_loss_on_damage(&self, damage: f32, is_overtime: bool) -> f32 {
        let rate = if is_overtime {
            tuning_ext::WALTER_SANITY_DAMAGE_OVERTIME_RATE as f32
        } else {
            tuning_ext::WALTER_SANITY_DAMAGE_RATE as f32
        };
        let protection = if self.walter_hat_equipped {
            tuning_ext::WALTERHAT_SANITY_DAMAGE_PROTECTION as f32
        } else {
            1.0
        };
        -damage.max(0.0) * rate * protection
    }

    pub fn feed_woby(&mut self, hunger_value: f32) {
        self.woby_hunger = (self.woby_hunger + hunger_value.max(0.0))
            .clamp(0.0, tuning_ext::WOBY_BIG_HUNGER as f32);
        if self.woby_hunger >= tuning_ext::WOBY_BIG_HUNGER as f32 {
            self.woby_form = WobyForm::Big;
        }
    }

    pub fn toggle_mount(&mut self) -> Result<bool, ExtCharacterError> {
        if self.woby_form != WobyForm::Big && !self.woby_mounted {
            return Err(ExtCharacterError::InsufficientResource("woby must be big to mount"));
        }
        self.woby_mounted = !self.woby_mounted;
        Ok(self.woby_mounted)
    }

    pub fn fire_slingshot(&mut self) -> Result<SlingshotShot, ExtCharacterError> {
        if self.ammo_count == 0 {
            return Err(ExtCharacterError::InsufficientResource("slingshot ammo"));
        }
        self.ammo_count -= 1;
        self.shots_fired = self.shots_fired.saturating_add(1);
        Ok(SlingshotShot {
            ammo: self.equipped_ammo,
            damage: self.equipped_ammo.damage(),
            coldness: self.equipped_ammo.coldness(),
            slows_target: self.equipped_ammo == SlingshotAmmo::Slow,
        })
    }
}

// =========================================================================
// 12. Wanda (id=17)
// =========================================================================

ext_numeric_enum!(WandaAgeTier {
    Young = 0,
    Middle = 1,
    Old = 2,
});

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WandaState {
    pub age_years: f32,
    pub ageless_watch_cooldown_sec: f32,
    pub backstep_watch_cooldown_sec: f32,
    pub backtrek_watch_cooldown_sec: f32,
    pub backtrek_anchor: Option<(f32, f32, f32)>,
    pub backsteps_used: u32,
    pub recalls_used: u32,
}

impl Default for WandaState {
    fn default() -> Self {
        Self {
            age_years: 38.0,
            ageless_watch_cooldown_sec: 0.0,
            backstep_watch_cooldown_sec: 0.0,
            backtrek_watch_cooldown_sec: 0.0,
            backtrek_anchor: None,
            backsteps_used: 0,
            recalls_used: 0,
        }
    }
}

impl WandaState {
    pub fn remaining_health_years(&self) -> f32 {
        (tuning_ext::WANDA_MAX_YEARS_OLD as f32 - self.age_years)
            .clamp(0.0, tuning_ext::WANDA_OLDAGER as f32)
    }

    pub fn age_tier(&self) -> WandaAgeTier {
        let ratio = self.remaining_health_years() / tuning_ext::WANDA_OLDAGER as f32;
        if ratio >= tuning_ext::WANDA_AGE_THRESHOLD_YOUNG as f32 {
            WandaAgeTier::Young
        } else if ratio <= tuning_ext::WANDA_AGE_THRESHOLD_OLD as f32 {
            WandaAgeTier::Old
        } else {
            WandaAgeTier::Middle
        }
    }

    pub fn regular_damage_mult(&self) -> f32 {
        match self.age_tier() {
            WandaAgeTier::Young => tuning_ext::WANDA_REGULAR_DAMAGE_YOUNG as f32,
            WandaAgeTier::Middle => tuning_ext::WANDA_REGULAR_DAMAGE_NORMAL as f32,
            WandaAgeTier::Old => tuning_ext::WANDA_REGULAR_DAMAGE_OLD as f32,
        }
    }

    pub fn shadow_damage_mult(&self) -> f32 {
        match self.age_tier() {
            WandaAgeTier::Young => tuning_ext::WANDA_SHADOW_DAMAGE_YOUNG as f32,
            WandaAgeTier::Middle => tuning_ext::WANDA_SHADOW_DAMAGE_NORMAL as f32,
            WandaAgeTier::Old => tuning_ext::WANDA_SHADOW_DAMAGE_OLD as f32,
        }
    }

    pub fn warp_distance(&self) -> f32 {
        match self.age_tier() {
            WandaAgeTier::Young => tuning_ext::WANDA_WARP_DIST_YOUNG as f32,
            WandaAgeTier::Middle => tuning_ext::WANDA_WARP_DIST_NORMAL as f32,
            WandaAgeTier::Old => tuning_ext::WANDA_WARP_DIST_OLD as f32,
        }
    }

    pub fn apply_age_damage(&mut self, raw_damage: f32) -> f32 {
        let delta_years = raw_damage.max(0.0) * tuning_ext::OLDAGE_HEALTH_SCALE as f32;
        self.age_years = (self.age_years + delta_years)
            .clamp(tuning_ext::WANDA_MIN_YEARS_OLD as f32, tuning_ext::WANDA_MAX_YEARS_OLD as f32);
        delta_years
    }

    pub fn is_expired(&self) -> bool {
        self.age_years >= tuning_ext::WANDA_MAX_YEARS_OLD as f32
    }

    pub fn use_ageless_watch(&mut self) -> Result<f32, ExtCharacterError> {
        if self.ageless_watch_cooldown_sec > 0.0 {
            return Err(ExtCharacterError::OnCooldown {
                action: "ageless_watch",
                remaining_sec: self.ageless_watch_cooldown_sec,
            });
        }
        let healed = tuning_ext::POCKETWATCH_HEAL_HEALING as f32;
        self.age_years = (self.age_years - healed)
            .clamp(tuning_ext::WANDA_MIN_YEARS_OLD as f32, tuning_ext::WANDA_MAX_YEARS_OLD as f32);
        self.ageless_watch_cooldown_sec = tuning_ext::POCKETWATCH_HEAL_COOLDOWN as f32;
        Ok(healed)
    }

    pub fn use_backstep_watch(&mut self) -> Result<f32, ExtCharacterError> {
        if self.backstep_watch_cooldown_sec > 0.0 {
            return Err(ExtCharacterError::OnCooldown {
                action: "backstep_watch",
                remaining_sec: self.backstep_watch_cooldown_sec,
            });
        }
        self.backstep_watch_cooldown_sec = tuning_ext::POCKETWATCH_WARP_COOLDOWN as f32;
        self.backsteps_used = self.backsteps_used.saturating_add(1);
        Ok(self.warp_distance())
    }

    pub fn set_backtrek_anchor(&mut self, pos: (f32, f32, f32)) {
        self.backtrek_anchor = Some(pos);
    }

    pub fn use_backtrek_watch(&mut self) -> Result<(f32, f32, f32), ExtCharacterError> {
        if self.backtrek_watch_cooldown_sec > 0.0 {
            return Err(ExtCharacterError::OnCooldown {
                action: "backtrek_watch",
                remaining_sec: self.backtrek_watch_cooldown_sec,
            });
        }
        let Some(anchor) = self.backtrek_anchor else {
            return Err(ExtCharacterError::InsufficientResource("backtrek anchor"));
        };
        self.backtrek_watch_cooldown_sec = tuning_ext::POCKETWATCH_RECALL_COOLDOWN as f32;
        self.recalls_used = self.recalls_used.saturating_add(1);
        Ok(anchor)
    }
}

// =========================================================================
// Unified Extended Character State & Tick Engine
// =========================================================================

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExtTickContext {
    pub dt_sec: f32,
    pub is_night_or_dark: bool,
    pub monster_sanity_drain_per_sec: f32,
    pub wetness_delta: f32,
    pub is_spring: bool,
    pub on_marsh_turf: bool,
    pub merm_king_alive: bool,
    pub active_light_nearby: bool,
    pub ambient_cold_drain: f32,
}

impl Default for ExtTickContext {
    fn default() -> Self {
        Self {
            dt_sec: 1.0,
            is_night_or_dark: false,
            monster_sanity_drain_per_sec: 0.0,
            wetness_delta: 0.0,
            is_spring: false,
            on_marsh_turf: false,
            merm_king_alive: false,
            active_light_nearby: true,
            ambient_cold_drain: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExtTickDelta {
    pub health_delta: f32,
    pub hunger_delta: f32,
    pub sanity_delta: f32,
    pub move_speed_mult: f32,
    pub damage_mult: f32,
    pub incoming_damage_mult: f32,
    pub craft_time_sec: f32,
    pub can_walk_water: bool,
    pub night_vision: bool,
    pub slip_penalty: f32,
}

impl Default for ExtTickDelta {
    fn default() -> Self {
        Self {
            health_delta: 0.0,
            hunger_delta: 0.0,
            sanity_delta: 0.0,
            move_speed_mult: 1.0,
            damage_mult: 1.0,
            incoming_damage_mult: 1.0,
            craft_time_sec: 1.0,
            can_walk_water: false,
            night_vision: false,
            slip_penalty: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtendedCharacterState {
    pub id: FullRosterId,
    pub health: f32,
    pub max_health: f32,
    pub hunger: f32,
    pub max_hunger: f32,
    pub sanity: f32,
    pub max_sanity: f32,
    pub woodie: WoodieState,
    pub wes: WesState,
    pub maxwell: MaxwellState,
    pub wigfrid: WigfridState,
    pub webber: WebberState,
    pub winona: WinonaState,
    pub warly: WarlyState,
    pub wortox: WortoxState,
    pub wormwood: WormwoodState,
    pub wurt: WurtState,
    pub walter: WalterState,
    pub wanda: WandaState,
}

impl ExtendedCharacterState {
    pub fn new(id: FullRosterId) -> Self {
        let spec = oracle_spec(id);
        let wanda = WandaState::default();
        let initial_health = if id == FullRosterId::Wanda {
            wanda.remaining_health_years()
        } else {
            spec.health as f32
        };
        Self {
            id,
            health: initial_health,
            max_health: spec.health as f32,
            hunger: spec.hunger as f32,
            max_hunger: spec.hunger as f32,
            sanity: spec.sanity as f32,
            max_sanity: spec.sanity as f32,
            woodie: WoodieState::default(),
            wes: WesState::default(),
            maxwell: MaxwellState::default(),
            wigfrid: WigfridState::default(),
            webber: WebberState::default(),
            winona: WinonaState::default(),
            warly: WarlyState::default(),
            wortox: WortoxState::default(),
            wormwood: WormwoodState::default(),
            wurt: WurtState::default(),
            walter: WalterState::default(),
            wanda,
        }
    }

    pub fn step_tick(&mut self, ctx: &ExtTickContext) -> ExtTickDelta {
        if !ctx.dt_sec.is_finite() || ctx.dt_sec <= 0.0 {
            return ExtTickDelta::default();
        }
        let dt = ctx.dt_sec;
        let monster_sanity_drain = if ctx.monster_sanity_drain_per_sec.is_finite() {
            ctx.monster_sanity_drain_per_sec
        } else {
            0.0
        };
        let wetness_delta = if ctx.wetness_delta.is_finite() {
            ctx.wetness_delta
        } else {
            0.0
        };
        let ambient_cold_drain = if ctx.ambient_cold_drain.is_finite() {
            ctx.ambient_cold_drain
        } else {
            0.0
        };
        let base_hunger = -(tuning_ext::BASE_HUNGER_RATE as f32) * dt;
        let mut out = ExtTickDelta {
            health_delta: 0.0,
            hunger_delta: base_hunger,
            sanity_delta: monster_sanity_drain * dt,
            move_speed_mult: 1.0,
            damage_mult: oracle_spec(self.id).damage_mult as f32,
            incoming_damage_mult: 1.0,
            craft_time_sec: 1.0,
            can_walk_water: false,
            night_vision: false,
            slip_penalty: 1.0,
        };

        match self.id {
            FullRosterId::Woodie => {
                if self.woodie.form != WoodieForm::Normal {
                    let drain_time = match self.woodie.form {
                        WoodieForm::Werebeaver => tuning_ext::BEAVER_DRAIN_TIME as f32,
                        WoodieForm::Weregoose => tuning_ext::WEREGOOSE_DRAIN_TIME as f32,
                        WoodieForm::Weremoose => tuning_ext::WEREMOOSE_DRAIN_TIME as f32,
                        WoodieForm::Normal => 1.0,
                    };
                    self.woodie.weremeter = (self.woodie.weremeter - (100.0 / drain_time) * dt).max(0.0);
                    if self.woodie.weremeter <= 0.0 {
                        self.woodie.revert_to_human();
                    }
                }
                out.move_speed_mult = self.woodie.run_speed() / tuning_ext::BASE_RUN_SPEED as f32;
                out.incoming_damage_mult = self.woodie.incoming_damage_mult();
                out.can_walk_water = self.woodie.can_walk_water;
                out.night_vision = self.woodie.night_vision;
            }
            FullRosterId::Wes => {
                out.hunger_delta = base_hunger * self.wes.hunger_drain_mult();
                if self.wes.speed_buff_remaining_sec > 0.0 {
                    self.wes.speed_buff_remaining_sec = (self.wes.speed_buff_remaining_sec - dt).max(0.0);
                    out.move_speed_mult = 1.25;
                }
                if ambient_cold_drain > 0.0 {
                    out.health_delta -= ambient_cold_drain * 0.25 * dt;
                }
            }
            FullRosterId::Maxwell => {
                out.sanity_delta += (tuning_ext::WAXWELL_PASSIVE_SANITY_PER_SEC as f32) * dt;
                let cap = self.maxwell.effective_max_sanity(self.max_sanity);
                if self.sanity > cap {
                    self.sanity = cap;
                }
            }
            FullRosterId::Wigfrid => {
                out.incoming_damage_mult = self.wigfrid.incoming_damage_mult();
                if self.wigfrid.active_songs[0].is_some() {
                    out.health_delta += tuning_ext::BATTLESONG_HEALTHGAIN_DELTA_SINGER as f32 * dt;
                }
                if self.wigfrid.active_songs[1].is_some() {
                    out.sanity_delta += tuning_ext::BATTLESONG_SANITYGAIN_DELTA as f32 * dt;
                }
                if self.wigfrid.active_songs[2].is_some() && out.sanity_delta < 0.0 {
                    out.sanity_delta *= tuning_ext::BATTLESONG_NEG_SANITY_AURA_MOD as f32;
                }
                if self.wigfrid.active_song_count() > 0 {
                    self.wigfrid.inspiration = (self.wigfrid.inspiration - 0.5 * dt).max(0.0);
                }
            }
            FullRosterId::Webber => {
                self.webber.silk_beard_age_seconds += dt;
            }
            FullRosterId::Winona => {
                out.craft_time_sec = self.winona.fast_craft_time_sec();
                if ctx.active_light_nearby {
                    self.winona.charlie_first_hit_shield = true;
                }
                if self.winona.generator_online {
                    let rate = tuning_ext::WINONA_BATTERY_LOW_FUEL_RATE_MULT as f32;
                    self.winona.generator_fuel_sec =
                        (self.winona.generator_fuel_sec - dt * rate).max(0.0);
                    if self.winona.generator_fuel_sec <= 0.0 {
                        self.winona.generator_online = false;
                    }
                }
            }
            FullRosterId::Warly => {
                out.hunger_delta = base_hunger * (tuning_ext::WARLY_HUNGER_RATE_MODIFIER as f32);
                for entry in &mut self.warly.food_memory {
                    entry.age_sec += dt;
                }
                self.warly
                    .food_memory
                    .retain(|e| e.age_sec < tuning_ext::WARLY_SAME_OLD_COOLDOWN as f32);
                if self.warly.spice_remaining_sec > 0.0 {
                    self.warly.spice_remaining_sec = (self.warly.spice_remaining_sec - dt).max(0.0);
                    if self.warly.spice_remaining_sec <= 0.0 {
                        self.warly.active_spice = SpiceKind::None;
                    }
                }
                out.damage_mult *= self.warly.spice_damage_mult();
                out.incoming_damage_mult *= self.warly.spice_damage_taken_mult();
            }
            FullRosterId::Wortox => {
                out.sanity_delta =
                    monster_sanity_drain * dt * (tuning_ext::WORTOX_SANITY_AURA_MULT as f32);
                if self.wortox.free_hop_timer_sec > 0.0 {
                    self.wortox.free_hop_timer_sec = (self.wortox.free_hop_timer_sec - dt).max(0.0);
                    if self.wortox.free_hop_timer_sec <= 0.0 {
                        self.wortox.free_hops_remaining = 0;
                    }
                }
            }
            FullRosterId::Wormwood => {
                if ctx.is_spring {
                    self.wormwood.bloom_progress_sec += dt;
                    let stage_dur = tuning_ext::WORMWOOD_BLOOM_STAGE_DURATION as f32;
                    let next_stage = ((self.wormwood.bloom_progress_sec / stage_dur).floor() as u8).min(3);
                    self.wormwood.bloom_stage = next_stage;
                    if next_stage >= 3 {
                        self.wormwood.bloom_full_remaining_sec =
                            tuning_ext::WORMWOOD_BLOOM_FULL_DURATION as f32;
                    }
                } else if self.wormwood.bloom_full_remaining_sec > 0.0 {
                    self.wormwood.bloom_full_remaining_sec =
                        (self.wormwood.bloom_full_remaining_sec - dt).max(0.0);
                    if self.wormwood.bloom_full_remaining_sec <= 0.0 {
                        self.wormwood.bloom_stage = 0;
                        self.wormwood.bloom_progress_sec = 0.0;
                    }
                }
                if self.wormwood.compost_heal_remaining_sec > 0.0 {
                    let heal_dt = dt.min(self.wormwood.compost_heal_remaining_sec);
                    self.wormwood.compost_heal_remaining_sec =
                        (self.wormwood.compost_heal_remaining_sec - heal_dt).max(0.0);
                    self.wormwood.compost_heal_tick_accum += heal_dt;
                    let tick = tuning_ext::WORMWOOD_COMPOST_HEALOVERTIME_TICK as f32;
                    while self.wormwood.compost_heal_tick_accum >= tick {
                        self.wormwood.compost_heal_tick_accum -= tick;
                        out.health_delta += tuning_ext::WORMWOOD_COMPOST_HEALOVERTIME_HEALTH as f32;
                    }
                }
                out.move_speed_mult = self.wormwood.speed_mult();
                out.hunger_delta = base_hunger * self.wormwood.hunger_rate_mult();
            }
            FullRosterId::Wurt => {
                self.wurt.merm_king_alive = ctx.merm_king_alive;
                self.wurt.on_marsh_turf = ctx.on_marsh_turf;
                self.wurt.wetness = (self.wurt.wetness + wetness_delta * dt).clamp(0.0, 100.0);
                let (mh, mhu, ms) = self.wurt.effective_caps();
                self.max_health = mh;
                self.max_hunger = mhu;
                self.max_sanity = ms;
                out.move_speed_mult = self.wurt.speed_mult();
                out.slip_penalty = self.wurt.slip_penalty();
            }
            FullRosterId::Walter => {
                out.sanity_delta = self.walter.fearless_sanity_drain(monster_sanity_drain);
                if self.health < self.max_health {
                    let missing_ratio = (self.max_health - self.health) / self.max_health.max(1.0);
                    out.sanity_delta -= missing_ratio * (tuning_ext::WALTER_SANITY_HEALTH_DRAIN as f32) * dt;
                }
                self.walter.woby_hunger = (self.walter.woby_hunger
                    - (tuning_ext::WOBY_BIG_HUNGER_RATE as f32) * dt)
                    .max(0.0);
                if self.walter.woby_hunger <= tuning_ext::WOBY_FORCE_TRANSFORM_HUNGER as f32 {
                    self.walter.woby_form = WobyForm::Small;
                    self.walter.woby_mounted = false;
                }
            }
            FullRosterId::Wanda => {
                self.wanda.ageless_watch_cooldown_sec =
                    (self.wanda.ageless_watch_cooldown_sec - dt).max(0.0);
                self.wanda.backstep_watch_cooldown_sec =
                    (self.wanda.backstep_watch_cooldown_sec - dt).max(0.0);
                self.wanda.backtrek_watch_cooldown_sec =
                    (self.wanda.backtrek_watch_cooldown_sec - dt).max(0.0);
                out.damage_mult = self.wanda.regular_damage_mult();
            }
            _ => {}
        }

        self.hunger = (self.hunger + out.hunger_delta).clamp(0.0, self.max_hunger);
        let eff_max_sanity = if self.id == FullRosterId::Maxwell {
            self.maxwell.effective_max_sanity(self.max_sanity)
        } else {
            self.max_sanity
        };
        self.sanity = (self.sanity + out.sanity_delta).clamp(0.0, eff_max_sanity);
        if self.id == FullRosterId::Wanda {
            self.health = self.wanda.remaining_health_years();
        } else {
            self.health = (self.health + out.health_delta).clamp(0.0, self.max_health);
        }

        out
    }

    pub fn digest(&self) -> WorldDigest {
        extended_character_state_digest(self)
    }

    pub fn state_digest(&self) -> u128 {
        let d = self.digest();
        ((d.hi as u128) << 64) | (d.lo as u128)
    }
}

/// Deterministic, SipHash-free 128-bit digest of `ExtendedCharacterState`.
pub fn extended_character_state_digest(state: &ExtendedCharacterState) -> WorldDigest {
    let mut h = DigestHasher::new();
    h.write_str("opendst.v21.extended_character_state.v1");
    h.write_u8(state.id.as_u8());
    h.write_f32(state.health);
    h.write_f32(state.max_health);
    h.write_f32(state.hunger);
    h.write_f32(state.max_hunger);
    h.write_f32(state.sanity);
    h.write_f32(state.max_sanity);

    // Woodie
    h.write_u8(state.woodie.form.as_u8());
    h.write_f32(state.woodie.weremeter);
    h.write_u8(u8::from(state.woodie.lucy_equipped));
    h.write_u8(u8::from(state.woodie.can_walk_water));
    h.write_u8(u8::from(state.woodie.night_vision));
    h.write_u32(state.woodie.transformations);
    h.write_u32(state.woodie.trees_chopped);
    h.write_u32(state.woodie.trees_planted);

    // Wes
    h.write_u32(state.wes.balloons_crafted);
    h.write_u32(state.wes.active_balloons);
    h.write_u32(state.wes.taunt_balloons);
    h.write_u32(state.wes.speed_balloons);
    h.write_f32(state.wes.speed_buff_remaining_sec);

    // Maxwell
    h.write_u32(state.maxwell.puppets.len() as u32);
    for p in &state.maxwell.puppets {
        h.write_u8(p.as_u8());
    }
    h.write_u32(state.maxwell.codex_casts);

    // Wigfrid
    h.write_f32(state.wigfrid.inspiration);
    for slot in state.wigfrid.active_songs {
        match slot {
            Some(s) => {
                h.write_u8(1);
                h.write_u8(s.as_u8());
            }
            None => h.write_u8(0),
        }
    }
    h.write_u16(state.wigfrid.battle_spear_uses);
    h.write_f32(state.wigfrid.battle_helm_durability);
    h.write_f32(state.wigfrid.leech_total_health);
    h.write_f32(state.wigfrid.leech_total_sanity);

    // Webber
    h.write_f32(state.webber.silk_beard_age_seconds);
    h.write_u16(state.webber.befriended_spiders);
    h.write_u8(u8::from(state.webber.spider_neutral));
    h.write_u32(state.webber.monster_meat_eaten);

    // Winona
    h.write_u8(u8::from(state.winona.charlie_first_hit_shield));
    h.write_u32(state.winona.charlie_shield_blocked_count);
    h.write_u32(state.winona.tape_repairs);
    h.write_u16(state.winona.catapult_count);
    h.write_f32(state.winona.catapult_hp);
    h.write_u8(u8::from(state.winona.generator_online));
    h.write_u8(u8::from(state.winona.generator_high_tier));
    h.write_f32(state.winona.generator_fuel_sec);

    // Warly
    h.write_u32(state.warly.food_memory.len() as u32);
    for entry in &state.warly.food_memory {
        h.write_u16(entry.dish_id);
        h.write_f32(entry.age_sec);
    }
    h.write_u8(state.warly.active_spice.as_u8());
    h.write_f32(state.warly.spice_remaining_sec);
    h.write_u8(u8::from(state.warly.portable_crockpot_deployed));
    h.write_u32(state.warly.crockpot_dishes_cooked);

    // Wortox
    h.write_u8(state.wortox.souls);
    h.write_u32(state.wortox.overload_drops);
    h.write_u32(state.wortox.total_souls_eaten);
    h.write_u32(state.wortox.total_soul_hops);
    h.write_u32(state.wortox.total_soul_releases);
    h.write_u8(state.wortox.free_hops_remaining);
    h.write_f32(state.wortox.free_hop_timer_sec);

    // Wormwood
    h.write_u8(state.wormwood.bloom_stage);
    h.write_f32(state.wormwood.bloom_progress_sec);
    h.write_f32(state.wormwood.bloom_full_remaining_sec);
    h.write_f32(state.wormwood.compost_heal_remaining_sec);
    h.write_f32(state.wormwood.compost_heal_tick_accum);
    h.write_u32(state.wormwood.seeds_planted);
    h.write_u32(state.wormwood.trees_chopped);

    // Wurt
    h.write_u8(u8::from(state.wurt.merm_king_alive));
    h.write_u8(u8::from(state.wurt.on_marsh_turf));
    h.write_f32(state.wurt.wetness);
    h.write_u8(u8::from(state.wurt.merm_neutral));
    h.write_u32(state.wurt.veggie_meals_eaten);

    // Walter
    h.write_u8(state.walter.woby_form.as_u8());
    h.write_u8(u8::from(state.walter.woby_mounted));
    h.write_f32(state.walter.woby_hunger);
    h.write_u8(state.walter.woby_storage_slots);
    h.write_u8(state.walter.equipped_ammo.as_u8());
    h.write_u16(state.walter.ammo_count);
    h.write_u32(state.walter.shots_fired);
    h.write_u8(u8::from(state.walter.walter_hat_equipped));

    // Wanda
    h.write_f32(state.wanda.age_years);
    h.write_f32(state.wanda.ageless_watch_cooldown_sec);
    h.write_f32(state.wanda.backstep_watch_cooldown_sec);
    h.write_f32(state.wanda.backtrek_watch_cooldown_sec);
    match state.wanda.backtrek_anchor {
        Some((x, y, z)) => {
            h.write_u8(1);
            h.write_f32(x);
            h.write_f32(y);
            h.write_f32(z);
        }
        None => h.write_u8(0),
    }
    h.write_u32(state.wanda.backsteps_used);
    h.write_u32(state.wanda.recalls_used);

    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn extract_json_number_field(block: &str, key: &str) -> Option<f64> {
        let needle = format!("\"{key}\":");
        let start = block.find(&needle)? + needle.len();
        let rest = block[start..].trim_start();
        let end = rest
            .find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-' && c != 'e' && c != 'E' && c != '+')
            .unwrap_or(rest.len());
        rest[..end].parse::<f64>().ok()
    }

    fn extract_json_string_field(block: &str, key: &str) -> Option<String> {
        let needle = format!("\"{key}\":");
        let start = block.find(&needle)? + needle.len();
        let rest = block[start..].trim_start();
        let after_quote = rest.strip_prefix('"')?;
        let end = after_quote.find('"')?;
        Some(after_quote[..end].to_string())
    }

    fn find_character_block<'a>(json: &'a str, prefab_id: &str) -> Option<&'a str> {
        let marker = format!("\"{prefab_id}\": {{");
        let start = json.find(&marker)?;
        let sub = &json[start + marker.len()..];
        let mut depth = 1usize;
        for (i, ch) in sub.char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(&sub[..i]);
                    }
                }
                _ => {}
            }
        }
        None
    }

    #[test]
    fn full_roster_mapping_covers_18_characters() {
        assert_eq!(FullRosterId::ALL.len(), 18);
        assert_eq!(FullRosterId::EXTENDED_ALL.len(), 12);
        for (idx, id) in FullRosterId::ALL.iter().enumerate() {
            assert_eq!(id.as_u8() as usize, idx);
            assert_eq!(FullRosterId::from_u8(idx as u8), Some(*id));
            assert_eq!(FullRosterId::from_prefab_name(id.prefab_name()), Some(*id));
            assert_eq!(id.is_stage6(), idx <= 5);
            assert_eq!(id.is_extended(), idx >= 6);
            if idx <= 5 {
                let s6 = id.to_stage6_kind().unwrap();
                assert_eq!(FullRosterId::from_stage6_kind(s6), *id);
            } else {
                assert!(id.to_stage6_kind().is_none());
            }
        }
        assert_eq!(FullRosterId::from_prefab_name("maxwell"), Some(FullRosterId::Maxwell));
        assert_eq!(FullRosterId::from_prefab_name("wigfrid"), Some(FullRosterId::Wigfrid));
    }

    #[test]
    fn oracle_parity_against_characters_full_json() {
        let candidates = [
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.cache/dst_oracle/characters_full.json"),
            Path::new(r"C:\Users\Administrator\.gemini\antigravity\scratch\opendst\.cache\dst_oracle\characters_full.json").to_path_buf(),
        ];
        let Some(oracle_path) = candidates.iter().find(|p| p.exists()) else {
            return; // Gracefully skip in CI when local oracle cache is absent.
        };
        let raw = std::fs::read_to_string(oracle_path).expect("read characters_full.json");
        for id in FullRosterId::ALL {
            let spec = oracle_spec(id);
            let block = find_character_block(&raw, spec.prefab_id)
                .unwrap_or_else(|| panic!("missing oracle block for {}", spec.prefab_id));
            assert_eq!(
                extract_json_string_field(block, "prefab").as_deref(),
                Some(spec.prefab_path),
                "prefab mismatch for {}",
                spec.prefab_id
            );
            for (field, expected) in [
                ("health", spec.health),
                ("hunger", spec.hunger),
                ("sanity", spec.sanity),
                ("hunger_rate", spec.hunger_rate),
                ("damage_mult", spec.damage_mult),
                ("base_unarmed_damage", spec.base_unarmed_damage),
                ("walk_speed", spec.walk_speed),
                ("run_speed", spec.run_speed),
            ] {
                let actual = extract_json_number_field(block, field)
                    .unwrap_or_else(|| panic!("missing field {field} for {}", spec.prefab_id));
                assert!(
                    (actual - expected).abs() < 1e-6,
                    "{}.{field}: oracle={actual} spec={expected}",
                    spec.prefab_id
                );
            }
        }
    }

    #[test]
    fn woodie_lucy_and_wereforms() {
        let mut s = ExtendedCharacterState::new(FullRosterId::Woodie);
        let (speed, sanity_d, _) = s.woodie.chop_tree();
        assert!((speed - 2.0).abs() < 1e-5);
        assert!((sanity_d - (-1.5)).abs() < 1e-5);
        assert!((s.woodie.plant_tree() - 5.0).abs() < 1e-5);

        s.woodie.transform_idol(WoodieForm::Werebeaver).unwrap();
        assert!(s.woodie.night_vision && !s.woodie.can_walk_water);
        let d = s.step_tick(&ExtTickContext::default());
        assert!(d.night_vision && (d.incoming_damage_mult - 0.75).abs() < 1e-5);

        s.woodie.transform_idol(WoodieForm::Weregoose).unwrap();
        assert!(s.woodie.can_walk_water && !s.woodie.night_vision);
        let d = s.step_tick(&ExtTickContext::default());
        assert!(d.can_walk_water && d.move_speed_mult > 1.35);

        s.woodie.transform_idol(WoodieForm::Weremoose).unwrap();
        let d = s.step_tick(&ExtTickContext::default());
        assert!((d.incoming_damage_mult - 0.10).abs() < 1e-5);
        assert!((s.woodie.attack_damage() - 59.5).abs() < 1e-4);
    }

    #[test]
    fn wes_low_vitals_damage_and_balloons() {
        let mut s = ExtendedCharacterState::new(FullRosterId::Wes);
        assert_eq!((s.max_health, s.max_hunger, s.max_sanity), (75.0, 75.0, 75.0));
        assert!((s.wes.damage_mult() - 0.75).abs() < 1e-5);
        assert!(s.wes.cold_insulation_penalty() < 0.0);
        let delta_s = s.wes.craft_balloon(BalloonKind::Speed, s.sanity).unwrap();
        s.sanity += delta_s;
        s.wes.craft_balloon(BalloonKind::Taunt, s.sanity).unwrap();
        assert_eq!(s.wes.active_balloons, 2);
        let d = s.step_tick(&ExtTickContext {
            ambient_cold_drain: 4.0,
            ..Default::default()
        });
        assert!(d.move_speed_mult > 1.2);
        assert!(d.hunger_delta < -(tuning_ext::BASE_HUNGER_RATE as f32));
        assert!(d.health_delta < 0.0);
        assert!((s.wes.pop_balloon(BalloonKind::Taunt).unwrap() - 5.0).abs() < 1e-5);
    }

    #[test]
    fn maxwell_passive_sanity_and_shadow_puppets() {
        let mut s = ExtendedCharacterState::new(FullRosterId::Maxwell);
        assert!((s.maxwell.passive_sanity_regen_per_min() - 6.666_667).abs() < 1e-3);
        s.maxwell.summon_puppet(ShadowPuppetKind::ShadowLogger).unwrap();
        s.maxwell.summon_puppet(ShadowPuppetKind::ShadowMiner).unwrap();
        s.maxwell.summon_puppet(ShadowPuppetKind::ShadowDuelist).unwrap();
        assert!((s.maxwell.effective_max_sanity(200.0) - 50.0).abs() < 1e-3);
        s.step_tick(&ExtTickContext::default());
        assert!(s.sanity <= 50.0 + 1e-4);
        assert!(s.maxwell.dismiss_puppet(ShadowPuppetKind::ShadowDuelist));
        assert!((s.maxwell.effective_max_sanity(200.0) - 120.0).abs() < 1e-3);
    }

    #[test]
    fn wigfrid_carnivore_leech_and_songs() {
        let mut s = ExtendedCharacterState::new(FullRosterId::Wigfrid);
        assert!(s.wigfrid.validate_diet(false).is_err());
        assert!(s.wigfrid.validate_diet(true).is_ok());
        assert!((s.wigfrid.attack_damage_mult() - 1.25).abs() < 1e-5);
        assert!((s.wigfrid.incoming_damage_mult() - 0.75).abs() < 1e-5);
        assert!(s.wigfrid.set_song_slot(0, Some(InspirationSong::HeartrendingBallad)).is_err());
        for _ in 0..10 {
            let (hp_l, san_l, _) = s.wigfrid.on_attack_hit(42.5, 200.0);
            assert!(hp_l > 0.0 && san_l > 0.0);
        }
        assert!(s.wigfrid.inspiration >= 20.0);
        s.wigfrid.set_song_slot(0, Some(InspirationSong::HeartrendingBallad)).unwrap();
        let d = s.step_tick(&ExtTickContext::default());
        assert!(d.health_delta > 0.0);
    }

    #[test]
    fn webber_spider_monster_meat_and_silk_beard() {
        let mut s = ExtendedCharacterState::new(FullRosterId::Webber);
        assert!(s.webber.spider_neutral);
        s.webber.befriend_spider(3);
        assert_eq!(s.webber.befriended_spiders, 3);
        let meal = s.webber.evaluate_food(true, -20.0, 18.75, -15.0);
        assert_eq!((meal.health_delta, meal.sanity_delta), (0.0, 0.0));
        assert!(s.webber.shave_beard().is_err());
        s.step_tick(&ExtTickContext {
            dt_sec: 9.0 * 480.0,
            ..Default::default()
        });
        assert_eq!(s.webber.beard_stage(), 3);
        assert!(s.webber.beard_insulation() > 100.0);
        assert_eq!(s.webber.shave_beard().unwrap(), 6);
        assert_eq!(s.webber.beard_stage(), 0);
    }

    #[test]
    fn winona_fast_craft_charlie_tape_and_grid() {
        let mut s = ExtendedCharacterState::new(FullRosterId::Winona);
        assert!((s.winona.fast_craft_time_sec() - 0.5).abs() < 1e-5);
        assert!(s.winona.try_block_charlie_hit());
        assert!(!s.winona.try_block_charlie_hit());
        s.step_tick(&ExtTickContext {
            active_light_nearby: true,
            ..Default::default()
        });
        assert!(s.winona.charlie_first_hit_shield);
        assert!((s.winona.repair_with_tape(0.4, 0.5) - 0.9).abs() < 1e-5);
        s.winona.deploy_catapult();
        assert!(s.winona.catapult_volley_damage().is_err());
        s.winona.refuel_generator(180.0, false);
        assert!((s.winona.catapult_volley_damage().unwrap() - 46.75).abs() < 1e-3);
    }

    #[test]
    fn warly_crockpot_memory_and_spices() {
        let mut s = ExtendedCharacterState::new(FullRosterId::Warly);
        assert!(s.warly.eat_dish(1, false, 10.0, 20.0, 5.0).is_err());
        let first = s.warly.eat_dish(42, true, 20.0, 50.0, 10.0).unwrap();
        let second = s.warly.eat_dish(42, true, 20.0, 50.0, 10.0).unwrap();
        let third = s.warly.eat_dish(42, true, 20.0, 50.0, 10.0).unwrap();
        assert!(first.memory_multiplier > second.memory_multiplier);
        assert!(second.memory_multiplier > third.memory_multiplier);

        s.warly.apply_spice(SpiceKind::Chili, 240.0);
        assert!((s.warly.spice_damage_mult() - 1.2).abs() < 1e-5);
        s.warly.apply_spice(SpiceKind::Garlic, 240.0);
        assert!((s.warly.spice_damage_taken_mult() - 0.67).abs() < 1e-5);
        s.warly.apply_spice(SpiceKind::Sugar, 240.0);
        assert!((s.warly.spice_work_mult() - 2.0).abs() < 1e-5);
        s.warly.apply_spice(SpiceKind::Salt, 240.0);
        assert!((s.warly.spice_heal_mult() - 1.25).abs() < 1e-5);

        s.step_tick(&ExtTickContext {
            dt_sec: 961.0,
            ..Default::default()
        });
        assert!(s.warly.food_memory.is_empty());
    }

    #[test]
    fn wortox_souls_overload_hop_release_and_food() {
        let mut s = ExtendedCharacterState::new(FullRosterId::Wortox);
        let (kept, dropped, san_p) = s.wortox.gain_souls(23);
        assert_eq!((kept, dropped), (20, 3));
        assert!(san_p < 0.0);
        let hop1 = s.wortox.soul_hop().unwrap();
        assert_eq!(hop1, 19);
        let hop2 = s.wortox.soul_hop().unwrap();
        assert_eq!(hop2, 19); // Free follow-up hop
        let heal = s.wortox.soul_release_heal(2).unwrap();
        assert!((heal - 16.0).abs() < 1e-5);
        let (hu, san) = s.wortox.eat_soul().unwrap();
        assert!((hu - 18.75).abs() < 1e-5 && (san - (-5.0)).abs() < 1e-5);
        let food = s.wortox.evaluate_normal_food(20.0, 40.0, 10.0);
        assert_eq!((food.health_delta, food.hunger_delta, food.sanity_delta), (10.0, 20.0, 5.0));
    }

    #[test]
    fn wormwood_no_food_heal_compost_bloom_and_fire() {
        let mut s = ExtendedCharacterState::new(FullRosterId::Wormwood);
        let food = s.wormwood.evaluate_food(40.0, 25.0, 10.0);
        assert_eq!(food.health_delta, 0.0);
        assert!(s.wormwood.plant_seed() > 0.0);
        assert!(s.wormwood.chop_tree() < 0.0);
        assert!((s.wormwood.fire_damage_mult() - 1.25).abs() < 1e-5);

        s.health = 100.0;
        s.wormwood.apply_compost_wrap();
        let d = s.step_tick(&ExtTickContext {
            dt_sec: 16.0,
            is_spring: false,
            ..Default::default()
        });
        assert!((d.health_delta - 16.0).abs() < 1e-4);

        let d_spring = s.step_tick(&ExtTickContext {
            dt_sec: 1500.0,
            is_spring: true,
            ..Default::default()
        });
        assert_eq!(s.wormwood.bloom_stage, 3);
        assert!((d_spring.move_speed_mult - 1.20).abs() < 1e-5);
        assert!(s.wormwood.hunger_rate_mult() > 1.5);
    }

    #[test]
    fn wurt_veg_king_marsh_and_wetness() {
        let mut s = ExtendedCharacterState::new(FullRosterId::Wurt);
        assert!(s.wurt.evaluate_food(true, false, 10.0, 20.0, 0.0).is_err());
        let veg = s.wurt.evaluate_food(false, true, 10.0, 30.0, 5.0).unwrap();
        assert!((veg.hunger_delta - 40.0).abs() < 1e-4);
        assert_eq!((s.wurt.wetness_sanity_drain(), s.wurt.slip_penalty()), (0.0, 0.0));
        let d = s.step_tick(&ExtTickContext {
            on_marsh_turf: true,
            merm_king_alive: true,
            wetness_delta: 20.0,
            ..Default::default()
        });
        assert!((d.move_speed_mult - 1.30).abs() < 1e-5);
        assert_eq!((s.max_health, s.max_hunger, s.max_sanity), (250.0, 250.0, 200.0));
    }

    #[test]
    fn walter_fearless_woby_and_slingshot() {
        let mut s = ExtendedCharacterState::new(FullRosterId::Walter);
        assert_eq!(s.walter.fearless_sanity_drain(-5.0), 0.0);
        assert!(s.walter.sanity_loss_on_damage(20.0, false) < 0.0);
        assert!(s.walter.toggle_mount().is_err());
        s.walter.feed_woby(50.0);
        assert_eq!(s.walter.woby_form, WobyForm::Big);
        assert!(s.walter.toggle_mount().unwrap());
        s.walter.equipped_ammo = SlingshotAmmo::Marble;
        let shot = s.walter.fire_slingshot().unwrap();
        assert!((shot.damage - 51.0).abs() < 1e-5);
        s.walter.equipped_ammo = SlingshotAmmo::Freeze;
        let fshot = s.walter.fire_slingshot().unwrap();
        assert!((fshot.coldness - 2.0).abs() < 1e-5);
        s.walter.equipped_ammo = SlingshotAmmo::Slow;
        let sshot = s.walter.fire_slingshot().unwrap();
        assert!(sshot.slows_target);
    }

    #[test]
    fn wanda_oldage_tiers_and_pocketwatches() {
        let mut s = ExtendedCharacterState::new(FullRosterId::Wanda);
        assert_eq!(s.wanda.age_tier(), WandaAgeTier::Middle);
        assert!((s.wanda.shadow_damage_mult() - 1.2).abs() < 1e-5);

        s.wanda.use_ageless_watch().unwrap();
        assert_eq!(s.wanda.age_tier(), WandaAgeTier::Young);
        assert!((s.wanda.warp_distance() - 8.0).abs() < 1e-5);
        assert!(s.wanda.use_ageless_watch().is_err());

        s.wanda.apply_age_damage(120.0); // +48 years -> 68 (Old)
        assert_eq!(s.wanda.age_tier(), WandaAgeTier::Old);
        assert!((s.wanda.shadow_damage_mult() - 1.75).abs() < 1e-5);
        assert!((s.wanda.regular_damage_mult() - 0.5).abs() < 1e-5);

        s.wanda.set_backtrek_anchor((10.0, 0.0, -5.0));
        assert!((s.wanda.use_backstep_watch().unwrap() - 2.0).abs() < 1e-5);
        assert_eq!(s.wanda.use_backtrek_watch().unwrap(), (10.0, 0.0, -5.0));
        assert!(s.wanda.use_backtrek_watch().is_err());
    }

    #[test]
    fn determinism_digest_across_identical_runs() {
        let run = || {
            let mut digests = Vec::with_capacity(12);
            for id in FullRosterId::EXTENDED_ALL {
                let mut s = ExtendedCharacterState::new(id);
                s.step_tick(&ExtTickContext {
                    dt_sec: 5.0,
                    is_spring: true,
                    on_marsh_turf: true,
                    merm_king_alive: true,
                    monster_sanity_drain_per_sec: -0.5,
                    ..Default::default()
                });
                digests.push(s.state_digest());
            }
            digests
        };
        let a = run();
        let b = run();
        assert_eq!(a, b);
        assert_eq!(a.len(), 12);
        for pair in a.windows(2) {
            assert_ne!(pair[0], pair[1]);
        }
    }

    #[test]
    fn step_tick_rejects_non_finite_inputs_and_clamps_compost_heal() {
        let mut s = ExtendedCharacterState::new(FullRosterId::Wormwood);
        let d_before = s.state_digest();
        let _ = s.step_tick(&ExtTickContext {
            dt_sec: f32::NAN,
            ..Default::default()
        });
        assert_eq!(s.state_digest(), d_before);
        let _ = s.step_tick(&ExtTickContext {
            dt_sec: f32::INFINITY,
            ..Default::default()
        });
        assert_eq!(s.state_digest(), d_before);

        let mut wurt = ExtendedCharacterState::new(FullRosterId::Wurt);
        let d = wurt.step_tick(&ExtTickContext {
            dt_sec: 1.0,
            monster_sanity_drain_per_sec: f32::INFINITY,
            wetness_delta: f32::NAN,
            ambient_cold_drain: f32::INFINITY,
            ..Default::default()
        });
        assert!(d.sanity_delta.is_finite() && wurt.sanity.is_finite() && wurt.wurt.wetness.is_finite());

        // Wormwood compost heal: remaining = 1.0s, step dt = 100.0s must only accumulate 1.0s!
        let mut wm = ExtendedCharacterState::new(FullRosterId::Wormwood);
        wm.health = 50.0;
        wm.wormwood.compost_heal_remaining_sec = 1.0;
        wm.wormwood.compost_heal_tick_accum = 0.0;
        let tick = tuning_ext::WORMWOOD_COMPOST_HEALOVERTIME_TICK as f32;
        let delta = wm.step_tick(&ExtTickContext {
            dt_sec: 100.0,
            ..Default::default()
        });
        assert_eq!(wm.wormwood.compost_heal_remaining_sec, 0.0);
        assert!(wm.wormwood.compost_heal_tick_accum < tick);
        let max_expected_ticks = (1.0 / tick).floor();
        assert!(
            delta.health_delta <= max_expected_ticks * (tuning_ext::WORMWOOD_COMPOST_HEALOVERTIME_HEALTH as f32) + 1e-4,
            "compost heal leaked beyond remaining duration: {}",
            delta.health_delta
        );
    }
}
