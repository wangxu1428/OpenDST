//! Deterministic native Day-1 survival simulation.

use serde::de::{Error as DeError, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

pub mod tuning {
    pub const WILSON_HEALTH: f32 = 150.0;
    pub const WILSON_HUNGER: f32 = 150.0;
    pub const WILSON_SANITY: f32 = 200.0;
    pub const WILSON_RUN_SPEED: f32 = 6.0;
    pub const SEG_TIME: f32 = 30.0;
    pub const DAY_SEGMENTS: u8 = 10;
    pub const DUSK_SEGMENTS: u8 = 4;
    pub const NIGHT_SEGMENTS: u8 = 2;
    pub const TOTAL_DAY_TIME: f32 = 480.0;
    pub const WILSON_HUNGER_RATE: f32 = 75.0 / 480.0;
    pub const STARVE_KILL_TIME: f32 = 120.0;
    pub const STARVE_DAMAGE_RATE: f32 = 150.0 / 120.0;
    pub const SANITY_NIGHT_MID: f32 = -5.0 / 60.0;
    pub const SANITY_NIGHT_DARK: f32 = -50.0 / 60.0;
    pub const SANITY_NIGHT_DRAIN_RATE: f32 = SANITY_NIGHT_MID;
    pub const AXE_USES: u16 = 100;
    pub const EVERGREEN_CHOPS_SMALL: u8 = 5;
    pub const EVERGREEN_CHOPS_NORMAL: u8 = 10;
    pub const EVERGREEN_CHOPS_TALL: u8 = 15;
    pub const CALORIES_TINY: f32 = 9.375;
    pub const CALORIES_SMALL: f32 = 12.5;
    pub const HEALING_TINY: f32 = 1.0;
    pub const CAMPFIRE_FUEL_START: f32 = 135.0;
    pub const CAMPFIRE_FUEL_MAX: f32 = 270.0;
    pub const CAMPFIRE_LIGHT_RADIUS: f32 = 12.0;
    pub const SMALL_FUEL: f32 = 15.0;
    pub const MED_FUEL: f32 = 45.0;
    pub const LARGE_FUEL: f32 = 180.0;
    pub const FUEL_SMALL: f32 = SMALL_FUEL;
    pub const FUEL_MED: f32 = MED_FUEL;
    pub const CHARLIE_WARN_SECONDS: f32 = 5.0;
    pub const CHARLIE_ATTACK_SECONDS: f32 = 8.0;
    pub const CHARLIE_DAMAGE: f32 = 100.0;
    pub const INTERACT_RADIUS: f32 = 3.2;
    pub const PICKUP_RADIUS: f32 = 2.6;
    pub const INVENTORY_SLOTS: usize = 15;

    pub fn engine_tuning_entries() -> [(&'static str, f64); 22] {
        [
            ("SEG_TIME", f64::from(SEG_TIME)),
            ("TOTAL_DAY_TIME", f64::from(TOTAL_DAY_TIME)),
            ("WILSON_HEALTH", f64::from(WILSON_HEALTH)),
            ("WILSON_HUNGER", f64::from(WILSON_HUNGER)),
            ("WILSON_SANITY", f64::from(WILSON_SANITY)),
            ("WILSON_HUNGER_RATE", f64::from(WILSON_HUNGER_RATE)),
            ("WILSON_RUN_SPEED", f64::from(WILSON_RUN_SPEED)),
            ("STARVE_KILL_TIME", f64::from(STARVE_KILL_TIME)),
            ("AXE_USES", f64::from(AXE_USES)),
            ("EVERGREEN_CHOPS_SMALL", f64::from(EVERGREEN_CHOPS_SMALL)),
            ("EVERGREEN_CHOPS_NORMAL", f64::from(EVERGREEN_CHOPS_NORMAL)),
            ("EVERGREEN_CHOPS_TALL", f64::from(EVERGREEN_CHOPS_TALL)),
            ("CALORIES_TINY", f64::from(CALORIES_TINY)),
            ("CALORIES_SMALL", f64::from(CALORIES_SMALL)),
            ("HEALING_TINY", f64::from(HEALING_TINY)),
            ("CAMPFIRE_FUEL_MAX", f64::from(CAMPFIRE_FUEL_MAX)),
            ("CAMPFIRE_FUEL_START", f64::from(CAMPFIRE_FUEL_START)),
            ("SMALL_FUEL", f64::from(SMALL_FUEL)),
            ("MED_FUEL", f64::from(MED_FUEL)),
            ("LARGE_FUEL", f64::from(LARGE_FUEL)),
            ("SANITY_NIGHT_MID", f64::from(SANITY_NIGHT_MID)),
            ("SANITY_NIGHT_DARK", f64::from(SANITY_NIGHT_DARK)),
        ]
    }
}

macro_rules! numeric_enum {
    ($name:ident { $($variant:ident = $code:expr),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[repr(u8)]
        pub enum $name { $($variant = $code),+ }

        impl Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where S: Serializer {
                serializer.serialize_u8(*self as u8)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where D: Deserializer<'de> {
                struct EnumVisitor;
                impl<'de> Visitor<'de> for EnumVisitor {
                    type Value = $name;
                    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                        formatter.write_str(concat!("a numeric ", stringify!($name), " code"))
                    }
                    fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E>
                    where E: DeError {
                        match value { $($code => Ok($name::$variant),)+ _ => Err(E::custom(concat!("invalid ", stringify!($name), " code"))) }
                    }
                    fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E>
                    where E: DeError {
                        if value < 0 { return Err(E::custom(concat!("invalid ", stringify!($name), " code"))); }
                        self.visit_u64(value as u64)
                    }
                }
                deserializer.deserialize_u8(EnumVisitor)
            }
        }
    };
}

numeric_enum!(SurvivalScenario {
    Day1Survival = 0,
    V06Survival = 1,
    V07World = 2,
    V08RaidCoop = 3,
});

impl Default for SurvivalScenario {
    fn default() -> Self {
        Self::Day1Survival
    }
}

numeric_enum!(ItemKind {
    None = 0,
    Twigs = 1,
    CutGrass = 2,
    Flint = 3,
    Log = 4,
    Berries = 5,
    Pinecone = 6,
    Axe = 7,
    Rocks = 8,
    GoldNugget = 9,
    Pickaxe = 10,
    Torch = 11,
    Rope = 12,
    Boards = 13,
    CutStone = 14,
    Spear = 15,
    ArmorWood = 16,
    ArmorGrass = 17,
    Meat = 18,
    CookedMeat = 19,
    MonsterMeat = 20,
    CookedMonsterMeat = 21,
    BerriesCooked = 22,
    Silk = 23,
    SpiderGland = 24,
    Charcoal = 25,
    Meatballs = 26,
    MeatyStew = 27,
    Ratatouille = 28,
    FistfulOfJam = 29,
    MonsterLasagna = 30,
    WetGoop = 31,
    SpoiledFood = 32,
    WinterHat = 33,
    BeefaloHat = 34,
    EarmuffsHat = 35,
    StrawHat = 36,
    Umbrella = 37,
    RainHat = 38,
    RainCoat = 39,
    HeatRock = 40,
    Backpack = 41,
    Seeds = 42,
    Poop = 43,
    Carrot = 44,
    CarrotCooked = 45,
    BeefaloWool = 46,
    PigSkin = 47,
    Houndstooth = 48,
    DeerclopsEyeball = 49,
    BeargerFur = 50,
    Reviver = 51,
    RedGem = 52,
    BlueGem = 53,
});

impl Default for ItemKind {
    fn default() -> Self {
        Self::None
    }
}

impl ItemKind {
    pub const fn from_u8(code: u8) -> Self {
        match code {
            1 => Self::Twigs,
            2 => Self::CutGrass,
            3 => Self::Flint,
            4 => Self::Log,
            5 => Self::Berries,
            6 => Self::Pinecone,
            7 => Self::Axe,
            8 => Self::Rocks,
            9 => Self::GoldNugget,
            10 => Self::Pickaxe,
            11 => Self::Torch,
            12 => Self::Rope,
            13 => Self::Boards,
            14 => Self::CutStone,
            15 => Self::Spear,
            16 => Self::ArmorWood,
            17 => Self::ArmorGrass,
            18 => Self::Meat,
            19 => Self::CookedMeat,
            20 => Self::MonsterMeat,
            21 => Self::CookedMonsterMeat,
            22 => Self::BerriesCooked,
            23 => Self::Silk,
            24 => Self::SpiderGland,
            25 => Self::Charcoal,
            26 => Self::Meatballs,
            27 => Self::MeatyStew,
            28 => Self::Ratatouille,
            29 => Self::FistfulOfJam,
            30 => Self::MonsterLasagna,
            31 => Self::WetGoop,
            32 => Self::SpoiledFood,
            33 => Self::WinterHat,
            34 => Self::BeefaloHat,
            35 => Self::EarmuffsHat,
            36 => Self::StrawHat,
            37 => Self::Umbrella,
            38 => Self::RainHat,
            39 => Self::RainCoat,
            40 => Self::HeatRock,
            41 => Self::Backpack,
            42 => Self::Seeds,
            43 => Self::Poop,
            44 => Self::Carrot,
            45 => Self::CarrotCooked,
            46 => Self::BeefaloWool,
            47 => Self::PigSkin,
            48 => Self::Houndstooth,
            49 => Self::DeerclopsEyeball,
            50 => Self::BeargerFur,
            51 => Self::Reviver,
            52 => Self::RedGem,
            53 => Self::BlueGem,
            _ => Self::None,
        }
    }

    pub const fn max_stack(&self) -> u16 {
        match self {
            Self::Twigs | Self::CutGrass | Self::Flint | Self::Berries | Self::Pinecone
            | Self::Rocks | Self::GoldNugget | Self::Rope | Self::CutStone | Self::Meat
            | Self::CookedMeat | Self::MonsterMeat | Self::CookedMonsterMeat
            | Self::BerriesCooked | Self::Silk | Self::SpiderGland | Self::Charcoal
            | Self::SpoiledFood | Self::Seeds | Self::Carrot | Self::CarrotCooked
            | Self::BeefaloWool | Self::PigSkin | Self::Houndstooth | Self::RedGem
            | Self::BlueGem => 40,
            Self::Log | Self::Boards | Self::Poop => 20,
            Self::BeargerFur => 10,
            Self::Axe | Self::Pickaxe | Self::Torch | Self::Spear | Self::ArmorWood
            | Self::ArmorGrass | Self::WinterHat | Self::BeefaloHat | Self::EarmuffsHat
            | Self::StrawHat | Self::Umbrella | Self::RainHat | Self::RainCoat
            | Self::HeatRock | Self::Backpack | Self::DeerclopsEyeball | Self::Reviver => 1,
            Self::Meatballs | Self::MeatyStew | Self::Ratatouille | Self::FistfulOfJam
            | Self::MonsterLasagna | Self::WetGoop => 20,
            Self::None => 0,
        }
    }

    pub const fn prefab_id(&self) -> u16 {
        match self {
            Self::None => 0,
            Self::Twigs => 9,
            Self::CutGrass => 10,
            Self::Flint => 5,
            Self::Log => 8,
            Self::Berries => 11,
            Self::Pinecone => 12,
            Self::Axe => 13,
            Self::Rocks => 14,
            Self::GoldNugget => 15,
            Self::Pickaxe => 16,
            Self::Torch => 17,
            Self::Rope => 18,
            Self::Boards => 19,
            Self::CutStone => 20,
            Self::Spear => 21,
            Self::ArmorWood => 22,
            Self::ArmorGrass => 23,
            Self::Meat => 24,
            Self::CookedMeat => 25,
            Self::MonsterMeat => 26,
            Self::CookedMonsterMeat => 27,
            Self::BerriesCooked => 28,
            Self::Silk => 29,
            Self::SpiderGland => 30,
            Self::Charcoal => 31,
            Self::Meatballs => 32,
            Self::MeatyStew => 33,
            Self::Ratatouille => 34,
            Self::FistfulOfJam => 35,
            Self::MonsterLasagna => 36,
            Self::WetGoop => 37,
            Self::SpoiledFood => 38,
            Self::WinterHat => 48,
            Self::BeefaloHat => 49,
            Self::EarmuffsHat => 50,
            Self::StrawHat => 51,
            Self::Umbrella => 52,
            Self::RainHat => 53,
            Self::RainCoat => 54,
            Self::HeatRock => 55,
            Self::Backpack => 56,
            Self::Seeds => 57,
            Self::Poop => 58,
            Self::Carrot => 59,
            Self::CarrotCooked => 60,
            Self::BeefaloWool => 61,
            Self::PigSkin => 62,
            Self::Houndstooth => 66,
            Self::DeerclopsEyeball => 67,
            Self::BeargerFur => 68,
            Self::Reviver => 69,
            Self::RedGem => 70,
            Self::BlueGem => 71,
        }
    }

    pub const fn prefab_name(&self) -> &'static str {
        match self {
            Self::None => "",
            Self::Twigs => "twigs",
            Self::CutGrass => "cutgrass",
            Self::Flint => "flint",
            Self::Log => "log",
            Self::Berries => "berries",
            Self::Pinecone => "pinecone",
            Self::Axe => "axe",
            Self::Rocks => "rocks",
            Self::GoldNugget => "goldnugget",
            Self::Pickaxe => "pickaxe",
            Self::Torch => "torch",
            Self::Rope => "rope",
            Self::Boards => "boards",
            Self::CutStone => "cutstone",
            Self::Spear => "spear",
            Self::ArmorWood => "armorwood",
            Self::ArmorGrass => "armorgrass",
            Self::Meat => "meat",
            Self::CookedMeat => "cookedmeat",
            Self::MonsterMeat => "monstermeat",
            Self::CookedMonsterMeat => "cookedmonstermeat",
            Self::BerriesCooked => "berries_cooked",
            Self::Silk => "silk",
            Self::SpiderGland => "spidergland",
            Self::Charcoal => "charcoal",
            Self::Meatballs => "meatballs",
            Self::MeatyStew => "meatystew",
            Self::Ratatouille => "ratatouille",
            Self::FistfulOfJam => "jammypreserves",
            Self::MonsterLasagna => "monsterlasagna",
            Self::WetGoop => "wetgoop",
            Self::SpoiledFood => "spoiled_food",
            Self::WinterHat => "winterhat",
            Self::BeefaloHat => "beefalohat",
            Self::EarmuffsHat => "earmuffshat",
            Self::StrawHat => "strawhat",
            Self::Umbrella => "umbrella",
            Self::RainHat => "rainhat",
            Self::RainCoat => "raincoat",
            Self::HeatRock => "heatrock",
            Self::Backpack => "backpack",
            Self::Seeds => "seeds",
            Self::Poop => "poop",
            Self::Carrot => "carrot",
            Self::CarrotCooked => "carrot_cooked",
            Self::BeefaloWool => "beefalowool",
            Self::PigSkin => "pigskin",
            Self::Houndstooth => "houndstooth",
            Self::DeerclopsEyeball => "deerclops_eyeball",
            Self::BeargerFur => "bearger_fur",
            Self::Reviver => "reviver",
            Self::RedGem => "redgem",
            Self::BlueGem => "bluegem",
        }
    }

    pub const fn to_raid_item(self) -> Option<crate::bosses::RaidItemKind> {
        use crate::bosses::RaidItemKind as R;
        match self {
            Self::Spear => Some(R::Spear),
            Self::ArmorGrass => Some(R::ArmorGrass),
            Self::ArmorWood => Some(R::ArmorWood),
            Self::Meat => Some(R::Meat),
            Self::MonsterMeat => Some(R::MonsterMeat),
            Self::Houndstooth => Some(R::Houndstooth),
            Self::DeerclopsEyeball => Some(R::DeerclopsEyeball),
            Self::BeargerFur => Some(R::BeargerFur),
            Self::Reviver => Some(R::Reviver),
            Self::RedGem => Some(R::RedGem),
            Self::BlueGem => Some(R::BlueGem),
            Self::SpiderGland => Some(R::SpiderGland),
            Self::CutGrass => Some(R::CutGrass),
            Self::Log => Some(R::Log),
            _ => None,
        }
    }

    pub const fn from_raid_item(item: crate::bosses::RaidItemKind) -> Self {
        use crate::bosses::RaidItemKind as R;
        match item {
            R::Spear => Self::Spear,
            R::ArmorGrass => Self::ArmorGrass,
            R::ArmorWood => Self::ArmorWood,
            R::Meat => Self::Meat,
            R::MonsterMeat => Self::MonsterMeat,
            R::Houndstooth => Self::Houndstooth,
            R::DeerclopsEyeball => Self::DeerclopsEyeball,
            R::BeargerFur => Self::BeargerFur,
            R::Reviver => Self::Reviver,
            R::RedGem => Self::RedGem,
            R::BlueGem => Self::BlueGem,
            R::SpiderGland | R::HealingSalve => Self::SpiderGland,
            R::CutGrass => Self::CutGrass,
            R::Log => Self::Log,
        }
    }

    pub const fn to_climate_gear(self) -> crate::climate::ClimateGearKind {
        match self {
            Self::WinterHat => crate::climate::ClimateGearKind::WinterHat,
            Self::BeefaloHat => crate::climate::ClimateGearKind::BeefaloHat,
            Self::EarmuffsHat => crate::climate::ClimateGearKind::EarmuffsHat,
            Self::StrawHat => crate::climate::ClimateGearKind::StrawHat,
            Self::Umbrella => crate::climate::ClimateGearKind::Umbrella,
            Self::RainHat => crate::climate::ClimateGearKind::RainHat,
            Self::RainCoat => crate::climate::ClimateGearKind::RainCoat,
            _ => crate::climate::ClimateGearKind::None,
        }
    }
}

numeric_enum!(CraftRecipe {
    Axe = 1,
    Campfire = 2,
    Pickaxe = 3,
    Torch = 4,
    ArmorGrass = 5,
    ResearchLab = 6,
    Firepit = 7,
    Rope = 8,
    Boards = 9,
    CutStone = 10,
    Spear = 11,
    ArmorWood = 12,
    Cookpot = 13,
    Backpack = 14,
    WinterHat = 15,
    BeefaloHat = 16,
    Umbrella = 17,
    HeatRock = 18,
    TreasureChest = 19,
    IceBox = 20,
    FarmPlot = 21,
    Reviver = 22,
});

impl CraftRecipe {
    pub const fn tech_tier(self) -> crate::data::TechTier {
        match self {
            Self::Axe | Self::Campfire | Self::Pickaxe | Self::Torch | Self::ArmorGrass
            | Self::ResearchLab | Self::Firepit | Self::Reviver => crate::data::TechTier::None,
            Self::Rope | Self::Boards | Self::CutStone | Self::Spear | Self::ArmorWood
            | Self::Cookpot | Self::Backpack | Self::WinterHat | Self::BeefaloHat
            | Self::Umbrella | Self::HeatRock | Self::TreasureChest | Self::IceBox
            | Self::FarmPlot => crate::data::TechTier::ScienceOne,
        }
    }
}
numeric_enum!(DayPhase { Day = 0, Dusk = 1, Night = 2 });
numeric_enum!(PromptKind {
    None = 0,
    PickSapling = 1,
    PickGrass = 2,
    PickBerryBush = 3,
    PickupItem = 4,
    ChopEvergreen = 5,
    NeedAxeForTree = 6,
    RefuelCampfire = 7,
    MineRock = 8,
    NeedPickaxeForRock = 9,
    HarvestCookpot = 10,
    OpenContainer = 11,
    InteractFarmPlot = 12,
    HauntResurrectionStone = 13,
    ReviveGhost = 14,
});
numeric_enum!(EntityAnimState {
    Idle = 0,
    Run = 1,
    Chop = 2,
    Depleted = 3,
    LitSmall = 4,
    LitMed = 5,
    LitLarge = 6,
    Extinguished = 7,
});

pub fn pack_sg_facing(state: EntityAnimState, facing: u8) -> u8 {
    ((state as u8) << 2) | (facing & 0x03)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WorldClock {
    pub day: u32,
    pub time_in_day: f32,
}

impl Default for WorldClock {
    fn default() -> Self {
        Self { day: 1, time_in_day: 0.0 }
    }
}

impl WorldClock {
    pub fn phase(&self) -> DayPhase {
        let dusk_start = f32::from(tuning::DAY_SEGMENTS) * tuning::SEG_TIME;
        let night_start = dusk_start + f32::from(tuning::DUSK_SEGMENTS) * tuning::SEG_TIME;
        if self.time_in_day < dusk_start {
            DayPhase::Day
        } else if self.time_in_day < night_start {
            DayPhase::Dusk
        } else {
            DayPhase::Night
        }
    }

    pub fn phase_progress(&self) -> f32 {
        let (start, duration) = match self.phase() {
            DayPhase::Day => (0.0, f32::from(tuning::DAY_SEGMENTS) * tuning::SEG_TIME),
            DayPhase::Dusk => (
                f32::from(tuning::DAY_SEGMENTS) * tuning::SEG_TIME,
                f32::from(tuning::DUSK_SEGMENTS) * tuning::SEG_TIME,
            ),
            DayPhase::Night => (
                f32::from(tuning::DAY_SEGMENTS + tuning::DUSK_SEGMENTS) * tuning::SEG_TIME,
                f32::from(tuning::NIGHT_SEGMENTS) * tuning::SEG_TIME,
            ),
        };
        ((self.time_in_day - start) / duration).clamp(0.0, 1.0)
    }

    pub fn advance(&mut self, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let total = self.time_in_day + dt;
        if total >= tuning::TOTAL_DAY_TIME {
            let days = (total / tuning::TOTAL_DAY_TIME).floor();
            self.day = self.day.saturating_add(days.min(u32::MAX as f32) as u32);
            self.time_in_day = total.rem_euclid(tuning::TOTAL_DAY_TIME);
        } else {
            self.time_in_day = total;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct InventorySlot {
    pub item: ItemKind,
    pub count: u16,
    pub uses: u16,
    #[serde(default)]
    pub freshness_permille: u16,
    #[serde(default)]
    pub freshness_remainder: f32,
}

impl Default for InventorySlot {
    fn default() -> Self {
        Self { item: ItemKind::None, count: 0, uses: 0, freshness_permille: 0, freshness_remainder: 0.0 }
    }
}

fn default_player_temp() -> f32 {
    crate::climate::tuning::STARTING_TEMP as f32
}

fn default_tile_grass() -> u16 {
    opendst_world::worldsim::world_tiles::GRASS
}

fn default_life_state() -> crate::bosses::PlayerLifeState {
    crate::bosses::PlayerLifeState::Alive
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerSurvivalState {
    pub entity_id: u32,
    pub player_slot: u32,
    pub x: f32,
    pub z: f32,
    pub move_x: f32,
    pub move_z: f32,
    pub facing: u8,
    pub anim_state: EntityAnimState,
    pub chop_anim_ticks: u8,
    pub health: f32,
    pub hunger: f32,
    pub sanity: f32,
    pub slots: [InventorySlot; tuning::INVENTORY_SLOTS],
    pub hands: InventorySlot,
    #[serde(default)]
    pub body_item: ItemKind,
    #[serde(default)]
    pub body_uses: u16,
    #[serde(default)]
    pub attack_cooldown_s: f32,
    pub dark_timer: f32,
    pub charlie_warning: bool,
    pub in_light: bool,
    pub alive: bool,
    pub items_picked: u32,
    pub trees_chopped: u32,
    pub axes_crafted: u32,
    pub campfires_crafted: u32,
    pub charlie_hits: u16,
    #[serde(default)]
    pub kills: u16,
    #[serde(default)]
    pub prototyped_mask: u16,
    #[serde(default = "default_player_temp")]
    pub temperature_c: f32,
    #[serde(default)]
    pub wetness: f32,
    #[serde(default)]
    pub temp_state: crate::climate::EntityTemperature,
    #[serde(default)]
    pub wetness_state: crate::climate::WetnessState,
    #[serde(default)]
    pub heat_rock: Option<crate::climate::HeatRockState>,
    #[serde(default)]
    pub head_item: ItemKind,
    #[serde(default)]
    pub head_uses: u16,
    #[serde(default)]
    pub backpack_slots: Vec<InventorySlot>,
    #[serde(default)]
    pub biomes_visited_mask: u16,
    #[serde(default = "default_tile_grass")]
    pub current_tile_id: u16,
    #[serde(default)]
    pub prototyped_mask_v07: u32,
    #[serde(default = "default_life_state")]
    pub life_state: crate::bosses::PlayerLifeState,
    #[serde(default)]
    pub health_penalty: f32,
    #[serde(default)]
    pub freeze_timer_s: f32,
    #[serde(default)]
    pub sleep_timer_s: f32,
    #[serde(default)]
    pub used_resurrection_stones: std::collections::BTreeSet<u32>,
    #[serde(default)]
    pub boss_damage_dealt: f64,
}

impl PlayerSurvivalState {
    fn new(player_slot: u32) -> Self {
        let offset = if player_slot == 0 { 0.0 } else { (player_slot as f32) * 1.25 };
        Self {
            entity_id: u32::MAX.wrapping_sub(player_slot),
            player_slot,
            x: offset,
            z: 0.0,
            move_x: 0.0,
            move_z: 0.0,
            facing: 0,
            anim_state: EntityAnimState::Idle,
            chop_anim_ticks: 0,
            health: tuning::WILSON_HEALTH,
            hunger: tuning::WILSON_HUNGER,
            sanity: tuning::WILSON_SANITY,
            slots: [InventorySlot::default(); tuning::INVENTORY_SLOTS],
            hands: InventorySlot::default(),
            body_item: ItemKind::None,
            body_uses: 0,
            attack_cooldown_s: 0.0,
            dark_timer: 0.0,
            charlie_warning: false,
            in_light: true,
            alive: true,
            items_picked: 0,
            trees_chopped: 0,
            axes_crafted: 0,
            campfires_crafted: 0,
            charlie_hits: 0,
            kills: 0,
            prototyped_mask: 0,
            temperature_c: default_player_temp(),
            wetness: 0.0,
            temp_state: crate::climate::EntityTemperature::new(),
            wetness_state: crate::climate::WetnessState::new(),
            heat_rock: None,
            head_item: ItemKind::None,
            head_uses: 0,
            backpack_slots: Vec::new(),
            biomes_visited_mask: 1,
            current_tile_id: default_tile_grass(),
            prototyped_mask_v07: 0,
            life_state: crate::bosses::PlayerLifeState::Alive,
            health_penalty: 0.0,
            freeze_timer_s: 0.0,
            sleep_timer_s: 0.0,
            used_resurrection_stones: std::collections::BTreeSet::new(),
            boss_damage_dealt: 0.0,
        }
    }

    pub fn effective_max_health(&self) -> f32 {
        let clamped = self
            .health_penalty
            .clamp(0.0, crate::bosses::tuning::MAXIMUM_HEALTH_PENALTY as f32);
        (tuning::WILSON_HEALTH * (1.0 - clamped)).max(1.0)
    }

    pub fn to_boss_armor(&self) -> crate::bosses::ArmorKind {
        if self.body_uses == 0 {
            return crate::bosses::ArmorKind::None;
        }
        match self.body_item {
            ItemKind::ArmorWood => crate::bosses::ArmorKind::ArmorWood,
            ItemKind::ArmorGrass => crate::bosses::ArmorKind::ArmorGrass,
            _ => crate::bosses::ArmorKind::None,
        }
    }

    pub fn can_act_living(&self) -> bool {
        self.alive
            && self.life_state == crate::bosses::PlayerLifeState::Alive
            && self.freeze_timer_s <= 0.0
            && self.sleep_timer_s <= 0.0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SurvivalEntityKind {
    Evergreen { chops_left: u8, max_chops: u8 },
    Sapling { regrow_secs: f32 },
    Grass { regrow_secs: f32 },
    BerryBush { regrow_secs: f32 },
    GroundItem { item: ItemKind, count: u16, uses: u16 },
    Campfire { fuel: f32, max_fuel: f32 },
    Rock { rocks_left: u8, flint_left: u8, gold_left: u8 },
    ResearchLab,
    Firepit { fuel: f32, max_fuel: f32 },
    Cookpot {
        slots: [ItemKind; 4],
        cook_timer: f32,
        cook_duration_s: f32,
        cook_result: ItemKind,
    },
    SpiderDen,
    PigHouse,
    Spider { brain: crate::ai::MobBrain },
    Pigman { brain: crate::ai::MobBrain },
    Hound { brain: crate::ai::MobBrain },
    TreasureChest { container_id: u32 },
    IceBox { container_id: u32 },
    FarmPlot { plot_id: u32 },
    ResurrectionStone { stone_id: u32 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SurvivalEntity {
    pub id: u32,
    pub x: f32,
    pub z: f32,
    pub kind: SurvivalEntityKind,
    pub alive: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SurvivalCommand {
    MoveIntent { player_slot: u32, x: f32, z: f32 },
    SmartAction { player_slot: u32 },
    CraftRecipe { player_slot: u32, recipe: CraftRecipe },
    UseSlot { player_slot: u32, slot: u8 },
    AttackNearest { player_slot: u32 },
    AttackEntity { player_slot: u32, entity_id: u32 },
    CookpotInsert { player_slot: u32, slot: u8 },
    ContainerTransfer { player_slot: u32, container_id: u32, slot: u8, to_container: bool },
    FarmInteract { player_slot: u32, plot_id: u32, action: u8, item_slot: u8 },
    ScenarioAdvanceClimate { player_slot: u32, season: u8, season_day: u16, rain_rate_u8: u8 },
    ContainerCasOp {
        player_slot: u32,
        target_tick: u32,
        client_seq: u32,
        client_op_id: u32,
        container_id: u32,
        slot: u8,
        op_kind: u8,
        item_kind: u8,
        count: u16,
        expected_version: u64,
    },
    ReviveInteract {
        player_slot: u32,
        mode: u8,
        target_id: u32,
    },
    ScenarioRaidTrigger {
        player_slot: u32,
        action: u8,
        target_slot: u8,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V07HudFields {
    pub season: u8,
    pub season_day: u16,
    pub ambient_temp_c_x10: i16,
    pub player_temp_c_x10: i16,
    pub wetness_u8: u8,
    pub rain_rate_u8: u8,
    pub current_tile_id: u16,
    pub head_item: u8,
    pub head_uses: u16,
    pub backpack_item_count: u8,
    pub chest_item_count: u8,
    pub farm_stage: u8,
    pub farm_growth_u8: u8,
    pub biomes_visited_mask: u16,
}

impl Default for V07HudFields {
    fn default() -> Self {
        Self {
            season: 0,
            season_day: 1,
            ambient_temp_c_x10: 200,
            player_temp_c_x10: 350,
            wetness_u8: 0,
            rain_rate_u8: 0,
            current_tile_id: 0,
            head_item: 0,
            head_uses: 0,
            backpack_item_count: 0,
            chest_item_count: 0,
            farm_stage: 0,
            farm_growth_u8: 0,
            biomes_visited_mask: 0,
        }
    }
}

mod rle_tiles {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S>(tiles: &Vec<u16>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut runs: Vec<(u16, u32)> = Vec::new();
        for &tile in tiles {
            if let Some(last) = runs.last_mut() {
                if last.0 == tile && last.1 < u32::MAX {
                    last.1 += 1;
                    continue;
                }
            }
            runs.push((tile, 1));
        }
        runs.serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Vec<u16>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let runs: Vec<(u16, u32)> = Vec::deserialize(deserializer)?;
        let mut total: usize = 0;
        for &(_, count) in &runs {
            total = total
                .checked_add(count as usize)
                .ok_or_else(|| serde::de::Error::custom("tile RLE overflow"))?;
            if total > 1_048_576 {
                return Err(serde::de::Error::custom("tile RLE exceeds maximum map size"));
            }
        }
        let mut tiles = Vec::with_capacity(total);
        for (tile, count) in runs {
            tiles.resize(tiles.len() + count as usize, tile);
        }
        Ok(tiles)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct V07WorldData {
    pub worldgen_seed: u64,
    pub map_width: u32,
    pub map_height: u32,
    pub tile_scale: f32,
    pub map_digest_128: u128,
    #[serde(with = "rle_tiles")]
    pub tiles: Vec<u16>,
    pub climate: crate::climate::ClimateWorldState,
    pub ambient_temp_c: f32,
    pub spawn_x: f32,
    pub spawn_z: f32,
    pub next_container_id: u32,
    pub next_plot_id: u32,
}

impl V07WorldData {
    pub fn validate_invariants(&self) -> Result<(), String> {
        if self.map_width == 0 || self.map_height == 0 {
            return Err(format!(
                "v07 map dimensions must be non-zero (got {}x{})",
                self.map_width, self.map_height
            ));
        }
        let expected_tiles = usize::try_from(self.map_width)
            .ok()
            .and_then(|w| usize::try_from(self.map_height).ok().and_then(|h| w.checked_mul(h)));
        if expected_tiles != Some(self.tiles.len()) {
            return Err(format!(
                "v07 tile count {} does not match {}x{}",
                self.tiles.len(),
                self.map_width,
                self.map_height
            ));
        }
        if !self.tile_scale.is_finite() || self.tile_scale <= 0.0 {
            return Err(format!(
                "v07 tile_scale must be finite and > 0.0 (got {})",
                self.tile_scale
            ));
        }
        if !self.ambient_temp_c.is_finite()
            || !self.spawn_x.is_finite()
            || !self.spawn_z.is_finite()
        {
            return Err("v07 ambient_temp_c/spawn coordinates must be finite".into());
        }
        Ok(())
    }

    pub fn world_to_tile(&self, x: f32, z: f32) -> Option<(u32, u32)> {
        if self.map_width == 0
            || self.map_height == 0
            || !x.is_finite()
            || !z.is_finite()
            || !self.tile_scale.is_finite()
            || self.tile_scale <= 0.0
        {
            return None;
        }
        let centre_x = (self.map_width as f32 - 1.0) * 0.5;
        let centre_z = (self.map_height as f32 - 1.0) * 0.5;
        let tx = (x / self.tile_scale + centre_x).round();
        let ty = (z / self.tile_scale + centre_z).round();
        if tx < 0.0 || ty < 0.0 || tx >= self.map_width as f32 || ty >= self.map_height as f32 {
            return None;
        }
        Some((tx as u32, ty as u32))
    }

    pub fn tile_at_world(&self, x: f32, z: f32) -> u16 {
        let Some((tx, ty)) = self.world_to_tile(x, z) else {
            return opendst_world::worldsim::world_tiles::INVALID;
        };
        let idx = ty as usize * self.map_width as usize + tx as usize;
        self.tiles
            .get(idx)
            .copied()
            .unwrap_or(opendst_world::worldsim::world_tiles::INVALID)
    }

    pub fn set_tile_at_world(&mut self, x: f32, z: f32, tile_id: u16) {
        if let Some((tx, ty)) = self.world_to_tile(x, z) {
            let idx = ty as usize * self.map_width as usize + tx as usize;
            if let Some(slot) = self.tiles.get_mut(idx) {
                *slot = tile_id;
            }
        }
    }

    pub fn is_walkable(&self, x: f32, z: f32) -> bool {
        let tile = self.tile_at_world(x, z);
        opendst_world::worldsim::is_land_tile(tile)
    }

    pub fn digest_into(&self, hasher: &mut crate::DigestHasher) {
        hasher.write_u64(self.worldgen_seed);
        hasher.write_u32(self.map_width);
        hasher.write_u32(self.map_height);
        hasher.write_f32(self.tile_scale);
        hasher.write_u64(self.map_digest_128 as u64);
        hasher.write_u64((self.map_digest_128 >> 64) as u64);
        hasher.write_u32(self.tiles.len() as u32);
        let mut run_tile = 0u16;
        let mut run_len = 0u32;
        for &tile in &self.tiles {
            if run_len > 0 && tile == run_tile {
                run_len += 1;
            } else {
                if run_len > 0 {
                    hasher.write_u16(run_tile);
                    hasher.write_u32(run_len);
                }
                run_tile = tile;
                run_len = 1;
            }
        }
        if run_len > 0 {
            hasher.write_u16(run_tile);
            hasher.write_u32(run_len);
        }
        let climate_digest = self.climate.climate_digest();
        hasher.write_u64(climate_digest.lo);
        hasher.write_u64(climate_digest.hi);
        hasher.write_f32(self.ambient_temp_c);
        hasher.write_f32(self.spawn_x);
        hasher.write_f32(self.spawn_z);
        hasher.write_u32(self.next_container_id);
        hasher.write_u32(self.next_plot_id);
    }
}

pub fn biome_bit_for_tile(tile_id: u16) -> u16 {
    use opendst_world::worldsim::world_tiles as wt;
    match tile_id {
        wt::GRASS => 1 << 0,
        wt::FOREST => 1 << 1,
        wt::SAVANNA => 1 << 2,
        wt::ROCKY => 1 << 3,
        wt::MARSH => 1 << 4,
        wt::DECIDUOUS => 1 << 5,
        wt::DIRT => 1 << 6,
        wt::PEBBLEBEACH | wt::METEOR | wt::SHELLBEACH | wt::WEB => 1 << 7,
        _ => 0,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct V08CasOutcome {
    pub client_op_id: u32,
    pub accepted: bool,
    pub conflict_reason: u8,
    pub server_version: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct V08RaidData {
    pub season: crate::bosses::SeasonKind,
    pub hound_scheduler: crate::bosses::HoundWaveScheduler,
    pub deerclops: Option<crate::bosses::DeerclopsStateGraph>,
    pub bearger: Option<crate::bosses::BeargerStateGraph>,
    pub revival_manager: crate::bosses::RevivalManager,
    pub shared_chest: crate::bosses::VersionedSharedChest,
    pub structures: std::collections::BTreeMap<u32, crate::bosses::CampStructure>,
    pub conflicts_arbitrated: u32,
    pub cas_commits: u32,
    pub items_duplicated: u32,
    pub conservation_ok: bool,
    pub revival_count: u32,
    pub last_revive_method: u8,
    pub deerclops_spawned: bool,
    pub deerclops_slain: bool,
    pub deerclops_eyeball_looted: bool,
    pub bearger_verified: bool,
    pub last_cas_by_player: std::collections::BTreeMap<u32, V08CasOutcome>,
}

impl V08RaidData {
    pub fn validate_invariants(&self) -> Result<(), String> {
        if !self.hound_scheduler.state_timer_s.is_finite()
            || !self.hound_scheduler.bark_timer_s.is_finite()
            || !self.hound_scheduler.spawn_timer_s.is_finite()
            || !self.hound_scheduler.spawn_stagger_s.is_finite()
        {
            return Err("v08 hound_scheduler has non-finite timer(s)".into());
        }
        for hound in &self.hound_scheduler.active_hounds {
            if !hound.x.is_finite()
                || !hound.z.is_finite()
                || !hound.hp.is_finite()
                || !hound.max_hp.is_finite()
                || hound.hp < 0.0
                || hound.max_hp <= 0.0
            {
                return Err(format!("v08 hound {} has invalid numeric state", hound.hound_id));
            }
        }
        if let Some(dc) = &self.deerclops {
            if !dc.x.is_finite()
                || !dc.z.is_finite()
                || !dc.hp.is_finite()
                || !dc.max_hp.is_finite()
                || dc.hp < 0.0
                || dc.max_hp <= 0.0
                || dc.damage_by_player.values().any(|v| !v.is_finite() || *v < 0.0)
            {
                return Err("v08 deerclops has invalid numeric state".into());
            }
        }
        if let Some(bg) = &self.bearger {
            if !bg.x.is_finite()
                || !bg.z.is_finite()
                || !bg.hp.is_finite()
                || !bg.max_hp.is_finite()
                || bg.hp < 0.0
                || bg.max_hp <= 0.0
                || bg.damage_by_player.values().any(|v| !v.is_finite() || *v < 0.0)
            {
                return Err("v08 bearger has invalid numeric state".into());
            }
        }
        if !self.shared_chest.x.is_finite()
            || !self.shared_chest.z.is_finite()
            || self.shared_chest.slots.is_empty()
        {
            return Err("v08 shared_chest has invalid coords or empty slot layout".into());
        }
        for (idx, slot) in self.shared_chest.slots.iter().enumerate() {
            if let Some(item) = slot.item {
                if slot.count == 0 || slot.count > item.max_stack() {
                    return Err(format!(
                        "v08 shared_chest slot {idx} has invalid count {} for {:?}",
                        slot.count, item
                    ));
                }
                if slot.freshness_permille > 1000 {
                    return Err(format!(
                        "v08 shared_chest slot {idx} has invalid freshness_permille {}",
                        slot.freshness_permille
                    ));
                }
            } else if slot.count != 0 || slot.uses != 0 || slot.freshness_permille != 0 {
                return Err(format!(
                    "v08 shared_chest empty slot {idx} has non-zero state (count={}, uses={}, freshness={})",
                    slot.count, slot.uses, slot.freshness_permille
                ));
            }
        }
        for (&rev_id, ch) in &self.revival_manager.active_channels {
            if !ch.elapsed_s.is_finite()
                || !ch.duration_s.is_finite()
                || ch.elapsed_s < 0.0
                || ch.duration_s <= 0.0
            {
                return Err(format!("v08 revive channel for player {rev_id} invalid"));
            }
        }
        for (&sid, st) in &self.structures {
            if !st.x.is_finite()
                || !st.z.is_finite()
                || !st.hp.is_finite()
                || !st.max_hp.is_finite()
                || !st.radius.is_finite()
                || st.max_hp <= 0.0
            {
                return Err(format!("v08 structure {sid} has invalid numeric state"));
            }
        }
        if self.last_revive_method > 2 {
            return Err(format!("v08 invalid last_revive_method {}", self.last_revive_method));
        }
        Ok(())
    }

    pub fn digest_into(&self, hasher: &mut crate::DigestHasher) {
        hasher.write_u8(self.season as u8);
        self.hound_scheduler.write_to_hasher(hasher);
        match &self.deerclops {
            Some(dc) => {
                hasher.write_u8(1);
                dc.write_to_hasher(hasher);
            }
            None => hasher.write_u8(0),
        }
        match &self.bearger {
            Some(bg) => {
                hasher.write_u8(1);
                bg.write_to_hasher(hasher);
            }
            None => hasher.write_u8(0),
        }
        self.revival_manager.write_to_hasher(hasher);
        self.shared_chest.write_to_hasher(hasher);
        hasher.write_u32(self.structures.len() as u32);
        for structure in self.structures.values() {
            hasher.write_u32(structure.structure_id);
            hasher.write_str(&structure.prefab);
            hasher.write_f32(structure.x);
            hasher.write_f32(structure.z);
            hasher.write_f32(structure.hp);
            hasher.write_f32(structure.max_hp);
            hasher.write_u8(u8::from(structure.alive));
            hasher.write_f32(structure.radius);
        }
        hasher.write_u32(self.conflicts_arbitrated);
        hasher.write_u32(self.cas_commits);
        hasher.write_u32(self.items_duplicated);
        hasher.write_u8(u8::from(self.conservation_ok));
        hasher.write_u32(self.revival_count);
        hasher.write_u8(self.last_revive_method);
        hasher.write_u8(u8::from(self.deerclops_spawned));
        hasher.write_u8(u8::from(self.deerclops_slain));
        hasher.write_u8(u8::from(self.deerclops_eyeball_looted));
        hasher.write_u8(u8::from(self.bearger_verified));
        hasher.write_u32(self.last_cas_by_player.len() as u32);
        for (&slot, outcome) in &self.last_cas_by_player {
            hasher.write_u32(slot);
            hasher.write_u32(outcome.client_op_id);
            hasher.write_u8(u8::from(outcome.accepted));
            hasher.write_u8(outcome.conflict_reason);
            hasher.write_u64(outcome.server_version);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct V08RaidHudFields {
    pub player_slot: u8,
    pub connected_players: u8,
    pub life_state: u8,
    pub health_penalty_pct: u8,
    pub freeze_timer_ds: u8,
    pub sleep_timer_ds: u8,
    pub reviving_progress_u8: u8,
    pub revival_count: u16,
    pub last_revive_method: u8,
    pub hound_wave_state: u8,
    pub hound_wave_index: u16,
    pub hounds_alive: u8,
    pub hounds_killed: u16,
    pub waves_cleared: u16,
    pub boss_kind: u8,
    pub boss_entity_id: u32,
    pub boss_hp: f32,
    pub boss_max_hp: f32,
    pub boss_phase: u8,
    pub boss_state: u8,
    pub boss_killed: bool,
    pub deerclops_eyeball_looted: bool,
    pub bearger_verified: bool,
    pub own_boss_damage_dealt: f32,
    pub chest_container_id: u32,
    pub chest_version: u64,
    pub chest_slots: [(u8, u16); 9],
    pub chest_conflicts_arbitrated: u32,
    pub chest_items_duplicated: u16,
    pub chest_conservation_ok: bool,
    pub last_cas_op_id: u32,
    pub last_cas_accepted: bool,
    pub last_cas_conflict_reason: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SurvivalNetEntity {
    pub entity_id: u32,
    pub x: f32,
    pub z: f32,
    pub prefab_id: u16,
    pub sg_and_facing: u8,
    pub hp_pct: u8,
    pub light_intensity_u8: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Day1World {
    pub seed: u64,
    pub tick: u64,
    pub clock: WorldClock,
    pub half_bound: f32,
    pub players: Vec<PlayerSurvivalState>,
    pub entities: Vec<SurvivalEntity>,
    pub next_entity_id: u32,
    rng_state: u64,
    #[serde(default)]
    pub scenario: SurvivalScenario,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v07: Option<V07WorldData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v08: Option<V08RaidData>,
}

impl Day1World {
    pub fn new_day1_clearing(seed: u64) -> Self {
        let mut world = Self {
            seed,
            tick: 0,
            clock: WorldClock::default(),
            half_bound: 120.0,
            players: vec![PlayerSurvivalState::new(0)],
            entities: Vec::with_capacity(180),
            next_entity_id: 1,
            rng_state: if seed == 0 { 0x9e37_79b9_7f4a_7c15 } else { seed },
            scenario: SurvivalScenario::Day1Survival,
            v07: None,
            v08: None,
        };
        let mut placed = Vec::new();
        for _ in 0..10 { world.spawn_near(&mut placed, 5.0, 32.0, |id, x, z| SurvivalEntity { id, x, z, kind: SurvivalEntityKind::Sapling { regrow_secs: 0.0 }, alive: true }); }
        for _ in 0..12 { world.spawn_near(&mut placed, 5.0, 32.0, |id, x, z| SurvivalEntity { id, x, z, kind: SurvivalEntityKind::Grass { regrow_secs: 0.0 }, alive: true }); }
        for _ in 0..8 { world.spawn_near(&mut placed, 5.0, 32.0, |id, x, z| world_ground(id, x, z, ItemKind::Flint, 1, 0)); }
        for _ in 0..8 { world.spawn_near(&mut placed, 5.0, 32.0, |id, x, z| SurvivalEntity { id, x, z, kind: SurvivalEntityKind::BerryBush { regrow_secs: 0.0 }, alive: true }); }
        for chops in [5, 10, 15, 5, 10, 15, 5, 10, 15, 5, 10, 15, 5, 10] {
            world.spawn_near(&mut placed, 5.0, 32.0, |id, x, z| SurvivalEntity { id, x, z, kind: SurvivalEntityKind::Evergreen { chops_left: chops, max_chops: chops }, alive: true });
        }
        for index in 0..120 {
            let choice = world.next_random() % 10;
            world.spawn_near(&mut placed, 34.0, 90.0, |id, x, z| {
                let kind = if choice < 6 {
                    let chops = [5, 10, 15][(index as usize + choice as usize) % 3];
                    SurvivalEntityKind::Evergreen { chops_left: chops, max_chops: chops }
                } else if choice < 8 {
                    SurvivalEntityKind::BerryBush { regrow_secs: 0.0 }
                } else if choice == 8 {
                    SurvivalEntityKind::Sapling { regrow_secs: 0.0 }
                } else {
                    SurvivalEntityKind::Grass { regrow_secs: 0.0 }
                };
                SurvivalEntity { id, x, z, kind, alive: true }
            });
        }
        world
    }

    /// Builds the deterministic v0.6 clearing with mining, crafting materials, and safe mob homes.
    pub fn new_v06_clearing(seed: u64) -> Self {
        let mut world = Self::new_day1_clearing(seed);
        world.scenario = SurvivalScenario::V06Survival;
        for (x, z, gold) in [
            (7.0, 5.0, true),
            (-8.0, 6.0, false),
            (9.0, -8.0, true),
            (-11.0, -9.0, false),
            (15.0, 9.0, true),
            (-16.0, 5.0, false),
            (5.0, 16.0, false),
            (-7.0, 17.0, true),
        ] {
            let id = world.allocate_entity_id();
            world.entities.push(SurvivalEntity {
                id,
                x,
                z,
                kind: SurvivalEntityKind::Rock {
                    rocks_left: crate::data::tuning::ROCKS_MINE as u8,
                    flint_left: 1,
                    gold_left: u8::from(gold),
                },
                alive: true,
            });
        }
        for (x, z) in [(-4.0, 7.0), (3.0, -9.0), (-6.0, -5.0), (6.0, -5.0)] {
            world.spawn_ground(x, z, ItemKind::Charcoal, 2, 0);
        }
        for (x, z) in [(-3.0, 1.0), (3.0, 1.5), (-1.5, -3.5)] {
            world.spawn_ground(x, z, ItemKind::Flint, 1, 0);
        }
        for (x, z) in [
            (-5.0, 2.0), (-3.5, 3.5), (-6.5, -1.5), (-4.5, -3.5), (2.5, 6.5), (4.5, -3.5),
        ] {
            let id = world.allocate_entity_id();
            world.entities.push(SurvivalEntity {
                id,
                x,
                z,
                kind: SurvivalEntityKind::Sapling { regrow_secs: 0.0 },
                alive: true,
            });
        }
        for (x, z) in [
            (-2.5, 4.5), (-5.5, 4.5), (-7.5, 1.5), (-6.5, -3.5), (-2.5, -5.5), (1.5, -5.5),
        ] {
            let id = world.allocate_entity_id();
            world.entities.push(SurvivalEntity {
                id,
                x,
                z,
                kind: SurvivalEntityKind::Grass { regrow_secs: 0.0 },
                alive: true,
            });
        }
        for (x, z) in [(-1.5, 6.0), (1.5, 5.5), (-3.5, 8.5)] {
            let id = world.allocate_entity_id();
            world.entities.push(SurvivalEntity {
                id,
                x,
                z,
                kind: SurvivalEntityKind::BerryBush { regrow_secs: 0.0 },
                alive: true,
            });
        }
        for (x, z) in [
            (-9.5, -2.0), (-9.5, 2.5), (-7.0, -7.0), (-3.0, -9.0), (2.0, 9.0),
        ] {
            let id = world.allocate_entity_id();
            world.entities.push(SurvivalEntity {
                id,
                x,
                z,
                kind: SurvivalEntityKind::Evergreen {
                    chops_left: tuning::EVERGREEN_CHOPS_SMALL,
                    max_chops: tuning::EVERGREEN_CHOPS_SMALL,
                },
                alive: true,
            });
        }

        let spider_den = (15.5, 2.5);
        let id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id,
            x: spider_den.0,
            z: spider_den.1,
            kind: SurvivalEntityKind::SpiderDen,
            alive: true,
        });
        let id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id,
            x: spider_den.0 + 1.5,
            z: spider_den.1,
            kind: SurvivalEntityKind::Spider {
                brain: crate::ai::MobBrain::new(crate::ai::MobKind::Spider, spider_den.0, spider_den.1),
            },
            alive: true,
        });

        let pig_house = (-18.0, -14.0);
        let id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id,
            x: pig_house.0,
            z: pig_house.1,
            kind: SurvivalEntityKind::PigHouse,
            alive: true,
        });
        let id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id,
            x: pig_house.0 + 1.2,
            z: pig_house.1,
            kind: SurvivalEntityKind::Pigman {
                brain: crate::ai::MobBrain::new(crate::ai::MobKind::Pigman, pig_house.0, pig_house.1),
            },
            alive: true,
        });
        world
    }

    /// Builds the deterministic Stage 3 (`v07_world`) 128x128 multi-biome continent with
    /// all 7 biomes, 5 ocean rings, cobblestone road topology, four-season climate,
    /// containers, farming, and a safe Grasslands starter clearing.
    pub fn new_v07_world(seed: u64) -> Self {
        use opendst_world::worldgen::{generate_world, WorldGenConfig};
        use opendst_world::worldsim::world_tiles as wt;

        let config = WorldGenConfig::forest(seed, 128, 128);
        let generated = generate_world(&config);
        let (sx, sz) = generated.spawn;
        let (map_width, map_height) = generated.map.get_size();
        let tile_scale = generated.map.tile_scale();
        let half_bound = ((map_width.max(map_height) as f32) * tile_scale) * 0.5 - 2.0;

        let mut climate = crate::climate::ClimateWorldState::new(seed);
        let ambient_temp_c = climate.clock.ambient_temp_c(climate.weather.rain_rate);

        let chest_pos = (sx - 3.0, sz + 3.0);
        let plot_pos = (sx + 3.0, sz + 3.0);
        climate.containers.push(crate::climate::ContainerState::new(
            1,
            crate::climate::ContainerKind::TreasureChest,
            chest_pos.0,
            chest_pos.1,
        ));
        climate.farm_plots.push(crate::climate::FarmPlotState::new(
            1,
            plot_pos.0,
            plot_pos.1,
        ));

        let mut v07_data = V07WorldData {
            worldgen_seed: seed,
            map_width,
            map_height,
            tile_scale,
            map_digest_128: generated.digest_128,
            tiles: generated.map.tiles().to_vec(),
            climate,
            ambient_temp_c,
            spawn_x: sx,
            spawn_z: sz,
            next_container_id: 2,
            next_plot_id: 2,
        };
        v07_data.set_tile_at_world(plot_pos.0, plot_pos.1, wt::FARMING_SOIL);

        let mut player = PlayerSurvivalState::new(0);
        player.x = sx;
        player.z = sz;
        let spawn_tile = v07_data.tile_at_world(sx, sz);
        player.current_tile_id = spawn_tile;
        player.biomes_visited_mask = biome_bit_for_tile(spawn_tile).max(1);
        player.temperature_c = v07_data.climate.player_temp.current_c;
        player.wetness = v07_data.climate.player_wetness.moisture;
        player.temp_state = v07_data.climate.player_temp.clone();
        player.wetness_state = v07_data.climate.player_wetness;

        let mut world = Self {
            seed,
            tick: 0,
            clock: WorldClock::default(),
            half_bound,
            players: vec![player],
            entities: Vec::with_capacity(256),
            next_entity_id: 1,
            rng_state: if seed == 0 { 0x9e37_79b9_7f4a_7c15 } else { seed },
            scenario: SurvivalScenario::V07World,
            v07: Some(v07_data),
            v08: None,
        };

        // Starter safe Grasslands clearing structures.
        let lab_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: lab_id,
            x: sx + 3.0,
            z: sz - 2.5,
            kind: SurvivalEntityKind::ResearchLab,
            alive: true,
        });
        let firepit_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: firepit_id,
            x: sx - 3.0,
            z: sz - 2.5,
            kind: SurvivalEntityKind::Firepit {
                fuel: crate::data::tuning::FIREPIT_FUEL_START,
                max_fuel: crate::data::tuning::FIREPIT_FUEL_MAX,
            },
            alive: true,
        });
        let chest_ent_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: chest_ent_id,
            x: chest_pos.0,
            z: chest_pos.1,
            kind: SurvivalEntityKind::TreasureChest { container_id: 1 },
            alive: true,
        });
        let plot_ent_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: plot_ent_id,
            x: plot_pos.0,
            z: plot_pos.1,
            kind: SurvivalEntityKind::FarmPlot { plot_id: 1 },
            alive: true,
        });

        // Starter clearing materials for crafting Backpack, WinterHat, BeefaloHat, Umbrella,
        // HeatRock, TreasureChest, IceBox, Firepit refueling, and FarmPlot planting/fertilizing.
        let starter_drops: [(f32, f32, ItemKind, u16); 15] = [
            (sx + 1.5, sz + 0.5, ItemKind::CutGrass, 10),
            (sx + 1.5, sz - 0.8, ItemKind::Twigs, 12),
            (sx - 1.5, sz + 0.5, ItemKind::BeefaloWool, 8),
            (sx - 1.5, sz - 0.8, ItemKind::Silk, 8),
            (sx + 0.0, sz + 1.8, ItemKind::PigSkin, 2),
            (sx + 2.2, sz + 1.8, ItemKind::Seeds, 4),
            (sx + 2.6, sz + 0.8, ItemKind::Poop, 4),
            (sx - 2.2, sz + 1.6, ItemKind::Log, 10),
            (sx - 2.6, sz - 0.2, ItemKind::Rocks, 12),
            (sx + 0.0, sz - 2.0, ItemKind::Flint, 4),
            (sx - 1.2, sz + 2.6, ItemKind::Boards, 4),
            (sx + 1.2, sz + 2.6, ItemKind::GoldNugget, 4),
            (sx - 0.5, sz - 2.8, ItemKind::CutStone, 4),
            (sx + 1.8, sz - 2.6, ItemKind::Berries, 4),
            (sx + 3.6, sz + 1.2, ItemKind::Carrot, 2),
        ];
        for (x, z, item, count) in starter_drops {
            world.spawn_ground(x, z, item, count, 0);
        }

        // Convert worldgen landmarks into deterministic simulation entities while honoring
        // the safe starter clearing and >= 12u hostile exclusion zone.
        let mut landmark_entities = 0usize;
        for landmark in &generated.landmarks {
            if landmark_entities >= 420 {
                break;
            }
            let d2 = distance_sq(landmark.x, landmark.z, sx, sz);
            if d2 < 5.5 * 5.5 {
                continue;
            }
            let is_hostile = landmark.prefab == "spiderden";
            if is_hostile && d2 < 12.0 * 12.0 {
                continue;
            }
            let kind = match landmark.prefab.as_str() {
                "evergreen" | "deciduoustree" => SurvivalEntityKind::Evergreen {
                    chops_left: tuning::EVERGREEN_CHOPS_NORMAL,
                    max_chops: tuning::EVERGREEN_CHOPS_NORMAL,
                },
                "sapling" => SurvivalEntityKind::Sapling { regrow_secs: 0.0 },
                "grass" | "reeds" => SurvivalEntityKind::Grass { regrow_secs: 0.0 },
                "berrybush" => SurvivalEntityKind::BerryBush { regrow_secs: 0.0 },
                "rock1" | "rock2" | "rock_flintless" => SurvivalEntityKind::Rock {
                    rocks_left: crate::data::tuning::ROCKS_MINE as u8,
                    flint_left: 1,
                    gold_left: u8::from(landmark.prefab == "rock2"),
                },
                "flint" => SurvivalEntityKind::GroundItem {
                    item: ItemKind::Flint,
                    count: 1,
                    uses: 0,
                },
                "carrot_planted" => SurvivalEntityKind::GroundItem {
                    item: ItemKind::Carrot,
                    count: 1,
                    uses: 0,
                },
                "spiderden" => SurvivalEntityKind::SpiderDen,
                "pighouse" => SurvivalEntityKind::PigHouse,
                _ => continue,
            };
            let id = world.allocate_entity_id();
            world.entities.push(SurvivalEntity {
                id,
                x: landmark.x,
                z: landmark.z,
                kind,
                alive: true,
            });
            landmark_entities += 1;
        }
        world
    }

    fn spawn_near<F>(&mut self, placed: &mut Vec<(f32, f32)>, min_radius: f32, max_radius: f32, make: F)
    where F: Fn(u32, f32, f32) -> SurvivalEntity {
        for _ in 0..20_000 {
            let x = self.random_range(-max_radius, max_radius);
            let z = self.random_range(-max_radius, max_radius);
            let radius_sq = x * x + z * z;
            if radius_sq < min_radius * min_radius || radius_sq > max_radius * max_radius {
                continue;
            }
            if placed.iter().any(|&(px, pz)| (px - x) * (px - x) + (pz - z) * (pz - z) < 6.25) {
                continue;
            }
            let id = self.allocate_entity_id();
            self.entities.push(make(id, x, z));
            placed.push((x, z));
            return;
        }
    }

    fn next_random(&mut self) -> u64 {
        let mut value = self.rng_state;
        value ^= value << 13;
        value ^= value >> 7;
        value ^= value << 17;
        self.rng_state = value;
        value
    }

    fn random_range(&mut self, min: f32, max: f32) -> f32 {
        let unit = (self.next_random() >> 40) as f32 / ((1u32 << 24) as f32);
        min + (max - min) * unit
    }

    fn allocate_entity_id(&mut self) -> u32 {
        let id = self.next_entity_id;
        self.next_entity_id = self.next_entity_id.wrapping_add(1).max(1);
        id
    }

    /// Builds the deterministic Stage 4 (`v08_raid_coop`) fortified camp with shared
    /// versioned `treasurechest`, `firepit`, `researchlab`, `cookpot`, `resurrectionstone`,
    /// periodic Hound wave scheduler (standard + elemental `icehound`), and multi-phase
    /// `Deerclops` / `Bearger` giant boss encounters for 2–4 concurrent co-op players.
    pub fn new_v08_raid_coop(seed: u64) -> Self {
        use crate::bosses::{CampStructure, HoundWaveScheduler, RaidItemKind, RevivalManager, SeasonKind, VersionedSharedChest};

        let mut p0 = PlayerSurvivalState::new(0);
        init_v08_player_loadout(&mut p0);

        let mut shared_chest = VersionedSharedChest::new(1, 0.0, -3.0, 9);
        shared_chest.seed_slot(0, RaidItemKind::Spear, 1);
        shared_chest.seed_slot(1, RaidItemKind::ArmorWood, 1);
        shared_chest.seed_slot(2, RaidItemKind::SpiderGland, 4);
        shared_chest.seed_slot(3, RaidItemKind::Reviver, 1);
        shared_chest.seed_slot(4, RaidItemKind::Meat, 4);

        let mut world = Self {
            seed,
            tick: 0,
            clock: WorldClock {
                day: 21,
                time_in_day: 20.0,
            },
            half_bound: 96.0,
            players: vec![p0],
            entities: Vec::with_capacity(96),
            next_entity_id: 1,
            rng_state: if seed == 0 { 0x9e37_79b9_7f4a_7c15 } else { seed },
            scenario: SurvivalScenario::V08RaidCoop,
            v07: None,
            v08: Some(V08RaidData {
                season: SeasonKind::Winter,
                hound_scheduler: HoundWaveScheduler::new(seed, 2.0),
                deerclops: None,
                bearger: None,
                revival_manager: RevivalManager::new(),
                shared_chest,
                structures: std::collections::BTreeMap::new(),
                conflicts_arbitrated: 0,
                cas_commits: 0,
                items_duplicated: 0,
                conservation_ok: true,
                revival_count: 0,
                last_revive_method: 0,
                deerclops_spawned: false,
                deerclops_slain: false,
                deerclops_eyeball_looted: false,
                bearger_verified: false,
                last_cas_by_player: std::collections::BTreeMap::new(),
            }),
        };

        // Fortified camp layout around (0.0, 0.0).
        let firepit_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: firepit_id,
            x: 0.0,
            z: 0.0,
            kind: SurvivalEntityKind::Firepit {
                fuel: crate::data::tuning::FIREPIT_FUEL_MAX,
                max_fuel: crate::data::tuning::FIREPIT_FUEL_MAX,
            },
            alive: true,
        });
        let lab_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: lab_id,
            x: -5.0,
            z: -4.0,
            kind: SurvivalEntityKind::ResearchLab,
            alive: true,
        });
        let cookpot_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: cookpot_id,
            x: 5.0,
            z: -4.0,
            kind: SurvivalEntityKind::Cookpot {
                slots: [ItemKind::None; 4],
                cook_timer: 0.0,
                cook_duration_s: 0.0,
                cook_result: ItemKind::None,
            },
            alive: true,
        });
        let chest_ent_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: chest_ent_id,
            x: 0.0,
            z: -3.0,
            kind: SurvivalEntityKind::TreasureChest { container_id: 1 },
            alive: true,
        });
        let stone_ent_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: stone_ent_id,
            x: -6.0,
            z: 4.0,
            kind: SurvivalEntityKind::ResurrectionStone { stone_id: 1 },
            alive: true,
        });

        if let Some(v08) = world.v08.as_mut() {
            v08.structures.insert(lab_id, CampStructure::new(lab_id, "researchlab", -5.0, -4.0, 600.0));
            v08.structures.insert(cookpot_id, CampStructure::new(cookpot_id, "cookpot", 5.0, -4.0, 600.0));
        }

        // Deterministic outer clearing trees, saplings, grass, and boulders (r = 22..52)
        // keeping the central combat arena uncluttered.
        let mut placed = vec![
            (0.0, 0.0),
            (-5.0, -4.0),
            (5.0, -4.0),
            (0.0, -3.0),
            (-6.0, 4.0),
        ];
        for i in 0..24 {
            let chops = [5u8, 10, 15][i % 3];
            world.spawn_near(&mut placed, 22.0, 52.0, |id, x, z| SurvivalEntity {
                id,
                x,
                z,
                kind: SurvivalEntityKind::Evergreen {
                    chops_left: chops,
                    max_chops: chops,
                },
                alive: true,
            });
        }
        for _ in 0..10 {
            world.spawn_near(&mut placed, 18.0, 44.0, |id, x, z| SurvivalEntity {
                id,
                x,
                z,
                kind: SurvivalEntityKind::Sapling { regrow_secs: 0.0 },
                alive: true,
            });
        }
        for _ in 0..10 {
            world.spawn_near(&mut placed, 18.0, 44.0, |id, x, z| SurvivalEntity {
                id,
                x,
                z,
                kind: SurvivalEntityKind::Grass { regrow_secs: 0.0 },
                alive: true,
            });
        }
        for _ in 0..6 {
            world.spawn_near(&mut placed, 22.0, 46.0, |id, x, z| SurvivalEntity {
                id,
                x,
                z,
                kind: SurvivalEntityKind::Rock {
                    rocks_left: crate::data::tuning::ROCKS_MINE as u8,
                    flint_left: 1,
                    gold_left: 1,
                },
                alive: true,
            });
        }
        world
    }

    pub fn ensure_player(&mut self, player_slot: u32) -> &mut PlayerSurvivalState {
        if let Some(index) = self.players.iter().position(|player| player.player_slot == player_slot) {
            return &mut self.players[index];
        }
        let mut player = PlayerSurvivalState::new(player_slot);
        if self.scenario == SurvivalScenario::V08RaidCoop {
            init_v08_player_loadout(&mut player);
        } else if let Some(v07) = &self.v07 {
            let offset = if player_slot == 0 { 0.0 } else { (player_slot as f32) * 1.25 };
            let (px, pz) = if v07.is_walkable(v07.spawn_x + offset, v07.spawn_z) {
                (v07.spawn_x + offset, v07.spawn_z)
            } else {
                (v07.spawn_x, v07.spawn_z)
            };
            player.x = px;
            player.z = pz;
            let tile = v07.tile_at_world(px, pz);
            player.current_tile_id = tile;
            player.biomes_visited_mask = biome_bit_for_tile(tile).max(1);
        }
        self.players.push(player);
        self.players.sort_by_key(|player| player.player_slot);
        let index = self.players.iter().position(|player| player.player_slot == player_slot).expect("inserted player");
        &mut self.players[index]
    }

    pub fn current_phase(&self) -> DayPhase {
        if let Some(v07) = &self.v07 {
            v07.climate.clock.phase()
        } else {
            self.clock.phase()
        }
    }

    pub fn current_phase_progress(&self) -> f32 {
        if let Some(v07) = &self.v07 {
            v07.climate.clock.phase_progress()
        } else {
            self.clock.phase_progress()
        }
    }

    pub fn v07_hud_fields(&self, player_slot: u32) -> V07HudFields {
        let Some(player) = self.players.iter().find(|p| p.player_slot == player_slot) else {
            return V07HudFields::default();
        };
        let backpack_item_count: u8 = player
            .backpack_slots
            .iter()
            .filter(|s| s.item != ItemKind::None && s.count > 0)
            .map(|s| u32::from(s.count))
            .sum::<u32>()
            .min(u32::from(u8::MAX)) as u8;
        if let Some(v07) = &self.v07 {
            let chest_item_count: u8 = v07
                .climate
                .containers
                .iter()
                .map(|c| c.total_items())
                .sum::<u32>()
                .min(u32::from(u8::MAX)) as u8;
            let (farm_stage, farm_growth_u8) = v07
                .climate
                .farm_plots
                .iter()
                .min_by(|a, b| {
                    distance_sq(player.x, player.z, a.x, a.z)
                        .total_cmp(&distance_sq(player.x, player.z, b.x, b.z))
                        .then_with(|| a.id.cmp(&b.id))
                })
                .map(|plot| {
                    (
                        plot.stage as u8,
                        (plot.growth_pct.clamp(0.0, 1.0) * 100.0).round() as u8,
                    )
                })
                .unwrap_or((0, 0));
            V07HudFields {
                season: v07.climate.clock.season as u8,
                season_day: v07.climate.clock.season_day.max(1),
                ambient_temp_c_x10: (v07.ambient_temp_c * 10.0)
                    .round()
                    .clamp(-500.0, 1500.0) as i16,
                player_temp_c_x10: (player.temperature_c * 10.0)
                    .round()
                    .clamp(-500.0, 1500.0) as i16,
                wetness_u8: player.wetness.round().clamp(0.0, 100.0) as u8,
                rain_rate_u8: (v07.climate.weather.rain_rate.clamp(0.0, 1.0) * 255.0).round() as u8,
                current_tile_id: player.current_tile_id,
                head_item: player.head_item as u8,
                head_uses: player.head_uses,
                backpack_item_count,
                chest_item_count,
                farm_stage,
                farm_growth_u8,
                biomes_visited_mask: player.biomes_visited_mask,
            }
        } else {
            V07HudFields {
                season: self.v08.as_ref().map_or(0, |v08| v08.season as u8),
                season_day: self.clock.day.clamp(1, u32::from(u16::MAX)) as u16,
                ambient_temp_c_x10: if self.v08.is_some() { 20 } else { 200 },
                player_temp_c_x10: (player.temperature_c * 10.0)
                    .round()
                    .clamp(-500.0, 1500.0) as i16,
                wetness_u8: player.wetness.round().clamp(0.0, 100.0) as u8,
                rain_rate_u8: 0,
                current_tile_id: player.current_tile_id,
                head_item: player.head_item as u8,
                head_uses: player.head_uses,
                backpack_item_count,
                chest_item_count: self.v08.as_ref().map_or(0, |v08| {
                    v08.shared_chest
                        .slots
                        .iter()
                        .map(|s| u32::from(s.count))
                        .sum::<u32>()
                        .min(u32::from(u8::MAX)) as u8
                }),
                farm_stage: 0,
                farm_growth_u8: 0,
                biomes_visited_mask: player.biomes_visited_mask,
            }
        }
    }

    pub fn v08_hud_fields(&self, player_slot: u32) -> Option<V08RaidHudFields> {
        let v08 = self.v08.as_ref()?;
        let player = self.players.iter().find(|p| p.player_slot == player_slot)?;
        let reviving_progress_u8 = v08
            .revival_manager
            .active_channels
            .get(&player_slot)
            .map_or(0, |ch| {
                if ch.duration_s > 0.0 {
                    ((ch.elapsed_s / ch.duration_s).clamp(0.0, 1.0) * 255.0).round() as u8
                } else {
                    0
                }
            });
        let hounds_alive = v08.hound_scheduler.alive_hound_count().min(u8::MAX as usize) as u8;
        let (boss_kind, boss_entity_id, boss_hp, boss_max_hp, boss_phase, boss_state) =
            if let Some(dc) = &v08.deerclops {
                (
                    1u8,
                    dc.entity_id,
                    dc.hp.max(0.0),
                    dc.max_hp.max(0.0),
                    dc.phase as u8,
                    dc.state as u8,
                )
            } else if let Some(bg) = &v08.bearger {
                (
                    2u8,
                    bg.entity_id,
                    bg.hp.max(0.0),
                    bg.max_hp.max(0.0),
                    bg.state as u8,
                    bg.state as u8,
                )
            } else {
                (0, 0, 0.0, 0.0, 0, 0)
            };
        let mut chest_slots = [(0u8, 0u16); 9];
        for (idx, slot) in v08.shared_chest.slots.iter().take(9).enumerate() {
            if let Some(item) = slot.item {
                chest_slots[idx] = (ItemKind::from_raid_item(item) as u8, slot.count);
            }
        }
        let last_cas = v08.last_cas_by_player.get(&player_slot).copied();
        Some(V08RaidHudFields {
            player_slot: player_slot.min(u32::from(u8::MAX)) as u8,
            connected_players: self.players.len().min(u8::MAX as usize) as u8,
            life_state: player.life_state as u8,
            health_penalty_pct: (player.health_penalty.clamp(0.0, 0.75) * 100.0).round() as u8,
            freeze_timer_ds: (player.freeze_timer_s.max(0.0) * 10.0)
                .round()
                .clamp(0.0, 255.0) as u8,
            sleep_timer_ds: (player.sleep_timer_s.max(0.0) * 10.0)
                .round()
                .clamp(0.0, 255.0) as u8,
            reviving_progress_u8,
            revival_count: v08.revival_count.min(u32::from(u16::MAX)) as u16,
            last_revive_method: v08.last_revive_method,
            hound_wave_state: v08.hound_scheduler.state as u8,
            hound_wave_index: v08.hound_scheduler.wave_index.min(u32::from(u16::MAX)) as u16,
            hounds_alive,
            hounds_killed: v08
                .hound_scheduler
                .total_hounds_killed
                .min(u32::from(u16::MAX)) as u16,
            waves_cleared: v08
                .hound_scheduler
                .total_waves_cleared
                .min(u32::from(u16::MAX)) as u16,
            boss_kind,
            boss_entity_id,
            boss_hp,
            boss_max_hp,
            boss_phase,
            boss_state,
            boss_killed: v08.deerclops_slain,
            deerclops_eyeball_looted: v08.deerclops_eyeball_looted,
            bearger_verified: v08.bearger_verified,
            own_boss_damage_dealt: player.boss_damage_dealt.max(0.0) as f32,
            chest_container_id: v08.shared_chest.container_id,
            chest_version: v08.shared_chest.version,
            chest_slots,
            chest_conflicts_arbitrated: v08.conflicts_arbitrated,
            chest_items_duplicated: v08.items_duplicated.min(u32::from(u16::MAX)) as u16,
            chest_conservation_ok: v08.conservation_ok,
            last_cas_op_id: last_cas.map_or(0, |c| c.client_op_id),
            last_cas_accepted: last_cas.is_some_and(|c| c.accepted),
            last_cas_conflict_reason: last_cas.map_or(u8::MAX, |c| c.conflict_reason),
        })
    }

    pub fn step_tick(&mut self, dt: f32, time_scale: f32, commands: &[SurvivalCommand]) {
        let safe_dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        let safe_scale = if time_scale.is_finite() { time_scale.clamp(0.0, 120.0) } else { 0.0 };
        let effective_dt = safe_dt * safe_scale;
        for player in &mut self.players {
            player.move_x = 0.0;
            player.move_z = 0.0;
            player.attack_cooldown_s = (player.attack_cooldown_s - safe_dt).max(0.0);
        }
        let mut cas_batch: Vec<PendingCasOp> = Vec::new();
        for command in commands {
            let slot = command_player_slot(command);
            self.ensure_player(slot);
            match command {
                SurvivalCommand::MoveIntent { x, z, .. } => {
                    if !x.is_finite() || !z.is_finite() { continue; }
                    let cx = f64::from(x.clamp(-1.0, 1.0));
                    let cz = f64::from(z.clamp(-1.0, 1.0));
                    let length_sq = cx * cx + cz * cz;
                    let scale = if length_sq > 1.0 { length_sq.sqrt().recip() } else { 1.0 };
                    let mx = (cx * scale) as f32;
                    let mz = (cz * scale) as f32;
                    if !mx.is_finite() || !mz.is_finite() { continue; }
                    let player = self.player_mut(slot);
                    player.move_x = mx;
                    player.move_z = mz;
                }
                SurvivalCommand::SmartAction { .. } => self.smart_action(slot),
                SurvivalCommand::CraftRecipe { recipe, .. } => self.craft(slot, *recipe),
                SurvivalCommand::UseSlot { slot: inventory_slot, .. } => self.use_slot(slot, *inventory_slot),
                SurvivalCommand::AttackNearest { .. } => self.attack_nearest(slot),
                SurvivalCommand::AttackEntity { entity_id, .. } => self.attack_entity(slot, *entity_id),
                SurvivalCommand::CookpotInsert { slot: inventory_slot, .. } => {
                    self.cookpot_insert(slot, *inventory_slot)
                }
                SurvivalCommand::ContainerTransfer { container_id, slot: transfer_slot, to_container, .. } => {
                    self.container_transfer(slot, *container_id, *transfer_slot, *to_container)
                }
                SurvivalCommand::FarmInteract { plot_id, action, item_slot, .. } => {
                    self.farm_interact(slot, *plot_id, *action, *item_slot)
                }
                SurvivalCommand::ScenarioAdvanceClimate { season, season_day, rain_rate_u8, .. } => {
                    self.scenario_advance_climate(*season, *season_day, *rain_rate_u8)
                }
                SurvivalCommand::ContainerCasOp {
                    target_tick: _,
                    client_seq,
                    client_op_id,
                    container_id,
                    slot: chest_slot,
                    op_kind,
                    item_kind,
                    count,
                    expected_version,
                    ..
                } => {
                    // Always stamp the server-authoritative execution tick (`self.tick`) so a
                    // client cannot forge `target_tick = 0` to preempt another peer in CAS ordering.
                    let authoritative_tick = self.tick;
                    if let Some(raid_item) = ItemKind::from_u8(*item_kind).to_raid_item() {
                        let op = if *op_kind == 0 {
                            crate::bosses::ContainerOpKind::Deposit { item: raid_item, count: *count }
                        } else {
                            crate::bosses::ContainerOpKind::Withdraw { item: raid_item, count: *count }
                        };
                        cas_batch.push(PendingCasOp::Valid(crate::bosses::ContainerOp {
                            target_tick: authoritative_tick,
                            player_id: slot,
                            client_seq: u64::from(*client_seq),
                            client_op_id: u64::from(*client_op_id),
                            container_id: *container_id,
                            slot: usize::from(*chest_slot),
                            expected_version: *expected_version,
                            op,
                        }));
                    } else {
                        cas_batch.push(PendingCasOp::UnsupportedItem {
                            target_tick: authoritative_tick,
                            player_id: slot,
                            client_seq: u64::from(*client_seq),
                            client_op_id: u64::from(*client_op_id),
                            container_id: *container_id,
                            expected_version: *expected_version,
                        });
                    }
                }
                SurvivalCommand::ReviveInteract { mode, target_id, .. } => {
                    self.revive_interact(slot, *mode, *target_id);
                }
                SurvivalCommand::ScenarioRaidTrigger { action, target_slot, .. } => {
                    self.scenario_raid_trigger(*action, *target_slot, safe_scale);
                }
            }
        }
        if !cas_batch.is_empty() {
            self.apply_v08_container_cas_batch(&cas_batch);
        }

        let bound = if self.v07.is_some() || self.v08.is_some() { self.half_bound } else { 118.0 };
        let is_v08 = self.scenario == SurvivalScenario::V08RaidCoop;
        for player in &mut self.players {
            let ghost_mobile = is_v08 && player.life_state == crate::bosses::PlayerLifeState::Ghost;
            if !player.alive && !ghost_mobile { continue; }
            if is_v08 && (player.freeze_timer_s > 0.0 || player.sleep_timer_s > 0.0) {
                player.anim_state = EntityAnimState::Idle;
                continue;
            }
            let speed_mult = if let Some(v07) = &self.v07 {
                if v07.tile_at_world(player.x, player.z) == opendst_world::worldsim::world_tiles::ROAD {
                    1.3
                } else {
                    1.0
                }
            } else {
                1.0
            };
            let step_speed = tuning::WILSON_RUN_SPEED * speed_mult;
            let cand_x = (player.x + player.move_x * step_speed * safe_dt).clamp(-bound, bound);
            let cand_z = (player.z + player.move_z * step_speed * safe_dt).clamp(-bound, bound);
            if cand_x.is_finite() && cand_z.is_finite() {
                if let Some(v07) = &self.v07 {
                    if v07.is_walkable(cand_x, cand_z) {
                        player.x = cand_x;
                        player.z = cand_z;
                    } else if v07.is_walkable(cand_x, player.z) {
                        player.x = cand_x;
                    } else if v07.is_walkable(player.x, cand_z) {
                        player.z = cand_z;
                    }
                    let tile = v07.tile_at_world(player.x, player.z);
                    player.current_tile_id = tile;
                    player.biomes_visited_mask |= biome_bit_for_tile(tile);
                } else {
                    player.x = cand_x;
                    player.z = cand_z;
                }
            }
            if player.move_x.abs() >= player.move_z.abs() && player.move_x != 0.0 {
                player.facing = if player.move_x > 0.0 { 0 } else { 1 };
            } else if player.move_z != 0.0 {
                player.facing = if player.move_z < 0.0 { 2 } else { 3 };
            }
            if player.chop_anim_ticks > 0 { player.chop_anim_ticks -= 1; }
            player.anim_state = if player.chop_anim_ticks > 0 { EntityAnimState::Chop }
                else if player.move_x != 0.0 || player.move_z != 0.0 { EntityAnimState::Run }
                else { EntityAnimState::Idle };
        }

        let (campfire_rain_mult, firepit_rain_mult, torch_rain_mult, regrowth_mult, base_perish_mult, world_heat_sources, env_report) =
            if self.v07.is_some() {
                let mut heat_sources = Vec::new();
                for entity in &self.entities {
                    if !entity.alive { continue; }
                    match entity.kind {
                        SurvivalEntityKind::Campfire { fuel, .. } if fuel > 0.0 => {
                            heat_sources.push(crate::climate::HeatSource::campfire(entity.x, entity.z));
                        }
                        SurvivalEntityKind::Firepit { fuel, .. } if fuel > 0.0 => {
                            heat_sources.push(crate::climate::HeatSource::firepit(entity.x, entity.z));
                        }
                        _ => {}
                    }
                }
                for player in &self.players {
                    if player.alive && player.hands.item == ItemKind::Torch && player.hands.uses > 0 {
                        heat_sources.push(crate::climate::HeatSource::torch(player.x, player.z));
                    }
                }
                let lightning_anchor = self
                    .players
                    .iter()
                    .find(|p| p.alive)
                    .map(|p| (p.x, p.z));
                let v07 = self.v07.as_mut().expect("checked is_some");
                let (lx, lz) = lightning_anchor.unwrap_or((v07.spawn_x, v07.spawn_z));
                let env = v07.climate.step_environment(effective_dt, lx, lz, false);
                v07.ambient_temp_c = env.ambient_temp_c;
                self.clock.day = v07.climate.clock.total_day;
                self.clock.time_in_day = v07.climate.clock.time_in_day;
                let cf_mult = v07.climate.weather.fire_rain_burn_multiplier(crate::climate::HeatSourceKind::Campfire);
                let fp_mult = v07.climate.weather.fire_rain_burn_multiplier(crate::climate::HeatSourceKind::Firepit);
                let tr_mult = v07.climate.weather.fire_rain_burn_multiplier(crate::climate::HeatSourceKind::Torch);
                let regrow_mult = env.season.growth_rate_mult();
                let p_mult = (crate::climate::tuning::PERISH_GLOBAL_MULT as f32)
                    * env.season.perish_mult();
                (cf_mult, fp_mult, tr_mult, regrow_mult, p_mult, heat_sources, Some(env))
            } else {
                self.clock.advance(effective_dt);
                (1.0, 1.0, 1.0, 1.0, 1.0, Vec::new(), None)
            };

        self.tick = self.tick.saturating_add(1);
        for entity in &mut self.entities {
            if !entity.alive { continue; }
            match &mut entity.kind {
                SurvivalEntityKind::Campfire { fuel, .. } if *fuel > 0.0 => {
                    *fuel = (*fuel - effective_dt * campfire_rain_mult).max(0.0);
                }
                SurvivalEntityKind::Firepit { fuel, .. } if *fuel > 0.0 => {
                    *fuel = (*fuel - effective_dt * firepit_rain_mult).max(0.0);
                }
                SurvivalEntityKind::Sapling { regrow_secs }
                | SurvivalEntityKind::Grass { regrow_secs }
                | SurvivalEntityKind::BerryBush { regrow_secs } if *regrow_secs > 0.0 => {
                    *regrow_secs = (*regrow_secs - effective_dt * regrowth_mult).max(0.0);
                }
                SurvivalEntityKind::Cookpot { cook_timer, cook_duration_s, cook_result, slots }
                    if *cook_timer > 0.0 => {
                        *cook_timer = (*cook_timer - effective_dt).max(0.0);
                        if *cook_timer == 0.0 {
                            let (dish, _) = crate::data::evaluate_crockpot(*slots);
                            *cook_result = dish;
                            *cook_duration_s = 0.0;
                            *slots = [ItemKind::None; 4];
                        }
                    }
                _ => {}
            }
        }

        let phase = self.current_phase();
        let is_night = phase == DayPhase::Night;
        let is_dusk = phase == DayPhase::Dusk;
        let lights: Vec<(f32, f32)> = self.entities.iter().filter_map(|entity| {
            if !entity.alive { return None; }
            match entity.kind {
                SurvivalEntityKind::Campfire { fuel, .. } if fuel > 0.0 => Some((entity.x, entity.z)),
                SurvivalEntityKind::Firepit { fuel, .. } if fuel > 0.0 => Some((entity.x, entity.z)),
                _ => None,
            }
        }).collect();
        for player in &mut self.players {
            if !player.alive { continue; }
            let old_hunger = player.hunger;
            let hunger_loss = tuning::WILSON_HUNGER_RATE * effective_dt;
            player.hunger = (player.hunger - hunger_loss).max(0.0);
            if old_hunger <= 0.0 {
                player.health = (player.health - tuning::STARVE_DAMAGE_RATE * effective_dt).max(0.0);
            } else if hunger_loss > old_hunger {
                player.health = (player.health - tuning::STARVE_DAMAGE_RATE * (hunger_loss - old_hunger) / tuning::WILSON_HUNGER_RATE).max(0.0);
            }
            let holding_torch = player.hands.item == ItemKind::Torch && player.hands.uses > 0;
            if holding_torch && effective_dt > 0.0 {
                let burn = effective_dt * torch_rain_mult + player.hands.freshness_remainder;
                let whole = burn.floor();
                player.hands.freshness_remainder = burn - whole;
                player.hands.uses = player.hands.uses.saturating_sub(whole.min(u16::MAX as f32) as u16);
                if player.hands.uses == 0 {
                    player.hands = InventorySlot::default();
                }
            }
            if let Some(env) = env_report {
                let loadout = crate::climate::ThermalLoadout {
                    head: player.head_item.to_climate_gear(),
                    body: player.body_item.to_climate_gear(),
                    hands: player.hands.item.to_climate_gear(),
                    beard_bits: 0,
                };
                let carries_heat_rock = has_item(player, ItemKind::HeatRock, 1);
                if carries_heat_rock && player.heat_rock.is_none() {
                    player.heat_rock = Some(crate::climate::HeatRockState::new(true));
                } else if !carries_heat_rock {
                    player.heat_rock = None;
                }
                let mut player_sources: Vec<crate::climate::HeatSource>;
                let sources_slice: &[crate::climate::HeatSource] = if let Some(rock) = player.heat_rock.as_mut() {
                    let mut rock_target = env.ambient_temp_c;
                    for src in &world_heat_sources {
                        let falloff = src.radial_falloff(player.x, player.z, env.season);
                        if falloff > 0.0 {
                            rock_target += src.heat_delta_c * falloff;
                        }
                    }
                    rock.step(effective_dt, rock_target);
                    player_sources = Vec::with_capacity(world_heat_sources.len() + 1);
                    player_sources.extend_from_slice(&world_heat_sources);
                    player_sources.push(rock.as_heat_source(player.x, player.z, env.ambient_temp_c));
                    &player_sources
                } else {
                    &world_heat_sources
                };
                let temp_res = player.temp_state.step(
                    effective_dt,
                    player.x,
                    player.z,
                    env.ambient_temp_c,
                    env.season,
                    env.phase,
                    &player.wetness_state,
                    &loadout,
                    sources_slice,
                );
                let wet_res = player.wetness_state.step(
                    effective_dt,
                    env.weather.rain_rate,
                    loadout.waterproofness(),
                    temp_res.fire_radiance_c,
                    env.ambient_temp_c,
                );
                player.temperature_c = temp_res.current_c;
                player.wetness = wet_res.moisture;
                if temp_res.health_delta != 0.0 {
                    player.health = (player.health + temp_res.health_delta).clamp(0.0, tuning::WILSON_HEALTH);
                }
                if wet_res.sanity_delta != 0.0 {
                    player.sanity = (player.sanity + wet_res.sanity_delta).clamp(0.0, tuning::WILSON_SANITY);
                }
                if let Some(strike) = env.weather.lightning_strike {
                    if !strike.absorbed_by_rod {
                        let radius = crate::climate::tuning::LIGHTNING_STRIKE_RADIUS as f32;
                        if distance_sq(player.x, player.z, strike.x, strike.z) <= radius * radius {
                            let dmg = crate::climate::tuning::LIGHTNING_DAMAGE as f32;
                            player.health = (player.health - dmg).max(0.0);
                        }
                    }
                }
            }
            player.in_light = !is_night
                || holding_torch
                || lights.iter().any(|&(x, z)| distance_sq(player.x, player.z, x, z) <= tuning::CAMPFIRE_LIGHT_RADIUS * tuning::CAMPFIRE_LIGHT_RADIUS);
            if !player.in_light {
                player.sanity = (player.sanity + tuning::SANITY_NIGHT_DARK * effective_dt).max(0.0);
            } else if is_dusk || is_night {
                player.sanity = (player.sanity + tuning::SANITY_NIGHT_MID * effective_dt).max(0.0);
            }
            if player.in_light {
                player.dark_timer = 0.0;
                player.charlie_warning = false;
            } else {
                player.dark_timer += effective_dt;
                player.charlie_warning = player.dark_timer >= tuning::CHARLIE_WARN_SECONDS;
                while player.dark_timer >= tuning::CHARLIE_ATTACK_SECONDS && player.alive {
                    apply_player_damage(player, tuning::CHARLIE_DAMAGE, true);
                    player.charlie_hits = player.charlie_hits.saturating_add(1);
                    player.dark_timer -= tuning::CHARLIE_ATTACK_SECONDS - tuning::CHARLIE_WARN_SECONDS;
                    if player.health <= 0.0 {
                        player.alive = false;
                        if is_v08 { player.life_state = crate::bosses::PlayerLifeState::Ghost; }
                    }
                }
            }
            if player.health <= 0.0 {
                player.alive = false;
                if is_v08 { player.life_state = crate::bosses::PlayerLifeState::Ghost; }
            }
        }
        if let (Some(v07), Some(p0)) = (self.v07.as_mut(), self.players.first()) {
            v07.climate.player_temp = p0.temp_state.clone();
            v07.climate.player_wetness = p0.wetness_state;
            v07.climate.heat_rock = p0.heat_rock;
        }
        self.tick_perishables(effective_dt, base_perish_mult);
        self.step_mob_ai(safe_dt);
        if self.v08.is_some() {
            self.step_v08_raid(safe_dt, safe_scale);
        }
    }

    fn player_mut(&mut self, slot: u32) -> &mut PlayerSurvivalState {
        let index = self.players.iter().position(|player| player.player_slot == slot).expect("player ensured");
        &mut self.players[index]
    }

    fn nearest_cookpot(&self, x: f32, z: f32) -> Option<usize> {
        self.entities.iter().enumerate().filter_map(|(index, entity)| {
            if !entity.alive || distance_sq(x, z, entity.x, entity.z) > tuning::INTERACT_RADIUS * tuning::INTERACT_RADIUS {
                return None;
            }
            matches!(entity.kind, SurvivalEntityKind::Cookpot { .. })
                .then_some((distance_sq(x, z, entity.x, entity.z), entity.id, index))
        }).min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1))).map(|(_, _, index)| index)
    }

    fn cookpot_insert(&mut self, player_slot: u32, inventory_slot: u8) {
        let inventory_slot = usize::from(inventory_slot);
        if inventory_slot >= tuning::INVENTORY_SLOTS { return; }
        let Some(player_index) = self.players.iter().position(|p| p.player_slot == player_slot && p.can_act_living()) else { return; };
        let (px, pz) = (self.players[player_index].x, self.players[player_index].z);
        let Some(index) = self.nearest_cookpot(px, pz) else { return; };
        let item = self.players[player_index].slots[inventory_slot].item;
        if item == ItemKind::None || self.players[player_index].slots[inventory_slot].count == 0 { return; }
        if !is_cookpot_ingredient(item) { return; }
        let mut starts_cooking = None;
        if let SurvivalEntityKind::Cookpot { slots, cook_timer, cook_result, .. } = &mut self.entities[index].kind {
            if *cook_timer > 0.0 || *cook_result != ItemKind::None { return; }
            let Some(empty) = slots.iter_mut().find(|slot| **slot == ItemKind::None) else { return; };
            *empty = item;
            if slots.iter().all(|slot| *slot != ItemKind::None) {
                let (_, duration) = crate::data::evaluate_crockpot(*slots);
                *cook_timer = duration;
                starts_cooking = Some(duration);
            }
        }
        let slot = &mut self.players[player_index].slots[inventory_slot];
        slot.count -= 1;
        if slot.count == 0 { *slot = InventorySlot::default(); }
        if let Some(duration) = starts_cooking {
            if let SurvivalEntityKind::Cookpot { cook_duration_s, .. } = &mut self.entities[index].kind {
                *cook_duration_s = duration;
            }
        }
    }

    fn smart_action(&mut self, player_slot: u32) {
        if self.scenario == SurvivalScenario::V08RaidCoop {
            if let Some(player) = self.players.iter().find(|p| p.player_slot == player_slot) {
                if player.life_state == crate::bosses::PlayerLifeState::Ghost {
                    self.revive_interact(player_slot, 1, 0);
                    return;
                }
            }
        }
        let (px, pz, hands_item, hands_uses, can_refuel) = match self.players.iter().find(|player| player.player_slot == player_slot) {
            Some(player) if player.alive && player.can_act_living() => (
                player.x,
                player.z,
                player.hands.item,
                player.hands.uses,
                has_item(player, ItemKind::Log, 1)
                    || has_item(player, ItemKind::Twigs, 1)
                    || has_item(player, ItemKind::CutGrass, 1)
                    || has_item(player, ItemKind::Charcoal, 1),
            ),
            _ => return,
        };
        let candidate = self.entities.iter().enumerate().filter_map(|(index, entity)| {
            if !entity.alive || distance_sq(px, pz, entity.x, entity.z) > tuning::INTERACT_RADIUS * tuning::INTERACT_RADIUS { return None; }
            let active = match &entity.kind {
                SurvivalEntityKind::GroundItem { .. } => true,
                SurvivalEntityKind::Sapling { regrow_secs } | SurvivalEntityKind::Grass { regrow_secs } | SurvivalEntityKind::BerryBush { regrow_secs } => *regrow_secs <= 0.0,
                SurvivalEntityKind::Evergreen { .. } => hands_item == ItemKind::Axe && hands_uses > 0,
                SurvivalEntityKind::Rock { .. } => hands_item == ItemKind::Pickaxe && hands_uses > 0,
                SurvivalEntityKind::Campfire { fuel, max_fuel } | SurvivalEntityKind::Firepit { fuel, max_fuel } => can_refuel && *fuel < *max_fuel,
                SurvivalEntityKind::Cookpot { cook_result, .. } => *cook_result != ItemKind::None,
                SurvivalEntityKind::FarmPlot { plot_id } => self.v07.as_ref().is_some_and(|v07| {
                    v07.climate
                        .farm_plots
                        .iter()
                        .any(|p| p.id == *plot_id && p.stage == crate::climate::FarmStage::Ready)
                }),
                SurvivalEntityKind::ResearchLab
                | SurvivalEntityKind::SpiderDen
                | SurvivalEntityKind::PigHouse
                | SurvivalEntityKind::Spider { .. }
                | SurvivalEntityKind::Pigman { .. }
                | SurvivalEntityKind::Hound { .. }
                | SurvivalEntityKind::TreasureChest { .. }
                | SurvivalEntityKind::IceBox { .. }
                | SurvivalEntityKind::ResurrectionStone { .. } => false,
            };
            active.then_some((distance_sq(px, pz, entity.x, entity.z), entity.id, index))
        }).min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let Some((_, _, index)) = candidate else { return; };
        let (kind, x, z) = {
            let entity = &self.entities[index];
            (entity.kind.clone(), entity.x, entity.z)
        };
        match kind {
            SurvivalEntityKind::GroundItem { item, count, uses } => {
                let remaining = add_item(self.player_mut(player_slot), item, count, uses);
                let picked = count - remaining;
                if picked > 0 {
                    if item == ItemKind::DeerclopsEyeball {
                        if let Some(v08) = self.v08.as_mut() {
                            v08.deerclops_eyeball_looted = true;
                        }
                    }
                    let player = self.player_mut(player_slot);
                    player.items_picked = player.items_picked.saturating_add(picked as u32);
                    if remaining == 0 { self.entities[index].alive = false; }
                    else if let SurvivalEntityKind::GroundItem { count, .. } = &mut self.entities[index].kind { *count = remaining; }
                }
            }
            SurvivalEntityKind::Sapling { regrow_secs } if regrow_secs <= 0.0 => {
                if add_item(self.player_mut(player_slot), ItemKind::Twigs, 1, 0) == 0 {
                    if let SurvivalEntityKind::Sapling { regrow_secs } = &mut self.entities[index].kind { *regrow_secs = 240.0; }
                    self.player_mut(player_slot).items_picked = self.player_mut(player_slot).items_picked.saturating_add(1);
                }
            }
            SurvivalEntityKind::Grass { regrow_secs } if regrow_secs <= 0.0 => {
                if add_item(self.player_mut(player_slot), ItemKind::CutGrass, 1, 0) == 0 {
                    if let SurvivalEntityKind::Grass { regrow_secs } = &mut self.entities[index].kind { *regrow_secs = 240.0; }
                    self.player_mut(player_slot).items_picked = self.player_mut(player_slot).items_picked.saturating_add(1);
                }
            }
            SurvivalEntityKind::BerryBush { regrow_secs } if regrow_secs <= 0.0 => {
                if add_item(self.player_mut(player_slot), ItemKind::Berries, 1, 0) == 0 {
                    if let SurvivalEntityKind::BerryBush { regrow_secs } = &mut self.entities[index].kind { *regrow_secs = 240.0; }
                    self.player_mut(player_slot).items_picked = self.player_mut(player_slot).items_picked.saturating_add(1);
                }
            }
            SurvivalEntityKind::Evergreen { chops_left, max_chops } => {
                let player = self.player_mut(player_slot);
                if player.hands.item != ItemKind::Axe || player.hands.uses == 0 { return; }
                let remaining = chops_left.saturating_sub(1);
                player.hands.uses -= 1;
                player.chop_anim_ticks = 6;
                if player.hands.uses == 0 { player.hands = InventorySlot::default(); }
                if let SurvivalEntityKind::Evergreen { chops_left, .. } = &mut self.entities[index].kind { *chops_left = remaining; }
                if remaining == 0 {
                    self.entities[index].alive = false;
                    self.player_mut(player_slot).trees_chopped = self.player_mut(player_slot).trees_chopped.saturating_add(1);
                    self.spawn_ground(x - 0.7, z, ItemKind::Log, 2, 0);
                    self.spawn_ground(x + 0.7, z, ItemKind::Pinecone, 1, 0);
                }
                let _ = max_chops;
            }
            SurvivalEntityKind::Rock { rocks_left, flint_left, gold_left } => {
                if self.players.iter().find(|p| p.player_slot == player_slot).is_none_or(|p| p.hands.item != ItemKind::Pickaxe || p.hands.uses == 0) { return; }
                let remaining = rocks_left.saturating_sub(1);
                let player = self.player_mut(player_slot);
                player.hands.uses -= 1;
                player.chop_anim_ticks = 6;
                if player.hands.uses == 0 { player.hands = InventorySlot::default(); }
                if let SurvivalEntityKind::Rock { rocks_left, .. } = &mut self.entities[index].kind { *rocks_left = remaining; }
                if remaining == 0 {
                    self.entities[index].alive = false;
                    let rock_drop = (crate::data::tuning::ROCKS_MINE as u16).max(1);
                    self.add_or_drop(player_slot, ItemKind::Rocks, rock_drop, 0, x, z);
                    if flint_left > 0 { self.add_or_drop(player_slot, ItemKind::Flint, u16::from(flint_left), 0, x, z); }
                    if gold_left > 0 { self.add_or_drop(player_slot, ItemKind::GoldNugget, u16::from(gold_left), 0, x, z); }
                }
            }
            SurvivalEntityKind::Cookpot { cook_result, .. } if cook_result != ItemKind::None => {
                if add_item(self.player_mut(player_slot), cook_result, 1, 0) == 0 {
                    if let SurvivalEntityKind::Cookpot { cook_result, .. } = &mut self.entities[index].kind { *cook_result = ItemKind::None; }
                }
            }
            SurvivalEntityKind::Campfire { fuel, max_fuel } | SurvivalEntityKind::Firepit { fuel, max_fuel } if fuel < max_fuel => {
                self.refuel(player_slot, index);
            }
            SurvivalEntityKind::FarmPlot { plot_id } => {
                self.farm_interact(player_slot, plot_id, 3, 0);
            }
            _ => {}
        }
    }

    fn refuel(&mut self, player_slot: u32, entity_index: usize) {
        let player = self.player_mut(player_slot);
        let (item, amount) = if has_item(player, ItemKind::Log, 1) { (ItemKind::Log, tuning::FUEL_MED) }
            else if has_item(player, ItemKind::Twigs, 1) { (ItemKind::Twigs, tuning::FUEL_SMALL) }
            else if has_item(player, ItemKind::CutGrass, 1) { (ItemKind::CutGrass, tuning::FUEL_SMALL) }
            else if has_item(player, ItemKind::Charcoal, 1) { (ItemKind::Charcoal, tuning::FUEL_MED) }
            else { return; };
        remove_items(player, &[(item, 1)]);
        match &mut self.entities[entity_index].kind {
            SurvivalEntityKind::Campfire { fuel, max_fuel } | SurvivalEntityKind::Firepit { fuel, max_fuel } => {
                *fuel = (*fuel + amount).min(*max_fuel);
            }
            _ => {}
        }
    }

    fn add_or_drop(&mut self, player_slot: u32, item: ItemKind, count: u16, uses: u16, x: f32, z: f32) {
        let leftover = add_item(self.player_mut(player_slot), item, count, uses);
        if leftover > 0 { self.spawn_ground(x, z, item, leftover, uses); }
    }

    fn craft(&mut self, player_slot: u32, recipe: CraftRecipe) {
        let Some(player_index) = self.players.iter().position(|player| player.player_slot == player_slot && player.can_act_living()) else { return; };
        if recipe == CraftRecipe::Reviver
            && self.players[player_index].health <= crate::bosses::engine_defaults::TELLTALE_HEART_SELF_HP_COST
        {
            return;
        }
        let ingredients = recipe_ingredients(recipe);
        let (px, pz) = (self.players[player_index].x, self.players[player_index].z);
        let near_lab = self.entities.iter().any(|entity| entity.alive
            && matches!(entity.kind, SurvivalEntityKind::ResearchLab)
            && distance_sq(px, pz, entity.x, entity.z) <= 4.5 * 4.5);
        let prototype_bit = 1u32 << (recipe as u8 - 1);
        let already_prototyped = (self.players[player_index].prototyped_mask_v07 & prototype_bit != 0)
            || ((recipe as u8) <= 16
                && self.players[player_index].prototyped_mask & (1u16 << (recipe as u8 - 1)) != 0);
        let tier_one_allowed = recipe.tech_tier() == crate::data::TechTier::None
            || near_lab || already_prototyped;
        if !tier_one_allowed || !has_all_items(&self.players[player_index], ingredients) { return; }
        let output_item = recipe_item(recipe);
        if output_item != ItemKind::None {
            let mut probe = self.players[player_index].clone();
            remove_items(&mut probe, ingredients);
            if !(recipe == CraftRecipe::Axe && probe.hands.item == ItemKind::None)
                && !can_add_item(&probe, output_item, 1)
            { return; }
        }

        remove_items(&mut self.players[player_index], ingredients);
        if recipe == CraftRecipe::Reviver {
            self.players[player_index].health = (self.players[player_index].health
                - crate::bosses::engine_defaults::TELLTALE_HEART_SELF_HP_COST)
                .max(1.0);
        }
        if recipe.tech_tier() == crate::data::TechTier::ScienceOne
            && near_lab && !already_prototyped
        {
            self.players[player_index].prototyped_mask_v07 |= prototype_bit;
            self.players[player_index].prototyped_mask |= (prototype_bit & 0xFFFF) as u16;
            self.players[player_index].sanity = (self.players[player_index].sanity + crate::data::tuning::SANITY_MED).min(tuning::WILSON_SANITY);
        }
        let place_bound = if self.v07.is_some() { self.half_bound } else { 118.0 };
        match recipe {
            CraftRecipe::Axe => {
                let axe = InventorySlot { item: ItemKind::Axe, count: 1, uses: tuning::AXE_USES, freshness_permille: 0, freshness_remainder: 0.0 };
                if self.players[player_index].hands.item == ItemKind::None { self.players[player_index].hands = axe; }
                else { let _ = add_item(&mut self.players[player_index], ItemKind::Axe, 1, tuning::AXE_USES); }
                self.players[player_index].axes_crafted = self.players[player_index].axes_crafted.saturating_add(1);
            }
            CraftRecipe::Campfire
            | CraftRecipe::ResearchLab
            | CraftRecipe::Firepit
            | CraftRecipe::Cookpot
            | CraftRecipe::TreasureChest
            | CraftRecipe::IceBox
            | CraftRecipe::FarmPlot => {
                let (px, pz, facing) = { let p = &self.players[player_index]; (p.x, p.z, p.facing) };
                let (dx, dz) = facing_delta(facing);
                let x = (px + dx * 2.2).clamp(-place_bound, place_bound);
                let z = (pz + dz * 2.2).clamp(-place_bound, place_bound);
                let kind = match recipe {
                    CraftRecipe::Campfire => {
                        self.players[player_index].campfires_crafted = self.players[player_index].campfires_crafted.saturating_add(1);
                        SurvivalEntityKind::Campfire { fuel: tuning::CAMPFIRE_FUEL_START, max_fuel: tuning::CAMPFIRE_FUEL_MAX }
                    }
                    CraftRecipe::ResearchLab => SurvivalEntityKind::ResearchLab,
                    CraftRecipe::Firepit => SurvivalEntityKind::Firepit {
                        fuel: crate::data::tuning::FIREPIT_FUEL_START,
                        max_fuel: crate::data::tuning::FIREPIT_FUEL_MAX,
                    },
                    CraftRecipe::Cookpot => SurvivalEntityKind::Cookpot { slots: [ItemKind::None; 4], cook_timer: 0.0, cook_duration_s: 0.0, cook_result: ItemKind::None },
                    CraftRecipe::TreasureChest => {
                        let cid = self.allocate_container(crate::climate::ContainerKind::TreasureChest, x, z);
                        SurvivalEntityKind::TreasureChest { container_id: cid }
                    }
                    CraftRecipe::IceBox => {
                        let cid = self.allocate_container(crate::climate::ContainerKind::IceBox, x, z);
                        SurvivalEntityKind::IceBox { container_id: cid }
                    }
                    CraftRecipe::FarmPlot => {
                        let pid = self.allocate_farm_plot(x, z);
                        SurvivalEntityKind::FarmPlot { plot_id: pid }
                    }
                    _ => unreachable!(),
                };
                let id = self.allocate_entity_id();
                self.entities.push(SurvivalEntity { id, x, z, kind, alive: true });
            }
            _ => {
                let item = recipe_item(recipe);
                let uses = item_uses(item);
                let _ = add_item(&mut self.players[player_index], item, 1, uses);
            }
        }
    }

    fn allocate_container(&mut self, kind: crate::climate::ContainerKind, x: f32, z: f32) -> u32 {
        if let Some(v07) = self.v07.as_mut() {
            let cid = v07.next_container_id.max(1);
            v07.next_container_id = cid.saturating_add(1);
            v07.climate.containers.push(crate::climate::ContainerState::new(cid, kind, x, z));
            cid
        } else {
            0
        }
    }

    fn allocate_farm_plot(&mut self, x: f32, z: f32) -> u32 {
        if let Some(v07) = self.v07.as_mut() {
            let pid = v07.next_plot_id.max(1);
            v07.next_plot_id = pid.saturating_add(1);
            v07.climate.farm_plots.push(crate::climate::FarmPlotState::new(pid, x, z));
            v07.set_tile_at_world(x, z, opendst_world::worldsim::world_tiles::FARMING_SOIL);
            pid
        } else {
            0
        }
    }

    fn use_slot(&mut self, player_slot: u32, slot: u8) {
        let slot_index = usize::from(slot);
        let Some(player_index) = self.players.iter().position(|player| player.player_slot == player_slot && player.can_act_living()) else { return; };
        let in_backpack = slot_index >= tuning::INVENTORY_SLOTS;
        let bp_index = slot_index.saturating_sub(tuning::INVENTORY_SLOTS);
        let item = if in_backpack {
            if self.players[player_index].body_item != ItemKind::Backpack
                || bp_index >= self.players[player_index].backpack_slots.len()
            {
                return;
            }
            self.players[player_index].backpack_slots[bp_index]
        } else {
            self.players[player_index].slots[slot_index]
        };
        if !in_backpack
            && self.nearest_cookpot(self.players[player_index].x, self.players[player_index].z).is_some()
            && is_cookpot_ingredient(item.item)
        {
            let before = self.players[player_index].slots[slot_index].count;
            self.cookpot_insert(player_slot, slot);
            if self.players[player_index].slots[slot_index].count < before { return; }
        }
        if item.count == 0 || item.item == ItemKind::None { return; }

        // Head equipment slot (v0.7).
        if matches!(
            item.item,
            ItemKind::WinterHat
                | ItemKind::BeefaloHat
                | ItemKind::EarmuffsHat
                | ItemKind::StrawHat
                | ItemKind::RainHat
        ) {
            let old_item = self.players[player_index].head_item;
            let old_uses = self.players[player_index].head_uses;
            self.players[player_index].head_item = item.item;
            self.players[player_index].head_uses = if item.uses > 0 { item.uses } else { item_uses(item.item) };
            let replacement = if old_item == ItemKind::None {
                InventorySlot::default()
            } else {
                InventorySlot { item: old_item, count: 1, uses: old_uses, freshness_permille: 0, freshness_remainder: 0.0 }
            };
            if in_backpack {
                self.players[player_index].backpack_slots[bp_index] = replacement;
            } else {
                self.players[player_index].slots[slot_index] = replacement;
            }
            return;
        }

        // Hands equipment slot.
        if matches!(
            item.item,
            ItemKind::Axe | ItemKind::Pickaxe | ItemKind::Spear | ItemKind::Torch | ItemKind::Umbrella
        ) {
            let old_hands = self.players[player_index].hands;
            let mut equipped = item;
            if equipped.uses == 0 {
                equipped.uses = item_uses(equipped.item);
            }
            self.players[player_index].hands = equipped;
            if in_backpack {
                self.players[player_index].backpack_slots[bp_index] = old_hands;
            } else {
                self.players[player_index].slots[slot_index] = old_hands;
            }
            return;
        }

        // Body equipment slot (ArmorWood, ArmorGrass, RainCoat, Backpack).
        if matches!(
            item.item,
            ItemKind::ArmorWood | ItemKind::ArmorGrass | ItemKind::RainCoat | ItemKind::Backpack
        ) {
            // Prevent putting a backpack inside a backpack slot.
            if in_backpack && item.item == ItemKind::Backpack {
                return;
            }
            let old_item = self.players[player_index].body_item;
            let old_uses = self.players[player_index].body_uses;
            if old_item == ItemKind::Backpack && item.item != ItemKind::Backpack {
                // Spill any backpack items back to main inventory or ground before unequipping.
                let spilled = std::mem::take(&mut self.players[player_index].backpack_slots);
                let (px, pz) = (self.players[player_index].x, self.players[player_index].z);
                for s in spilled {
                    if s.item != ItemKind::None && s.count > 0 {
                        let leftover = add_item_main_only(&mut self.players[player_index], s.item, s.count, s.uses);
                        if leftover > 0 {
                            self.spawn_ground(px, pz, s.item, leftover, s.uses);
                        }
                    }
                }
            }
            self.players[player_index].body_item = item.item;
            self.players[player_index].body_uses = if item.uses > 0 { item.uses } else { item_uses(item.item) };
            if item.item == ItemKind::Backpack && self.players[player_index].backpack_slots.len() != 8 {
                self.players[player_index].backpack_slots = vec![InventorySlot::default(); 8];
            }
            let replacement = if old_item == ItemKind::None {
                InventorySlot::default()
            } else {
                InventorySlot { item: old_item, count: 1, uses: old_uses, freshness_permille: 0, freshness_remainder: 0.0 }
            };
            if in_backpack {
                self.players[player_index].backpack_slots[bp_index] = replacement;
            } else {
                self.players[player_index].slots[slot_index] = replacement;
            }
            return;
        }

        let (px, pz) = (self.players[player_index].x, self.players[player_index].z);
        if let Some((cooked, fuel_index)) = self.nearby_roaster(px, pz, item.item) {
            if item.count == 1 {
                let cooked_slot = InventorySlot {
                    item: cooked,
                    count: 1,
                    uses: 0,
                    freshness_permille: 1000,
                    freshness_remainder: 0.0,
                };
                if in_backpack {
                    self.players[player_index].backpack_slots[bp_index] = cooked_slot;
                } else {
                    self.players[player_index].slots[slot_index] = cooked_slot;
                }
            } else {
                self.consume_any_slot(player_index, slot_index);
                let leftover = add_item(&mut self.players[player_index], cooked, 1, 0);
                if leftover > 0 {
                    self.spawn_ground(px, pz, cooked, leftover, 0);
                }
            }
            if let Some(index) = fuel_index { let _ = index; }
            return;
        }
        if let Some(fuel_amount) = fuel_value(item.item) {
            if let Some(fire_index) = self.nearest_refuelable_fire(px, pz) {
                self.consume_any_slot(player_index, slot_index);
                match &mut self.entities[fire_index].kind {
                    SurvivalEntityKind::Campfire { fuel, max_fuel }
                    | SurvivalEntityKind::Firepit { fuel, max_fuel } => {
                        *fuel = (*fuel + fuel_amount).min(*max_fuel);
                    }
                    _ => {}
                }
                return;
            }
        }
        if item.item == ItemKind::Reviver {
            self.revive_interact(player_slot, 0, u32::MAX);
            return;
        }
        if item.item == ItemKind::SpiderGland {
            self.consume_any_slot(player_index, slot_index);
            let max_hp = self.players[player_index].effective_max_health();
            self.players[player_index].health = (self.players[player_index].health + crate::data::tuning::HEALING_MEDSMALL).min(max_hp);
            return;
        }
        if let Some((hunger, health, sanity)) = food_values(item.item) {
            self.consume_any_slot(player_index, slot_index);
            let player = &mut self.players[player_index];
            let max_hp = player.effective_max_health();
            player.hunger = (player.hunger + hunger).min(tuning::WILSON_HUNGER);
            player.health = (player.health + health).clamp(0.0, max_hp);
            player.sanity = (player.sanity + sanity).clamp(0.0, tuning::WILSON_SANITY);
        }
    }

    fn consume_any_slot(&mut self, player_index: usize, slot_index: usize) {
        if slot_index >= tuning::INVENTORY_SLOTS {
            let bp_idx = slot_index - tuning::INVENTORY_SLOTS;
            if let Some(slot) = self.players[player_index].backpack_slots.get_mut(bp_idx) {
                slot.count = slot.count.saturating_sub(1);
                if slot.count == 0 { *slot = InventorySlot::default(); }
            }
        } else {
            let slot = &mut self.players[player_index].slots[slot_index];
            slot.count = slot.count.saturating_sub(1);
            if slot.count == 0 { *slot = InventorySlot::default(); }
        }
    }

    fn container_transfer(&mut self, player_slot: u32, container_id: u32, slot: u8, to_container: bool) {
        let Some(player_index) = self.players.iter().position(|p| p.player_slot == player_slot && p.can_act_living()) else { return; };
        let (px, pz) = (self.players[player_index].x, self.players[player_index].z);
        let Some(v07) = self.v07.as_mut() else { return; };
        let reach_sq = 4.5 * 4.5;
        let container_idx = if container_id == 0 {
            v07.climate
                .containers
                .iter()
                .enumerate()
                .filter(|(_, c)| distance_sq(px, pz, c.x, c.z) <= reach_sq)
                .min_by(|(_, a), (_, b)| {
                    distance_sq(px, pz, a.x, a.z)
                        .total_cmp(&distance_sq(px, pz, b.x, b.z))
                        .then_with(|| a.id.cmp(&b.id))
                })
                .map(|(i, _)| i)
        } else {
            v07.climate
                .containers
                .iter()
                .position(|c| c.id == container_id && distance_sq(px, pz, c.x, c.z) <= reach_sq)
        };
        let Some(c_idx) = container_idx else { return; };

        if to_container {
            let slot_idx = usize::from(slot);
            let taken = if slot_idx < tuning::INVENTORY_SLOTS {
                let s = self.players[player_index].slots[slot_idx];
                if s.item == ItemKind::None || s.count == 0 || s.item == ItemKind::Backpack {
                    return;
                }
                self.players[player_index].slots[slot_idx] = InventorySlot::default();
                s
            } else {
                let bp_idx = slot_idx - tuning::INVENTORY_SLOTS;
                if self.players[player_index].body_item != ItemKind::Backpack
                    || bp_idx >= self.players[player_index].backpack_slots.len()
                {
                    return;
                }
                let s = self.players[player_index].backpack_slots[bp_idx];
                if s.item == ItemKind::None || s.count == 0 || s.item == ItemKind::Backpack {
                    return;
                }
                self.players[player_index].backpack_slots[bp_idx] = InventorySlot::default();
                s
            };
            let stack = if let Some(pt) = perish_time(taken.item) {
                let mut cs = crate::climate::ContainerSlot::perishable(
                    taken.item as u16,
                    taken.count,
                    taken.item.max_stack(),
                    pt,
                );
                cs.freshness = (f32::from(taken.freshness_permille.clamp(1, 1000)) / 1000.0).clamp(0.0, 1.0);
                cs
            } else {
                crate::climate::ContainerSlot::non_perishable(
                    taken.item as u16,
                    taken.count,
                    taken.item.max_stack(),
                )
            };
            if let Some(leftover) = v07.climate.containers[c_idx].insert(stack) {
                let restored = InventorySlot {
                    item: taken.item,
                    count: leftover.count,
                    uses: taken.uses,
                    freshness_permille: if leftover.is_perishable() {
                        (leftover.freshness.clamp(0.0, 1.0) * 1000.0).round() as u16
                    } else {
                        0
                    },
                    freshness_remainder: 0.0,
                };
                if slot_idx < tuning::INVENTORY_SLOTS {
                    self.players[player_index].slots[slot_idx] = restored;
                } else {
                    self.players[player_index].backpack_slots[slot_idx - tuning::INVENTORY_SLOTS] = restored;
                }
            }
        } else {
            let slot_idx = usize::from(slot);
            let Some(peek) = v07.climate.containers[c_idx].slots.get(slot_idx) else {
                return;
            };
            if peek.is_empty() {
                return;
            }
            let Ok(item_code) = u8::try_from(peek.item_id) else {
                return;
            };
            let item = ItemKind::from_u8(item_code);
            if item == ItemKind::None {
                return;
            }
            let Some(taken) = v07.climate.containers[c_idx].take_slot(slot_idx) else {
                return;
            };
            let fresh_permille = if taken.is_perishable() {
                (taken.freshness.clamp(0.0, 1.0) * 1000.0).round().clamp(1.0, 1000.0) as u16
            } else {
                1000
            };
            let leftover = add_item_with_freshness(
                &mut self.players[player_index],
                item,
                taken.count,
                item_uses(item),
                fresh_permille,
            );
            if leftover > 0 {
                let mut back = taken;
                back.count = leftover;
                if let Some(uninserted) = v07.climate.containers[c_idx].insert(back) {
                    eprintln!(
                        "opendst-sim warning: container_transfer failed to re-insert leftover (container_id={}, item_id={}, count={})",
                        v07.climate.containers[c_idx].id,
                        uninserted.item_id,
                        uninserted.count
                    );
                }
            }
        }
    }

    fn farm_interact(&mut self, player_slot: u32, plot_id: u32, action: u8, item_slot: u8) {
        let Some(player_index) = self.players.iter().position(|p| p.player_slot == player_slot && p.can_act_living()) else { return; };
        let (px, pz) = (self.players[player_index].x, self.players[player_index].z);
        let reach_sq = 4.5 * 4.5;
        let plot_idx = {
            let Some(v07) = self.v07.as_ref() else { return; };
            if plot_id == 0 {
                v07.climate
                    .farm_plots
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| distance_sq(px, pz, p.x, p.z) <= reach_sq)
                    .min_by(|(_, a), (_, b)| {
                        distance_sq(px, pz, a.x, a.z)
                            .total_cmp(&distance_sq(px, pz, b.x, b.z))
                            .then_with(|| a.id.cmp(&b.id))
                    })
                    .map(|(i, _)| i)
            } else {
                v07.climate
                    .farm_plots
                    .iter()
                    .position(|p| p.id == plot_id && distance_sq(px, pz, p.x, p.z) <= reach_sq)
            }
        };
        let Some(p_idx) = plot_idx else { return; };

        match action {
            // 0 = plant seeds
            0 => {
                let Some(seed_slot) = find_item_slot_prefer(&self.players[player_index], ItemKind::Seeds, usize::from(item_slot)) else {
                    return;
                };
                let planted = self
                    .v07
                    .as_mut()
                    .is_some_and(|v07| v07.climate.farm_plots[p_idx].plant(crate::climate::CropKind::Carrot).is_ok());
                if planted {
                    self.consume_any_slot(player_index, seed_slot);
                }
            }
            // 1 = water
            1 => {
                if let Some(v07) = self.v07.as_mut() {
                    v07.climate.farm_plots[p_idx].water(35.0);
                }
            }
            // 2 = fertilize with poop
            2 => {
                let Some(poop_slot) = find_item_slot_prefer(&self.players[player_index], ItemKind::Poop, usize::from(item_slot)) else {
                    return;
                };
                if let Some(v07) = self.v07.as_mut() {
                    v07.climate.farm_plots[p_idx].fertilize_poop();
                    self.consume_any_slot(player_index, poop_slot);
                }
            }
            // 3 = harvest
            3 => {
                let harvested = self
                    .v07
                    .as_mut()
                    .and_then(|v07| v07.climate.farm_plots[p_idx].harvest().ok());
                if let Some(yield_) = harvested {
                    let crop_item = ItemKind::from_u8(yield_.crop_item_code as u8);
                    if crop_item != ItemKind::None && yield_.crop_count > 0 {
                        self.add_or_drop(player_slot, crop_item, yield_.crop_count, 0, px, pz);
                    }
                    if yield_.seeds_count > 0 {
                        self.add_or_drop(player_slot, ItemKind::Seeds, yield_.seeds_count, 0, px, pz);
                    }
                }
            }
            _ => {}
        }
    }

    fn scenario_advance_climate(&mut self, season: u8, season_day: u16, rain_rate_u8: u8) {
        if self.scenario != SurvivalScenario::V07World {
            return;
        }
        let Some(v07) = self.v07.as_mut() else { return; };
        let Some(season_kind) = crate::climate::SeasonKind::from_u8(season) else { return; };
        v07.climate.clock.set_season_day(season_kind, season_day.max(1), 60.0);
        if rain_rate_u8 > 0 {
            v07.climate.weather.force_rain(f32::from(rain_rate_u8) / 255.0, 600.0);
        } else {
            v07.climate.weather.force_clear(600.0);
        }
        v07.ambient_temp_c = v07.climate.clock.ambient_temp_c(v07.climate.weather.rain_rate);
        self.clock.day = v07.climate.clock.total_day;
        self.clock.time_in_day = v07.climate.clock.time_in_day;
    }

    /// Computes exact item conservation counts across all players, shared chests, and ground pickups.
    pub fn v08_conservation_totals(&self) -> std::collections::BTreeMap<u8, u32> {
        let mut totals = std::collections::BTreeMap::new();
        for player in &self.players {
            for slot in player
                .slots
                .iter()
                .chain(player.backpack_slots.iter())
                .chain(std::iter::once(&player.hands))
            {
                if slot.item != ItemKind::None && slot.count > 0 {
                    *totals.entry(slot.item as u8).or_insert(0) += u32::from(slot.count);
                }
            }
            if player.body_item != ItemKind::None {
                *totals.entry(player.body_item as u8).or_insert(0) += 1;
            }
            if player.head_item != ItemKind::None {
                *totals.entry(player.head_item as u8).or_insert(0) += 1;
            }
        }
        if let Some(v08) = &self.v08 {
            for slot in &v08.shared_chest.slots {
                if let Some(item) = slot.item {
                    if slot.count > 0 {
                        let code = ItemKind::from_raid_item(item) as u8;
                        *totals.entry(code).or_insert(0) += u32::from(slot.count);
                    }
                }
            }
        }
        for entity in &self.entities {
            if !entity.alive {
                continue;
            }
            if let SurvivalEntityKind::GroundItem { item, count, .. } = entity.kind {
                if item != ItemKind::None && count > 0 {
                    *totals.entry(item as u8).or_insert(0) += u32::from(count);
                }
            }
        }
        totals
    }

    fn apply_v08_container_cas_batch(&mut self, ops: &[PendingCasOp]) {
        use crate::bosses::{
            ContainerConflict, ContainerConflictReason, ContainerOpKind, ContainerOpResult,
        };
        if self.v08.is_none() {
            return;
        }
        let mut sorted = ops.to_vec();
        sorted.sort_by_key(|o| o.sort_key());

        for pending in sorted {
            let op = match pending {
                PendingCasOp::Valid(op) => op,
                PendingCasOp::UnsupportedItem {
                    player_id,
                    client_op_id,
                    container_id,
                    expected_version,
                    ..
                } => {
                    let v08 = self.v08.as_mut().unwrap();
                    let conflict = ContainerConflict {
                        container_id,
                        client_op_id,
                        player_id,
                        expected_version,
                        server_version: v08.shared_chest.version,
                        reason: ContainerConflictReason::SlotItemMismatch,
                        authoritative_slots: v08.shared_chest.slots.clone(),
                    };
                    v08.conflicts_arbitrated = v08.conflicts_arbitrated.saturating_add(1);
                    v08.last_cas_by_player.insert(
                        conflict.player_id,
                        V08CasOutcome {
                            client_op_id: conflict.client_op_id as u32,
                            accepted: false,
                            conflict_reason: conflict.reason as u8,
                            server_version: conflict.server_version,
                        },
                    );
                    continue;
                }
            };

            let before = self.v08_conservation_totals();
            let Some(player_idx) = self.players.iter().position(|p| p.player_slot == op.player_id) else {
                continue;
            };
            let alive = self.players[player_idx].can_act_living();

            // Pre-check inventory capacity for Withdraw so a committed withdraw can never overflow or drop items.
            if let ContainerOpKind::Withdraw { item, count } = op.op {
                let kind = ItemKind::from_raid_item(item);
                let chest_version = self.v08.as_ref().unwrap().shared_chest.version;
                let container_matches =
                    self.v08.as_ref().unwrap().shared_chest.container_id == op.container_id;
                if alive
                    && container_matches
                    && op.expected_version == chest_version
                    && count > 0
                    && !can_add_item(&self.players[player_idx], kind, count)
                {
                    let v08 = self.v08.as_mut().unwrap();
                    v08.conflicts_arbitrated = v08.conflicts_arbitrated.saturating_add(1);
                    v08.last_cas_by_player.insert(
                        op.player_id,
                        V08CasOutcome {
                            client_op_id: op.client_op_id as u32,
                            accepted: false,
                            conflict_reason: ContainerConflictReason::SlotCapacityExceeded as u8,
                            server_version: v08.shared_chest.version,
                        },
                    );
                    continue;
                }
            }

            // Capture slot metadata before mutation so Deposit can merge conservatively and
            // Withdraw can restore exact uses & freshness_permille even if the slot empties.
            let prev_slot = self
                .v08
                .as_ref()
                .unwrap()
                .shared_chest
                .slots
                .get(op.slot)
                .copied();

            // Mirror removable player inventory counts into temporary BTreeMap for VersionedSharedChest::apply_op.
            let mut temp_inv = std::collections::BTreeMap::new();
            for slot in self.players[player_idx]
                .slots
                .iter()
                .chain(self.players[player_idx].backpack_slots.iter())
            {
                if slot.count > 0 {
                    if let Some(raid_item) = slot.item.to_raid_item() {
                        *temp_inv.entry(raid_item).or_insert(0) += u32::from(slot.count);
                    }
                }
            }

            let result = self
                .v08
                .as_mut()
                .unwrap()
                .shared_chest
                .apply_op(&op, &mut temp_inv, alive);

            match result {
                ContainerOpResult::Committed { new_version, .. } => {
                    match op.op {
                        ContainerOpKind::Deposit { item, count } => {
                            let kind = ItemKind::from_raid_item(item);
                            let (dep_uses, dep_fresh) =
                                remove_items_with_metadata(&mut self.players[player_idx], kind, count);
                            let chest_slot =
                                &mut self.v08.as_mut().unwrap().shared_chest.slots[op.slot];
                            let had_existing =
                                prev_slot.is_some_and(|s| s.item == Some(item) && s.count > 0);
                            if had_existing {
                                let prev = prev_slot.unwrap();
                                if item_keeps_uses(kind) {
                                    let old_uses = if prev.uses > 0 {
                                        prev.uses
                                    } else {
                                        item_uses(kind)
                                    };
                                    chest_slot.uses = old_uses.min(dep_uses);
                                } else {
                                    chest_slot.uses = 0;
                                }
                                if perish_time(kind).is_some() {
                                    let old_c = u64::from(prev.count);
                                    let new_c = u64::from(count);
                                    let old_f = u64::from(if prev.freshness_permille > 0 {
                                        prev.freshness_permille.min(1000)
                                    } else {
                                        1000
                                    });
                                    let merged_f =
                                        ((old_c * old_f + new_c * u64::from(dep_fresh))
                                            / (old_c + new_c)) as u16;
                                    chest_slot.freshness_permille = merged_f.clamp(1, 1000);
                                } else {
                                    chest_slot.freshness_permille = 0;
                                }
                            } else {
                                chest_slot.uses = if item_keeps_uses(kind) { dep_uses } else { 0 };
                                chest_slot.freshness_permille = if perish_time(kind).is_some() {
                                    dep_fresh.clamp(1, 1000)
                                } else {
                                    0
                                };
                            }
                        }
                        ContainerOpKind::Withdraw { item, count } => {
                            let kind = ItemKind::from_raid_item(item);
                            let prev = prev_slot.unwrap_or_default();
                            let restored_uses = if item_keeps_uses(kind) {
                                if prev.uses > 0 {
                                    prev.uses
                                } else {
                                    item_uses(kind)
                                }
                            } else {
                                0
                            };
                            let restored_fresh = if perish_time(kind).is_some() {
                                if prev.freshness_permille > 0 {
                                    prev.freshness_permille.min(1000)
                                } else {
                                    1000
                                }
                            } else {
                                0
                            };
                            let leftover = add_item_with_freshness(
                                &mut self.players[player_idx],
                                kind,
                                count,
                                restored_uses,
                                restored_fresh,
                            );
                            debug_assert_eq!(leftover, 0);
                        }
                    }
                    let v08 = self.v08.as_mut().unwrap();
                    v08.cas_commits = v08.cas_commits.saturating_add(1);
                    v08.last_cas_by_player.insert(
                        op.player_id,
                        V08CasOutcome {
                            client_op_id: op.client_op_id as u32,
                            accepted: true,
                            conflict_reason: u8::MAX,
                            server_version: new_version,
                        },
                    );
                }
                ContainerOpResult::Conflict(conflict) => {
                    let v08 = self.v08.as_mut().unwrap();
                    v08.conflicts_arbitrated = v08.conflicts_arbitrated.saturating_add(1);
                    v08.last_cas_by_player.insert(
                        op.player_id,
                        V08CasOutcome {
                            client_op_id: op.client_op_id as u32,
                            accepted: false,
                            conflict_reason: conflict.reason as u8,
                            server_version: conflict.server_version,
                        },
                    );
                }
            }

            let after = self.v08_conservation_totals();
            if after != before {
                let v08 = self.v08.as_mut().unwrap();
                v08.conservation_ok = false;
                v08.items_duplicated = v08.items_duplicated.saturating_add(1);
            }
        }
    }

    fn build_raid_players_map(&self) -> std::collections::BTreeMap<u32, crate::bosses::RaidPlayerState> {
        let mut map = std::collections::BTreeMap::new();
        for p in &self.players {
            let mut rp = crate::bosses::RaidPlayerState::new(p.player_slot, p.x, p.z);
            rp.health = p.health;
            rp.base_max_health = tuning::WILSON_HEALTH;
            rp.health_penalty = p.health_penalty;
            rp.sanity = p.sanity;
            rp.base_max_sanity = tuning::WILSON_SANITY;
            rp.life_state = p.life_state;
            rp.armor = p.to_boss_armor();
            rp.freeze_remaining_s = p.freeze_timer_s;
            rp.sleep_remaining_s = p.sleep_timer_s;
            rp.used_resurrection_stones = p.used_resurrection_stones.clone();
            for slot in p.slots.iter().chain(p.backpack_slots.iter()) {
                if slot.count > 0 {
                    if let Some(ri) = slot.item.to_raid_item() {
                        rp.add_item(ri, u32::from(slot.count));
                    }
                }
            }
            map.insert(p.player_slot, rp);
        }
        map
    }

    fn revive_interact(&mut self, player_slot: u32, mode: u8, target_id: u32) {
        if self.scenario != SurvivalScenario::V08RaidCoop || self.v08.is_none() {
            return;
        }
        match mode {
            // 0 = Telltale Heart (`reviver`) co-op channel
            0 => {
                let Some(reviver) = self
                    .players
                    .iter()
                    .find(|p| p.player_slot == player_slot && p.can_act_living())
                else {
                    return;
                };
                if !has_item(reviver, ItemKind::Reviver, 1) {
                    return;
                }
                let (rx, rz) = (reviver.x, reviver.z);
                let range_sq = crate::bosses::engine_defaults::REVIVE_INTERACT_RANGE
                    * crate::bosses::engine_defaults::REVIVE_INTERACT_RANGE;
                let ghost_slot = if target_id == u32::MAX {
                    self.players
                        .iter()
                        .filter(|p| {
                            p.player_slot != player_slot
                                && p.life_state == crate::bosses::PlayerLifeState::Ghost
                                && distance_sq(rx, rz, p.x, p.z) <= range_sq
                        })
                        .min_by(|a, b| {
                            distance_sq(rx, rz, a.x, a.z)
                                .total_cmp(&distance_sq(rx, rz, b.x, b.z))
                                .then_with(|| a.player_slot.cmp(&b.player_slot))
                        })
                        .map(|p| p.player_slot)
                } else {
                    self.players
                        .iter()
                        .find(|p| {
                            p.player_slot == target_id
                                && p.life_state == crate::bosses::PlayerLifeState::Ghost
                                && distance_sq(rx, rz, p.x, p.z) <= range_sq
                        })
                        .map(|p| p.player_slot)
                };
                let Some(ghost_slot) = ghost_slot else {
                    return;
                };
                let raid_players = self.build_raid_players_map();
                let _ = self
                    .v08
                    .as_mut()
                    .unwrap()
                    .revival_manager
                    .begin_telltale_revive(player_slot, ghost_slot, &raid_players);
            }
            // 1 = ResurrectionStone (`resurrectionstone`) haunt by Ghost
            1 => {
                let Some(player_idx) = self.players.iter().position(|p| {
                    p.player_slot == player_slot
                        && p.life_state == crate::bosses::PlayerLifeState::Ghost
                }) else {
                    return;
                };
                let (px, pz) = (self.players[player_idx].x, self.players[player_idx].z);
                let stone_id = self
                    .entities
                    .iter()
                    .filter_map(|e| {
                        if !e.alive || distance_sq(px, pz, e.x, e.z) > 3.5 * 3.5 {
                            return None;
                        }
                        if let SurvivalEntityKind::ResurrectionStone { stone_id } = e.kind {
                            if (target_id == 0 || target_id == stone_id)
                                && !self.players[player_idx]
                                    .used_resurrection_stones
                                    .contains(&stone_id)
                            {
                                return Some((distance_sq(px, pz, e.x, e.z), stone_id));
                            }
                        }
                        None
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
                    .map(|(_, sid)| sid);
                let Some(stone_id) = stone_id else {
                    return;
                };
                let mut raid_players = self.build_raid_players_map();
                let outcome = self
                    .v08
                    .as_mut()
                    .unwrap()
                    .revival_manager
                    .revive_at_resurrection_stone(player_slot, stone_id, true, &mut raid_players);
                if let Ok(outcome) = outcome {
                    let p = &mut self.players[player_idx];
                    p.life_state = crate::bosses::PlayerLifeState::Alive;
                    p.alive = true;
                    p.health = outcome.restored_health;
                    p.sanity = (p.sanity + outcome.target_sanity_delta).clamp(0.0, tuning::WILSON_SANITY);
                    p.used_resurrection_stones.insert(stone_id);
                    let v08 = self.v08.as_mut().unwrap();
                    v08.revival_count = v08.revival_count.saturating_add(1);
                    v08.last_revive_method = 2;
                }
            }
            _ => {}
        }
    }

    fn scenario_raid_trigger(&mut self, action: u8, target_slot: u8, time_scale: f32) {
        if self.scenario != SurvivalScenario::V08RaidCoop || self.v08.is_none() {
            return;
        }
        match action {
            // 0 = Immediately trigger / advance hound wave to spawning
            0 => {
                let living = self.players.iter().filter(|p| p.alive).count().max(1);
                let day = self.clock.day;
                let v08 = self.v08.as_mut().unwrap();
                match v08.hound_scheduler.state {
                    crate::bosses::HoundWaveState::Idle
                    | crate::bosses::HoundWaveState::Cooldown => {
                        v08.hound_scheduler
                            .trigger_warning_now(day, v08.season, living, time_scale);
                        v08.hound_scheduler.state_timer_s = 0.0;
                    }
                    crate::bosses::HoundWaveState::Warning => {
                        v08.hound_scheduler.state_timer_s = 0.0;
                    }
                    _ => {}
                }
            }
            // 1 = Spawn Deerclops immediately
            1 => {
                let v08 = self.v08.as_mut().unwrap();
                if v08.deerclops.is_none() {
                    v08.deerclops = Some(crate::bosses::DeerclopsStateGraph::new(20_001, 12.0, 0.0));
                    v08.deerclops_spawned = true;
                }
            }
            // 2 = Spawn Bearger immediately
            2 => {
                let seed = self.seed;
                let v08 = self.v08.as_mut().unwrap();
                if v08.bearger.is_none() {
                    v08.bearger = Some(crate::bosses::BeargerStateGraph::new(20_002, -12.0, 0.0, seed));
                }
            }
            // 3 = Deterministic Bearger StateGraph verification hook
            3 => {
                let mut bg = crate::bosses::BeargerStateGraph::new(20_002, 0.0, 0.0, self.seed);
                let mut structures = std::collections::BTreeMap::new();
                let hibernated = bg.enter_hibernation().is_some();
                let mut entered_disgruntled = false;
                for _ in 0..3 {
                    if matches!(bg.record_stolen_target(), Some(crate::bosses::BeargerEvent::BecameDisgruntled)) {
                        entered_disgruntled = true;
                    }
                }
                let views = [crate::bosses::TargetPlayerView {
                    player_id: 0,
                    x: 4.0,
                    z: 0.0,
                    alive: true,
                    armor: crate::bosses::ArmorKind::ArmorWood,
                }];
                let _ = bg.step(0.5, crate::bosses::SeasonKind::Autumn, &views, &mut structures);
                if hibernated && entered_disgruntled && (bg.max_hp - 6000.0).abs() < 1e-3 {
                    self.v08.as_mut().unwrap().bearger_verified = true;
                }
            }
            // 4 = Controlled test downing of target_slot to Ghost state
            4 => {
                let slot = u32::from(target_slot);
                if let Some(player) = self.players.iter_mut().find(|p| p.player_slot == slot && p.alive) {
                    player.health = 0.0;
                    player.alive = false;
                    player.life_state = crate::bosses::PlayerLifeState::Ghost;
                }
            }
            _ => {}
        }
    }

    fn try_attack_v08_target(
        &mut self,
        player_index: usize,
        player_slot: u32,
        entity_id: u32,
        player_pos: (f32, f32),
        damage: f32,
    ) -> bool {
        let mut drops_to_spawn: Vec<crate::bosses::LootDrop> = Vec::new();
        let mut chill_burst: Option<(f32, f32, f32)> = None;
        let mut killed_enemy = false;
        let mut boss_damage_done: f64 = 0.0;

        let hit_kind = {
            let Some(v08) = self.v08.as_ref() else {
                return false;
            };
            if let Some(hound) = v08
                .hound_scheduler
                .active_hounds
                .iter()
                .find(|h| h.alive && h.hound_id == entity_id)
            {
                if distance_sq(player_pos.0, player_pos.1, hound.x, hound.z) <= 3.5 * 3.5 {
                    Some(0u8)
                } else {
                    return true;
                }
            } else if let Some(dc) = &v08.deerclops {
                if dc.entity_id == entity_id && dc.state != crate::bosses::DeerclopsState::Dead {
                    if distance_sq(player_pos.0, player_pos.1, dc.x, dc.z) <= 5.5 * 5.5 {
                        Some(1u8)
                    } else {
                        return true;
                    }
                } else {
                    None
                }
            } else {
                None
            }
            .or_else(|| {
                v08.bearger.as_ref().and_then(|bg| {
                    if bg.entity_id == entity_id && bg.state != crate::bosses::BeargerState::Dead {
                        if distance_sq(player_pos.0, player_pos.1, bg.x, bg.z) <= 5.5 * 5.5 {
                            Some(2u8)
                        } else {
                            Some(255u8)
                        }
                    } else {
                        None
                    }
                })
            })
        };

        let Some(kind) = hit_kind else {
            return false;
        };
        if kind == 255 {
            return true;
        }

        if self.players[player_index].hands.item != ItemKind::None {
            self.players[player_index].hands.uses = self.players[player_index].hands.uses.saturating_sub(1);
            if self.players[player_index].hands.uses == 0 {
                self.players[player_index].hands = InventorySlot::default();
            }
        }
        self.players[player_index].attack_cooldown_s = crate::data::tuning::WILSON_ATTACK_PERIOD;
        self.players[player_index].chop_anim_ticks = 4;

        let tick = self.tick;
        {
            let v08 = self.v08.as_mut().unwrap();
            match kind {
                0 => {
                    if let Some(outcome) = v08
                        .hound_scheduler
                        .apply_damage_to_hound(entity_id, player_slot, damage)
                    {
                        killed_enemy = true;
                        drops_to_spawn.extend(outcome.drops);
                        if let crate::bosses::HoundDeathEffect::ChillBurst { x, z, radius, .. } =
                            outcome.death_effect
                        {
                            chill_burst = Some((x, z, radius));
                        }
                    }
                }
                1 => {
                    if let Some(dc) = v08.deerclops.as_mut() {
                        let before_total = dc.damage_by_player.get(&player_slot).copied().unwrap_or(0.0);
                        let events = dc.apply_damage(player_slot, damage, tick);
                        let after_total = dc.damage_by_player.get(&player_slot).copied().unwrap_or(0.0);
                        boss_damage_done = (after_total - before_total).max(0.0);
                        for ev in events {
                            if let crate::bosses::DeerclopsEvent::Slain { drops, .. } = ev {
                                killed_enemy = true;
                                v08.deerclops_slain = true;
                                drops_to_spawn.extend(drops);
                            }
                        }
                    }
                }
                2 => {
                    if let Some(bg) = v08.bearger.as_mut() {
                        let before_total = bg.damage_by_player.get(&player_slot).copied().unwrap_or(0.0);
                        let events = bg.apply_damage(player_slot, damage, tick);
                        let after_total = bg.damage_by_player.get(&player_slot).copied().unwrap_or(0.0);
                        boss_damage_done = (after_total - before_total).max(0.0);
                        v08.bearger_verified = true;
                        for ev in events {
                            if let crate::bosses::BeargerEvent::Slain { drops, .. } = ev {
                                killed_enemy = true;
                                drops_to_spawn.extend(drops);
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        if boss_damage_done > 0.0 {
            self.players[player_index].boss_damage_dealt += boss_damage_done;
        }
        if killed_enemy {
            self.players[player_index].kills = self.players[player_index].kills.saturating_add(1);
        }
        if let Some((cx, cz, radius)) = chill_burst {
            let r2 = radius * radius;
            for p in &mut self.players {
                if p.alive && distance_sq(p.x, p.z, cx, cz) <= r2 {
                    p.freeze_timer_s = crate::bosses::tuning::PLAYER_FREEZE_WEAR_OFF_TIME as f32;
                }
            }
        }
        for (idx, drop) in drops_to_spawn.into_iter().enumerate() {
            let item = ItemKind::from_raid_item(drop.item);
            let angle = (idx as f32) * 1.1;
            let ox = if idx == 0 { 0.0 } else { angle.cos() * 0.7 };
            let oz = if idx == 0 { 0.0 } else { angle.sin() * 0.7 };
            self.spawn_ground(
                (drop.x + ox).clamp(-self.half_bound, self.half_bound),
                (drop.z + oz).clamp(-self.half_bound, self.half_bound),
                item,
                drop.count,
                item_uses(item),
            );
        }
        true
    }

    fn step_v08_raid(&mut self, dt: f32, time_scale: f32) {
        if !dt.is_finite() || dt <= 0.0 || self.v08.is_none() {
            return;
        }

        // 1. Status timers + Ghost / Boss sanity auras.
        let raid_players_snapshot = self.build_raid_players_map();
        let mut sanity_deltas: Vec<(usize, f32)> = Vec::with_capacity(self.players.len());
        {
            let v08 = self.v08.as_ref().unwrap();
            for (idx, p) in self.players.iter().enumerate() {
                if !p.alive || p.life_state != crate::bosses::PlayerLifeState::Alive {
                    continue;
                }
                let mut rate = crate::bosses::ghost_sanity_drain_rate(
                    p.player_slot,
                    &raid_players_snapshot,
                );
                if let Some(dc) = &v08.deerclops {
                    rate += dc.sanity_aura_at(p.x, p.z);
                }
                if let Some(bg) = &v08.bearger {
                    rate += bg.sanity_aura_at(p.x, p.z);
                }
                sanity_deltas.push((idx, (rate as f32) * dt));
            }
        }
        for p in &mut self.players {
            p.freeze_timer_s = (p.freeze_timer_s - dt).max(0.0);
            p.sleep_timer_s = (p.sleep_timer_s - dt).max(0.0);
        }
        for (idx, delta) in sanity_deltas {
            if delta.is_finite() && delta != 0.0 {
                let p = &mut self.players[idx];
                p.sanity = (p.sanity + delta).clamp(0.0, tuning::WILSON_SANITY);
            }
        }

        // 2. Step HoundWaveScheduler.
        let views: Vec<crate::bosses::TargetPlayerView> = self
            .players
            .iter()
            .map(|p| crate::bosses::TargetPlayerView {
                player_id: p.player_slot,
                x: p.x,
                z: p.z,
                alive: p.alive && p.life_state == crate::bosses::PlayerLifeState::Alive,
                armor: p.to_boss_armor(),
            })
            .collect();
        let blocked: Vec<(f32, f32, f32)> = self
            .entities
            .iter()
            .filter(|e| {
                e.alive
                    && matches!(
                        e.kind,
                        SurvivalEntityKind::Firepit { .. }
                            | SurvivalEntityKind::ResearchLab
                            | SurvivalEntityKind::Cookpot { .. }
                            | SurvivalEntityKind::TreasureChest { .. }
                            | SurvivalEntityKind::ResurrectionStone { .. }
                    )
            })
            .map(|e| (e.x, e.z, 1.5))
            .collect();
        let day = self.clock.day;
        let hound_events = {
            let v08 = self.v08.as_mut().unwrap();
            let season = v08.season;
            v08.hound_scheduler
                .step(dt, day, season, time_scale, &views, &blocked)
        };
        for ev in hound_events {
            if let crate::bosses::HoundWaveEvent::HoundAttack {
                target_player_id,
                raw_damage,
                ..
            } = ev
            {
                if let Some(p) = self
                    .players
                    .iter_mut()
                    .find(|p| p.player_slot == target_player_id && p.alive)
                {
                    p.sleep_timer_s = 0.0;
                    apply_player_damage(p, raw_damage, false);
                    if p.health <= 0.0 {
                        p.health = 0.0;
                        p.alive = false;
                        p.life_state = crate::bosses::PlayerLifeState::Ghost;
                    }
                }
            }
        }

        // Auto-spawn Deerclops once the first Hound wave is cleared.
        {
            let v08 = self.v08.as_mut().unwrap();
            if v08.hound_scheduler.total_waves_cleared >= 1 && !v08.deerclops_spawned {
                v08.deerclops = Some(crate::bosses::DeerclopsStateGraph::new(20_001, 16.0, 0.0));
                v08.deerclops_spawned = true;
            }
        }

        // 3. Step Deerclops StateGraph.
        let views_dc: Vec<crate::bosses::TargetPlayerView> = self
            .players
            .iter()
            .map(|p| crate::bosses::TargetPlayerView {
                player_id: p.player_slot,
                x: p.x,
                z: p.z,
                alive: p.alive && p.life_state == crate::bosses::PlayerLifeState::Alive,
                armor: p.to_boss_armor(),
            })
            .collect();
        let mut destroyed_structures: Vec<u32> = Vec::new();
        let dc_events = {
            let v08 = self.v08.as_mut().unwrap();
            let structures = &mut v08.structures;
            v08.deerclops
                .as_mut()
                .map(|dc| dc.step(dt, &views_dc, structures))
                .unwrap_or_default()
        };
        for ev in dc_events {
            match ev {
                crate::bosses::DeerclopsEvent::IceSwipeHitPlayer {
                    player_id,
                    raw_damage,
                    frozen,
                    ..
                } => {
                    if let Some(p) = self
                        .players
                        .iter_mut()
                        .find(|p| p.player_slot == player_id && p.alive)
                    {
                        p.sleep_timer_s = 0.0;
                        if raw_damage.is_finite() {
                            apply_player_damage(p, raw_damage, false);
                        }
                        if frozen {
                            p.freeze_timer_s =
                                crate::bosses::tuning::PLAYER_FREEZE_WEAR_OFF_TIME as f32;
                        }
                        if p.health <= 0.0 {
                            p.health = 0.0;
                            p.alive = false;
                            p.life_state = crate::bosses::PlayerLifeState::Ghost;
                        }
                    }
                }
                crate::bosses::DeerclopsEvent::StructureHit {
                    structure_id,
                    destroyed: true,
                    ..
                } => destroyed_structures.push(structure_id),
                _ => {}
            }
        }

        // 4. Step Bearger StateGraph.
        let views_bg: Vec<crate::bosses::TargetPlayerView> = self
            .players
            .iter()
            .map(|p| crate::bosses::TargetPlayerView {
                player_id: p.player_slot,
                x: p.x,
                z: p.z,
                alive: p.alive && p.life_state == crate::bosses::PlayerLifeState::Alive,
                armor: p.to_boss_armor(),
            })
            .collect();
        let bg_events = {
            let v08 = self.v08.as_mut().unwrap();
            let season = v08.season;
            let structures = &mut v08.structures;
            v08.bearger
                .as_mut()
                .map(|bg| bg.step(dt, season, &views_bg, structures))
                .unwrap_or_default()
        };
        let mut fur_drops: Vec<crate::bosses::LootDrop> = Vec::new();
        for ev in bg_events {
            match ev {
                crate::bosses::BeargerEvent::FurShed { drop } => fur_drops.push(drop),
                crate::bosses::BeargerEvent::SwipeHitPlayer {
                    player_id,
                    raw_damage,
                    ..
                }
                | crate::bosses::BeargerEvent::GroundPoundHitPlayer {
                    player_id,
                    raw_damage,
                    ..
                } => {
                    if let Some(p) = self
                        .players
                        .iter_mut()
                        .find(|p| p.player_slot == player_id && p.alive)
                    {
                        p.sleep_timer_s = 0.0;
                        if raw_damage.is_finite() {
                            apply_player_damage(p, raw_damage, false);
                        }
                        if p.health <= 0.0 {
                            p.health = 0.0;
                            p.alive = false;
                            p.life_state = crate::bosses::PlayerLifeState::Ghost;
                        }
                    }
                }
                crate::bosses::BeargerEvent::YawnSleepApplied {
                    player_id,
                    sleep_time_s,
                } => {
                    if let Some(p) = self
                        .players
                        .iter_mut()
                        .find(|p| p.player_slot == player_id && p.alive)
                    {
                        p.sleep_timer_s = p.sleep_timer_s.max(sleep_time_s);
                    }
                }
                crate::bosses::BeargerEvent::StructureHit {
                    structure_id,
                    destroyed: true,
                    ..
                } => destroyed_structures.push(structure_id),
                _ => {}
            }
        }
        for sid in destroyed_structures {
            if let Some(ent) = self.entities.iter_mut().find(|e| e.id == sid) {
                ent.alive = false;
            }
        }
        for drop in fur_drops {
            self.spawn_ground(drop.x, drop.z, ItemKind::from_raid_item(drop.item), drop.count, 0);
        }

        // 5. Step active co-op Telltale Heart (`reviver`) channels.
        let mut raid_players = self.build_raid_players_map();
        let outcomes = self
            .v08
            .as_mut()
            .unwrap()
            .revival_manager
            .step_channels(dt, &mut raid_players);
        // Mark actively channeling revivers so peers see reviving animation state.
        let active_revivers: Vec<u32> = self
            .v08
            .as_ref()
            .unwrap()
            .revival_manager
            .active_channels
            .keys()
            .copied()
            .collect();
        for rev_slot in active_revivers {
            if let Some(p) = self.players.iter_mut().find(|p| p.player_slot == rev_slot) {
                p.anim_state = EntityAnimState::LitSmall;
            }
        }
        for outcome in outcomes {
            if let crate::bosses::ReviveSource::TelltaleHeart { reviver_player_id } = outcome.source {
                if let Some(rev) = self
                    .players
                    .iter_mut()
                    .find(|p| p.player_slot == reviver_player_id)
                {
                    remove_items(rev, &[(ItemKind::Reviver, 1)]);
                    rev.sanity = (rev.sanity + outcome.reviver_sanity_bonus).min(tuning::WILSON_SANITY);
                }
                if let Some(target) = self
                    .players
                    .iter_mut()
                    .find(|p| p.player_slot == outcome.revived_player_id)
                {
                    target.life_state = crate::bosses::PlayerLifeState::Alive;
                    target.alive = true;
                    target.health_penalty = outcome.new_health_penalty;
                    target.health = outcome.restored_health;
                }
                let v08 = self.v08.as_mut().unwrap();
                v08.revival_count = v08.revival_count.saturating_add(1);
                v08.last_revive_method = 1;
            }
        }

        // 6. Track whether any player currently holds DeerclopsEyeball.
        let has_eyeball = self.players.iter().any(|p| has_item(p, ItemKind::DeerclopsEyeball, 1));
        if has_eyeball {
            self.v08.as_mut().unwrap().deerclops_eyeball_looted = true;
        }
    }

    fn nearest_refuelable_fire(&self, x: f32, z: f32) -> Option<usize> {
        self.entities
            .iter()
            .enumerate()
            .filter_map(|(index, entity)| {
                if !entity.alive
                    || distance_sq(x, z, entity.x, entity.z)
                        > tuning::INTERACT_RADIUS * tuning::INTERACT_RADIUS
                {
                    return None;
                }
                match entity.kind {
                    SurvivalEntityKind::Campfire { fuel, max_fuel }
                    | SurvivalEntityKind::Firepit { fuel, max_fuel }
                        if fuel < max_fuel =>
                    {
                        Some((distance_sq(x, z, entity.x, entity.z), entity.id, index))
                    }
                    _ => None,
                }
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
            .map(|(_, _, index)| index)
    }

    fn nearby_roaster(&self, x: f32, z: f32, item: ItemKind) -> Option<(ItemKind, Option<usize>)> {
        let cooked = match item {
            ItemKind::Berries => ItemKind::BerriesCooked,
            ItemKind::Meat => ItemKind::CookedMeat,
            ItemKind::MonsterMeat => ItemKind::CookedMonsterMeat,
            ItemKind::Carrot => ItemKind::CarrotCooked,
            _ => return None,
        };
        self.entities.iter().enumerate().filter_map(|(index, entity)| {
            if !entity.alive || distance_sq(x, z, entity.x, entity.z) > 3.0 * 3.0 { return None; }
            match entity.kind {
                SurvivalEntityKind::Campfire { fuel, .. } | SurvivalEntityKind::Firepit { fuel, .. } if fuel > 0.0 => {
                    Some((distance_sq(x, z, entity.x, entity.z), entity.id, cooked, Some(index)))
                }
                _ => None,
            }
        }).min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
            .map(|(_, _, cooked, index)| (cooked, index))
    }

    fn attack_nearest(&mut self, player_slot: u32) {
        let Some(player) = self.players.iter().find(|player| player.player_slot == player_slot && player.can_act_living()) else { return; };
        let (px, pz) = (player.x, player.z);
        let mut best: Option<(f32, u32)> = self.entities.iter().filter_map(|entity| {
            if !entity.alive || !matches!(entity.kind, SurvivalEntityKind::Spider { .. } | SurvivalEntityKind::Pigman { .. } | SurvivalEntityKind::Hound { .. }) { return None; }
            let dist = distance_sq(px, pz, entity.x, entity.z);
            (dist <= 3.0 * 3.0).then_some((dist, entity.id))
        }).min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        if let Some(v08) = &self.v08 {
            for hound in &v08.hound_scheduler.active_hounds {
                if !hound.alive { continue; }
                let dist = distance_sq(px, pz, hound.x, hound.z);
                if dist <= 3.5 * 3.5 {
                    let candidate = (dist, hound.hound_id);
                    if best.is_none_or(|b| candidate.0 < b.0 || (candidate.0 == b.0 && candidate.1 < b.1)) {
                        best = Some(candidate);
                    }
                }
            }
            if let Some(dc) = &v08.deerclops {
                if dc.state != crate::bosses::DeerclopsState::Dead {
                    let dist = distance_sq(px, pz, dc.x, dc.z);
                    if dist <= 5.5 * 5.5 {
                        let candidate = (dist, dc.entity_id);
                        if best.is_none_or(|b| candidate.0 < b.0 || (candidate.0 == b.0 && candidate.1 < b.1)) {
                            best = Some(candidate);
                        }
                    }
                }
            }
            if let Some(bg) = &v08.bearger {
                if bg.state != crate::bosses::BeargerState::Dead {
                    let dist = distance_sq(px, pz, bg.x, bg.z);
                    if dist <= 5.5 * 5.5 {
                        let candidate = (dist, bg.entity_id);
                        if best.is_none_or(|b| candidate.0 < b.0 || (candidate.0 == b.0 && candidate.1 < b.1)) {
                            best = Some(candidate);
                        }
                    }
                }
            }
        }
        if let Some((_, entity_id)) = best { self.attack_entity(player_slot, entity_id); }
    }

    fn attack_entity(&mut self, player_slot: u32, entity_id: u32) {
        let Some(player_index) = self.players.iter().position(|player| player.player_slot == player_slot && player.can_act_living()) else { return; };
        if self.players[player_index].attack_cooldown_s > 0.0 { return; }
        let player_pos = (self.players[player_index].x, self.players[player_index].z);
        let damage = item_damage(self.players[player_index].hands.item);
        if damage <= 0.0 { return; }

        if self.v08.is_some() {
            if self.try_attack_v08_target(player_index, player_slot, entity_id, player_pos, damage) {
                return;
            }
        }

        let Some(entity_index) = self.entities.iter().position(|entity| entity.id == entity_id && entity.alive
            && matches!(entity.kind, SurvivalEntityKind::Spider { .. } | SurvivalEntityKind::Pigman { .. } | SurvivalEntityKind::Hound { .. })) else { return; };
        if distance_sq(player_pos.0, player_pos.1, self.entities[entity_index].x, self.entities[entity_index].z) > 3.0 * 3.0 { return; }
        let attacker = self.players[player_index].hands.item;
        if self.players[player_index].hands.item != ItemKind::None {
            self.players[player_index].hands.uses = self.players[player_index].hands.uses.saturating_sub(1);
            if self.players[player_index].hands.uses == 0 { self.players[player_index].hands = InventorySlot::default(); }
        }
        self.players[player_index].attack_cooldown_s = crate::data::tuning::WILSON_ATTACK_PERIOD;
        match &mut self.entities[entity_index].kind {
            SurvivalEntityKind::Spider { brain } | SurvivalEntityKind::Pigman { brain } | SurvivalEntityKind::Hound { brain } => {
                brain.on_attacked(damage, player_pos);
                brain.provoked_by_player = true;
            }
            _ => return,
        }
        let dead = match &self.entities[entity_index].kind {
            SurvivalEntityKind::Spider { brain } | SurvivalEntityKind::Pigman { brain } | SurvivalEntityKind::Hound { brain } => brain.health <= 0.0,
            _ => false,
        };
        if dead {
            let (x, z, species) = {
                let entity = &self.entities[entity_index];
                let species = match entity.kind {
                    SurvivalEntityKind::Spider { .. } => crate::ai::MobKind::Spider,
                    SurvivalEntityKind::Pigman { .. } => crate::ai::MobKind::Pigman,
                    _ => crate::ai::MobKind::Hound,
                };
                (entity.x, entity.z, species)
            };
            self.entities[entity_index].alive = false;
            let loot = mob_loot(species);
            for (item, count) in loot { self.spawn_ground(x, z, item, count, 0); }
            self.players[player_index].kills = self.players[player_index].kills.saturating_add(1);
        }
        let _ = attacker;
    }

    fn tick_perishables(&mut self, effective_dt: f32, base_perish_mult: f32) {
        if effective_dt <= 0.0 || base_perish_mult <= 0.0 { return; }
        let is_v07 = self.v07.is_some();
        for player in &mut self.players {
            let dt = if is_v07 {
                effective_dt * base_perish_mult * player.wetness_state.perish_mult()
            } else {
                effective_dt * base_perish_mult
            };
            for slot in player
                .slots
                .iter_mut()
                .chain(player.backpack_slots.iter_mut())
                .chain(std::iter::once(&mut player.hands))
            {
                if slot.item == ItemKind::Torch { continue; }
                let Some(perish_time) = perish_time(slot.item) else { slot.freshness_permille = 0; slot.freshness_remainder = 0.0; continue; };
                if slot.count == 0 || slot.freshness_permille == 0 { continue; }
                let decay = dt * 1000.0 / perish_time + slot.freshness_remainder;
                let whole = decay.floor();
                slot.freshness_remainder = decay - whole;
                slot.freshness_permille = slot.freshness_permille.saturating_sub(whole.min(u16::MAX as f32) as u16);
                if slot.freshness_permille == 0 { slot.item = ItemKind::SpoiledFood; slot.freshness_remainder = 0.0; }
            }
        }
    }

    fn step_mob_ai(&mut self, dt: f32) {
        if dt <= 0.0 { return; }
        let phase = self.current_phase();
        let bound = if self.v07.is_some() { self.half_bound } else { 118.0 };
        let living_players: Vec<(usize, f32, f32)> = self.players.iter().enumerate()
            .filter(|(_, player)| player.alive).map(|(index, player)| (index, player.x, player.z)).collect();
        let pig_target_dist_sq = crate::data::tuning::PIG_TARGET_DIST * crate::data::tuning::PIG_TARGET_DIST;
        enum MobTarget {
            Player(usize),
            HostileMob(usize),
            None,
        }
        for entity_index in 0..self.entities.len() {
            if !self.entities[entity_index].alive { continue; }
            let is_mob = matches!(
                self.entities[entity_index].kind,
                SurvivalEntityKind::Spider { .. } | SurvivalEntityKind::Pigman { .. } | SurvivalEntityKind::Hound { .. }
            );
            if !is_mob { continue; }
            let is_pigman = matches!(self.entities[entity_index].kind, SurvivalEntityKind::Pigman { .. });
            let (mob_x, mob_z) = (self.entities[entity_index].x, self.entities[entity_index].z);

            let hostile_mob_target = if is_pigman {
                self.entities.iter().enumerate().filter_map(|(idx, ent)| {
                    if idx == entity_index || !ent.alive { return None; }
                    if !matches!(ent.kind, SurvivalEntityKind::Spider { .. } | SurvivalEntityKind::Hound { .. }) { return None; }
                    let d2 = distance_sq(mob_x, mob_z, ent.x, ent.z);
                    (d2 <= pig_target_dist_sq).then_some((d2, ent.id, idx, ent.x, ent.z))
                }).min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
                    .map(|(_, _, idx, x, z)| (idx, x, z))
            } else {
                None
            };

            let player_target = living_players.iter().min_by(|a, b| {
                distance_sq(mob_x, mob_z, a.1, a.2).total_cmp(&distance_sq(mob_x, mob_z, b.1, b.2))
                    .then_with(|| self.players[a.0].player_slot.cmp(&self.players[b.0].player_slot))
            }).copied();

            let pig_provoked_by_player = match &self.entities[entity_index].kind {
                SurvivalEntityKind::Pigman { brain } => brain.provoked_by_player,
                _ => false,
            };

            // Stage 2 R2 P2 fix: isolate Pigman aggro on hostile mobs vs players.
            // If no hostile mob is present and no player provoked this Pigman, clear any
            // residual mob-combat aggro so an innocent player is never permanently attacked.
            if is_pigman && hostile_mob_target.is_none() {
                if let SurvivalEntityKind::Pigman { brain } = &mut self.entities[entity_index].kind {
                    if !brain.provoked_by_player {
                        if brain.aggro {
                            brain.aggro = false;
                            if matches!(
                                brain.state,
                                crate::ai::StateGraph::Chase
                                    | crate::ai::StateGraph::AttackWindup
                                    | crate::ai::StateGraph::AttackCooldown
                            ) {
                                brain.state = crate::ai::StateGraph::Idle;
                                brain.timer = 0.0;
                            }
                        }
                    } else if player_target.is_none() {
                        brain.provoked_by_player = false;
                        brain.aggro = false;
                    }
                }
            }

            let (target, target_pos, target_alive, provoked) = if let Some((idx, tx, tz)) = hostile_mob_target {
                (MobTarget::HostileMob(idx), (tx, tz), true, true)
            } else if let Some((idx, tx, tz)) = player_target {
                (MobTarget::Player(idx), (tx, tz), true, is_pigman && pig_provoked_by_player)
            } else {
                (MobTarget::None, (mob_x, mob_z), false, false)
            };

            let rng_sample = self.next_random();
            let actions = match &mut self.entities[entity_index].kind {
                SurvivalEntityKind::Spider { brain } | SurvivalEntityKind::Pigman { brain } | SurvivalEntityKind::Hound { brain } => {
                    brain.set_position(mob_x, mob_z);
                    brain.step_with_rng(dt, target_pos, target_alive, provoked, phase, rng_sample)
                }
                _ => continue,
            };
            for action in actions {
                match action {
                    crate::ai::BrainAction::Move { dx, dz, speed } => {
                        let cand_x = (self.entities[entity_index].x + dx * speed * dt).clamp(-bound, bound);
                        let cand_z = (self.entities[entity_index].z + dz * speed * dt).clamp(-bound, bound);
                        let walkable = self.v07.as_ref().is_none_or(|v07| v07.is_walkable(cand_x, cand_z));
                        if walkable {
                            let entity = &mut self.entities[entity_index];
                            entity.x = cand_x;
                            entity.z = cand_z;
                        }
                    }
                    crate::ai::BrainAction::Attack { damage } => {
                        match target {
                            MobTarget::Player(target_index) => {
                                if is_pigman && !pig_provoked_by_player {
                                    continue;
                                }
                                if self.players[target_index].alive
                                    && distance_sq(self.entities[entity_index].x, self.entities[entity_index].z,
                                        self.players[target_index].x, self.players[target_index].z) <= 3.0 * 3.0
                                {
                                    apply_player_damage(&mut self.players[target_index], damage, false);
                                    if self.players[target_index].health <= 0.0 { self.players[target_index].alive = false; }
                                }
                            }
                            MobTarget::HostileMob(target_idx) => {
                                if self.entities[target_idx].alive
                                    && distance_sq(self.entities[entity_index].x, self.entities[entity_index].z,
                                        self.entities[target_idx].x, self.entities[target_idx].z) <= 3.0 * 3.0
                                {
                                    let attacker_pos = (self.entities[entity_index].x, self.entities[entity_index].z);
                                    let killed = match &mut self.entities[target_idx].kind {
                                        SurvivalEntityKind::Spider { brain }
                                        | SurvivalEntityKind::Hound { brain } => {
                                            brain.on_attacked(damage, attacker_pos)
                                        }
                                        _ => false,
                                    };
                                    if killed {
                                        let (tx, tz, species) = {
                                            let ent = &self.entities[target_idx];
                                            let species = match ent.kind {
                                                SurvivalEntityKind::Spider { .. } => crate::ai::MobKind::Spider,
                                                _ => crate::ai::MobKind::Hound,
                                            };
                                            (ent.x, ent.z, species)
                                        };
                                        self.entities[target_idx].alive = false;
                                        for (item, count) in mob_loot(species) {
                                            self.spawn_ground(tx, tz, item, count, 0);
                                        }
                                        if let SurvivalEntityKind::Pigman { brain } = &mut self.entities[entity_index].kind {
                                            brain.aggro = brain.provoked_by_player;
                                            if !brain.provoked_by_player {
                                                brain.state = crate::ai::StateGraph::Idle;
                                                brain.timer = 0.0;
                                            }
                                        }
                                    }
                                }
                            }
                            MobTarget::None => {}
                        }
                    }
                    crate::ai::BrainAction::Dead => self.entities[entity_index].alive = false,
                    crate::ai::BrainAction::Loot { .. } => {}
                }
            }
        }
    }


    fn spawn_ground(&mut self, x: f32, z: f32, item: ItemKind, count: u16, uses: u16) {
        let id = self.allocate_entity_id();
        self.entities.push(world_ground(id, x, z, item, count, uses));
    }

    pub fn nearest_prompt(&self, player_slot: u32) -> (PromptKind, u32) {
        let Some(player) = self.players.iter().find(|player| player.player_slot == player_slot && player.alive) else { return (PromptKind::None, 0); };
        self.entities.iter().filter_map(|entity| {
            if !entity.alive { return None; }
            let distance = distance_sq(player.x, player.z, entity.x, entity.z);
            if distance > tuning::INTERACT_RADIUS * tuning::INTERACT_RADIUS { return None; }
            let prompt = match &entity.kind {
                SurvivalEntityKind::GroundItem { .. } => PromptKind::PickupItem,
                SurvivalEntityKind::Sapling { regrow_secs } if *regrow_secs <= 0.0 => PromptKind::PickSapling,
                SurvivalEntityKind::Grass { regrow_secs } if *regrow_secs <= 0.0 => PromptKind::PickGrass,
                SurvivalEntityKind::BerryBush { regrow_secs } if *regrow_secs <= 0.0 => PromptKind::PickBerryBush,
                SurvivalEntityKind::Evergreen { .. } => if player.hands.item == ItemKind::Axe && player.hands.uses > 0 { PromptKind::ChopEvergreen } else { PromptKind::NeedAxeForTree },
                SurvivalEntityKind::Rock { .. } => if player.hands.item == ItemKind::Pickaxe && player.hands.uses > 0 { PromptKind::MineRock } else { PromptKind::NeedPickaxeForRock },
                SurvivalEntityKind::Cookpot { cook_result, .. } if *cook_result != ItemKind::None => PromptKind::HarvestCookpot,
                SurvivalEntityKind::Campfire { fuel, max_fuel } if *fuel < *max_fuel => PromptKind::RefuelCampfire,
                SurvivalEntityKind::Firepit { fuel, max_fuel } if *fuel < *max_fuel => PromptKind::RefuelCampfire,
                SurvivalEntityKind::TreasureChest { .. } | SurvivalEntityKind::IceBox { .. } => PromptKind::OpenContainer,
                SurvivalEntityKind::FarmPlot { .. } => PromptKind::InteractFarmPlot,
                SurvivalEntityKind::ResurrectionStone { .. } => PromptKind::HauntResurrectionStone,
                _ => return None,
            };
            Some((distance, entity.id, prompt))
        }).min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
            .map(|(_, id, prompt)| (prompt, id)).unwrap_or((PromptKind::None, 0))
    }

    pub fn craftable_mask(&self, player_slot: u32) -> u16 {
        let Some(player) = self.players.iter().find(|player| player.player_slot == player_slot) else { return 0; };
        let near_lab = self.entities.iter().any(|entity| entity.alive
            && matches!(entity.kind, SurvivalEntityKind::ResearchLab)
            && distance_sq(player.x, player.z, entity.x, entity.z) <= 4.5 * 4.5);
        let mut mask = 0u16;
        for code in 1..=16 {
            let recipe = craft_recipe_from_code(code).expect("all recipe codes 1..=16 are assigned");
            let bit = 1u16 << (code - 1);
            let tier_ok = recipe.tech_tier() == crate::data::TechTier::None
                || near_lab
                || player.prototyped_mask & bit != 0
                || player.prototyped_mask_v07 & (1u32 << (code - 1)) != 0;
            if tier_ok && has_all_items(player, recipe_ingredients(recipe)) { mask |= bit; }
        }
        mask
    }

    pub fn tech_tier(&self, player_slot: u32) -> crate::data::TechTier {
        let Some(player) = self.players.iter().find(|player| player.player_slot == player_slot) else { return crate::data::TechTier::None; };
        let near_lab = self.entities.iter().any(|entity| entity.alive
            && matches!(entity.kind, SurvivalEntityKind::ResearchLab)
            && distance_sq(player.x, player.z, entity.x, entity.z) <= 4.5 * 4.5);
        if near_lab { crate::data::TechTier::ScienceOne } else { crate::data::TechTier::None }
    }

    pub fn cookpot_hud_state(&self, player_slot: u32) -> ([u8; 4], u8, u8) {
        let Some(player) = self.players.iter().find(|player| player.player_slot == player_slot) else { return ([0; 4], 0, 0); };
        let Some(index) = self.nearest_cookpot(player.x, player.z) else { return ([0; 4], 0, 0); };
        match &self.entities[index].kind {
            SurvivalEntityKind::Cookpot { slots, cook_timer, cook_duration_s, cook_result } => {
                let slots = slots.map(|item| item as u8);
                let progress = if *cook_duration_s > 0.0 {
                    (((*cook_duration_s - *cook_timer) / *cook_duration_s).clamp(0.0, 1.0) * 255.0).round() as u8
                } else if *cook_result != ItemKind::None { 255 } else { 0 };
                (slots, progress, *cook_result as u8)
            }
            _ => ([0; 4], 0, 0),
        }
    }

    pub fn iter_net_entities(&self) -> Vec<SurvivalNetEntity> {
        let mut result = Vec::with_capacity(self.players.len() + self.entities.len() + 16);
        let is_v08 = self.scenario == SurvivalScenario::V08RaidCoop;
        for player in &self.players {
            let is_ghost = is_v08 && player.life_state == crate::bosses::PlayerLifeState::Ghost;
            if !player.alive && !is_ghost { continue; }
            let prefab_id = if is_ghost { 77 } else { 1 };
            let hp_pct = if is_ghost {
                0
            } else {
                percentage(player.health, player.effective_max_health())
            };
            result.push(SurvivalNetEntity {
                entity_id: player.entity_id,
                x: player.x,
                z: player.z,
                prefab_id,
                sg_and_facing: pack_sg_facing(player.anim_state, player.facing),
                hp_pct,
                light_intensity_u8: 0,
            });
        }
        for entity in &self.entities {
            if !entity.alive { continue; }
            let (prefab_id, anim, hp_pct, light) = match &entity.kind {
                SurvivalEntityKind::Evergreen { chops_left, max_chops } => (2, if *chops_left == 0 { EntityAnimState::Depleted } else { EntityAnimState::Idle }, percentage(f32::from(*chops_left), f32::from(*max_chops)), 0),
                SurvivalEntityKind::Sapling { regrow_secs } => (3, if *regrow_secs > 0.0 { EntityAnimState::Depleted } else { EntityAnimState::Idle }, 100, 0),
                SurvivalEntityKind::Grass { regrow_secs } => (4, if *regrow_secs > 0.0 { EntityAnimState::Depleted } else { EntityAnimState::Idle }, 100, 0),
                SurvivalEntityKind::BerryBush { regrow_secs } => (6, if *regrow_secs > 0.0 { EntityAnimState::Depleted } else { EntityAnimState::Idle }, 100, 0),
                SurvivalEntityKind::GroundItem { item, .. } => (item.prefab_id(), EntityAnimState::Idle, 100, 0),
                SurvivalEntityKind::Campfire { fuel, max_fuel } => {
                    let anim = if *fuel <= 0.0 { EntityAnimState::Extinguished } else if *fuel < 30.0 { EntityAnimState::LitSmall } else if *fuel < 60.0 { EntityAnimState::LitMed } else { EntityAnimState::LitLarge };
                    (7, anim, percentage(*fuel, *max_fuel), if *fuel > 0.0 { 255 } else { 0 })
                }
                SurvivalEntityKind::Rock { rocks_left, .. } => (39, EntityAnimState::Idle, percentage(f32::from(*rocks_left), crate::data::tuning::ROCKS_MINE), 0),
                SurvivalEntityKind::ResearchLab => (40, EntityAnimState::Idle, 100, 0),
                SurvivalEntityKind::Firepit { fuel, max_fuel } => {
                    let anim = if *fuel <= 0.0 { EntityAnimState::Extinguished } else if *fuel < 30.0 { EntityAnimState::LitSmall } else if *fuel < 60.0 { EntityAnimState::LitMed } else { EntityAnimState::LitLarge };
                    (41, anim, percentage(*fuel, *max_fuel), if *fuel > 0.0 { 255 } else { 0 })
                }
                SurvivalEntityKind::Cookpot { cook_timer, cook_duration_s, .. } => {
                    let cooking = *cook_timer > 0.0;
                    (42, if cooking { EntityAnimState::LitMed } else { EntityAnimState::Idle },
                        if cooking && *cook_duration_s > 0.0 { percentage(*cook_duration_s - *cook_timer, *cook_duration_s) } else { 100 }, 0)
                }
                SurvivalEntityKind::SpiderDen => (43, EntityAnimState::Idle, 100, 0),
                SurvivalEntityKind::PigHouse => (44, EntityAnimState::Idle, 100, 0),
                SurvivalEntityKind::Spider { brain } => (45, mob_anim(brain.state), percentage(brain.health, crate::data::tuning::SPIDER_HEALTH), 0),
                SurvivalEntityKind::Pigman { brain } => (46, mob_anim(brain.state), percentage(brain.health, crate::data::tuning::PIG_HEALTH), 0),
                SurvivalEntityKind::Hound { brain } => (47, mob_anim(brain.state), percentage(brain.health, crate::data::tuning::HOUND_HEALTH), 0),
                SurvivalEntityKind::TreasureChest { container_id } => {
                    let items = if let Some(v08) = &self.v08 {
                        if v08.shared_chest.container_id == *container_id {
                            v08.shared_chest.slots.iter().filter(|s| s.item.is_some() && s.count > 0).count()
                        } else {
                            0
                        }
                    } else {
                        self.v07.as_ref().and_then(|v07| {
                            v07.climate.containers.iter().find(|c| c.id == *container_id)
                        }).map_or(0, |c| c.occupied_slots())
                    };
                    (63, EntityAnimState::Idle, percentage(items as f32, 9.0), 0)
                }
                SurvivalEntityKind::IceBox { container_id } => {
                    let items = self.v07.as_ref().and_then(|v07| {
                        v07.climate.containers.iter().find(|c| c.id == *container_id)
                    }).map_or(0, |c| c.occupied_slots());
                    (64, EntityAnimState::Idle, percentage(items as f32, 9.0), 0)
                }
                SurvivalEntityKind::FarmPlot { plot_id } => {
                    let (anim, pct) = self.v07.as_ref().and_then(|v07| {
                        v07.climate.farm_plots.iter().find(|p| p.id == *plot_id)
                    }).map_or((EntityAnimState::Idle, 0), |plot| {
                        let anim = match plot.stage {
                            crate::climate::FarmStage::Empty => EntityAnimState::Idle,
                            crate::climate::FarmStage::Planted => EntityAnimState::LitSmall,
                            crate::climate::FarmStage::Growing => EntityAnimState::LitMed,
                            crate::climate::FarmStage::Ready => EntityAnimState::LitLarge,
                            crate::climate::FarmStage::Withered => EntityAnimState::Depleted,
                        };
                        (anim, (plot.growth_pct.clamp(0.0, 1.0) * 100.0).round() as u8)
                    });
                    (65, anim, pct, 0)
                }
                SurvivalEntityKind::ResurrectionStone { .. } => (76, EntityAnimState::Idle, 100, 0),
            };
            result.push(SurvivalNetEntity { entity_id: entity.id, x: entity.x, z: entity.z, prefab_id, sg_and_facing: pack_sg_facing(anim, 0), hp_pct, light_intensity_u8: light });
        }
        if let Some(v08) = &self.v08 {
            for hound in &v08.hound_scheduler.active_hounds {
                if !hound.alive { continue; }
                let prefab_id = match hound.kind {
                    crate::bosses::HoundKind::Hound => 47,
                    crate::bosses::HoundKind::FireHound => 72,
                    crate::bosses::HoundKind::IceHound => 73,
                };
                let anim = if hound.attack_cooldown_s > hound.kind.attack_period() * 0.7 {
                    EntityAnimState::Chop
                } else {
                    EntityAnimState::Run
                };
                result.push(SurvivalNetEntity {
                    entity_id: hound.hound_id,
                    x: hound.x,
                    z: hound.z,
                    prefab_id,
                    sg_and_facing: pack_sg_facing(anim, 0),
                    hp_pct: percentage(hound.hp, hound.max_hp),
                    light_intensity_u8: if hound.kind == crate::bosses::HoundKind::FireHound { 128 } else { 0 },
                });
            }
            if let Some(dc) = &v08.deerclops {
                if dc.state != crate::bosses::DeerclopsState::Dead {
                    let anim = match dc.state {
                        crate::bosses::DeerclopsState::IceSwipeWindup
                        | crate::bosses::DeerclopsState::IceSwipeHit
                        | crate::bosses::DeerclopsState::StructureSmash => EntityAnimState::Chop,
                        crate::bosses::DeerclopsState::AggroChase
                        | crate::bosses::DeerclopsState::Patrol => EntityAnimState::Run,
                        crate::bosses::DeerclopsState::Stagger => EntityAnimState::Depleted,
                        crate::bosses::DeerclopsState::Dead => EntityAnimState::Idle,
                    };
                    let facing = rad_to_facing4(dc.facing_rad);
                    result.push(SurvivalNetEntity {
                        entity_id: dc.entity_id,
                        x: dc.x,
                        z: dc.z,
                        prefab_id: 74,
                        sg_and_facing: pack_sg_facing(anim, facing),
                        hp_pct: percentage(dc.hp, dc.max_hp),
                        light_intensity_u8: 0,
                    });
                }
            }
            if let Some(bg) = &v08.bearger {
                if bg.state != crate::bosses::BeargerState::Dead {
                    let anim = match bg.state {
                        crate::bosses::BeargerState::SwipeAttack
                        | crate::bosses::BeargerState::GroundPoundWindup
                        | crate::bosses::BeargerState::GroundPoundHit
                        | crate::bosses::BeargerState::Yawn => EntityAnimState::Chop,
                        crate::bosses::BeargerState::Forage
                        | crate::bosses::BeargerState::Disgruntled => EntityAnimState::Run,
                        crate::bosses::BeargerState::Hibernate => EntityAnimState::Depleted,
                        crate::bosses::BeargerState::Dead => EntityAnimState::Idle,
                    };
                    result.push(SurvivalNetEntity {
                        entity_id: bg.entity_id,
                        x: bg.x,
                        z: bg.z,
                        prefab_id: 75,
                        sg_and_facing: pack_sg_facing(anim, 0),
                        hp_pct: percentage(bg.hp, bg.max_hp),
                        light_intensity_u8: 0,
                    });
                }
            }
        }
        result.sort_by_key(|entity| entity.entity_id);
        result
    }

    /// Post-deserialize structural and numerical invariant validation.
    pub fn validate_invariants(&self) -> Result<(), String> {
        let expects_v07 = self.scenario == SurvivalScenario::V07World;
        if expects_v07 != self.v07.is_some() {
            return Err(format!(
                "scenario {:?} incompatible with v07.is_some() == {}",
                self.scenario,
                self.v07.is_some()
            ));
        }
        let expects_v08 = self.scenario == SurvivalScenario::V08RaidCoop;
        if expects_v08 != self.v08.is_some() {
            return Err(format!(
                "scenario {:?} incompatible with v08.is_some() == {}",
                self.scenario,
                self.v08.is_some()
            ));
        }
        if let Some(v07) = &self.v07 {
            v07.validate_invariants()?;
        }
        if let Some(v08) = &self.v08 {
            v08.validate_invariants()?;
        }
        for player in &self.players {
            if !player.temperature_c.is_finite()
                || !player.wetness.is_finite()
                || !player.temp_state.current_c.is_finite()
                || !player.temp_state.target_c.is_finite()
                || !player.wetness_state.moisture.is_finite()
                || !player.health_penalty.is_finite()
                || !(0.0..=0.7501).contains(&player.health_penalty)
                || !player.freeze_timer_s.is_finite()
                || player.freeze_timer_s < 0.0
                || !player.sleep_timer_s.is_finite()
                || player.sleep_timer_s < 0.0
                || !player.boss_damage_dealt.is_finite()
                || player.boss_damage_dealt < 0.0
            {
                return Err(format!(
                    "player_slot {} has invalid numeric state",
                    player.player_slot
                ));
            }
        }
        Ok(())
    }

    /// Computes the Schema v6 authoritative world digest including ALL v0.5–v0.8 state
    /// (multi-player records, `life_state`, `health_penalty`, freeze/sleep, boss damage,
    /// hound wave scheduler, Deerclops/Bearger StateGraphs, revival manager & counts,
    /// versioned shared chest slots/version/conflicts, and item conservation state).
    pub fn survival_digest(&self) -> [u8; 16] {
        use crate::DigestHasher;
        let mut hasher = DigestHasher::new();
        hasher.write_u64(self.seed);
        hasher.write_u64(self.tick);
        hasher.write_u32(self.clock.day);
        hasher.write_f32(self.clock.time_in_day);
        hasher.write_f32(self.half_bound);
        hasher.write_u8(self.scenario as u8);
        hasher.write_u32(self.players.len() as u32);
        for player in &self.players {
            hasher.write_u32(player.entity_id);
            hasher.write_u32(player.player_slot);
            hasher.write_f32(player.x); hasher.write_f32(player.z);
            hasher.write_f32(player.move_x); hasher.write_f32(player.move_z);
            hasher.write_u8(player.facing); hasher.write_u8(player.anim_state as u8); hasher.write_u8(player.chop_anim_ticks);
            hasher.write_f32(player.health); hasher.write_f32(player.hunger); hasher.write_f32(player.sanity);
            hasher.write_f32(player.dark_timer); hasher.write_u8(u8::from(player.charlie_warning)); hasher.write_u8(u8::from(player.in_light)); hasher.write_u8(u8::from(player.alive));
            hasher.write_u32(player.items_picked); hasher.write_u32(player.trees_chopped); hasher.write_u32(player.axes_crafted); hasher.write_u32(player.campfires_crafted); hasher.write_u16(player.charlie_hits);
            hasher.write_u8(player.body_item as u8); hasher.write_u16(player.body_uses); hasher.write_f32(player.attack_cooldown_s);
            hasher.write_u16(player.kills); hasher.write_u16(player.prototyped_mask);
            hasher.write_f32(player.temperature_c);
            hasher.write_f32(player.wetness);
            player.temp_state.digest_into(&mut hasher);
            player.wetness_state.digest_into(&mut hasher);
            match &player.heat_rock {
                Some(rock) => {
                    hasher.write_u8(1);
                    rock.digest_into(&mut hasher);
                }
                None => hasher.write_u8(0),
            }
            hasher.write_u8(player.head_item as u8);
            hasher.write_u16(player.head_uses);
            hasher.write_u16(player.biomes_visited_mask);
            hasher.write_u16(player.current_tile_id);
            hasher.write_u32(player.prototyped_mask_v07);
            hasher.write_u8(player.life_state as u8);
            hasher.write_f32(player.health_penalty);
            hasher.write_f32(player.freeze_timer_s);
            hasher.write_f32(player.sleep_timer_s);
            hasher.write_u32(player.used_resurrection_stones.len() as u32);
            for &stone_id in &player.used_resurrection_stones {
                hasher.write_u32(stone_id);
            }
            hasher.write_u64(if player.boss_damage_dealt == 0.0 { 0 } else { player.boss_damage_dealt.to_bits() });
            write_inventory(&mut hasher, player.hands);
            for slot in player.slots { write_inventory(&mut hasher, slot); }
            hasher.write_u32(player.backpack_slots.len() as u32);
            for slot in &player.backpack_slots { write_inventory(&mut hasher, *slot); }
        }
        hasher.write_u32(self.entities.len() as u32);
        for entity in &self.entities {
            hasher.write_u32(entity.id); hasher.write_f32(entity.x); hasher.write_f32(entity.z); hasher.write_u8(u8::from(entity.alive));
            match &entity.kind {
                SurvivalEntityKind::Evergreen { chops_left, max_chops } => { hasher.write_u8(0); hasher.write_u8(*chops_left); hasher.write_u8(*max_chops); }
                SurvivalEntityKind::Sapling { regrow_secs } => { hasher.write_u8(1); hasher.write_f32(*regrow_secs); }
                SurvivalEntityKind::Grass { regrow_secs } => { hasher.write_u8(2); hasher.write_f32(*regrow_secs); }
                SurvivalEntityKind::BerryBush { regrow_secs } => { hasher.write_u8(3); hasher.write_f32(*regrow_secs); }
                SurvivalEntityKind::GroundItem { item, count, uses } => { hasher.write_u8(4); hasher.write_u8(*item as u8); hasher.write_u16(*count); hasher.write_u16(*uses); }
                SurvivalEntityKind::Campfire { fuel, max_fuel } => { hasher.write_u8(5); hasher.write_f32(*fuel); hasher.write_f32(*max_fuel); }
                SurvivalEntityKind::Rock { rocks_left, flint_left, gold_left } => { hasher.write_u8(6); hasher.write_u8(*rocks_left); hasher.write_u8(*flint_left); hasher.write_u8(*gold_left); }
                SurvivalEntityKind::ResearchLab => { hasher.write_u8(7); }
                SurvivalEntityKind::Firepit { fuel, max_fuel } => { hasher.write_u8(8); hasher.write_f32(*fuel); hasher.write_f32(*max_fuel); }
                SurvivalEntityKind::Cookpot { slots, cook_timer, cook_duration_s, cook_result } => {
                    hasher.write_u8(9); for item in slots { hasher.write_u8(*item as u8); }
                    hasher.write_f32(*cook_timer); hasher.write_f32(*cook_duration_s); hasher.write_u8(*cook_result as u8);
                }
                SurvivalEntityKind::SpiderDen => { hasher.write_u8(10); }
                SurvivalEntityKind::PigHouse => { hasher.write_u8(11); }
                SurvivalEntityKind::Spider { brain } => { hasher.write_u8(12); write_brain_v5(&mut hasher, brain); }
                SurvivalEntityKind::Pigman { brain } => { hasher.write_u8(13); write_brain_v5(&mut hasher, brain); }
                SurvivalEntityKind::Hound { brain } => { hasher.write_u8(14); write_brain_v5(&mut hasher, brain); }
                SurvivalEntityKind::TreasureChest { container_id } => { hasher.write_u8(15); hasher.write_u32(*container_id); }
                SurvivalEntityKind::IceBox { container_id } => { hasher.write_u8(16); hasher.write_u32(*container_id); }
                SurvivalEntityKind::FarmPlot { plot_id } => { hasher.write_u8(17); hasher.write_u32(*plot_id); }
                SurvivalEntityKind::ResurrectionStone { stone_id } => { hasher.write_u8(18); hasher.write_u32(*stone_id); }
            }
        }
        match &self.v07 {
            Some(v07) => {
                hasher.write_u8(1);
                v07.digest_into(&mut hasher);
            }
            None => hasher.write_u8(0),
        }
        match &self.v08 {
            Some(v08) => {
                hasher.write_u8(1);
                v08.digest_into(&mut hasher);
            }
            None => hasher.write_u8(0),
        }
        hasher.write_u32(self.next_entity_id);
        hasher.write_u64(self.rng_state);
        let digest = hasher.finish();
        let mut bytes = [0u8; 16];
        bytes[..8].copy_from_slice(&digest.lo.to_le_bytes());
        bytes[8..].copy_from_slice(&digest.hi.to_le_bytes());
        bytes
    }

    /// Computes the exact v0.7 Schema v5 digest for legacy ODSV v5 save verification.
    pub fn survival_digest_v5(&self) -> [u8; 16] {
        use crate::DigestHasher;
        let mut hasher = DigestHasher::new();
        hasher.write_u64(self.seed);
        hasher.write_u64(self.tick);
        hasher.write_u32(self.clock.day);
        hasher.write_f32(self.clock.time_in_day);
        hasher.write_f32(self.half_bound);
        hasher.write_u8(self.scenario as u8);
        hasher.write_u32(self.players.len() as u32);
        for player in &self.players {
            hasher.write_u32(player.entity_id);
            hasher.write_u32(player.player_slot);
            hasher.write_f32(player.x); hasher.write_f32(player.z);
            hasher.write_f32(player.move_x); hasher.write_f32(player.move_z);
            hasher.write_u8(player.facing); hasher.write_u8(player.anim_state as u8); hasher.write_u8(player.chop_anim_ticks);
            hasher.write_f32(player.health); hasher.write_f32(player.hunger); hasher.write_f32(player.sanity);
            hasher.write_f32(player.dark_timer); hasher.write_u8(u8::from(player.charlie_warning)); hasher.write_u8(u8::from(player.in_light)); hasher.write_u8(u8::from(player.alive));
            hasher.write_u32(player.items_picked); hasher.write_u32(player.trees_chopped); hasher.write_u32(player.axes_crafted); hasher.write_u32(player.campfires_crafted); hasher.write_u16(player.charlie_hits);
            hasher.write_u8(player.body_item as u8); hasher.write_u16(player.body_uses); hasher.write_f32(player.attack_cooldown_s);
            hasher.write_u16(player.kills); hasher.write_u16(player.prototyped_mask);
            hasher.write_f32(player.temperature_c);
            hasher.write_f32(player.wetness);
            player.temp_state.digest_into(&mut hasher);
            player.wetness_state.digest_into(&mut hasher);
            match &player.heat_rock {
                Some(rock) => {
                    hasher.write_u8(1);
                    rock.digest_into(&mut hasher);
                }
                None => hasher.write_u8(0),
            }
            hasher.write_u8(player.head_item as u8);
            hasher.write_u16(player.head_uses);
            hasher.write_u16(player.biomes_visited_mask);
            hasher.write_u16(player.current_tile_id);
            hasher.write_u32(player.prototyped_mask_v07);
            write_inventory(&mut hasher, player.hands);
            for slot in player.slots { write_inventory(&mut hasher, slot); }
            hasher.write_u32(player.backpack_slots.len() as u32);
            for slot in &player.backpack_slots { write_inventory(&mut hasher, *slot); }
        }
        hasher.write_u32(self.entities.len() as u32);
        for entity in &self.entities {
            hasher.write_u32(entity.id); hasher.write_f32(entity.x); hasher.write_f32(entity.z); hasher.write_u8(u8::from(entity.alive));
            match &entity.kind {
                SurvivalEntityKind::Evergreen { chops_left, max_chops } => { hasher.write_u8(0); hasher.write_u8(*chops_left); hasher.write_u8(*max_chops); }
                SurvivalEntityKind::Sapling { regrow_secs } => { hasher.write_u8(1); hasher.write_f32(*regrow_secs); }
                SurvivalEntityKind::Grass { regrow_secs } => { hasher.write_u8(2); hasher.write_f32(*regrow_secs); }
                SurvivalEntityKind::BerryBush { regrow_secs } => { hasher.write_u8(3); hasher.write_f32(*regrow_secs); }
                SurvivalEntityKind::GroundItem { item, count, uses } => { hasher.write_u8(4); hasher.write_u8(*item as u8); hasher.write_u16(*count); hasher.write_u16(*uses); }
                SurvivalEntityKind::Campfire { fuel, max_fuel } => { hasher.write_u8(5); hasher.write_f32(*fuel); hasher.write_f32(*max_fuel); }
                SurvivalEntityKind::Rock { rocks_left, flint_left, gold_left } => { hasher.write_u8(6); hasher.write_u8(*rocks_left); hasher.write_u8(*flint_left); hasher.write_u8(*gold_left); }
                SurvivalEntityKind::ResearchLab => { hasher.write_u8(7); }
                SurvivalEntityKind::Firepit { fuel, max_fuel } => { hasher.write_u8(8); hasher.write_f32(*fuel); hasher.write_f32(*max_fuel); }
                SurvivalEntityKind::Cookpot { slots, cook_timer, cook_duration_s, cook_result } => {
                    hasher.write_u8(9); for item in slots { hasher.write_u8(*item as u8); }
                    hasher.write_f32(*cook_timer); hasher.write_f32(*cook_duration_s); hasher.write_u8(*cook_result as u8);
                }
                SurvivalEntityKind::SpiderDen => { hasher.write_u8(10); }
                SurvivalEntityKind::PigHouse => { hasher.write_u8(11); }
                SurvivalEntityKind::Spider { brain } => { hasher.write_u8(12); write_brain_v5(&mut hasher, brain); }
                SurvivalEntityKind::Pigman { brain } => { hasher.write_u8(13); write_brain_v5(&mut hasher, brain); }
                SurvivalEntityKind::Hound { brain } => { hasher.write_u8(14); write_brain_v5(&mut hasher, brain); }
                SurvivalEntityKind::TreasureChest { container_id } => { hasher.write_u8(15); hasher.write_u32(*container_id); }
                SurvivalEntityKind::IceBox { container_id } => { hasher.write_u8(16); hasher.write_u32(*container_id); }
                SurvivalEntityKind::FarmPlot { plot_id } => { hasher.write_u8(17); hasher.write_u32(*plot_id); }
                SurvivalEntityKind::ResurrectionStone { .. } => {}
            }
        }
        match &self.v07 {
            Some(v07) => {
                hasher.write_u8(1);
                v07.digest_into(&mut hasher);
            }
            None => hasher.write_u8(0),
        }
        hasher.write_u32(self.next_entity_id);
        hasher.write_u64(self.rng_state);
        let digest = hasher.finish();
        let mut bytes = [0u8; 16];
        bytes[..8].copy_from_slice(&digest.lo.to_le_bytes());
        bytes[8..].copy_from_slice(&digest.hi.to_le_bytes());
        bytes
    }

    /// Computes the exact v0.6 Schema v4 digest for legacy ODSV v4 save verification.
    pub fn survival_digest_v4(&self) -> [u8; 16] {
        use crate::DigestHasher;
        let mut hasher = DigestHasher::new();
        hasher.write_u64(self.seed);
        hasher.write_u64(self.tick);
        hasher.write_u32(self.clock.day);
        hasher.write_f32(self.clock.time_in_day);
        hasher.write_f32(self.half_bound);
        hasher.write_u32(self.players.len() as u32);
        for player in &self.players {
            hasher.write_u32(player.entity_id);
            hasher.write_u32(player.player_slot);
            hasher.write_f32(player.x); hasher.write_f32(player.z);
            hasher.write_f32(player.move_x); hasher.write_f32(player.move_z);
            hasher.write_u8(player.facing); hasher.write_u8(player.anim_state as u8); hasher.write_u8(player.chop_anim_ticks);
            hasher.write_f32(player.health); hasher.write_f32(player.hunger); hasher.write_f32(player.sanity);
            hasher.write_f32(player.dark_timer); hasher.write_u8(u8::from(player.charlie_warning)); hasher.write_u8(u8::from(player.in_light)); hasher.write_u8(u8::from(player.alive));
            hasher.write_u32(player.items_picked); hasher.write_u32(player.trees_chopped); hasher.write_u32(player.axes_crafted); hasher.write_u32(player.campfires_crafted); hasher.write_u16(player.charlie_hits);
            hasher.write_u8(player.body_item as u8); hasher.write_u16(player.body_uses); hasher.write_f32(player.attack_cooldown_s);
            hasher.write_u16(player.kills); hasher.write_u16(player.prototyped_mask);
            write_inventory(&mut hasher, player.hands);
            for slot in player.slots { write_inventory(&mut hasher, slot); }
        }
        hasher.write_u32(self.entities.len() as u32);
        for entity in &self.entities {
            hasher.write_u32(entity.id); hasher.write_f32(entity.x); hasher.write_f32(entity.z); hasher.write_u8(u8::from(entity.alive));
            match &entity.kind {
                SurvivalEntityKind::Evergreen { chops_left, max_chops } => { hasher.write_u8(0); hasher.write_u8(*chops_left); hasher.write_u8(*max_chops); }
                SurvivalEntityKind::Sapling { regrow_secs } => { hasher.write_u8(1); hasher.write_f32(*regrow_secs); }
                SurvivalEntityKind::Grass { regrow_secs } => { hasher.write_u8(2); hasher.write_f32(*regrow_secs); }
                SurvivalEntityKind::BerryBush { regrow_secs } => { hasher.write_u8(3); hasher.write_f32(*regrow_secs); }
                SurvivalEntityKind::GroundItem { item, count, uses } => { hasher.write_u8(4); hasher.write_u8(*item as u8); hasher.write_u16(*count); hasher.write_u16(*uses); }
                SurvivalEntityKind::Campfire { fuel, max_fuel } => { hasher.write_u8(5); hasher.write_f32(*fuel); hasher.write_f32(*max_fuel); }
                SurvivalEntityKind::Rock { rocks_left, flint_left, gold_left } => { hasher.write_u8(6); hasher.write_u8(*rocks_left); hasher.write_u8(*flint_left); hasher.write_u8(*gold_left); }
                SurvivalEntityKind::ResearchLab => { hasher.write_u8(7); }
                SurvivalEntityKind::Firepit { fuel, max_fuel } => { hasher.write_u8(8); hasher.write_f32(*fuel); hasher.write_f32(*max_fuel); }
                SurvivalEntityKind::Cookpot { slots, cook_timer, cook_duration_s, cook_result } => {
                    hasher.write_u8(9); for item in slots { hasher.write_u8(*item as u8); }
                    hasher.write_f32(*cook_timer); hasher.write_f32(*cook_duration_s); hasher.write_u8(*cook_result as u8);
                }
                SurvivalEntityKind::SpiderDen => { hasher.write_u8(10); }
                SurvivalEntityKind::PigHouse => { hasher.write_u8(11); }
                SurvivalEntityKind::Spider { brain } => { hasher.write_u8(12); write_brain(&mut hasher, brain); }
                SurvivalEntityKind::Pigman { brain } => { hasher.write_u8(13); write_brain(&mut hasher, brain); }
                SurvivalEntityKind::Hound { brain } => { hasher.write_u8(14); write_brain(&mut hasher, brain); }
                _ => {}
            }
        }
        hasher.write_u32(self.next_entity_id);
        hasher.write_u64(self.rng_state);
        let digest = hasher.finish();
        let mut bytes = [0u8; 16];
        bytes[..8].copy_from_slice(&digest.lo.to_le_bytes());
        bytes[8..].copy_from_slice(&digest.hi.to_le_bytes());
        bytes
    }

    /// Computes the exact pre-v0.6 v3 digest for legacy ODSV save verification.
    pub fn survival_digest_v3(&self) -> [u8; 16] {
        use crate::DigestHasher;
        let mut hasher = DigestHasher::new();
        hasher.write_u64(self.seed);
        hasher.write_u64(self.tick);
        hasher.write_u32(self.clock.day);
        hasher.write_f32(self.clock.time_in_day);
        hasher.write_f32(self.half_bound);
        hasher.write_u32(self.players.len() as u32);
        for player in &self.players {
            hasher.write_u32(player.entity_id);
            hasher.write_u32(player.player_slot);
            hasher.write_f32(player.x); hasher.write_f32(player.z);
            hasher.write_f32(player.move_x); hasher.write_f32(player.move_z);
            hasher.write_u8(player.facing); hasher.write_u8(player.anim_state as u8); hasher.write_u8(player.chop_anim_ticks);
            hasher.write_f32(player.health); hasher.write_f32(player.hunger); hasher.write_f32(player.sanity);
            hasher.write_f32(player.dark_timer); hasher.write_u8(u8::from(player.charlie_warning)); hasher.write_u8(u8::from(player.in_light)); hasher.write_u8(u8::from(player.alive));
            hasher.write_u32(player.items_picked); hasher.write_u32(player.trees_chopped); hasher.write_u32(player.axes_crafted); hasher.write_u32(player.campfires_crafted); hasher.write_u32(u32::from(player.charlie_hits));
            write_inventory_v3(&mut hasher, player.hands);
            for slot in player.slots { write_inventory_v3(&mut hasher, slot); }
        }
        hasher.write_u32(self.entities.len() as u32);
        for entity in &self.entities {
            hasher.write_u32(entity.id); hasher.write_f32(entity.x); hasher.write_f32(entity.z); hasher.write_u8(u8::from(entity.alive));
            match &entity.kind {
                SurvivalEntityKind::Evergreen { chops_left, max_chops } => { hasher.write_u8(0); hasher.write_u8(*chops_left); hasher.write_u8(*max_chops); }
                SurvivalEntityKind::Sapling { regrow_secs } => { hasher.write_u8(1); hasher.write_f32(*regrow_secs); }
                SurvivalEntityKind::Grass { regrow_secs } => { hasher.write_u8(2); hasher.write_f32(*regrow_secs); }
                SurvivalEntityKind::BerryBush { regrow_secs } => { hasher.write_u8(3); hasher.write_f32(*regrow_secs); }
                SurvivalEntityKind::GroundItem { item, count, uses } => { hasher.write_u8(4); hasher.write_u8(*item as u8); hasher.write_u16(*count); hasher.write_u16(*uses); }
                SurvivalEntityKind::Campfire { fuel, max_fuel } => { hasher.write_u8(5); hasher.write_f32(*fuel); hasher.write_f32(*max_fuel); }
                _ => {}
            }
        }
        hasher.write_u32(self.next_entity_id);
        hasher.write_u64(self.rng_state);
        let digest = hasher.finish();
        let mut bytes = [0u8; 16];
        bytes[..8].copy_from_slice(&digest.lo.to_le_bytes());
        bytes[8..].copy_from_slice(&digest.hi.to_le_bytes());
        bytes
    }

    pub fn survival_digest_hex(&self) -> String {
        self.survival_digest().iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

fn command_player_slot(command: &SurvivalCommand) -> u32 {
    match command {
        SurvivalCommand::MoveIntent { player_slot, .. }
        | SurvivalCommand::SmartAction { player_slot }
        | SurvivalCommand::CraftRecipe { player_slot, .. }
        | SurvivalCommand::UseSlot { player_slot, .. }
        | SurvivalCommand::AttackNearest { player_slot }
        | SurvivalCommand::AttackEntity { player_slot, .. }
        | SurvivalCommand::CookpotInsert { player_slot, .. }
        | SurvivalCommand::ContainerTransfer { player_slot, .. }
        | SurvivalCommand::FarmInteract { player_slot, .. }
        | SurvivalCommand::ScenarioAdvanceClimate { player_slot, .. }
        | SurvivalCommand::ContainerCasOp { player_slot, .. }
        | SurvivalCommand::ReviveInteract { player_slot, .. }
        | SurvivalCommand::ScenarioRaidTrigger { player_slot, .. } => *player_slot,
    }
}

fn recipe_ingredients(recipe: CraftRecipe) -> &'static [(ItemKind, u16)] {
    match recipe {
        CraftRecipe::Axe => &[(ItemKind::Twigs, 1), (ItemKind::Flint, 1)],
        CraftRecipe::Campfire => &[(ItemKind::CutGrass, 3), (ItemKind::Log, 2)],
        CraftRecipe::Pickaxe => &[(ItemKind::Twigs, 2), (ItemKind::Flint, 2)],
        CraftRecipe::Torch => &[(ItemKind::CutGrass, 2), (ItemKind::Twigs, 2)],
        CraftRecipe::ArmorGrass => &[(ItemKind::CutGrass, 10), (ItemKind::Twigs, 2)],
        CraftRecipe::ResearchLab => &[(ItemKind::GoldNugget, 1), (ItemKind::Log, 4), (ItemKind::Rocks, 4)],
        CraftRecipe::Firepit => &[(ItemKind::Log, 2), (ItemKind::Rocks, 12)],
        CraftRecipe::Rope => &[(ItemKind::CutGrass, 3)],
        CraftRecipe::Boards => &[(ItemKind::Log, 4)],
        CraftRecipe::CutStone => &[(ItemKind::Rocks, 3)],
        CraftRecipe::Spear => &[(ItemKind::Twigs, 2), (ItemKind::Rope, 1), (ItemKind::Flint, 1)],
        CraftRecipe::ArmorWood => &[(ItemKind::Log, 8), (ItemKind::Rope, 2)],
        CraftRecipe::Cookpot => &[(ItemKind::CutStone, 3), (ItemKind::Charcoal, 6), (ItemKind::Twigs, 6)],
        CraftRecipe::Backpack => &[(ItemKind::CutGrass, 4), (ItemKind::Twigs, 4)],
        CraftRecipe::WinterHat => &[(ItemKind::BeefaloWool, 4), (ItemKind::Silk, 4)],
        CraftRecipe::BeefaloHat => &[(ItemKind::BeefaloWool, 6), (ItemKind::Silk, 2)],
        CraftRecipe::Umbrella => &[(ItemKind::Twigs, 6), (ItemKind::PigSkin, 1), (ItemKind::Silk, 2)],
        CraftRecipe::HeatRock => &[(ItemKind::Rocks, 6), (ItemKind::Flint, 3)],
        CraftRecipe::TreasureChest => &[(ItemKind::Boards, 3)],
        CraftRecipe::IceBox => &[(ItemKind::GoldNugget, 2), (ItemKind::CutStone, 2), (ItemKind::Boards, 1)],
        CraftRecipe::FarmPlot => &[(ItemKind::CutGrass, 8), (ItemKind::Poop, 4), (ItemKind::Log, 4)],
        CraftRecipe::Reviver => &[(ItemKind::SpiderGland, 1), (ItemKind::CutGrass, 3)],
    }
}

fn recipe_item(recipe: CraftRecipe) -> ItemKind {
    match recipe {
        CraftRecipe::Axe => ItemKind::Axe,
        CraftRecipe::Pickaxe => ItemKind::Pickaxe,
        CraftRecipe::Torch => ItemKind::Torch,
        CraftRecipe::ArmorGrass => ItemKind::ArmorGrass,
        CraftRecipe::Rope => ItemKind::Rope,
        CraftRecipe::Boards => ItemKind::Boards,
        CraftRecipe::CutStone => ItemKind::CutStone,
        CraftRecipe::Spear => ItemKind::Spear,
        CraftRecipe::ArmorWood => ItemKind::ArmorWood,
        CraftRecipe::Backpack => ItemKind::Backpack,
        CraftRecipe::WinterHat => ItemKind::WinterHat,
        CraftRecipe::BeefaloHat => ItemKind::BeefaloHat,
        CraftRecipe::Umbrella => ItemKind::Umbrella,
        CraftRecipe::HeatRock => ItemKind::HeatRock,
        CraftRecipe::Reviver => ItemKind::Reviver,
        CraftRecipe::Campfire
        | CraftRecipe::ResearchLab
        | CraftRecipe::Firepit
        | CraftRecipe::Cookpot
        | CraftRecipe::TreasureChest
        | CraftRecipe::IceBox
        | CraftRecipe::FarmPlot => ItemKind::None,
    }
}

pub fn craft_recipe_from_code(code: u8) -> Option<CraftRecipe> {
    match code {
        1 => Some(CraftRecipe::Axe), 2 => Some(CraftRecipe::Campfire), 3 => Some(CraftRecipe::Pickaxe),
        4 => Some(CraftRecipe::Torch), 5 => Some(CraftRecipe::ArmorGrass), 6 => Some(CraftRecipe::ResearchLab),
        7 => Some(CraftRecipe::Firepit), 8 => Some(CraftRecipe::Rope), 9 => Some(CraftRecipe::Boards),
        10 => Some(CraftRecipe::CutStone), 11 => Some(CraftRecipe::Spear), 12 => Some(CraftRecipe::ArmorWood),
        13 => Some(CraftRecipe::Cookpot), 14 => Some(CraftRecipe::Backpack), 15 => Some(CraftRecipe::WinterHat),
        16 => Some(CraftRecipe::BeefaloHat), 17 => Some(CraftRecipe::Umbrella), 18 => Some(CraftRecipe::HeatRock),
        19 => Some(CraftRecipe::TreasureChest), 20 => Some(CraftRecipe::IceBox), 21 => Some(CraftRecipe::FarmPlot),
        22 => Some(CraftRecipe::Reviver),
        _ => None,
    }
}

fn mob_anim(state: crate::ai::StateGraph) -> EntityAnimState {
    match state {
        crate::ai::StateGraph::Wander | crate::ai::StateGraph::Chase | crate::ai::StateGraph::ReturnHome => EntityAnimState::Run,
        crate::ai::StateGraph::AttackWindup | crate::ai::StateGraph::AttackCooldown => EntityAnimState::Chop,
        crate::ai::StateGraph::Idle | crate::ai::StateGraph::HitStun | crate::ai::StateGraph::Dead => EntityAnimState::Idle,
    }
}

fn facing_delta(facing: u8) -> (f32, f32) {
    match facing { 0 => (1.0, 0.0), 1 => (-1.0, 0.0), 2 => (0.0, -1.0), _ => (0.0, 1.0) }
}

fn item_uses(item: ItemKind) -> u16 {
    let def = crate::data::item_def(item);
    if let Some(weapon) = def.weapon {
        weapon.uses
    } else if let Some(armor) = def.armor {
        armor.durability.round() as u16
    } else {
        match item {
            ItemKind::WinterHat => crate::climate::tuning::WINTERHAT_PERISHTIME as u16,
            ItemKind::BeefaloHat => crate::climate::tuning::BEEFALOHAT_PERISHTIME as u16,
            ItemKind::EarmuffsHat => crate::climate::tuning::EARMUFF_PERISHTIME as u16,
            ItemKind::StrawHat => crate::climate::tuning::STRAWHAT_PERISHTIME as u16,
            ItemKind::RainHat => crate::climate::tuning::RAINHAT_PERISHTIME as u16,
            ItemKind::RainCoat => crate::climate::tuning::RAINCOAT_PERISHTIME as u16,
            ItemKind::HeatRock => crate::climate::tuning::HEATROCK_NUMUSES as u16,
            _ => 0,
        }
    }
}

fn item_damage(item: ItemKind) -> f32 {
    crate::data::weapon_def(item).map_or(crate::data::tuning::UNARMED_DAMAGE, |weapon| weapon.damage)
}

fn fuel_value(item: ItemKind) -> Option<f32> {
    match item {
        ItemKind::Log | ItemKind::Charcoal => Some(tuning::FUEL_MED),
        ItemKind::Twigs | ItemKind::CutGrass => Some(tuning::FUEL_SMALL),
        _ => None,
    }
}

fn is_cookpot_ingredient(item: ItemKind) -> bool {
    item == ItemKind::Twigs
        || crate::data::food_def(item).is_some_and(|food| {
            food.tags.meat > 0.0
                || food.tags.fruit > 0.0
                || food.tags.veggie > 0.0
                || food.tags.monster > 0.0
        })
}

fn food_values(item: ItemKind) -> Option<(f32, f32, f32)> {
    crate::data::food_def(item).map(|food| (food.hunger, food.health, food.sanity))
}

fn perish_time(item: ItemKind) -> Option<f32> {
    crate::data::food_def(item).and_then(|food| food.perish_time_s)
}

fn mob_loot(species: crate::ai::MobKind) -> Vec<(ItemKind, u16)> {
    crate::ai::deterministic_loot(species)
        .into_iter()
        .map(|drop| (drop.item, u16::from(drop.count)))
        .collect()
}

fn apply_player_damage(player: &mut PlayerSurvivalState, damage: f32, bypass_armor: bool) {
    let mut health_damage = damage.max(0.0);
    if !bypass_armor && player.body_uses > 0 {
        let absorb = crate::data::armor_def(player.body_item).map_or(0.0, |armor| armor.absorption);
        let absorbed = (health_damage * absorb).min(f32::from(player.body_uses));
        health_damage -= absorbed;
        player.body_uses = player.body_uses.saturating_sub(absorbed.ceil() as u16);
        if player.body_uses == 0 { player.body_item = ItemKind::None; }
    }
    player.health = (player.health - health_damage).max(0.0);
}

fn distance_sq(x1: f32, z1: f32, x2: f32, z2: f32) -> f32 {
    (x1 - x2) * (x1 - x2) + (z1 - z2) * (z1 - z2)
}

fn percentage(value: f32, max: f32) -> u8 {
    if max <= 0.0 { 0 } else { ((value / max).clamp(0.0, 1.0) * 100.0).round() as u8 }
}

fn world_ground(id: u32, x: f32, z: f32, item: ItemKind, count: u16, uses: u16) -> SurvivalEntity {
    SurvivalEntity { id, x, z, kind: SurvivalEntityKind::GroundItem { item, count, uses }, alive: true }
}

fn has_item(player: &PlayerSurvivalState, item: ItemKind, count: u16) -> bool {
    let total: u16 = player
        .slots
        .iter()
        .chain(player.backpack_slots.iter())
        .filter(|slot| slot.item == item)
        .map(|slot| slot.count)
        .sum();
    total >= count
}

fn find_item_slot_prefer(player: &PlayerSurvivalState, item: ItemKind, preferred: usize) -> Option<usize> {
    if preferred < tuning::INVENTORY_SLOTS {
        if player.slots[preferred].item == item && player.slots[preferred].count > 0 {
            return Some(preferred);
        }
    } else if player.body_item == ItemKind::Backpack {
        let bp_idx = preferred - tuning::INVENTORY_SLOTS;
        if let Some(s) = player.backpack_slots.get(bp_idx) {
            if s.item == item && s.count > 0 {
                return Some(preferred);
            }
        }
    }
    if let Some(i) = player.slots.iter().position(|s| s.item == item && s.count > 0) {
        return Some(i);
    }
    if player.body_item == ItemKind::Backpack {
        if let Some(i) = player.backpack_slots.iter().position(|s| s.item == item && s.count > 0) {
            return Some(tuning::INVENTORY_SLOTS + i);
        }
    }
    None
}

fn has_all_items(player: &PlayerSurvivalState, ingredients: &[(ItemKind, u16)]) -> bool {
    ingredients.iter().all(|&(item, count)| has_item(player, item, count))
}

#[derive(Debug, Clone, Copy)]
enum PendingCasOp {
    Valid(crate::bosses::ContainerOp),
    UnsupportedItem {
        target_tick: u64,
        player_id: u32,
        client_seq: u64,
        client_op_id: u64,
        container_id: u32,
        expected_version: u64,
    },
}

impl PendingCasOp {
    const fn sort_key(&self) -> (u64, u32, u64, u64) {
        match *self {
            Self::Valid(op) => (op.target_tick, op.player_id, op.client_seq, op.client_op_id),
            Self::UnsupportedItem {
                target_tick,
                player_id,
                client_seq,
                client_op_id,
                ..
            } => (target_tick, player_id, client_seq, client_op_id),
        }
    }
}

fn remove_items(player: &mut PlayerSurvivalState, ingredients: &[(ItemKind, u16)]) {
    for &(item, mut count) in ingredients {
        for slot in player.slots.iter_mut().chain(player.backpack_slots.iter_mut()) {
            if slot.item != item || count == 0 { continue; }
            let removed = slot.count.min(count);
            slot.count -= removed;
            count -= removed;
            if slot.count == 0 { *slot = InventorySlot::default(); }
        }
    }
}

/// Removes `count` units of `item` from player inventory (main slots then backpack) and
/// returns conservative `(uses, freshness_permille)` metadata without repairing or unspoiling.
fn remove_items_with_metadata(
    player: &mut PlayerSurvivalState,
    item: ItemKind,
    mut count: u16,
) -> (u16, u16) {
    let tracks_uses = item_keeps_uses(item);
    let tracks_fresh = perish_time(item).is_some();
    let mut min_uses: Option<u16> = None;
    let mut fresh_weighted_sum: u64 = 0;
    let mut fresh_removed: u64 = 0;

    for slot in player.slots.iter_mut().chain(player.backpack_slots.iter_mut()) {
        if slot.item != item || count == 0 {
            continue;
        }
        let removed = slot.count.min(count);
        if tracks_uses {
            let slot_uses = if slot.uses > 0 { slot.uses } else { item_uses(item) };
            min_uses = Some(min_uses.map_or(slot_uses, |m| m.min(slot_uses)));
        }
        if tracks_fresh {
            let slot_fresh = if slot.freshness_permille > 0 {
                slot.freshness_permille.min(1000)
            } else {
                1000
            };
            fresh_weighted_sum += u64::from(removed) * u64::from(slot_fresh);
            fresh_removed += u64::from(removed);
        }
        slot.count -= removed;
        count -= removed;
        if slot.count == 0 {
            *slot = InventorySlot::default();
        }
    }

    let captured_uses = if tracks_uses {
        min_uses.unwrap_or_else(|| item_uses(item))
    } else {
        0
    };
    let captured_fresh = if tracks_fresh && fresh_removed > 0 {
        ((fresh_weighted_sum / fresh_removed) as u16).clamp(1, 1000)
    } else {
        0
    };
    (captured_uses, captured_fresh)
}

fn item_keeps_uses(item: ItemKind) -> bool {
    matches!(
        item,
        ItemKind::Axe
            | ItemKind::Pickaxe
            | ItemKind::Spear
            | ItemKind::Torch
            | ItemKind::ArmorWood
            | ItemKind::ArmorGrass
            | ItemKind::WinterHat
            | ItemKind::BeefaloHat
            | ItemKind::EarmuffsHat
            | ItemKind::StrawHat
            | ItemKind::Umbrella
            | ItemKind::RainHat
            | ItemKind::RainCoat
            | ItemKind::HeatRock
    )
}

fn add_item_main_only(player: &mut PlayerSurvivalState, item: ItemKind, count: u16, uses: u16) -> u16 {
    add_item_inner(player, item, count, uses, 1000, false)
}

fn add_item_with_freshness(
    player: &mut PlayerSurvivalState,
    item: ItemKind,
    count: u16,
    uses: u16,
    freshness_permille: u16,
) -> u16 {
    add_item_inner(player, item, count, uses, freshness_permille, true)
}

fn add_item(player: &mut PlayerSurvivalState, item: ItemKind, count: u16, uses: u16) -> u16 {
    add_item_inner(player, item, count, uses, 1000, true)
}

fn add_item_inner(
    player: &mut PlayerSurvivalState,
    item: ItemKind,
    count: u16,
    uses: u16,
    freshness_permille: u16,
    allow_backpack: bool,
) -> u16 {
    if item == ItemKind::None || count == 0 { return count; }
    let max_stack = item.max_stack();
    let mut remaining = count;
    let use_bp = allow_backpack && player.body_item == ItemKind::Backpack && item != ItemKind::Backpack;
    let new_fresh = if perish_time(item).is_some() { freshness_permille.clamp(1, 1000) } else { 0 };
    if item != ItemKind::Axe && max_stack > 1 {
        for slot in &mut player.slots {
            if slot.item == item && slot.count < max_stack {
                let added = remaining.min(max_stack - slot.count);
                if perish_time(item).is_some() {
                    let old_count = u32::from(slot.count);
                    let new_count = u32::from(added);
                    let old_fresh = u32::from(slot.freshness_permille.min(1000));
                    let total = old_count + new_count;
                    slot.freshness_permille = ((old_count * old_fresh + new_count * u32::from(new_fresh)) / total) as u16;
                    slot.freshness_remainder *= (old_count as f32) / (total as f32);
                }
                slot.count += added;
                remaining -= added;
                if remaining == 0 { return 0; }
            }
        }
        if use_bp {
            for slot in &mut player.backpack_slots {
                if slot.item == item && slot.count < max_stack {
                    let added = remaining.min(max_stack - slot.count);
                    if perish_time(item).is_some() {
                        let old_count = u32::from(slot.count);
                        let new_count = u32::from(added);
                        let old_fresh = u32::from(slot.freshness_permille.min(1000));
                        let total = old_count + new_count;
                        slot.freshness_permille = ((old_count * old_fresh + new_count * u32::from(new_fresh)) / total) as u16;
                        slot.freshness_remainder *= (old_count as f32) / (total as f32);
                    }
                    slot.count += added;
                    remaining -= added;
                    if remaining == 0 { return 0; }
                }
            }
        }
    }
    for slot in &mut player.slots {
        if slot.item == ItemKind::None {
            let added = remaining.min(max_stack);
            *slot = InventorySlot {
                item,
                count: added,
                uses: if item_keeps_uses(item) { uses } else { 0 },
                freshness_permille: new_fresh,
                freshness_remainder: 0.0,
            };
            remaining -= added;
            if remaining == 0 { return 0; }
        }
    }
    if use_bp {
        for slot in &mut player.backpack_slots {
            if slot.item == ItemKind::None {
                let added = remaining.min(max_stack);
                *slot = InventorySlot {
                    item,
                    count: added,
                    uses: if item_keeps_uses(item) { uses } else { 0 },
                    freshness_permille: new_fresh,
                    freshness_remainder: 0.0,
                };
                remaining -= added;
                if remaining == 0 { return 0; }
            }
        }
    }
    remaining
}

fn can_add_item(player: &PlayerSurvivalState, item: ItemKind, count: u16) -> bool {
    let mut probe = player.clone();
    add_item(&mut probe, item, count, item_uses(item)) == 0
}

fn write_inventory(hasher: &mut crate::DigestHasher, slot: InventorySlot) {
    hasher.write_u8(slot.item as u8);
    hasher.write_u16(slot.count);
    hasher.write_u16(slot.uses);
    hasher.write_u16(slot.freshness_permille);
    hasher.write_f32(slot.freshness_remainder);
}

fn write_inventory_v3(hasher: &mut crate::DigestHasher, slot: InventorySlot) {
    hasher.write_u8(slot.item as u8);
    hasher.write_u16(slot.count);
    hasher.write_u16(slot.uses);
}

fn write_brain(hasher: &mut crate::DigestHasher, brain: &crate::ai::MobBrain) {
    hasher.write_u8(brain.species as u8);
    hasher.write_u8(brain.state as u8);
    hasher.write_f32(brain.health);
    hasher.write_f32(brain.timer);
    hasher.write_f32(brain.home_x); hasher.write_f32(brain.home_z);
    hasher.write_f32(brain.x); hasher.write_f32(brain.z);
    hasher.write_u8(u8::from(brain.aggro));
    hasher.write_u8(u8::from(brain.death_reported));
    hasher.write_f32(brain.target_x);
    hasher.write_f32(brain.target_z);
    hasher.write_u8(brain.wander_heading);
}

fn init_v08_player_loadout(player: &mut PlayerSurvivalState) {
    let (px, pz) = match player.player_slot {
        0 => (-2.5, 0.5),
        1 => (2.5, 0.5),
        2 => (-2.5, 3.0),
        3 => (2.5, 3.0),
        other => ((other as f32) * 1.5, 3.0),
    };
    player.x = px;
    player.z = pz;
    player.hands = InventorySlot {
        item: ItemKind::Spear,
        count: 1,
        uses: item_uses(ItemKind::Spear),
        freshness_permille: 0,
        freshness_remainder: 0.0,
    };
    player.body_item = ItemKind::ArmorWood;
    player.body_uses = item_uses(ItemKind::ArmorWood);
    player.slots[0] = InventorySlot {
        item: ItemKind::Log,
        count: 6,
        uses: 0,
        freshness_permille: 0,
        freshness_remainder: 0.0,
    };
    player.slots[1] = InventorySlot {
        item: ItemKind::Meatballs,
        count: 4,
        uses: 0,
        freshness_permille: 1000,
        freshness_remainder: 0.0,
    };
    player.slots[2] = InventorySlot {
        item: ItemKind::SpiderGland,
        count: 2,
        uses: 0,
        freshness_permille: 0,
        freshness_remainder: 0.0,
    };
    player.slots[3] = InventorySlot {
        item: ItemKind::CutGrass,
        count: 6,
        uses: 0,
        freshness_permille: 0,
        freshness_remainder: 0.0,
    };
    player.slots[4] = InventorySlot {
        item: ItemKind::Reviver,
        count: 1,
        uses: 0,
        freshness_permille: 0,
        freshness_remainder: 0.0,
    };
    player.slots[5] = InventorySlot {
        item: ItemKind::Torch,
        count: 1,
        uses: item_uses(ItemKind::Torch),
        freshness_permille: 0,
        freshness_remainder: 0.0,
    };
}

fn rad_to_facing4(rad: f32) -> u8 {
    let (c, s) = (rad.cos(), rad.sin());
    if c.abs() >= s.abs() {
        if c >= 0.0 { 0 } else { 1 }
    } else if s < 0.0 {
        2
    } else {
        3
    }
}

fn write_brain_v5(hasher: &mut crate::DigestHasher, brain: &crate::ai::MobBrain) {
    write_brain(hasher, brain);
    hasher.write_u8(u8::from(brain.provoked_by_player));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place_one_near<F>(world: &mut Day1World, kind: F) -> usize
    where F: Fn(&SurvivalEntityKind) -> bool {
        for entity in &mut world.entities {
            entity.x = 60.0;
            entity.z = 60.0;
        }
        let index = world.entities.iter().position(|entity| entity.alive && kind(&entity.kind)).expect("matching entity exists");
        world.entities[index].x = 0.8;
        world.entities[index].z = 0.0;
        index
    }

    #[test]
    fn day1_full_survival_arc() {
        let mut world = Day1World::new_day1_clearing(17);
        place_one_near(&mut world, |kind| matches!(kind, SurvivalEntityKind::Sapling { .. }));
        world.step_tick(0.0, 1.0, &[SurvivalCommand::SmartAction { player_slot: 0 }]);
        place_one_near(&mut world, |kind| matches!(kind, SurvivalEntityKind::Grass { .. }));
        world.step_tick(0.0, 1.0, &[SurvivalCommand::SmartAction { player_slot: 0 }]);
        place_one_near(&mut world, |kind| matches!(kind, SurvivalEntityKind::BerryBush { .. }));
        world.step_tick(0.0, 1.0, &[SurvivalCommand::SmartAction { player_slot: 0 }]);
        place_one_near(&mut world, |kind| matches!(kind, SurvivalEntityKind::GroundItem { item: ItemKind::Flint, .. }));
        world.step_tick(0.0, 1.0, &[SurvivalCommand::SmartAction { player_slot: 0 }]);
        assert!(has_item(&world.players[0], ItemKind::Twigs, 1));
        assert!(has_item(&world.players[0], ItemKind::CutGrass, 1));
        assert!(has_item(&world.players[0], ItemKind::Berries, 1));
        assert!(has_item(&world.players[0], ItemKind::Flint, 1));
        assert!(world.craftable_mask(0) & 1 != 0);
        world.step_tick(0.0, 1.0, &[SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::Axe }]);
        assert_eq!(world.players[0].hands.item, ItemKind::Axe);
        for chops in [tuning::EVERGREEN_CHOPS_SMALL, tuning::EVERGREEN_CHOPS_NORMAL] {
            let index = place_one_near(&mut world, |kind| matches!(kind, SurvivalEntityKind::Evergreen { max_chops, .. } if *max_chops == chops));
            for _ in 0..chops {
                world.step_tick(0.0, 1.0, &[SurvivalCommand::SmartAction { player_slot: 0 }]);
            }
            assert!(!world.entities[index].alive);
        }
        for entity in &mut world.entities {
            if matches!(&entity.kind, SurvivalEntityKind::GroundItem { item: ItemKind::Log, .. }) { entity.x = 0.8; entity.z = 0.0; }
        }
        for _ in 0..2 { world.step_tick(0.0, 1.0, &[SurvivalCommand::SmartAction { player_slot: 0 }]); }
        assert!(has_item(&world.players[0], ItemKind::Log, 4));
        for _ in 0..2 {
            place_one_near(&mut world, |kind| matches!(kind, SurvivalEntityKind::Grass { regrow_secs } if *regrow_secs == 0.0));
            world.step_tick(0.0, 1.0, &[SurvivalCommand::SmartAction { player_slot: 0 }]);
        }
        assert!(has_item(&world.players[0], ItemKind::CutGrass, 3));
        world.step_tick(0.0, 1.0, &[SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::Campfire }]);
        assert_eq!(world.players[0].campfires_crafted, 1);
        world.clock.time_in_day = 419.0;
        world.step_tick(1.0, 1.0, &[]);
        assert_eq!(world.clock.phase(), DayPhase::Night);
        assert!(world.players[0].in_light);
        assert_eq!(world.players[0].charlie_hits, 0);
        world.players[0].x = 30.0;
        world.step_tick(5.0, 1.0, &[]);
        assert!(world.players[0].charlie_warning);
        world.step_tick(3.0, 1.0, &[]);
        assert_eq!(world.players[0].charlie_hits, 1);
        assert_eq!(world.players[0].health, 50.0);
    }

    #[test]
    fn starvation_damages_at_authoritative_rate() {
        let mut world = Day1World::new_day1_clearing(2);
        let player = world.ensure_player(0);
        player.hunger = 0.0;
        world.step_tick(2.0, 1.0, &[]);
        assert_eq!(world.players[0].health, tuning::WILSON_HEALTH - 2.0 * tuning::STARVE_DAMAGE_RATE);
    }

    #[test]
    fn identical_command_streams_have_identical_digests() {
        let mut left = Day1World::new_day1_clearing(0x1234);
        let mut right = Day1World::new_day1_clearing(0x1234);
        let stream = [
            SurvivalCommand::MoveIntent { player_slot: 0, x: 0.5, z: 0.5 },
            SurvivalCommand::SmartAction { player_slot: 0 },
            SurvivalCommand::MoveIntent { player_slot: 1, x: -1.0, z: 0.0 },
        ];
        for _ in 0..50 {
            left.step_tick(0.25, 2.0, &stream);
            right.step_tick(0.25, 2.0, &stream);
            assert_eq!(left.survival_digest_hex(), right.survival_digest_hex());
        }
    }

    #[test]
    fn spawn_layout_and_numeric_codes_are_stable() {
        let world = Day1World::new_day1_clearing(9);
        assert!(world.entities.iter().filter(|entity| matches!(entity.kind, SurvivalEntityKind::Sapling { .. })).count() >= 10);
        assert!(world.entities.iter().filter(|entity| matches!(entity.kind, SurvivalEntityKind::Grass { .. })).count() >= 12);
        assert!(world.entities.iter().filter(|entity| matches!(entity.kind, SurvivalEntityKind::Evergreen { .. })).count() >= 14);
        assert_eq!(ItemKind::Axe as u8, 7);
        assert_eq!(CraftRecipe::Axe as u8, 1);
        assert_eq!(DayPhase::Night as u8, 2);
        assert_eq!(pack_sg_facing(EntityAnimState::Run, 3), 7);
    }

    #[test]
    fn crafting_axe_with_full_backpack_and_occupied_hands_preserves_ingredients() {
        let mut world = Day1World::new_day1_clearing(42);
        let player = world.ensure_player(0);
        player.hands = InventorySlot { item: ItemKind::Axe, count: 1, uses: 50, freshness_permille: 0, freshness_remainder: 0.0 };
        player.slots[0] = InventorySlot { item: ItemKind::Twigs, count: 5, uses: 0, freshness_permille: 0, freshness_remainder: 0.0 };
        player.slots[1] = InventorySlot { item: ItemKind::Flint, count: 5, uses: 0, freshness_permille: 0, freshness_remainder: 0.0 };
        for slot in 2..tuning::INVENTORY_SLOTS {
            player.slots[slot] = InventorySlot { item: ItemKind::Log, count: 2, uses: 0, freshness_permille: 0, freshness_remainder: 0.0 };
        }
        world.step_tick(0.0, 1.0, &[SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::Axe }]);
        let player = &world.players[0];
        assert_eq!(player.slots[0].count, 5, "twigs must not be destroyed when backpack is full");
        assert_eq!(player.slots[1].count, 5, "flint must not be destroyed when backpack is full");
        assert_eq!(player.axes_crafted, 0);
    }

    #[test]
    fn dead_player_cannot_use_slot() {
        let mut world = Day1World::new_day1_clearing(43);
        let player = world.ensure_player(0);
        player.alive = false;
        player.health = 0.0;
        player.hunger = 10.0;
        player.slots[0] = InventorySlot { item: ItemKind::Berries, count: 3, uses: 0, freshness_permille: 1000, freshness_remainder: 0.0 };
        world.step_tick(0.0, 1.0, &[SurvivalCommand::UseSlot { player_slot: 0, slot: 0 }]);
        assert_eq!(world.players[0].slots[0].count, 3);
        assert_eq!(world.players[0].hunger, 10.0);
    }

    #[test]
    fn armor_absorbs_damage_but_charlie_bypasses_it() {
        let mut player = PlayerSurvivalState::new(0);
        player.body_item = ItemKind::ArmorWood;
        player.body_uses = 315;
        apply_player_damage(&mut player, 20.0, false);
        assert_eq!(player.health, 146.0);
        assert_eq!(player.body_uses, 299);
        apply_player_damage(&mut player, 100.0, true);
        assert_eq!(player.health, 46.0);
        assert_eq!(player.body_uses, 299);
    }

    #[test]
    fn science_prototype_grants_sanity_and_spoilage_is_deterministic() {
        let mut world = Day1World::new_v06_clearing(77);
        let lab_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity { id: lab_id, x: 2.0, z: 0.0, kind: SurvivalEntityKind::ResearchLab, alive: true });
        let player = world.ensure_player(0);
        player.x = 0.0;
        player.z = 0.0;
        player.sanity = 150.0;
        player.slots[0] = InventorySlot { item: ItemKind::CutGrass, count: 3, uses: 0, freshness_permille: 0, freshness_remainder: 0.0 };
        let sanity_before = player.sanity;
        world.step_tick(0.0, 1.0, &[SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::Rope }]);
        assert_eq!(world.players[0].prototyped_mask & (1 << 7), 1 << 7);
        assert_eq!(world.players[0].sanity, sanity_before + 15.0);
        world.players[0].slots[1] = InventorySlot { item: ItemKind::Berries, count: 1, uses: 0, freshness_permille: 1, freshness_remainder: 0.0 };
        world.step_tick(2880.0, 1.0, &[]);
        assert_eq!(world.players[0].slots[1].item, ItemKind::SpoiledFood);
    }

    #[test]
    fn cookpot_insert_rejects_non_food_items() {
        let mut world = Day1World::new_v06_clearing(101);
        let pot_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: pot_id,
            x: 1.0,
            z: 0.0,
            kind: SurvivalEntityKind::Cookpot {
                slots: [ItemKind::None; 4],
                cook_timer: 0.0,
                cook_duration_s: 0.0,
                cook_result: ItemKind::None,
            },
            alive: true,
        });
        let player = world.ensure_player(0);
        player.x = 0.0;
        player.z = 0.0;
        player.slots[0] = InventorySlot { item: ItemKind::Log, count: 3, uses: 0, freshness_permille: 0, freshness_remainder: 0.0 };
        player.slots[1] = InventorySlot { item: ItemKind::Spear, count: 1, uses: 150, freshness_permille: 0, freshness_remainder: 0.0 };
        player.slots[2] = InventorySlot { item: ItemKind::Berries, count: 2, uses: 0, freshness_permille: 1000, freshness_remainder: 0.0 };

        world.step_tick(0.0, 1.0, &[
            SurvivalCommand::CookpotInsert { player_slot: 0, slot: 0 },
            SurvivalCommand::CookpotInsert { player_slot: 0, slot: 1 },
        ]);
        assert_eq!(world.players[0].slots[0].count, 3, "non-food Log must not be inserted into cookpot");
        assert_eq!(world.players[0].slots[1].count, 1, "non-food Spear must not be inserted into cookpot");
        let pot = world.entities.iter().find(|e| e.id == pot_id).unwrap();
        assert!(matches!(pot.kind, SurvivalEntityKind::Cookpot { slots, .. } if slots == [ItemKind::None; 4]));

        world.step_tick(0.0, 1.0, &[SurvivalCommand::CookpotInsert { player_slot: 0, slot: 2 }]);
        assert_eq!(world.players[0].slots[2].count, 1, "valid ingredient Berries must insert");
        let pot = world.entities.iter().find(|e| e.id == pot_id).unwrap();
        assert!(matches!(pot.kind, SurvivalEntityKind::Cookpot { slots, .. } if slots[0] == ItemKind::Berries));
    }

    #[test]
    fn held_torch_burns_down_at_normal_time_scale() {
        let mut world = Day1World::new_day1_clearing(102);
        let player = world.ensure_player(0);
        player.hands = InventorySlot {
            item: ItemKind::Torch,
            count: 1,
            uses: item_uses(ItemKind::Torch),
            freshness_permille: 0,
            freshness_remainder: 0.0,
        };
        for _ in 0..91 {
            world.step_tick(1.0 / 30.0, 1.0, &[]);
        }
        assert_eq!(world.players[0].hands.item, ItemKind::Torch);
        assert!(world.players[0].hands.uses < 75, "held torch must burn down at dt=1/30, time_scale=1.0");
        assert_eq!(world.players[0].hands.uses, 72);
    }

    #[test]
    fn roasting_stack_with_full_inventory_does_not_delete_food() {
        let mut world = Day1World::new_day1_clearing(103);
        let fire_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: fire_id,
            x: 1.0,
            z: 0.0,
            kind: SurvivalEntityKind::Campfire {
                fuel: tuning::CAMPFIRE_FUEL_START,
                max_fuel: tuning::CAMPFIRE_FUEL_MAX,
            },
            alive: true,
        });
        let player = world.ensure_player(0);
        player.x = 0.0;
        player.z = 0.0;
        player.slots[0] = InventorySlot { item: ItemKind::Berries, count: 3, uses: 0, freshness_permille: 1000, freshness_remainder: 0.0 };
        for slot in 1..tuning::INVENTORY_SLOTS {
            player.slots[slot] = InventorySlot { item: ItemKind::Log, count: 1, uses: 0, freshness_permille: 0, freshness_remainder: 0.0 };
        }

        world.step_tick(0.0, 1.0, &[SurvivalCommand::UseSlot { player_slot: 0, slot: 0 }]);
        assert_eq!(world.players[0].slots[0].count, 2);
        let dropped = world.entities.iter().any(|e| {
            e.alive && matches!(e.kind, SurvivalEntityKind::GroundItem { item: ItemKind::BerriesCooked, count: 1, .. })
        });
        assert!(dropped, "cooked food must drop to ground when inventory is full");
    }

    #[test]
    fn extreme_move_intent_never_produces_nan() {
        let mut world = Day1World::new_day1_clearing(104);
        for (x, z) in [
            (1e20_f32, 1e20_f32),
            (-1e20_f32, 1e20_f32),
            (f32::NAN, 0.5_f32),
            (f32::INFINITY, -f32::INFINITY),
        ] {
            world.step_tick(1.0 / 30.0, 1.0, &[SurvivalCommand::MoveIntent { player_slot: 0, x, z }]);
            let player = &world.players[0];
            assert!(player.x.is_finite() && player.z.is_finite(), "player position became non-finite for ({x}, {z})");
            assert!(player.move_x.is_finite() && player.move_z.is_finite(), "player move became non-finite for ({x}, {z})");
            assert!(player.move_x.hypot(player.move_z) <= 1.0001);
        }
    }

    #[test]
    fn survival_stats_match_data_single_source_of_truth() {
        for item in [
            ItemKind::Berries,
            ItemKind::BerriesCooked,
            ItemKind::Meat,
            ItemKind::CookedMeat,
            ItemKind::MonsterMeat,
            ItemKind::CookedMonsterMeat,
            ItemKind::Meatballs,
            ItemKind::MeatyStew,
        ] {
            let food = crate::data::food_def(item).expect("food item has FoodDef");
            assert_eq!(food_values(item), Some((food.hunger, food.health, food.sanity)));
            assert_eq!(perish_time(item), food.perish_time_s);
        }
        assert_eq!(item_damage(ItemKind::Spear), crate::data::weapon_def(ItemKind::Spear).unwrap().damage);
        assert_eq!(item_damage(ItemKind::None), crate::data::tuning::UNARMED_DAMAGE);
        assert_eq!(item_uses(ItemKind::ArmorGrass), crate::data::armor_def(ItemKind::ArmorGrass).unwrap().durability.round() as u16);
        assert_eq!(crate::data::armor_def(ItemKind::ArmorGrass).unwrap().durability, 157.5);
    }

    #[test]
    fn multi_hit_rock_mining_requires_six_pickaxe_swings() {
        let mut world = Day1World::new_v06_clearing(105);
        let rock_idx = place_one_near(&mut world, |kind| matches!(kind, SurvivalEntityKind::Rock { gold_left, .. } if *gold_left > 0));
        let player = world.ensure_player(0);
        player.hands = InventorySlot { item: ItemKind::Pickaxe, count: 1, uses: item_uses(ItemKind::Pickaxe), freshness_permille: 0, freshness_remainder: 0.0 };
        for swing in 1..6 {
            world.step_tick(0.0, 1.0, &[SurvivalCommand::SmartAction { player_slot: 0 }]);
            assert!(world.entities[rock_idx].alive, "rock must survive swing {swing}/6");
            assert_eq!(world.players[0].hands.uses, 33 - swing as u16);
        }
        world.step_tick(0.0, 1.0, &[SurvivalCommand::SmartAction { player_slot: 0 }]);
        assert!(!world.entities[rock_idx].alive, "rock must break on 6th swing");
        assert_eq!(world.players[0].hands.uses, 33 - 6);
        assert!(has_item(&world.players[0], ItemKind::Rocks, 6));
        assert!(has_item(&world.players[0], ItemKind::GoldNugget, 1));
    }

    #[test]
    fn weighted_freshness_merge_and_tech_tier_and_mob_ai() {
        let mut world = Day1World::new_v06_clearing(106);
        let player = world.ensure_player(0);
        player.slots[0] = InventorySlot { item: ItemKind::Berries, count: 1, uses: 0, freshness_permille: 500, freshness_remainder: 0.0 };
        assert_eq!(add_item(player, ItemKind::Berries, 1, 0), 0);
        assert_eq!(player.slots[0].count, 2);
        assert_eq!(player.slots[0].freshness_permille, 750);

        // tech_tier must require proximity to ResearchLab, not prototyped_mask alone
        player.prototyped_mask = 1 << 7;
        assert_eq!(world.tech_tier(0), crate::data::TechTier::None);

        // Mob AI still steps with no living players (Pigman returns home at dusk/night) & Pigman targets nearby Spider
        let pig_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: pig_id,
            x: -40.0,
            z: -40.0,
            kind: SurvivalEntityKind::Pigman {
                brain: crate::ai::MobBrain::new(crate::ai::MobKind::Pigman, -50.0, -40.0),
            },
            alive: true,
        });
        world.players[0].alive = false;
        world.clock.time_in_day = 430.0; // Night
        world.step_tick(1.0 / 30.0, 1.0, &[]);
        let pig = world.entities.iter().find(|e| e.id == pig_id).unwrap();
        assert!(matches!(&pig.kind, SurvivalEntityKind::Pigman { brain } if brain.state == crate::ai::StateGraph::ReturnHome));

        // Spawn Spider next to Pigman during Day -> Pigman aggros on Spider
        world.clock.time_in_day = 10.0;
        let spider_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: spider_id,
            x: -39.0,
            z: -40.0,
            kind: SurvivalEntityKind::Spider {
                brain: crate::ai::MobBrain::new(crate::ai::MobKind::Spider, -39.0, -40.0),
            },
            alive: true,
        });
        world.step_tick(1.0 / 30.0, 1.0, &[]);
        let pig = world.entities.iter().find(|e| e.id == pig_id).unwrap();
        assert!(matches!(&pig.kind, SurvivalEntityKind::Pigman { brain } if brain.aggro));
    }

    #[test]
    fn pigman_does_not_aggro_innocent_player_after_hostile_mob_dies() {
        let mut world = Day1World::new_v06_clearing(707);
        // Clear other mobs so only our test Pigman & Spider exist near player.
        for ent in &mut world.entities {
            if matches!(ent.kind, SurvivalEntityKind::Spider { .. } | SurvivalEntityKind::Pigman { .. } | SurvivalEntityKind::Hound { .. }) {
                ent.alive = false;
            }
        }
        world.players[0].x = 0.0;
        world.players[0].z = 0.0;
        world.players[0].health = tuning::WILSON_HEALTH;
        world.clock.time_in_day = 20.0; // Day

        let pig_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: pig_id,
            x: 1.5,
            z: 0.0,
            kind: SurvivalEntityKind::Pigman {
                brain: crate::ai::MobBrain::new(crate::ai::MobKind::Pigman, 1.5, 0.0),
            },
            alive: true,
        });
        let spider_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: spider_id,
            x: 4.5,
            z: 0.0,
            kind: SurvivalEntityKind::Spider {
                brain: crate::ai::MobBrain::new(crate::ai::MobKind::Spider, 4.5, 0.0),
            },
            alive: true,
        });

        // Step a few ticks so Pigman acquires hostile Spider and becomes aggro.
        for _ in 0..5 {
            world.step_tick(1.0 / 30.0, 1.0, &[]);
        }
        let pig = world.entities.iter().find(|e| e.id == pig_id).unwrap();
        assert!(matches!(&pig.kind, SurvivalEntityKind::Pigman { brain } if brain.aggro && !brain.provoked_by_player));

        // Now Spider dies (e.g. killed by player or external cause) while player stands right beside Pigman!
        world.entities.iter_mut().find(|e| e.id == spider_id).unwrap().alive = false;
        let hp_before = world.players[0].health;
        for _ in 0..90 {
            world.step_tick(1.0 / 30.0, 1.0, &[]);
        }
        let pig = world.entities.iter().find(|e| e.id == pig_id).unwrap();
        assert!(
            matches!(&pig.kind, SurvivalEntityKind::Pigman { brain } if !brain.aggro && !brain.provoked_by_player),
            "unprovoked Pigman must drop aggro when hostile mob target dies"
        );
        assert_eq!(world.players[0].health, hp_before, "innocent player must take zero damage from unprovoked Pigman");

        // Now player provokes the Pigman -> Pigman MUST retaliate!
        world.entities.iter_mut().find(|e| e.id == pig_id).unwrap().x = 1.0;
        world.entities.iter_mut().find(|e| e.id == pig_id).unwrap().z = 0.0;
        world.step_tick(1.0 / 30.0, 1.0, &[SurvivalCommand::AttackEntity { player_slot: 0, entity_id: pig_id }]);
        let pig = world.entities.iter().find(|e| e.id == pig_id).unwrap();
        assert!(matches!(&pig.kind, SurvivalEntityKind::Pigman { brain } if brain.aggro && brain.provoked_by_player));
    }

    #[test]
    fn v07_world_deterministic_worldgen_walkability_road_speed_and_biomes() {
        use opendst_world::worldsim::world_tiles as wt;

        let world_a = Day1World::new_v07_world(1337);
        let world_b = Day1World::new_v07_world(1337);
        assert_eq!(world_a.scenario, SurvivalScenario::V07World);
        assert_eq!(world_a.survival_digest(), world_b.survival_digest());

        let v07 = world_a.v07.as_ref().expect("v07 data present");
        assert_eq!((v07.map_width, v07.map_height), (128, 128));
        // Verify all 7 biome tiles + road + ocean exist on the generated 128x128 continent.
        for tile in [wt::GRASS, wt::FOREST, wt::SAVANNA, wt::ROCKY, wt::MARSH, wt::DECIDUOUS, wt::ROAD, wt::OCEAN_COASTAL, wt::OCEAN_HAZARDOUS] {
            assert!(v07.tiles.contains(&tile), "generated v07 world missing tile {tile}");
        }
        // Verify >= 12u hostile spiderden exclusion around spawn.
        for ent in &world_a.entities {
            if matches!(ent.kind, SurvivalEntityKind::SpiderDen) {
                let dist = distance_sq(ent.x, ent.z, v07.spawn_x, v07.spawn_z).sqrt();
                assert!(dist >= 12.0, "spiderden too close to spawn: {dist}");
            }
        }

        // Verify ROAD=2 grants 1.3x speed bonus and OCEAN blocks movement.
        let mut world = Day1World::new_v07_world(1337);
        let (sx, sz) = (world.players[0].x, world.players[0].z);
        world.v07.as_mut().unwrap().set_tile_at_world(sx, sz, wt::GRASS);
        world.v07.as_mut().unwrap().set_tile_at_world(sx + 4.0, sz, wt::GRASS);
        let x0 = world.players[0].x;
        world.step_tick(1.0 / 30.0, 1.0, &[SurvivalCommand::MoveIntent { player_slot: 0, x: 1.0, z: 0.0 }]);
        let grass_dx = world.players[0].x - x0;

        world.v07.as_mut().unwrap().set_tile_at_world(world.players[0].x, sz, wt::ROAD);
        let x1 = world.players[0].x;
        world.step_tick(1.0 / 30.0, 1.0, &[SurvivalCommand::MoveIntent { player_slot: 0, x: 1.0, z: 0.0 }]);
        let road_dx = world.players[0].x - x1;
        assert!((road_dx / grass_dx - 1.3).abs() < 0.02, "expected 1.3x road speed bonus, got {}", road_dx / grass_dx);

        // Place player adjacent to ocean and try walking into OCEAN_COASTAL -> must stay on walkable land!
        world.v07.as_mut().unwrap().set_tile_at_world(sx + 4.0, sz, wt::OCEAN_COASTAL);
        world.players[0].x = sx + 1.9;
        world.players[0].z = sz;
        for _ in 0..10 {
            world.step_tick(1.0 / 30.0, 1.0, &[SurvivalCommand::MoveIntent { player_slot: 0, x: 1.0, z: 0.0 }]);
        }
        assert!(world.v07.as_ref().unwrap().is_walkable(world.players[0].x, world.players[0].z));
        assert_ne!(world.players[0].current_tile_id, wt::OCEAN_COASTAL);
    }

    #[test]
    fn v07_climate_winter_freeze_warm_and_spring_rain_umbrella() {
        let mut world = Day1World::new_v07_world(1337);
        // Move away from starter firepit, switch to Winter solstice -> temp cools down.
        let (sx, sz) = (world.players[0].x, world.players[0].z);
        for ent in &mut world.entities {
            if matches!(ent.kind, SurvivalEntityKind::Firepit { .. }) {
                ent.x = sx + 40.0;
                ent.z = sz + 40.0;
            }
        }
        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[SurvivalCommand::ScenarioAdvanceClimate { player_slot: 0, season: 1, season_day: 8, rain_rate_u8: 0 }],
        );
        let hud_winter = world.v07_hud_fields(0);
        assert_eq!(hud_winter.season, 1);
        assert!(hud_winter.ambient_temp_c_x10 < 50, "Winter ambient should be cold (< 5.0C), got {}", hud_winter.ambient_temp_c_x10);
        let temp_start = world.players[0].temperature_c;
        for _ in 0..60 {
            world.step_tick(1.0 / 30.0, 8.0, &[]);
        }
        let temp_cooled = world.players[0].temperature_c;
        assert!(temp_cooled < temp_start, "player must cool in Winter away from fire");

        // Equip WinterHat and stand next to lit Firepit -> player warms back up!
        world.players[0].slots[0] = InventorySlot { item: ItemKind::WinterHat, count: 1, uses: 4800, freshness_permille: 0, freshness_remainder: 0.0 };
        world.step_tick(1.0 / 30.0, 1.0, &[SurvivalCommand::UseSlot { player_slot: 0, slot: 0 }]);
        assert_eq!(world.players[0].head_item, ItemKind::WinterHat);
        for ent in &mut world.entities {
            if matches!(ent.kind, SurvivalEntityKind::Firepit { .. }) {
                ent.x = world.players[0].x + 1.0;
                ent.z = world.players[0].z;
            }
        }
        for _ in 0..60 {
            world.step_tick(1.0 / 30.0, 8.0, &[]);
        }
        assert!(world.players[0].temperature_c > temp_cooled, "player must warm beside lit Firepit in Winter");

        // Switch to Spring rain -> wetness rises without umbrella, stays controlled with Umbrella equipped.
        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[SurvivalCommand::ScenarioAdvanceClimate { player_slot: 0, season: 2, season_day: 5, rain_rate_u8: 230 }],
        );
        world.players[0].slots[1] = InventorySlot { item: ItemKind::Umbrella, count: 1, uses: 20, freshness_permille: 0, freshness_remainder: 0.0 };
        world.step_tick(1.0 / 30.0, 1.0, &[SurvivalCommand::UseSlot { player_slot: 0, slot: 1 }]);
        assert_eq!(world.players[0].hands.item, ItemKind::Umbrella);
        let wet_start = world.players[0].wetness;
        for _ in 0..60 {
            world.step_tick(1.0 / 30.0, 4.0, &[]);
        }
        assert!(world.v07_hud_fields(0).rain_rate_u8 > 0);
        assert!(world.players[0].wetness < 35.0 && world.players[0].wetness >= wet_start, "Umbrella keeps wetness below wet threshold");
    }

    #[test]
    fn v07_backpack_container_transfer_and_farm_lifecycle() {
        let mut world = Day1World::new_v07_world(1337);
        // Equip Backpack -> expands 8 slots; fill main 15 slots and verify overflow into backpack!
        world.players[0].slots[0] = InventorySlot { item: ItemKind::Backpack, count: 1, uses: 0, freshness_permille: 0, freshness_remainder: 0.0 };
        world.step_tick(1.0 / 30.0, 1.0, &[SurvivalCommand::UseSlot { player_slot: 0, slot: 0 }]);
        assert_eq!(world.players[0].body_item, ItemKind::Backpack);
        assert_eq!(world.players[0].backpack_slots.len(), 8);
        for s in &mut world.players[0].slots {
            *s = InventorySlot { item: ItemKind::Rocks, count: 40, uses: 0, freshness_permille: 0, freshness_remainder: 0.0 };
        }
        assert_eq!(add_item(&mut world.players[0], ItemKind::Carrot, 5, 0), 0);
        assert_eq!(world.v07_hud_fields(0).backpack_item_count, 5);

        // Move Carrot from backpack slot 15 into starter TreasureChest and back -> atomic zero duplication!
        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[SurvivalCommand::ContainerTransfer { player_slot: 0, container_id: 0, slot: 15, to_container: true }],
        );
        assert_eq!(world.v07_hud_fields(0).backpack_item_count, 0);
        assert_eq!(world.v07_hud_fields(0).chest_item_count, 5);
        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[SurvivalCommand::ContainerTransfer { player_slot: 0, container_id: 0, slot: 0, to_container: false }],
        );
        assert_eq!(world.v07_hud_fields(0).chest_item_count, 0);
        assert_eq!(world.v07_hud_fields(0).backpack_item_count, 5);

        // Farm lifecycle: plant Seeds -> water -> fertilize -> grow to Grown -> harvest Carrot + Seeds!
        world.players[0].slots[0] = InventorySlot { item: ItemKind::Seeds, count: 2, uses: 0, freshness_permille: 1000, freshness_remainder: 0.0 };
        world.players[0].slots[1] = InventorySlot { item: ItemKind::Poop, count: 2, uses: 0, freshness_permille: 0, freshness_remainder: 0.0 };
        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[
                SurvivalCommand::FarmInteract { player_slot: 0, plot_id: 0, action: 0, item_slot: 0 },
                SurvivalCommand::FarmInteract { player_slot: 0, plot_id: 0, action: 1, item_slot: 0 },
                SurvivalCommand::FarmInteract { player_slot: 0, plot_id: 0, action: 2, item_slot: 1 },
            ],
        );
        assert_eq!(world.v07_hud_fields(0).farm_stage, 1);
        for _ in 0..800 {
            world.players[0].hunger = tuning::WILSON_HUNGER;
            world.players[0].health = tuning::WILSON_HEALTH;
            for ent in &mut world.entities {
                if let SurvivalEntityKind::Firepit { fuel, max_fuel } = &mut ent.kind {
                    *fuel = *max_fuel;
                }
            }
            world.step_tick(1.0 / 30.0, 60.0, &[]);
            if world.v07_hud_fields(0).farm_stage == 3 {
                break;
            }
        }
        assert!(world.players[0].alive, "player must stay alive during farm growth test");
        assert_eq!(world.v07_hud_fields(0).farm_stage, 3, "farm plot should reach Ready stage");
        let carrots_before: u16 = world.players[0].slots.iter().chain(world.players[0].backpack_slots.iter())
            .filter(|s| s.item == ItemKind::Carrot).map(|s| s.count).sum();
        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[SurvivalCommand::FarmInteract { player_slot: 0, plot_id: 0, action: 3, item_slot: 0 }],
        );
        let carrots_after: u16 = world.players[0].slots.iter().chain(world.players[0].backpack_slots.iter())
            .filter(|s| s.item == ItemKind::Carrot).map(|s| s.count).sum();
        assert_eq!(carrots_after, carrots_before + 1);
        assert_eq!(world.v07_hud_fields(0).farm_stage, 0);
    }

    #[test]
    fn v07_multiplayer_climate_and_lightning_are_decoupled_per_player() {
        let mut world = Day1World::new_v07_world(1337);
        world.ensure_player(1);
        let (sx, sz) = (world.players[0].x, world.players[0].z);

        // Place player 0 right beside a lit Firepit and place player 1 far away in Winter.
        for ent in &mut world.entities {
            if matches!(ent.kind, SurvivalEntityKind::Firepit { .. }) {
                ent.x = sx + 1.0;
                ent.z = sz;
            }
        }
        world.players[1].x = sx + 60.0;
        world.players[1].z = sz + 60.0;

        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[SurvivalCommand::ScenarioAdvanceClimate {
                player_slot: 0,
                season: 1,
                season_day: 8,
                rain_rate_u8: 0,
            }],
        );

        let p0_start = world.players[0].temperature_c;
        let p1_start = world.players[1].temperature_c;
        for _ in 0..90 {
            world.players[0].hunger = tuning::WILSON_HUNGER;
            world.players[1].hunger = tuning::WILSON_HUNGER;
            world.step_tick(1.0 / 30.0, 8.0, &[]);
        }
        let p0_temp = world.players[0].temperature_c;
        let p1_temp = world.players[1].temperature_c;
        assert!(
            p0_temp > p1_temp + 10.0,
            "player 0 beside Firepit ({p0_temp:.2}C) must stay significantly warmer than distant player 1 ({p1_temp:.2}C)"
        );
        assert!(
            p0_temp >= p0_start - 2.0,
            "player 0 near Firepit must stay warm (start={p0_start:.2}C, end={p0_temp:.2}C)"
        );
        assert!(
            p1_temp < p1_start - 10.0,
            "distant player 1 in Winter must cool independently (start={p1_start:.2}C, end={p1_temp:.2}C)"
        );

        // Spring rain: player 0 equips Umbrella while player 1 has no rain gear -> wetness diverges!
        world.players[0].slots[0] = InventorySlot {
            item: ItemKind::Umbrella,
            count: 1,
            uses: 20,
            freshness_permille: 0,
            freshness_remainder: 0.0,
        };
        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[
                SurvivalCommand::UseSlot { player_slot: 0, slot: 0 },
                SurvivalCommand::ScenarioAdvanceClimate {
                    player_slot: 0,
                    season: 2,
                    season_day: 5,
                    rain_rate_u8: 230,
                },
            ],
        );
        // Move fire away so wetness comparison tests gear decoupling cleanly.
        for ent in &mut world.entities {
            if matches!(ent.kind, SurvivalEntityKind::Firepit { .. }) {
                ent.x = sx - 80.0;
                ent.z = sz - 80.0;
            }
        }
        // Reset health and trigger storm ticks until lightning strikes near player 0.
        world.players[0].health = tuning::WILSON_HEALTH;
        world.players[1].health = tuning::WILSON_HEALTH;
        let mut saw_lightning_hit_p0_only = false;
        for _ in 0..300 {
            world.players[0].hunger = tuning::WILSON_HUNGER;
            world.players[1].hunger = tuning::WILSON_HUNGER;
            let p0_hp_before = world.players[0].health;
            let p1_hp_before = world.players[1].health;
            world.step_tick(1.0 / 30.0, 8.0, &[]);
            if world.players[0].health < p0_hp_before - 5.0 {
                assert!(
                    (world.players[1].health - p1_hp_before).abs() < 0.01,
                    "distant player 1 must not take lightning damage from strike near player 0"
                );
                saw_lightning_hit_p0_only = true;
                break;
            }
        }
        assert!(
            world.players[1].wetness > world.players[0].wetness + 10.0,
            "unprotected player 1 ({:.2}) must get wetter than Umbrella-equipped player 0 ({:.2})",
            world.players[1].wetness,
            world.players[0].wetness
        );
        assert!(
            saw_lightning_hit_p0_only,
            "storm should trigger a lightning strike within radius of player 0 without harming distant player 1"
        );
    }

    #[test]
    fn v07_container_withdraw_preserves_invalid_item_id_without_destroying_slot() {
        let mut world = Day1World::new_v07_world(1337);
        let (px, pz) = (world.players[0].x, world.players[0].z);
        {
            let v07 = world.v07.as_mut().unwrap();
            let chest = &mut v07.climate.containers[0];
            chest.x = px + 1.0;
            chest.z = pz;
            chest.slots[0] = crate::climate::ContainerSlot::non_perishable(300, 3, 20);
            chest.slots[1] = crate::climate::ContainerSlot::non_perishable(250, 2, 20);
        }
        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[
                SurvivalCommand::ContainerTransfer { player_slot: 0, container_id: 0, slot: 0, to_container: false },
                SurvivalCommand::ContainerTransfer { player_slot: 0, container_id: 0, slot: 1, to_container: false },
            ],
        );
        let chest = &world.v07.as_ref().unwrap().climate.containers[0];
        assert_eq!(chest.slots[0].item_id, 300, "out-of-u8 item_id must not be removed");
        assert_eq!(chest.slots[0].count, 3);
        assert_eq!(chest.slots[1].item_id, 250, "unknown ItemKind code must not be removed");
        assert_eq!(chest.slots[1].count, 2);
    }

    #[test]
    fn v08_raid_coop_multiplayer_cas_chest_hound_boss_revival_and_digest() {
        let mut world = Day1World::new_v08_raid_coop(1337);
        world.ensure_player(1);
        assert_eq!(world.players.len(), 2);
        assert!(world.validate_invariants().is_ok());

        // 1. Craft Reviver (1 SpiderGland + 3 CutGrass + 40.0 HP self-cost).
        let hp_before_craft = world.players[0].health;
        let revivers_before = world.players[0]
            .slots
            .iter()
            .filter(|s| s.item == ItemKind::Reviver)
            .map(|s| s.count)
            .sum::<u16>();
        world.step_tick(
            0.0,
            1.0,
            &[SurvivalCommand::CraftRecipe {
                player_slot: 0,
                recipe: CraftRecipe::Reviver,
            }],
        );
        assert!((world.players[0].health - (hp_before_craft - 40.0)).abs() < 1e-3);
        let revivers_after = world.players[0]
            .slots
            .iter()
            .filter(|s| s.item == ItemKind::Reviver)
            .map(|s| s.count)
            .sum::<u16>();
        assert_eq!(revivers_after, revivers_before + 1);

        // 2. Simultaneous CAS conflict on VersionedSharedChest slot 0 (1 Spear).
        let before_totals = world.v08_conservation_totals();
        let chest_ver = world.v08.as_ref().unwrap().shared_chest.version;
        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[
                // Reverse order in slice to verify canonical (target_tick, player_slot, client_seq) sorting!
                SurvivalCommand::ContainerCasOp {
                    player_slot: 1,
                    target_tick: 1,
                    client_seq: 1,
                    client_op_id: 202,
                    container_id: 1,
                    slot: 0,
                    op_kind: 1, // Withdraw
                    item_kind: ItemKind::Spear as u8,
                    count: 1,
                    expected_version: chest_ver,
                },
                SurvivalCommand::ContainerCasOp {
                    player_slot: 0,
                    target_tick: 1,
                    client_seq: 1,
                    client_op_id: 101,
                    container_id: 1,
                    slot: 0,
                    op_kind: 1, // Withdraw
                    item_kind: ItemKind::Spear as u8,
                    count: 1,
                    expected_version: chest_ver,
                },
            ],
        );
        let v08 = world.v08.as_ref().unwrap();
        assert_eq!(v08.shared_chest.version, chest_ver + 1);
        assert_eq!(v08.cas_commits, 1);
        assert_eq!(v08.conflicts_arbitrated, 1);
        assert_eq!(v08.items_duplicated, 0);
        assert!(v08.conservation_ok);
        assert_eq!(world.v08_conservation_totals(), before_totals);
        assert!(v08.last_cas_by_player.get(&0).unwrap().accepted);
        assert!(!v08.last_cas_by_player.get(&1).unwrap().accepted);

        // 3. Trigger Hound wave immediately, kill all hounds, verify Deerclops auto-spawns.
        world.step_tick(
            1.0 / 30.0,
            8.0,
            &[SurvivalCommand::ScenarioRaidTrigger {
                player_slot: 0,
                action: 0,
                target_slot: 0,
            }],
        );
        for _ in 0..160 {
            world.step_tick(1.0 / 30.0, 8.0, &[]);
            if !world.v08.as_ref().unwrap().hound_scheduler.active_hounds.is_empty()
                && world.v08.as_ref().unwrap().hound_scheduler.pending_spawns.is_empty()
            {
                break;
            }
        }
        assert!(
            !world.v08.as_ref().unwrap().hound_scheduler.active_hounds.is_empty(),
            "hound wave must spawn active hounds"
        );
        // Move P1 to each hound and slay them.
        loop {
            let next_hound = world
                .v08
                .as_ref()
                .unwrap()
                .hound_scheduler
                .active_hounds
                .iter()
                .find(|h| h.alive)
                .map(|h| (h.hound_id, h.x, h.z));
            let Some((hid, hx, hz)) = next_hound else { break; };
            world.players[0].x = hx + 1.0;
            world.players[0].z = hz;
            world.players[0].health = tuning::WILSON_HEALTH;
            world.players[0].attack_cooldown_s = 0.0;
            world.players[0].hands = InventorySlot {
                item: ItemKind::Spear,
                count: 1,
                uses: 150,
                freshness_permille: 0,
                freshness_remainder: 0.0,
            };
            world.step_tick(
                1.0 / 30.0,
                8.0,
                &[SurvivalCommand::AttackEntity {
                    player_slot: 0,
                    entity_id: hid,
                }],
            );
        }
        world.step_tick(1.0 / 30.0, 8.0, &[]);
        assert!(world.v08.as_ref().unwrap().hound_scheduler.total_waves_cleared >= 1);
        assert!(world.v08.as_ref().unwrap().deerclops_spawned);
        assert!(world.v08.as_ref().unwrap().deerclops.is_some());

        // 4. Ghost state + Telltale Heart (Reviver) 6.0s co-op revival.
        world.players[0].x = 0.0;
        world.players[0].z = 0.0;
        world.players[0].sanity = 80.0;
        world.players[0].freeze_timer_s = 0.0;
        world.players[0].sleep_timer_s = 0.0;
        world.players[1].x = 1.5;
        world.players[1].z = 0.0;
        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[SurvivalCommand::ScenarioRaidTrigger {
                player_slot: 0,
                action: 4,
                target_slot: 1,
            }],
        );
        assert_eq!(world.players[1].life_state, crate::bosses::PlayerLifeState::Ghost);
        assert!(!world.players[1].alive);
        // Ghost player must appear in AOI net entities with prefab_id 77!
        assert!(world
            .iter_net_entities()
            .iter()
            .any(|e| e.entity_id == world.players[1].entity_id && e.prefab_id == 77));

        // Keep Deerclops far away while stepping 6.2s of revival channel.
        if let Some(dc) = world.v08.as_mut().unwrap().deerclops.as_mut() {
            dc.x = 50.0;
            dc.z = 50.0;
        }
        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[SurvivalCommand::ReviveInteract {
                player_slot: 0,
                mode: 0,
                target_id: 1,
            }],
        );
        assert!(
            world.v08.as_ref().unwrap().revival_manager.active_channels.contains_key(&0),
            "Telltale Heart channel must start for thawed living reviver"
        );
        for _ in 0..190 {
            world.step_tick(1.0 / 30.0, 1.0, &[]);
        }
        assert!(world.players[1].alive);
        assert_eq!(world.players[1].life_state, crate::bosses::PlayerLifeState::Alive);
        assert!((world.players[1].health - 50.0).abs() < 1e-3);
        assert!((world.players[1].health_penalty - 0.125).abs() < 1e-4);
        assert!(world.players[0].sanity > 140.0, "reviver must receive +80 sanity bonus");
        assert_eq!(world.v08.as_ref().unwrap().revival_count, 1);
        assert_eq!(world.v08.as_ref().unwrap().last_revive_method, 1);

        // 5. Co-op Deerclops kill by BOTH P1 and P2 + DeerclopsEyeball loot.
        let dc_id = world.v08.as_ref().unwrap().deerclops.as_ref().unwrap().entity_id;
        world.v08.as_mut().unwrap().deerclops.as_mut().unwrap().x = 2.0;
        world.v08.as_mut().unwrap().deerclops.as_mut().unwrap().z = 0.0;
        world.players[0].x = 0.0;
        world.players[0].z = 0.0;
        world.players[1].x = 4.0;
        world.players[1].z = 0.0;
        while !world.v08.as_ref().unwrap().deerclops_slain {
            for p in &mut world.players {
                p.health = p.effective_max_health();
                p.attack_cooldown_s = 0.0;
                p.freeze_timer_s = 0.0;
                p.hands = InventorySlot {
                    item: ItemKind::Spear,
                    count: 1,
                    uses: 150,
                    freshness_permille: 0,
                    freshness_remainder: 0.0,
                };
            }
            world.step_tick(
                1.0 / 30.0,
                1.0,
                &[
                    SurvivalCommand::AttackEntity { player_slot: 0, entity_id: dc_id },
                    SurvivalCommand::AttackEntity { player_slot: 1, entity_id: dc_id },
                ],
            );
        }
        assert!(world.players[0].boss_damage_dealt > 0.0);
        assert!(world.players[1].boss_damage_dealt > 0.0);
        let eyeball_pos = world
            .entities
            .iter()
            .find_map(|e| {
                if e.alive {
                    if let SurvivalEntityKind::GroundItem {
                        item: ItemKind::DeerclopsEyeball,
                        ..
                    } = e.kind
                    {
                        return Some((e.x, e.z));
                    }
                }
                None
            })
            .expect("slain Deerclops must drop DeerclopsEyeball");
        world.players[0].x = eyeball_pos.0;
        world.players[0].z = eyeball_pos.1;
        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[SurvivalCommand::SmartAction { player_slot: 0 }],
        );
        assert!(world.v08.as_ref().unwrap().deerclops_eyeball_looted);

        // 6. Digest sensitivity across v0.8 fields.
        let d1 = world.survival_digest();
        world.v08.as_mut().unwrap().revival_count += 1;
        let d2 = world.survival_digest();
        assert_ne!(d1, d2, "v0.8 state changes must change Schema v6 survival_digest");
    }

    #[test]
    fn v08_boss_armor_break_overflows_excess_damage_into_health() {
        let mut world = Day1World::new_v08_raid_coop(2081);
        world.players[0].x = 0.0;
        world.players[0].z = 0.0;
        world.players[0].health = 150.0;
        world.players[0].body_item = ItemKind::ArmorWood;
        world.players[0].body_uses = 1;

        // Place Deerclops directly in melee range in IceSwipeHit state facing player 0 (75.0 raw dmg).
        let mut dc = crate::bosses::DeerclopsStateGraph::new(20_001, 2.0, 0.0);
        dc.facing_rad = std::f32::consts::PI; // facing -X towards (0, 0)
        dc.state = crate::bosses::DeerclopsState::IceSwipeHit;
        dc.state_timer_s = 0.0;
        world.v08.as_mut().unwrap().deerclops = Some(dc);
        world.v08.as_mut().unwrap().deerclops_spawned = true;

        world.step_tick(1.0 / 30.0, 1.0, &[]);

        assert_eq!(world.players[0].body_uses, 0, "1-durability ArmorWood must break");
        assert_eq!(world.players[0].body_item, ItemKind::None, "broken armor must unequip");
        assert!(
            (world.players[0].health - 76.0).abs() < 1e-3,
            "1-durability ArmorWood must absorb only 1 dmg and overflow 74.0 dmg into health (got {})",
            world.players[0].health
        );

        // Now verify Bearger 175.0 swipe against 1-durability ArmorWood overflows 174.0 into health!
        world.v08.as_mut().unwrap().deerclops = None;
        world.players[0].health = 150.0;
        world.players[0].body_item = ItemKind::ArmorWood;
        world.players[0].body_uses = 1;
        let mut bg = crate::bosses::BeargerStateGraph::new(20_002, 2.0, 0.0, 2081);
        bg.state = crate::bosses::BeargerState::SwipeAttack;
        world.v08.as_mut().unwrap().bearger = Some(bg);

        world.step_tick(1.0 / 30.0, 1.0, &[]);

        assert_eq!(world.players[0].body_uses, 0);
        assert_eq!(world.players[0].body_item, ItemKind::None);
        assert_eq!(world.players[0].health, 0.0);
        assert!(!world.players[0].alive);
        assert_eq!(world.players[0].life_state, crate::bosses::PlayerLifeState::Ghost);
    }

    #[test]
    fn v08_step_tick_preserves_caller_command_order_and_server_target_tick() {
        // Part A: Verify step_tick respects caller's canonical command order instead of re-sorting by player_slot.
        let mut world = Day1World::new_v08_raid_coop(2082);
        world.ensure_player(1);
        world.players[0].x = 0.0;
        world.players[0].z = 0.0;
        world.players[1].x = 0.0;
        world.players[1].z = 0.0;
        for p in &mut world.players {
            for s in &mut p.slots {
                *s = InventorySlot::default();
            }
        }
        let ground_id = world.allocate_entity_id();
        world.entities.push(world_ground(ground_id, 0.2, 0.0, ItemKind::RedGem, 1, 0));

        // Caller passes player_slot 1 BEFORE player_slot 0; player 1 must execute first and pick up the RedGem.
        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[
                SurvivalCommand::SmartAction { player_slot: 1 },
                SurvivalCommand::SmartAction { player_slot: 0 },
            ],
        );
        assert!(
            has_item(&world.players[1], ItemKind::RedGem, 1),
            "player_slot 1 passed first by caller must execute before player_slot 0"
        );
        assert!(
            !has_item(&world.players[0], ItemKind::RedGem, 1),
            "player_slot 0 must not preempt player_slot 1 when caller ordered slot 1 first"
        );

        // Part B: Verify forged target_tick = 0 on ContainerCasOp CANNOT preempt peer slot 0 in CAS resolution.
        world.tick = 100;
        let chest_ver = world.v08.as_ref().unwrap().shared_chest.version;
        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[
                SurvivalCommand::ContainerCasOp {
                    player_slot: 1,
                    target_tick: 0, // forged client tick trying to jump ahead of slot 0!
                    client_seq: 1,
                    client_op_id: 9001,
                    container_id: 1,
                    slot: 0,
                    op_kind: 1, // Withdraw Spear
                    item_kind: ItemKind::Spear as u8,
                    count: 1,
                    expected_version: chest_ver,
                },
                SurvivalCommand::ContainerCasOp {
                    player_slot: 0,
                    target_tick: 100,
                    client_seq: 1,
                    client_op_id: 9000,
                    container_id: 1,
                    slot: 0,
                    op_kind: 1, // Withdraw Spear
                    item_kind: ItemKind::Spear as u8,
                    count: 1,
                    expected_version: chest_ver,
                },
            ],
        );
        let v08 = world.v08.as_ref().unwrap();
        assert!(
            v08.last_cas_by_player.get(&0).is_some_and(|c| c.accepted),
            "slot 0 must win canonical CAS order at authoritative tick"
        );
        assert!(
            v08.last_cas_by_player.get(&1).is_some_and(|c| !c.accepted
                && c.conflict_reason == crate::bosses::ContainerConflictReason::VersionMismatch as u8),
            "slot 1 with forged target_tick=0 must lose with VersionMismatch"
        );
    }

    #[test]
    fn v08_cas_chest_preserves_uses_and_freshness_without_free_repair_or_unspoil() {
        let mut world = Day1World::new_v08_raid_coop(2083);
        for s in &mut world.players[0].slots {
            *s = InventorySlot::default();
        }
        world.players[0].slots[0] = InventorySlot {
            item: ItemKind::Spear,
            count: 1,
            uses: 42,
            freshness_permille: 0,
            freshness_remainder: 0.0,
        };
        world.players[0].slots[1] = InventorySlot {
            item: ItemKind::Meat,
            count: 1,
            uses: 0,
            freshness_permille: 350,
            freshness_remainder: 0.0,
        };

        let ver0 = world.v08.as_ref().unwrap().shared_chest.version;
        let digest_before = world.survival_digest();

        // Deposit damaged Spear (uses=42) into empty chest slot 5.
        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[SurvivalCommand::ContainerCasOp {
                player_slot: 0,
                target_tick: 1,
                client_seq: 1,
                client_op_id: 501,
                container_id: 1,
                slot: 5,
                op_kind: 0, // Deposit
                item_kind: ItemKind::Spear as u8,
                count: 1,
                expected_version: ver0,
            }],
        );
        let ver1 = world.v08.as_ref().unwrap().shared_chest.version;
        assert_eq!(ver1, ver0 + 1);
        assert_eq!(world.v08.as_ref().unwrap().shared_chest.slots[5].uses, 42);

        // Deposit stale Meat (freshness_permille=350) into empty chest slot 6.
        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[SurvivalCommand::ContainerCasOp {
                player_slot: 0,
                target_tick: 2,
                client_seq: 2,
                client_op_id: 502,
                container_id: 1,
                slot: 6,
                op_kind: 0, // Deposit
                item_kind: ItemKind::Meat as u8,
                count: 1,
                expected_version: ver1,
            }],
        );
        let ver2 = world.v08.as_ref().unwrap().shared_chest.version;
        assert_eq!(ver2, ver1 + 1);
        assert_eq!(world.v08.as_ref().unwrap().shared_chest.slots[6].freshness_permille, 350);

        // Digest must change when chest slot uses/freshness change.
        let digest_stored = world.survival_digest();
        assert_ne!(digest_before, digest_stored);
        let mut mutated = world.clone();
        mutated.v08.as_mut().unwrap().shared_chest.slots[5].uses = 41;
        assert_ne!(digest_stored, mutated.survival_digest());
        mutated.v08.as_mut().unwrap().shared_chest.slots[5].uses = 42;
        mutated.v08.as_mut().unwrap().shared_chest.slots[6].freshness_permille = 349;
        assert_ne!(digest_stored, mutated.survival_digest());

        // Withdraw Spear (slot 5) and Meat (slot 6) back into player 0 inventory.
        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[SurvivalCommand::ContainerCasOp {
                player_slot: 0,
                target_tick: 3,
                client_seq: 3,
                client_op_id: 503,
                container_id: 1,
                slot: 5,
                op_kind: 1, // Withdraw
                item_kind: ItemKind::Spear as u8,
                count: 1,
                expected_version: ver2,
            }],
        );
        let ver3 = world.v08.as_ref().unwrap().shared_chest.version;
        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[SurvivalCommand::ContainerCasOp {
                player_slot: 0,
                target_tick: 4,
                client_seq: 4,
                client_op_id: 504,
                container_id: 1,
                slot: 6,
                op_kind: 1, // Withdraw
                item_kind: ItemKind::Meat as u8,
                count: 1,
                expected_version: ver3,
            }],
        );

        let spear_slot = world.players[0]
            .slots
            .iter()
            .find(|s| s.item == ItemKind::Spear && s.count == 1)
            .expect("withdrawn Spear must be in player inventory");
        let meat_slot = world.players[0]
            .slots
            .iter()
            .find(|s| s.item == ItemKind::Meat && s.count == 1)
            .expect("withdrawn Meat must be in player inventory");
        assert_eq!(spear_slot.uses, 42, "Spear uses must be preserved (zero free repair)");
        assert_eq!(
            meat_slot.freshness_permille, 350,
            "Meat freshness_permille must be preserved (zero free unspoil)"
        );
    }

    #[test]
    fn v08_freeze_and_sleep_block_cookpot_use_transfer_and_farm_handlers() {
        // Test all 4 gated handlers under freeze_timer_s > 0 and sleep_timer_s > 0.
        let mut world = Day1World::new_v07_world(2084);
        world.players[0].x = 0.0;
        world.players[0].z = 0.0;
        world.players[0].hunger = 50.0;
        world.players[0].slots[0] = InventorySlot {
            item: ItemKind::Berries,
            count: 3,
            uses: 0,
            freshness_permille: 1000,
            freshness_remainder: 0.0,
        };
        world.players[0].slots[1] = InventorySlot {
            item: ItemKind::Log,
            count: 2,
            uses: 0,
            freshness_permille: 0,
            freshness_remainder: 0.0,
        };
        world.players[0].slots[2] = InventorySlot {
            item: ItemKind::Seeds,
            count: 2,
            uses: 0,
            freshness_permille: 0,
            freshness_remainder: 0.0,
        };
        let cp_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: cp_id,
            x: 1.0,
            z: 0.0,
            kind: SurvivalEntityKind::Cookpot {
                slots: [ItemKind::None; 4],
                cook_timer: 0.0,
                cook_duration_s: 0.0,
                cook_result: ItemKind::None,
            },
            alive: true,
        });
        let container_id = world.allocate_container(crate::climate::ContainerKind::TreasureChest, 1.5, 0.0);
        let plot_id = world.allocate_farm_plot(-1.5, 0.0);

        for (freeze, sleep) in [(5.0_f32, 0.0_f32), (0.0_f32, 5.0_f32)] {
            world.players[0].freeze_timer_s = freeze;
            world.players[0].sleep_timer_s = sleep;
            world.players[0].hunger = 50.0;
            world.step_tick(
                1.0 / 30.0,
                1.0,
                &[
                    SurvivalCommand::CookpotInsert { player_slot: 0, slot: 0 },
                    SurvivalCommand::UseSlot { player_slot: 0, slot: 0 },
                    SurvivalCommand::ContainerTransfer {
                        player_slot: 0,
                        container_id,
                        slot: 1,
                        to_container: true,
                    },
                    SurvivalCommand::FarmInteract {
                        player_slot: 0,
                        plot_id,
                        action: 0, // Till/plant
                        item_slot: 2,
                    },
                ],
            );
            assert_eq!(world.players[0].slots[0].count, 3, "frozen/asleep player cannot cookpot_insert or eat");
            assert_eq!(world.players[0].slots[1].count, 2, "frozen/asleep player cannot container_transfer");
            assert_eq!(world.players[0].slots[2].count, 2, "frozen/asleep player cannot farm_interact");
            let v07 = world.v07.as_ref().unwrap();
            let chest = v07.climate.containers.iter().find(|c| c.id == container_id).unwrap();
            assert!(chest.slots.iter().all(|s| s.item_id == 0), "container must remain untouched");
            let plot = v07.climate.farm_plots.iter().find(|p| p.id == plot_id).unwrap();
            assert_eq!(plot.stage as u8, 0, "farm plot must remain untouched");
        }
    }

    #[test]
    fn v08_non_raid_container_cas_item_emits_explicit_conflict() {
        let mut world = Day1World::new_v08_raid_coop(2085);
        let ver = world.v08.as_ref().unwrap().shared_chest.version;
        let before_conflicts = world.v08.as_ref().unwrap().conflicts_arbitrated;

        // ItemKind::Twigs is valid in wire range 1..=53 but is NOT a raid chest item (to_raid_item() == None).
        world.step_tick(
            1.0 / 30.0,
            1.0,
            &[SurvivalCommand::ContainerCasOp {
                player_slot: 0,
                target_tick: 1,
                client_seq: 1,
                client_op_id: 7777,
                container_id: 1,
                slot: 5,
                op_kind: 0, // Deposit
                item_kind: ItemKind::Twigs as u8,
                count: 1,
                expected_version: ver,
            }],
        );

        let v08 = world.v08.as_ref().unwrap();
        assert_eq!(v08.shared_chest.version, ver, "chest version must not advance on invalid item");
        assert_eq!(v08.conflicts_arbitrated, before_conflicts + 1);
        let outcome = v08
            .last_cas_by_player
            .get(&0)
            .expect("non-raid ContainerCasOp must emit explicit conflict outcome");
        assert_eq!(outcome.client_op_id, 7777);
        assert!(!outcome.accepted);
        assert_ne!(outcome.conflict_reason, 0, "conflict reason must be non-zero");
        assert_eq!(
            outcome.conflict_reason,
            crate::bosses::ContainerConflictReason::SlotItemMismatch as u8
        );
        assert_eq!(outcome.server_version, ver);
    }
}
