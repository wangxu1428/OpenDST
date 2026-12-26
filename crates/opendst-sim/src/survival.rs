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
    V09CavesMaster = 4,
    V09CavesUnder = 5,
    V10Parity = 6,
    V21RosterBosses = 7,
    V22EcoRuins = 8,
    V23OceanLunar = 9,
    FullDst = 10,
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
    Lightbulb = 54,
    Lantern = 55,
    MinerHat = 56,
    BatWing = 57,
    Guano = 58,
    Wormlight = 59,
    Nitre = 60,
    Marble = 61,
    Lighter = 62,
    AbigailFlower = 63,
    Gears = 64,
    BookHorticulture = 65,
    ElectricalDoodad = 66,
    TopHat = 67,
    FootballHat = 68,
    HamBat = 69,
    ArmorMarble = 70,
    NightSword = 71,
    ArmorSanity = 72,
    PanFlute = 73,
    LivingLog = 74,
    NightmareFuel = 75,
    Papyrus = 76,
    CutReeds = 77,
    Mandrake = 78,
    Rabbit = 79,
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
            54 => Self::Lightbulb,
            55 => Self::Lantern,
            56 => Self::MinerHat,
            57 => Self::BatWing,
            58 => Self::Guano,
            59 => Self::Wormlight,
            60 => Self::Nitre,
            61 => Self::Marble,
            62 => Self::Lighter,
            63 => Self::AbigailFlower,
            64 => Self::Gears,
            65 => Self::BookHorticulture,
            66 => Self::ElectricalDoodad,
            67 => Self::TopHat,
            68 => Self::FootballHat,
            69 => Self::HamBat,
            70 => Self::ArmorMarble,
            71 => Self::NightSword,
            72 => Self::ArmorSanity,
            73 => Self::PanFlute,
            74 => Self::LivingLog,
            75 => Self::NightmareFuel,
            76 => Self::Papyrus,
            77 => Self::CutReeds,
            78 => Self::Mandrake,
            79 => Self::Rabbit,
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
            | Self::BlueGem | Self::Lightbulb | Self::Nitre | Self::Marble
            | Self::Gears | Self::ElectricalDoodad | Self::NightmareFuel | Self::Papyrus
            | Self::CutReeds => 40,
            Self::Log | Self::Boards | Self::Poop | Self::BatWing | Self::Guano
            | Self::LivingLog => 20,
            Self::BeargerFur | Self::Wormlight | Self::Mandrake | Self::Rabbit => 10,
            Self::Axe | Self::Pickaxe | Self::Torch | Self::Spear | Self::ArmorWood
            | Self::ArmorGrass | Self::WinterHat | Self::BeefaloHat | Self::EarmuffsHat
            | Self::StrawHat | Self::Umbrella | Self::RainHat | Self::RainCoat
            | Self::HeatRock | Self::Backpack | Self::DeerclopsEyeball | Self::Reviver
            | Self::Lantern | Self::MinerHat | Self::Lighter | Self::AbigailFlower
            | Self::BookHorticulture | Self::TopHat | Self::FootballHat | Self::HamBat
            | Self::ArmorMarble | Self::NightSword | Self::ArmorSanity | Self::PanFlute => 1,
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
            Self::Lightbulb => 78,
            Self::Lantern => 79,
            Self::MinerHat => 80,
            Self::BatWing => 81,
            Self::Guano => 82,
            Self::Wormlight => 83,
            Self::Nitre => 84,
            Self::Marble => 85,
            Self::Lighter => 96,
            Self::AbigailFlower => 97,
            Self::Gears => 98,
            Self::BookHorticulture => 99,
            Self::ElectricalDoodad => 100,
            Self::TopHat => 101,
            Self::FootballHat => 102,
            Self::HamBat => 103,
            Self::ArmorMarble => 104,
            Self::NightSword => 105,
            Self::ArmorSanity => 106,
            Self::PanFlute => 107,
            Self::LivingLog => 108,
            Self::NightmareFuel => 109,
            Self::Papyrus => 110,
            Self::CutReeds => 111,
            Self::Mandrake => 112,
            Self::Rabbit => 113,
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
            Self::Lightbulb => "lightbulb",
            Self::Lantern => "lantern",
            Self::MinerHat => "minerhat",
            Self::BatWing => "batwing",
            Self::Guano => "guano",
            Self::Wormlight => "wormlight",
            Self::Nitre => "nitre",
            Self::Marble => "marble",
            Self::Lighter => "lighter",
            Self::AbigailFlower => "abigail_flower",
            Self::Gears => "gears",
            Self::BookHorticulture => "book_horticulture",
            Self::ElectricalDoodad => "transistor",
            Self::TopHat => "tophat",
            Self::FootballHat => "footballhat",
            Self::HamBat => "hambat",
            Self::ArmorMarble => "armormarble",
            Self::NightSword => "nightsword",
            Self::ArmorSanity => "armorsanity",
            Self::PanFlute => "panflute",
            Self::LivingLog => "livinglog",
            Self::NightmareFuel => "nightmarefuel",
            Self::Papyrus => "papyrus",
            Self::CutReeds => "cutreeds",
            Self::Mandrake => "mandrake",
            Self::Rabbit => "rabbit",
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
    Lantern = 23,
    MinerHat = 24,
    ElectricalDoodad = 25,
    ResearchLab2 = 26,
    ResearchLab4 = 27,
    TopHat = 28,
    FootballHat = 29,
    HamBat = 30,
    ArmorMarble = 31,
    Tent = 32,
    NightSword = 33,
    ArmorSanity = 34,
    PanFlute = 35,
    BookHorticulture = 36,
});

impl CraftRecipe {
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Axe),
            2 => Some(Self::Campfire),
            3 => Some(Self::Pickaxe),
            4 => Some(Self::Torch),
            5 => Some(Self::ArmorGrass),
            6 => Some(Self::ResearchLab),
            7 => Some(Self::Firepit),
            8 => Some(Self::Rope),
            9 => Some(Self::Boards),
            10 => Some(Self::CutStone),
            11 => Some(Self::Spear),
            12 => Some(Self::ArmorWood),
            13 => Some(Self::Cookpot),
            14 => Some(Self::Backpack),
            15 => Some(Self::WinterHat),
            16 => Some(Self::BeefaloHat),
            17 => Some(Self::Umbrella),
            18 => Some(Self::HeatRock),
            19 => Some(Self::TreasureChest),
            20 => Some(Self::IceBox),
            21 => Some(Self::FarmPlot),
            22 => Some(Self::Reviver),
            23 => Some(Self::Lantern),
            24 => Some(Self::MinerHat),
            25 => Some(Self::ElectricalDoodad),
            26 => Some(Self::ResearchLab2),
            27 => Some(Self::ResearchLab4),
            28 => Some(Self::TopHat),
            29 => Some(Self::FootballHat),
            30 => Some(Self::HamBat),
            31 => Some(Self::ArmorMarble),
            32 => Some(Self::Tent),
            33 => Some(Self::NightSword),
            34 => Some(Self::ArmorSanity),
            35 => Some(Self::PanFlute),
            36 => Some(Self::BookHorticulture),
            _ => None,
        }
    }

    pub const fn canonical_name(self) -> &'static str {
        match self {
            Self::Axe => "axe",
            Self::Campfire => "campfire",
            Self::Pickaxe => "pickaxe",
            Self::Torch => "torch",
            Self::ArmorGrass => "armorgrass",
            Self::ResearchLab => "researchlab",
            Self::Firepit => "firepit",
            Self::Rope => "rope",
            Self::Boards => "boards",
            Self::CutStone => "cutstone",
            Self::Spear => "spear",
            Self::ArmorWood => "armorwood",
            Self::Cookpot => "cookpot",
            Self::Backpack => "backpack",
            Self::WinterHat => "winterhat",
            Self::BeefaloHat => "beefalohat",
            Self::Umbrella => "umbrella",
            Self::HeatRock => "heatrock",
            Self::TreasureChest => "treasurechest",
            Self::IceBox => "icebox",
            Self::FarmPlot => "farmplot",
            Self::Reviver => "reviver",
            Self::Lantern => "lantern",
            Self::MinerHat => "minerhat",
            Self::ElectricalDoodad => "electricaldoodad",
            Self::ResearchLab2 => "researchlab2",
            Self::ResearchLab4 => "researchlab4",
            Self::TopHat => "tophat",
            Self::FootballHat => "footballhat",
            Self::HamBat => "hambat",
            Self::ArmorMarble => "armormarble",
            Self::Tent => "tent",
            Self::NightSword => "nightsword",
            Self::ArmorSanity => "armorsanity",
            Self::PanFlute => "panflute",
            Self::BookHorticulture => "bookhorticulture",
        }
    }

    pub const fn canonical_name_for_code(code: u8) -> Option<&'static str> {
        match Self::from_code(code) {
            Some(recipe) => Some(recipe.canonical_name()),
            None => None,
        }
    }

    pub const fn tech_tier(self) -> crate::data::TechTier {
        match self {
            Self::Axe | Self::Campfire | Self::Pickaxe | Self::Torch | Self::ArmorGrass
            | Self::ResearchLab | Self::Firepit | Self::Reviver => crate::data::TechTier::None,
            Self::Rope | Self::Boards | Self::CutStone | Self::Spear | Self::ArmorWood
            | Self::Cookpot | Self::Backpack | Self::WinterHat | Self::BeefaloHat
            | Self::Umbrella | Self::HeatRock | Self::TreasureChest | Self::IceBox
            | Self::FarmPlot | Self::Lantern | Self::MinerHat
            | Self::ElectricalDoodad | Self::ResearchLab2 | Self::ResearchLab4
            | Self::BookHorticulture => crate::data::TechTier::ScienceOne,
            Self::TopHat | Self::FootballHat | Self::HamBat | Self::ArmorMarble | Self::Tent => {
                crate::data::TechTier::ScienceTwo
            }
            Self::NightSword | Self::ArmorSanity | Self::PanFlute => {
                crate::data::TechTier::MagicOne
            }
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
    EnterCave = 15,
    ExitCave = 16,
    PickFlowerCave = 17,
    MineCaveBoulder = 18,
    SleepTent = 19,
});

numeric_enum!(AudioEventKind {
    Swing = 1,
    Hit = 2,
    Chop = 3,
    Mine = 4,
    Prototype = 5,
    CookFinish = 6,
    PhaseChange = 7,
    Thunder = 8,
    BossRoar = 9,
    PerkProc = 10,
});

/// Bounded deterministic simulation audio hook event (never couples sim to audio hardware).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AudioEvent {
    pub tick: u64,
    pub kind: AudioEventKind,
    pub entity_id: u32,
    pub x: f32,
    pub z: f32,
}

pub const V10_AUDIO_RING_CAPACITY: usize = 64;
pub const V10_REVEAL_CHUNK_GRID: usize = 16;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct V10ParityData {
    pub revealed_chunks: [u64; 4],
    pub audio_events: std::collections::VecDeque<AudioEvent>,
    pub audio_events_emitted: u32,
    pub last_audio_event_kind: u8,
    pub characters_verified_mask: u8,
    pub anim_state_transitions: u32,
    pub wickerbottom_book_uses: u16,
    pub panflute_used: bool,
    pub tent_blocked_wickerbottom: bool,
    pub prototype_sanity_bonus_awarded: f32,
    pub rabbits_spawned_by_magic_prototyper: u32,
    pub mob_sleep_timers: std::collections::BTreeMap<u32, f32>,
    pub last_phase: DayPhase,
}

impl Default for V10ParityData {
    fn default() -> Self {
        Self {
            revealed_chunks: [0u64; 4],
            audio_events: std::collections::VecDeque::with_capacity(V10_AUDIO_RING_CAPACITY),
            audio_events_emitted: 0,
            last_audio_event_kind: 0,
            characters_verified_mask: 0,
            anim_state_transitions: 0,
            wickerbottom_book_uses: 0,
            panflute_used: false,
            tent_blocked_wickerbottom: false,
            prototype_sanity_bonus_awarded: 0.0,
            rabbits_spawned_by_magic_prototyper: 0,
            mob_sleep_timers: std::collections::BTreeMap::new(),
            last_phase: DayPhase::Day,
        }
    }
}

impl V10ParityData {
    pub fn push_audio_event(&mut self, tick: u64, kind: AudioEventKind, entity_id: u32, x: f32, z: f32) {
        if self.audio_events.len() >= V10_AUDIO_RING_CAPACITY {
            self.audio_events.pop_front();
        }
        self.audio_events.push_back(AudioEvent { tick, kind, entity_id, x, z });
        self.audio_events_emitted = self.audio_events_emitted.saturating_add(1);
        self.last_audio_event_kind = kind as u8;
    }

    pub fn reveal_around_world_pos(&mut self, x: f32, z: f32, map_width: u32, map_height: u32, tile_scale: f32) {
        if map_width == 0 || map_height == 0 || !tile_scale.is_finite() || tile_scale <= 0.0 {
            return;
        }
        let half_w = (map_width as f32) * tile_scale * 0.5;
        let half_h = (map_height as f32) * tile_scale * 0.5;
        let tx = ((x + half_w) / tile_scale).floor().clamp(0.0, (map_width - 1) as f32) as usize;
        let tz = ((z + half_h) / tile_scale).floor().clamp(0.0, (map_height - 1) as f32) as usize;
        let cw = (map_width as usize / V10_REVEAL_CHUNK_GRID).max(1);
        let ch = (map_height as usize / V10_REVEAL_CHUNK_GRID).max(1);
        let cx = (tx / cw).min(V10_REVEAL_CHUNK_GRID - 1) as isize;
        let cz = (tz / ch).min(V10_REVEAL_CHUNK_GRID - 1) as isize;
        for dz in -1isize..=1 {
            for dx in -1isize..=1 {
                let nx = cx + dx;
                let nz = cz + dz;
                if (0..V10_REVEAL_CHUNK_GRID as isize).contains(&nx)
                    && (0..V10_REVEAL_CHUNK_GRID as isize).contains(&nz)
                {
                    let bit = (nz as usize) * V10_REVEAL_CHUNK_GRID + (nx as usize);
                    self.revealed_chunks[bit / 64] |= 1u64 << (bit % 64);
                }
            }
        }
    }

    pub fn revealed_chunks_count(&self) -> u16 {
        self.revealed_chunks.iter().map(|w| w.count_ones() as u16).sum()
    }

    pub fn validate_invariants(&self) -> Result<(), String> {
        if self.audio_events.len() > V10_AUDIO_RING_CAPACITY {
            return Err("v10 audio_events exceeds ring capacity".into());
        }
        if self.last_audio_event_kind > 10 || self.characters_verified_mask > 0x3F {
            return Err("v10 invalid audio kind or character verification mask".into());
        }
        if !self.prototype_sanity_bonus_awarded.is_finite() || self.prototype_sanity_bonus_awarded < 0.0 {
            return Err("v10 invalid prototype_sanity_bonus_awarded".into());
        }
        for (&id, &t) in &self.mob_sleep_timers {
            if !t.is_finite() || t < 0.0 {
                return Err(format!("v10 invalid sleep timer for entity {id}"));
            }
        }
        Ok(())
    }

    pub fn digest_into(&self, hasher: &mut crate::DigestHasher) {
        for word in self.revealed_chunks {
            hasher.write_u64(word);
        }
        hasher.write_u32(self.audio_events_emitted);
        hasher.write_u8(self.last_audio_event_kind);
        hasher.write_u32(self.audio_events.len() as u32);
        for ev in &self.audio_events {
            hasher.write_u64(ev.tick);
            hasher.write_u8(ev.kind as u8);
            hasher.write_u32(ev.entity_id);
            hasher.write_f32(ev.x);
            hasher.write_f32(ev.z);
        }
        hasher.write_u8(self.characters_verified_mask);
        hasher.write_u32(self.anim_state_transitions);
        hasher.write_u16(self.wickerbottom_book_uses);
        hasher.write_u8(u8::from(self.panflute_used));
        hasher.write_u8(u8::from(self.tent_blocked_wickerbottom));
        hasher.write_f32(self.prototype_sanity_bonus_awarded);
        hasher.write_u32(self.rabbits_spawned_by_magic_prototyper);
        hasher.write_u32(self.mob_sleep_timers.len() as u32);
        for (&eid, &rem) in &self.mob_sleep_timers {
            hasher.write_u32(eid);
            hasher.write_f32(rem);
        }
        hasher.write_u8(self.last_phase as u8);
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct V10ParityHudFields {
    pub character_id: u8,
    pub max_health: f32,
    pub max_hunger: f32,
    pub max_sanity: f32,
    pub wolfgang_form: u8,
    pub abigail_active: bool,
    pub abigail_hp: f32,
    pub wx78_gears_eaten: u16,
    pub lighter_fuel_s: f32,
    pub beard_days: u16,
    pub prototyped_mask_u64: u64,
    pub highest_tech_tier: u8,
    pub has_researchlab2: bool,
    pub has_researchlab4: bool,
    pub audio_events_emitted: u32,
    pub last_audio_event_kind: u8,
    pub characters_verified_mask: u8,
    pub anim_state_transitions: u32,
    pub revealed_chunks_count: u16,
    pub wickerbottom_book_uses: u16,
    pub panflute_used: bool,
    pub tent_blocked_wickerbottom: bool,
    pub last_prototype_sanity_bonus_x10: u16,
}
numeric_enum!(EntityAnimState {
    Idle = 0,
    Run = 1,
    Chop = 2,
    Depleted = 3,
    LitSmall = 4,
    LitMed = 5,
    LitLarge = 6,
    Extinguished = 7,
    Attack = 8,
    Sleep = 9,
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
    #[serde(default)]
    pub character: crate::characters::CharacterState,
    #[serde(default)]
    pub prototyped_mask_u64: u64,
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
            character: crate::characters::CharacterState::default(),
            prototyped_mask_u64: 0,
        }
    }

    pub fn effective_max_health(&self) -> f32 {
        let base_hp = self.character.effective_max_health();
        let clamped = self
            .health_penalty
            .clamp(0.0, crate::bosses::tuning::MAXIMUM_HEALTH_PENALTY as f32);
        (base_hp * (1.0 - clamped)).max(1.0)
    }

    pub fn effective_max_hunger(&self) -> f32 {
        self.character.effective_max_hunger().max(1.0)
    }

    pub fn effective_max_sanity(&self) -> f32 {
        self.character.effective_max_sanity().max(1.0)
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
    CaveEntrance { portal_id: u32, target_shard_id: u16, target_portal_id: u32 },
    CaveExit { portal_id: u32, target_shard_id: u16, target_portal_id: u32 },
    FlowerCave { flower_id: u32 },
    BatCave { spawner_id: u32 },
    CaveInBoulder { boulder_id: u32, mines_left: u8 },
    ResearchLab2,
    ResearchLab4,
    Tent { uses_left: u16 },
    Abigail { owner_slot: u32, hp: f32, max_hp: f32, pulse_timer_s: f32 },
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
    UsePortal {
        player_slot: u32,
        portal_id: u32,
    },
    CaveLightAction {
        player_slot: u32,
        action: u8,
        slot: u8,
    },
    SelectCharacter {
        player_slot: u32,
        character_id: u8,
    },
    UseCharacterPerk {
        player_slot: u32,
        action: u8,
        param: u8,
    },
    DeployStructureAt {
        player_slot: u32,
        recipe_id: u8,
        x: f32,
        z: f32,
    },
    SelectFullCharacter {
        player_slot: u32,
        character_id: u8,
    },
    UseExtendedPerk {
        player_slot: u32,
        action: u8,
        param: u8,
    },
    CookFullPot {
        player_slot: u32,
        ing0: u8,
        ing1: u8,
        ing2: u8,
        ing3: u8,
        portable: bool,
    },
    EcosystemAction {
        player_slot: u32,
        action: u8,
        target_id: u32,
        param: u8,
    },
    FarmingRuinsAction {
        player_slot: u32,
        action: u8,
        x_q: i16,
        z_q: i16,
        param: u8,
    },
    OceanBoatAction {
        player_slot: u32,
        action: u8,
        dir_x_q: i16,
        dir_z_q: i16,
        param: u8,
    },
    LunarEndgameAction {
        player_slot: u32,
        action: u8,
        param: u8,
    },
}

/// Phase 2 (`v2.1`–`v2.3` / `full_dst`) HUD & wire snapshot fields.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Phase2WorldHudFields {
    pub full_character_id: u8,
    pub active_boss_kind: u8,
    pub active_boss_hp: f32,
    pub active_boss_max_hp: f32,
    pub active_boss_phase: u8,
    pub bosses_defeated_mask: u16,
    pub beefalo_mounted: bool,
    pub beefalo_domestication_permille: u16,
    pub cooked_dishes_count: u32,
    pub giant_crops_harvested: u16,
    pub nightmare_phase: u8,
    pub ancient_altar_repaired: bool,
    pub on_boat: bool,
    pub boat_hull_hp: f32,
    pub boat_leaks: u8,
    pub moon_phase: u8,
    pub enlightenment_pct: u8,
    pub fuelweaver_hp: f32,
    pub champion_phase: u8,
    pub champion_hp: f32,
    pub deployed_structures_count: u32,
}

mod farm_world_json_serde {
    use super::{Deserialize, Deserializer, Serialize, Serializer};
    use crate::farming_full::{FarmPlant, FarmRng, FarmWorld, SoilTile, SoilTileCoord};
    use std::collections::BTreeMap;

    #[derive(Serialize, Deserialize)]
    struct FarmWorldSurrogate {
        rng: FarmRng,
        next_plant_id: u64,
        tiles: Vec<(SoilTileCoord, SoilTile)>,
        plants: BTreeMap<u64, FarmPlant>,
    }

    pub fn serialize<S: Serializer>(world: &FarmWorld, serializer: S) -> Result<S::Ok, S::Error> {
        let surrogate = FarmWorldSurrogate {
            rng: world.rng.clone(),
            next_plant_id: world.next_plant_id,
            tiles: world.tiles.iter().map(|(&k, v)| (k, v.clone())).collect(),
            plants: world.plants.clone(),
        };
        surrogate.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<FarmWorld, D::Error> {
        let surrogate = FarmWorldSurrogate::deserialize(deserializer)?;
        let tiles: BTreeMap<SoilTileCoord, SoilTile> = surrogate.tiles.into_iter().collect();
        Ok(FarmWorld {
            rng: surrogate.rng,
            next_plant_id: surrogate.next_plant_id,
            tiles,
            plants: surrogate.plants,
        })
    }
}

/// Phase 2 (`v2.1`–`v2.3` / `full_dst`) deterministic simulation container.
/// Stored as `Option<Phase2WorldData>` on `Day1World` with `#[serde(default)]`
/// so all ODSV v3–v8 saves deserialize cleanly with bit-exact digests.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Phase2WorldData {
    pub extended_characters: std::collections::BTreeMap<u8, crate::characters_ext::ExtendedCharacterState>,
    pub extended_bosses: crate::bosses_ext::ExtendedBossManager,
    pub ecosystem: crate::ecosystem::EcosystemWorld,
    #[serde(with = "farm_world_json_serde")]
    pub farming_full: crate::farming_full::FarmWorld,
    pub ruins: crate::ruins::RuinsWorld,
    pub ocean: crate::ocean::OceanWorldState,
    pub lunar: crate::lunar::LunarWorldState,
    pub bosses_defeated_mask: u16,
    pub giant_crops_harvested: u16,
    pub cooked_dishes_count: u32,
    pub last_cooked_dish_code: u16,
    pub deployed_structures_count: u32,
    pub ancient_crafted_count: u32,
    #[serde(default)]
    pub watering_can_uses: std::collections::BTreeMap<u8, u8>,
    pub last_action_ok: bool,
}

impl PartialEq for Phase2WorldData {
    fn eq(&self, other: &Self) -> bool {
        self.extended_characters == other.extended_characters
            && self.extended_bosses == other.extended_bosses
            && self.ecosystem == other.ecosystem
            && self.farming_full.state_digest() == other.farming_full.state_digest()
            && self.ruins.state_digest() == other.ruins.state_digest()
            && self.ocean == other.ocean
            && self.lunar == other.lunar
            && self.bosses_defeated_mask == other.bosses_defeated_mask
            && self.giant_crops_harvested == other.giant_crops_harvested
            && self.cooked_dishes_count == other.cooked_dishes_count
            && self.last_cooked_dish_code == other.last_cooked_dish_code
            && self.deployed_structures_count == other.deployed_structures_count
            && self.ancient_crafted_count == other.ancient_crafted_count
            && self.watering_can_uses == other.watering_can_uses
            && self.last_action_ok == other.last_action_ok
    }
}

impl Phase2WorldData {
    pub fn new(seed: u64, scenario: SurvivalScenario) -> Self {
        use crate::bosses_ext::ExtendedBossKind;
        use crate::characters_ext::{ExtendedCharacterState, FullRosterId};
        use crate::ecosystem::{
            BeefaloState, BunnymanState, ClockworkKind, ClockworkMob, HiveKind, PigKingState,
            PondState, RockLobsterState, TallbirdEcosystem, WalrusCampState,
        };
        use crate::farming_full::{FarmCropKind, SoilTileCoord};
        use crate::lunar::{MoonGlassNode, StoneFruitBush, StoneFruitStage};
        use crate::ocean::{BoatEntity, BoatKind};

        let mut extended_characters = std::collections::BTreeMap::new();
        extended_characters.insert(0, ExtendedCharacterState::new(FullRosterId::Wilson));

        let mut extended_bosses = crate::bosses_ext::ExtendedBossManager::new(seed ^ 0x21B0_5501);
        if matches!(
            scenario,
            SurvivalScenario::V21RosterBosses | SurvivalScenario::FullDst
        ) {
            let spawns = match scenario {
                SurvivalScenario::FullDst => [
                    (ExtendedBossKind::Dragonfly, 52.0, 0.0),
                    (ExtendedBossKind::MooseGoose, -52.0, 0.0),
                    (ExtendedBossKind::Antlion, 18.0, -14.0),
                    (ExtendedBossKind::BeeQueen, 0.0, -56.0),
                    (ExtendedBossKind::AncientGuardian, 48.0, 48.0),
                    (ExtendedBossKind::Klaus, -48.0, -48.0),
                ],
                _ => [
                    (ExtendedBossKind::Dragonfly, 24.0, 0.0),
                    (ExtendedBossKind::MooseGoose, -24.0, 0.0),
                    (ExtendedBossKind::Antlion, 0.0, 26.0),
                    (ExtendedBossKind::BeeQueen, 0.0, -26.0),
                    (ExtendedBossKind::AncientGuardian, 22.0, 22.0),
                    (ExtendedBossKind::Klaus, -22.0, -22.0),
                ],
            };
            for (kind, x, z) in spawns {
                extended_bosses.spawn_boss(kind, x, z);
            }
        }

        let mut ecosystem = crate::ecosystem::EcosystemWorld::default();
        let mut farming_full = crate::farming_full::FarmWorld::new(seed ^ 0x22FA_0001);
        let ruins = crate::ruins::RuinsWorld::new(seed ^ 0x22A1_0001);
        if matches!(
            scenario,
            SurvivalScenario::V22EcoRuins | SurvivalScenario::FullDst
        ) {
            ecosystem.beefalo_herd.push(BeefaloState::new(1, (8.0, 0.0)));
            ecosystem.pig_king = Some(PigKingState::new((-10.0, 6.0)));
            ecosystem.walrus_camps.push(WalrusCampState::new((-14.0, -10.0)));
            ecosystem.bees.add_hive(1, HiveKind::Beebox, (6.0, -8.0), 4);
            ecosystem.tallbirds.push(TallbirdEcosystem::new((16.0, -10.0)));
            ecosystem.ponds.push(PondState::new(1, (-8.0, 12.0), false));
            ecosystem
                .clockworks
                .push(ClockworkMob::new(1, ClockworkKind::Knight, (18.0, 12.0)));
            ecosystem.bunnymen.push(BunnymanState::new(1, (-16.0, 14.0)));
            ecosystem
                .rock_lobsters
                .push(RockLobsterState::new(1, (14.0, -16.0)));

            let tile = SoilTileCoord { x: 0, z: 0 };
            farming_full.till_tile(tile);
            let _ = farming_full.plant_crop(FarmCropKind::Carrot, tile, 0.5, 0.5);
        }

        let mut ocean = crate::ocean::OceanWorldState::new(seed ^ 0x230C_0001);
        let mut lunar = crate::lunar::LunarWorldState::new(seed ^ 0x231A_0001);
        if matches!(
            scenario,
            SurvivalScenario::V23OceanLunar | SurvivalScenario::FullDst
        ) {
            ocean.add_boat(BoatEntity::new_standard(1, BoatKind::Wood, 0.0, 0.0));
            ocean.spawn_malbatross(1, 20.0, 12.0);
            lunar
                .hot_springs
                .insert(1, crate::lunar::HotSpringState::new(1, -6.0, 4.0));
            lunar.stone_fruit_bushes.insert(
                1,
                StoneFruitBush::new(1, 6.0, 4.0, StoneFruitStage::Ripe),
            );
            lunar
                .moon_glass_nodes
                .insert(1, MoonGlassNode::new(1, 8.0, -4.0));
            lunar.spawn_fuelweaver(1);
            lunar.spawn_celestial_champion(1);
        }

        Self {
            extended_characters,
            extended_bosses,
            ecosystem,
            farming_full,
            ruins,
            ocean,
            lunar,
            bosses_defeated_mask: 0,
            giant_crops_harvested: 0,
            cooked_dishes_count: 0,
            last_cooked_dish_code: 0,
            deployed_structures_count: 0,
            ancient_crafted_count: 0,
            watering_can_uses: std::collections::BTreeMap::new(),
            last_action_ok: true,
        }
    }

    pub fn validate_invariants(&self) -> Result<(), String> {
        if self.bosses_defeated_mask > 0x01FF {
            return Err("phase2 bosses_defeated_mask out of range".into());
        }
        for (&slot, ch) in &self.extended_characters {
            if (ch.id as u8) > 17
                || !ch.max_health.is_finite()
                || ch.max_health <= 0.0
                || !ch.max_hunger.is_finite()
                || ch.max_hunger <= 0.0
                || !ch.max_sanity.is_finite()
                || ch.max_sanity <= 0.0
                || !ch.health.is_finite()
                || ch.health < 0.0
                || ch.health > ch.max_health
                || !ch.hunger.is_finite()
                || ch.hunger < 0.0
                || ch.hunger > ch.max_hunger
                || !ch.sanity.is_finite()
                || ch.sanity < 0.0
                || ch.sanity > ch.max_sanity
            {
                return Err(format!("phase2 extended_character slot {slot} invalid"));
            }
        }
        if self.extended_bosses.bosses.len() > 256 {
            return Err("phase2 extended_bosses count exceeds maximum 256".into());
        }
        for (&id, boss) in &self.extended_bosses.bosses {
            if !boss.x.is_finite()
                || !boss.z.is_finite()
                || !boss.hp.is_finite()
                || !boss.max_hp.is_finite()
                || boss.hp < 0.0
                || boss.max_hp <= 0.0
                || boss.hp > boss.max_hp
            {
                return Err(format!("phase2 extended boss {id} has invalid numeric state"));
            }
        }
        for b in &self.ecosystem.beefalo_herd {
            if !b.pos.0.is_finite()
                || !b.pos.1.is_finite()
                || !b.domestication.is_finite()
                || !(0.0..=1.0).contains(&b.domestication)
                || !b.hunger.is_finite()
            {
                return Err(format!("phase2 beefalo {} has invalid state", b.id));
            }
        }
        if !self.ocean.sim_time_s.is_finite() || self.ocean.sim_time_s < 0.0 {
            return Err("phase2 ocean sim_time_s invalid".into());
        }
        for (&id, boat) in &self.ocean.boats {
            if !boat.x.is_finite()
                || !boat.z.is_finite()
                || !boat.vx.is_finite()
                || !boat.vz.is_finite()
                || !boat.heading_rad.is_finite()
                || !boat.hull_hp.is_finite()
                || !boat.max_hull_hp.is_finite()
                || boat.hull_hp < 0.0
                || boat.max_hull_hp <= 0.0
                || boat.hull_hp > boat.max_hull_hp
            {
                return Err(format!("phase2 boat {id} has invalid numeric state"));
            }
        }
        if let Some(mal) = &self.ocean.malbatross {
            if !mal.hp.is_finite()
                || mal.hp < 0.0
                || !mal.max_hp.is_finite()
                || mal.max_hp <= 0.0
                || mal.hp > mal.max_hp
                || !mal.x.is_finite()
                || !mal.z.is_finite()
            {
                return Err("phase2 malbatross has invalid numeric state".into());
            }
        }
        if !self.lunar.sim_time_s.is_finite()
            || self.lunar.sim_time_s < 0.0
            || self.lunar.moon.day > 100_000
            || !self.lunar.moon.elapsed_in_day_s.is_finite()
            || self.lunar.moon.elapsed_in_day_s < 0.0
            || self.lunar.moon.elapsed_in_day_s > crate::lunar::tuning::TOTAL_DAY_TIME
            || !self.lunar.lunacy.value.is_finite()
            || self.lunar.lunacy.value < 0.0
            || !self.lunar.lunacy.max_value.is_finite()
            || self.lunar.lunacy.max_value <= 0.0
            || self.lunar.lunacy.max_value > 10_000.0
            || self.lunar.lunacy.value > self.lunar.lunacy.max_value
        {
            return Err("phase2 lunar state invalid".into());
        }
        if let Some(fw) = &self.lunar.fuelweaver {
            if !fw.hp.is_finite()
                || fw.hp < 0.0
                || !fw.max_hp.is_finite()
                || fw.max_hp <= 0.0
                || fw.hp > fw.max_hp
            {
                return Err("phase2 fuelweaver has invalid numeric state".into());
            }
        }
        if let Some(ch) = &self.lunar.champion {
            if !ch.hp.is_finite()
                || ch.hp < 0.0
                || !ch.max_hp.is_finite()
                || ch.max_hp <= 0.0
                || ch.hp > ch.max_hp
            {
                return Err("phase2 champion has invalid numeric state".into());
            }
        }
        for (&slot, &uses) in &self.watering_can_uses {
            if uses > crate::farming_full::WATERINGCAN_USES as u8 {
                return Err(format!("phase2 watering_can_uses slot {slot} exceeds max"));
            }
        }
        Ok(())
    }

    pub fn digest_into(&self, hasher: &mut crate::DigestHasher) {
        hasher.write_u32(self.extended_characters.len() as u32);
        for (&slot, ch) in &self.extended_characters {
            hasher.write_u8(slot);
            let d = ch.digest();
            hasher.write_u64(d.lo);
            hasher.write_u64(d.hi);
        }
        let b = self.extended_bosses.state_digest();
        hasher.write_u64(b as u64);
        hasher.write_u64((b >> 64) as u64);
        let e = self.ecosystem.state_digest();
        hasher.write_u64(e.lo);
        hasher.write_u64(e.hi);
        let f = self.farming_full.state_digest();
        hasher.write_u64(f.lo);
        hasher.write_u64(f.hi);
        let r = self.ruins.state_digest();
        hasher.write_u64(r.lo);
        hasher.write_u64(r.hi);
        let o = self.ocean.state_digest();
        hasher.write_u64(o.lo);
        hasher.write_u64(o.hi);
        let l = self.lunar.state_digest();
        hasher.write_u64(l.lo);
        hasher.write_u64(l.hi);
        hasher.write_u16(self.bosses_defeated_mask);
        hasher.write_u16(self.giant_crops_harvested);
        hasher.write_u32(self.cooked_dishes_count);
        hasher.write_u16(self.last_cooked_dish_code);
        hasher.write_u32(self.deployed_structures_count);
        hasher.write_u32(self.ancient_crafted_count);
        hasher.write_u32(self.watering_can_uses.len() as u32);
        for (&slot, &uses) in &self.watering_can_uses {
            hasher.write_u8(slot);
            hasher.write_u8(uses);
        }
        hasher.write_u8(u8::from(self.last_action_ok));
    }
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

/// Durable two-phase migration WAL state per shard (`PendingOut`/`Staging` are transient;
/// `CommittedOut`/`CommittedIn`/`RolledBack` are terminal).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShardWalState {
    PendingOut,
    Staging,
    CommittedOut,
    CommittedIn,
    RolledBack,
}

/// Durable WAL record stored both in Schema v7 saves and sibling `migration_wal.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShardWalRecord {
    pub transfer_id: u64,
    pub player_id: u64,
    pub migration_epoch: u64,
    pub source_shard: u16,
    pub target_shard: u16,
    pub state: ShardWalState,
    pub item_conservation_hash: String,
    pub tick: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<crate::caves::PlayerMigrationPayload>,
}

/// Independent light fuel & toggle state carried per player across Forest/Caves shards.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PlayerLightState {
    pub lantern_fuel_s: f32,
    pub lantern_lit: bool,
    pub miner_hat_fuel_s: f32,
    pub miner_hat_lit: bool,
    pub wormlight_s: f32,
}

/// Pre-migration atomic freeze anchor for a player locked in `PendingOut` state on their source shard.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PendingOutFreeze {
    pub x: f32,
    pub z: f32,
    pub original_epoch: u64,
}

/// Checked conversion from authoritative 1-based `player_id` to 0-based `player_slot`.
/// Rejects `0` and values exceeding `u32::MAX + 1`.
pub fn v09_player_id_to_slot(player_id: u64) -> Option<u32> {
    player_id.checked_sub(1).and_then(|v| u32::try_from(v).ok())
}

impl Default for PlayerLightState {
    fn default() -> Self {
        Self {
            lantern_fuel_s: 0.0,
            lantern_lit: false,
            miner_hat_fuel_s: 0.0,
            miner_hat_lit: false,
            wormlight_s: 0.0,
        }
    }
}

/// Globally unique per-slot `item_uid` shadow table stored in `V09ShardData` so v0.5–v0.8
/// `InventorySlot` serialization stays 100% untouched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerItemUids {
    pub slots: [u64; tuning::INVENTORY_SLOTS],
    pub hands: u64,
    pub head: u64,
    pub body: u64,
    #[serde(default)]
    pub backpack: Vec<u64>,
}

impl Default for PlayerItemUids {
    fn default() -> Self {
        Self {
            slots: [0; tuning::INVENTORY_SLOTS],
            hands: 0,
            head: 0,
            body: 0,
            backpack: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct V09CaveHudFields {
    pub shard_id: u16,
    pub shard_kind: u8,
    pub migration_epoch: u64,
    pub migrations_completed: u32,
    pub active_portal_id: u32,
    pub sinkhole_beam_active: bool,
    pub in_cave_light: bool,
    pub lantern_equipped: bool,
    pub lantern_lit: bool,
    pub lantern_fuel_s: f32,
    pub miner_hat_equipped: bool,
    pub miner_hat_lit: bool,
    pub miner_hat_fuel_s: f32,
    pub wormlight_remaining_s: f32,
    pub quake_phase: u8,
    pub quake_count: u32,
    pub quake_drops_spawned: u32,
    pub lightbulbs_picked: u32,
    pub bats_alive: u16,
    pub bats_killed: u16,
    pub sanity_rate_x1000: i16,
    pub item_count_total: u16,
    pub duplicate_item_uids: u16,
    pub max_simultaneous_shards: u8,
    pub rollback_errors: u16,
    pub item_conservation_hash: [u8; 16],
}

/// Authoritative Stage 5 (`v0.9`) dual-shard, WAL migration, `item_uid`, and cave simulation state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct V09ShardData {
    pub shard_id: u16,
    pub shard_kind: opendst_world::ShardKind,
    pub next_item_uid: u64,
    pub migration_epoch_by_player: std::collections::BTreeMap<u64, u64>,
    pub migrations_completed: u32,
    pub rollback_errors: u16,
    pub max_simultaneous_shards: u8,
    pub lightbulbs_picked: u32,
    pub bats_killed: u16,
    pub quake_count: u32,
    pub quake_drops_spawned: u32,
    pub last_sanity_rate_x1000: i16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cave_world: Option<crate::caves::CaveWorldState>,
    #[serde(default)]
    pub player_lights: std::collections::BTreeMap<u32, PlayerLightState>,
    #[serde(default)]
    pub item_uids: std::collections::BTreeMap<u32, PlayerItemUids>,
    #[serde(default)]
    pub wal_entries: Vec<ShardWalRecord>,
    #[serde(default)]
    pub migrated_out_players: std::collections::BTreeMap<u64, u16>,
    #[serde(default)]
    pub pending_out_players: std::collections::BTreeMap<u32, PendingOutFreeze>,
    #[serde(default, skip_serializing)]
    pub pending_portal_requests: Vec<(u32, u32)>,
    pub cave_tile_seed: u64,
}

impl V09ShardData {
    pub fn validate_invariants(&self) -> Result<(), String> {
        if self.next_item_uid == 0 {
            return Err("v09 next_item_uid must be >= 1".into());
        }
        if self.max_simultaneous_shards > 1 {
            return Err(format!(
                "v09 max_simultaneous_shards violated: {}",
                self.max_simultaneous_shards
            ));
        }
        for (&slot, freeze) in &self.pending_out_players {
            if !freeze.x.is_finite() || !freeze.z.is_finite() {
                return Err(format!(
                    "v09 pending_out player_slot {slot} has non-finite freeze coordinates"
                ));
            }
        }
        for (&slot, light) in &self.player_lights {
            if !light.lantern_fuel_s.is_finite()
                || light.lantern_fuel_s < 0.0
                || !light.miner_hat_fuel_s.is_finite()
                || light.miner_hat_fuel_s < 0.0
                || !light.wormlight_s.is_finite()
                || light.wormlight_s < 0.0
            {
                return Err(format!("v09 player_slot {slot} has invalid light fuel"));
            }
        }
        if let Some(cave) = &self.cave_world {
            if !cave.sim_time_s.is_finite()
                || cave.sim_time_s < 0.0
                || !cave.surface_season_temp_c.is_finite()
                || !cave.surface_rain_rate.is_finite()
            {
                return Err("v09 cave_world has non-finite climate/time state".into());
            }
        }
        Ok(())
    }

    pub fn digest_into(&self, hasher: &mut crate::DigestHasher) {
        hasher.write_u16(self.shard_id);
        hasher.write_u8(crate::caves::shard_kind_code(self.shard_kind));
        hasher.write_u64(self.next_item_uid);
        hasher.write_u32(self.migration_epoch_by_player.len() as u32);
        for (&pid, &epoch) in &self.migration_epoch_by_player {
            hasher.write_u64(pid);
            hasher.write_u64(epoch);
        }
        hasher.write_u32(self.migrations_completed);
        hasher.write_u16(self.rollback_errors);
        hasher.write_u8(self.max_simultaneous_shards);
        hasher.write_u32(self.lightbulbs_picked);
        hasher.write_u16(self.bats_killed);
        hasher.write_u32(self.quake_count);
        hasher.write_u32(self.quake_drops_spawned);
        hasher.write_u16(self.last_sanity_rate_x1000 as u16);
        hasher.write_u64(self.cave_tile_seed);
        hasher.write_u32(self.player_lights.len() as u32);
        for (&slot, light) in &self.player_lights {
            hasher.write_u32(slot);
            hasher.write_f32(light.lantern_fuel_s);
            hasher.write_u8(u8::from(light.lantern_lit));
            hasher.write_f32(light.miner_hat_fuel_s);
            hasher.write_u8(u8::from(light.miner_hat_lit));
            hasher.write_f32(light.wormlight_s);
        }
        hasher.write_u32(self.item_uids.len() as u32);
        for (&slot, uids) in &self.item_uids {
            hasher.write_u32(slot);
            hasher.write_u64(uids.hands);
            hasher.write_u64(uids.head);
            hasher.write_u64(uids.body);
            for uid in uids.slots {
                hasher.write_u64(uid);
            }
            hasher.write_u32(uids.backpack.len() as u32);
            for &uid in &uids.backpack {
                hasher.write_u64(uid);
            }
        }
        hasher.write_u32(self.wal_entries.len() as u32);
        for rec in &self.wal_entries {
            hasher.write_u64(rec.transfer_id);
            hasher.write_u64(rec.player_id);
            hasher.write_u64(rec.migration_epoch);
            hasher.write_u16(rec.source_shard);
            hasher.write_u16(rec.target_shard);
            hasher.write_u8(rec.state as u8);
            hasher.write_bytes(rec.item_conservation_hash.as_bytes());
            hasher.write_u64(rec.tick);
        }
        hasher.write_u32(self.migrated_out_players.len() as u32);
        for (&pid, &target) in &self.migrated_out_players {
            hasher.write_u64(pid);
            hasher.write_u16(target);
        }
        hasher.write_u32(self.pending_out_players.len() as u32);
        for (&slot, freeze) in &self.pending_out_players {
            hasher.write_u32(slot);
            hasher.write_f32(freeze.x);
            hasher.write_f32(freeze.z);
            hasher.write_u64(freeze.original_epoch);
        }
        match &self.cave_world {
            Some(cave) => {
                hasher.write_u8(1);
                let cd = cave.cave_digest();
                hasher.write_u64(cd.lo);
                hasher.write_u64(cd.hi);
            }
            None => hasher.write_u8(0),
        }
    }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v09: Option<V09ShardData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v10: Option<V10ParityData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase2: Option<Phase2WorldData>,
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
            v09: None,
            v10: None,
            phase2: None,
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
            v09: None,
            v10: None,
            phase2: None,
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
            v09: None,
            v10: None,
            phase2: None,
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

    /// Deterministic Stage 5 (`v09_caves_master`, `shard_id = 0`, `ShardKind::Master`)
    /// forest clearing with `cave_entrance` sinkhole (`portal_id=1 -> shard 1, portal 101`),
    /// `researchlab`, `firepit`, and uniquely UID-tracked expedition kit (`torch`, `armorwood`,
    /// `twigs`, `rope`, `flint`, `spear`, `pickaxe`, `berries`) for zero-Charlie cave descent.
    pub fn new_v09_caves_master(seed: u64) -> Self {
        let mut world = Self::new_day1_clearing(seed);
        world.scenario = SurvivalScenario::V09CavesMaster;
        world.half_bound = 96.0;
        world.clock = WorldClock {
            day: 1,
            time_in_day: 15.0,
        };

        // Keep immediate sinkhole clearing clean of trees.
        world.entities.retain(|e| {
            distance_sq(e.x, e.z, 0.0, 0.0) > 5.0 * 5.0
                && distance_sq(e.x, e.z, 6.0, 0.0) > 4.0 * 4.0
                && distance_sq(e.x, e.z, -4.0, -3.0) > 3.5 * 3.5
                && distance_sq(e.x, e.z, -2.0, 2.5) > 3.5 * 3.5
        });

        let portal_ent_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: portal_ent_id,
            x: 6.0,
            z: 0.0,
            kind: SurvivalEntityKind::CaveEntrance {
                portal_id: 1,
                target_shard_id: 1,
                target_portal_id: 101,
            },
            alive: true,
        });
        let lab_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: lab_id,
            x: -4.0,
            z: -3.0,
            kind: SurvivalEntityKind::ResearchLab,
            alive: true,
        });
        let firepit_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: firepit_id,
            x: -2.0,
            z: 2.5,
            kind: SurvivalEntityKind::Firepit {
                fuel: crate::data::tuning::FIREPIT_FUEL_MAX,
                max_fuel: crate::data::tuning::FIREPIT_FUEL_MAX,
            },
            alive: true,
        });

        // Starter expedition kit for Player 0 (`player_id = 1`) with disjoint Master UID base `1..`.
        let p0 = &mut world.players[0];
        p0.x = 0.0;
        p0.z = 0.0;
        p0.hands = InventorySlot {
            item: ItemKind::Torch,
            count: 1,
            uses: crate::data::tuning::TORCH_FUEL as u16,
            freshness_permille: 0,
            freshness_remainder: 0.0,
        };
        p0.body_item = ItemKind::ArmorWood;
        p0.body_uses = crate::data::tuning::ARMORWOOD as u16;
        p0.slots[0] = InventorySlot {
            item: ItemKind::Twigs,
            count: 4,
            uses: 0,
            freshness_permille: 0,
            freshness_remainder: 0.0,
        };
        p0.slots[1] = InventorySlot {
            item: ItemKind::Rope,
            count: 2,
            uses: 0,
            freshness_permille: 0,
            freshness_remainder: 0.0,
        };
        p0.slots[2] = InventorySlot {
            item: ItemKind::Flint,
            count: 2,
            uses: 0,
            freshness_permille: 0,
            freshness_remainder: 0.0,
        };
        p0.slots[3] = InventorySlot {
            item: ItemKind::Spear,
            count: 1,
            uses: crate::data::tuning::SPEAR_USES as u16,
            freshness_permille: 0,
            freshness_remainder: 0.0,
        };
        p0.slots[4] = InventorySlot {
            item: ItemKind::Pickaxe,
            count: 1,
            uses: crate::data::tuning::PICKAXE_USES as u16,
            freshness_permille: 0,
            freshness_remainder: 0.0,
        };
        p0.slots[5] = InventorySlot {
            item: ItemKind::Berries,
            count: 4,
            uses: 0,
            freshness_permille: 1000,
            freshness_remainder: 0.0,
        };
        p0.current_tile_id = opendst_world::worldsim::world_tiles::GRASS;

        world.v09 = Some(V09ShardData {
            shard_id: 0,
            shard_kind: opendst_world::ShardKind::Master,
            next_item_uid: 1,
            migration_epoch_by_player: std::collections::BTreeMap::new(),
            migrations_completed: 0,
            rollback_errors: 0,
            max_simultaneous_shards: 1,
            lightbulbs_picked: 0,
            bats_killed: 0,
            quake_count: 0,
            quake_drops_spawned: 0,
            last_sanity_rate_x1000: 0,
            cave_world: None,
            player_lights: std::collections::BTreeMap::new(),
            item_uids: std::collections::BTreeMap::new(),
            wal_entries: Vec::new(),
            migrated_out_players: std::collections::BTreeMap::new(),
            pending_out_players: std::collections::BTreeMap::new(),
            pending_portal_requests: Vec::new(),
            cave_tile_seed: seed,
        });
        world.v09_sync_all_item_uids();
        world
    }

    /// Deterministic Stage 5 (`v09_caves_under`, `shard_id = 1`, `ShardKind::Caves`)
    /// subterranean cave shard: starts with ZERO active players (single-home invariant),
    /// `cave_exit` (`portal_id=101 -> shard 0, portal 1`), camp `researchlab`, `flower_cave`
    /// clusters, `batcave` + initial patrol `bat`, `worm`, `monkey`, `cavein_boulder`,
    /// perpetual cave darkness, and deterministic earthquake scheduler.
    pub fn new_v09_caves_under(seed: u64) -> Self {
        let mut cave = crate::caves::CaveWorldState::v09_caves_under_preset(seed);
        cave.flower_caves.clear();
        cave.flower_caves
            .insert(1, crate::caves::FlowerCave::new(1, 4.0, 1.5, 2, false));
        cave.flower_caves
            .insert(2, crate::caves::FlowerCave::new(2, -5.5, 3.5, 3, false));
        cave.flower_caves
            .insert(3, crate::caves::FlowerCave::new(3, 10.0, -4.5, 1, true));
        cave.bat_spawners.clear();
        cave.bat_spawners.insert(
            1,
            crate::caves::BatSpawner::new(1, crate::caves::BatSpawnerKind::BatCave, 12.0, 0.0),
        );
        cave.spawn_bat(10.5, 1.2, Some(1));
        cave.earthquake = crate::caves::EarthquakeScheduler::new_with_initial_cooldown(8.0);
        cave.next_item_uid = 1_000_000;

        let mut world = Self {
            seed,
            tick: 0,
            clock: WorldClock {
                day: 1,
                time_in_day: f32::from(tuning::DAY_SEGMENTS + tuning::DUSK_SEGMENTS) * tuning::SEG_TIME + 1.0,
            },
            half_bound: 96.0,
            players: Vec::new(),
            entities: Vec::with_capacity(64),
            next_entity_id: 1,
            rng_state: if seed == 0 { 0x9e37_79b9_7f4a_7c15 } else { seed ^ 0xCAFE_0909 },
            scenario: SurvivalScenario::V09CavesUnder,
            v07: None,
            v08: None,
            v09: Some(V09ShardData {
                shard_id: 1,
                shard_kind: opendst_world::ShardKind::Caves,
                next_item_uid: 1_000_000,
                migration_epoch_by_player: std::collections::BTreeMap::new(),
                migrations_completed: 0,
                rollback_errors: 0,
                max_simultaneous_shards: 1,
                lightbulbs_picked: 0,
                bats_killed: 0,
                quake_count: 0,
                quake_drops_spawned: 0,
                last_sanity_rate_x1000: -83,
                cave_world: Some(cave),
                player_lights: std::collections::BTreeMap::new(),
                item_uids: std::collections::BTreeMap::new(),
                wal_entries: Vec::new(),
                migrated_out_players: std::collections::BTreeMap::new(),
                pending_out_players: std::collections::BTreeMap::new(),
                pending_portal_requests: Vec::new(),
                cave_tile_seed: seed,
            }),
            v10: None,
            phase2: None,
        };

        let exit_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: exit_id,
            x: 0.0,
            z: 0.0,
            kind: SurvivalEntityKind::CaveExit {
                portal_id: 101,
                target_shard_id: 0,
                target_portal_id: 1,
            },
            alive: true,
        });
        let lab_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: lab_id,
            x: -3.5,
            z: -2.5,
            kind: SurvivalEntityKind::ResearchLab,
            alive: true,
        });
        for (flower_id, fx, fz) in [(1u32, 4.0f32, 1.5f32), (2, -5.5, 3.5), (3, 10.0, -4.5)] {
            let eid = world.allocate_entity_id();
            world.entities.push(SurvivalEntity {
                id: eid,
                x: fx,
                z: fz,
                kind: SurvivalEntityKind::FlowerCave { flower_id },
                alive: true,
            });
        }
        let batcave_eid = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: batcave_eid,
            x: 12.0,
            z: 0.0,
            kind: SurvivalEntityKind::BatCave { spawner_id: 1 },
            alive: true,
        });
        let boulder_eid = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: boulder_eid,
            x: 7.5,
            z: 5.5,
            kind: SurvivalEntityKind::CaveInBoulder {
                boulder_id: 1,
                mines_left: crate::caves::tuning::CAVEIN_BOULDER_MINE as u8,
            },
            alive: true,
        });
        world
    }

    /// Builds the deterministic Stage 6 (`v10_parity`) multi-character, Alchemy Engine
    /// (`researchlab2`), Prestihatitator (`researchlab4`), minimap fog-of-war, and AudioEvent
    /// parity world on a deterministic 128x128 multi-biome continent.
    pub fn new_v10_parity(seed: u64) -> Self {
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
        let mut starter_plot = crate::climate::FarmPlotState::new(1, plot_pos.0, plot_pos.1);
        starter_plot.stage = crate::climate::FarmStage::Planted;
        starter_plot.growth_pct = 0.1;
        starter_plot.nutrients = 80.0;
        starter_plot.soil_moisture = 80.0;
        climate.farm_plots.push(starter_plot);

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

        let mut v10_data = V10ParityData::default();
        v10_data.reveal_around_world_pos(sx, sz, map_width, map_height, tile_scale);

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
            rng_state: if seed == 0 { 0x9e37_79b9_7f4a_7c15 } else { seed ^ 0xA010_2026 },
            scenario: SurvivalScenario::V10Parity,
            v07: Some(v07_data),
            v08: None,
            v09: None,
            v10: Some(v10_data),
            phase2: None,
        };

        // Starter safe clearing structures.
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

        // Depleted berry bushes & saplings for Wickerbottom's BookHorticulture acceleration.
        for (bx, bz) in [(sx + 4.5, sz + 1.5), (sx + 5.0, sz + 2.5)] {
            let id = world.allocate_entity_id();
            world.entities.push(SurvivalEntity {
                id,
                x: bx,
                z: bz,
                kind: SurvivalEntityKind::BerryBush { regrow_secs: 240.0 },
                alive: true,
            });
        }
        let tree_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: tree_id,
            x: sx - 5.5,
            z: sz - 0.5,
            kind: SurvivalEntityKind::Evergreen { chops_left: 5, max_chops: 5 },
            alive: true,
        });
        let rock_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: rock_id,
            x: sx - 5.5,
            z: sz + 2.0,
            kind: SurvivalEntityKind::Rock { rocks_left: 4, flint_left: 2, gold_left: 2 },
            alive: true,
        });

        // Deterministic Spider combat target outside immediate aggro range (7.5 > 4.0) for
        // character melee multipliers, Abigail AoE pulse, and PanFlute sleep testing.
        let spider_x = sx + 7.5;
        let spider_z = sz;
        let spider_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: spider_id,
            x: spider_x,
            z: spider_z,
            kind: SurvivalEntityKind::Spider {
                brain: crate::ai::MobBrain::new(crate::ai::MobKind::Spider, spider_x, spider_z),
            },
            alive: true,
        });

        // Starter materials split cleanly into Zone A (12 core stacks within INTERACT_RADIUS of
        // spawn, leaving 3 open inventory slots for prototyping researchlab2/researchlab4/SCIENCE_TWO/
        // NightSword/Gears) and Zone B (10 extra stacks a short step south at sz + 3.6..4.4).
        let starter_drops: [(f32, f32, ItemKind, u16); 22] = [
            // Zone A (12 stacks within <= 2.6u of spawn)
            (sx + 1.2, sz + 0.4, ItemKind::GoldNugget, 12),
            (sx + 1.2, sz - 0.6, ItemKind::CutStone, 8),
            (sx + 2.0, sz + 0.0, ItemKind::Boards, 16),
            (sx + 2.0, sz - 1.2, ItemKind::Silk, 20),
            (sx + 0.6, sz + 1.5, ItemKind::Rabbit, 6),
            (sx - 1.2, sz + 0.4, ItemKind::PigSkin, 6),
            (sx - 1.2, sz - 0.6, ItemKind::Twigs, 20),
            (sx - 2.0, sz + 0.0, ItemKind::Meat, 8),
            (sx - 2.0, sz - 1.2, ItemKind::Rope, 12),
            (sx + 0.0, sz + 2.2, ItemKind::Gears, 4),
            (sx + 0.0, sz - 2.0, ItemKind::LivingLog, 4),
            (sx + 1.0, sz - 2.0, ItemKind::NightmareFuel, 16),
            // Zone B (10 stacks a short step south at sz + 3.6..4.4, outside spawn INTERACT_RADIUS)
            (sx - 1.2, sz + 3.8, ItemKind::Papyrus, 10),
            (sx + 0.0, sz + 3.8, ItemKind::CutReeds, 10),
            (sx + 1.2, sz + 3.8, ItemKind::Mandrake, 2),
            (sx - 2.2, sz + 4.0, ItemKind::Marble, 16),
            (sx + 2.2, sz + 4.0, ItemKind::Log, 12),
            (sx - 1.6, sz + 4.4, ItemKind::CutGrass, 12),
            (sx - 0.5, sz + 4.4, ItemKind::Flint, 6),
            (sx + 0.5, sz + 4.4, ItemKind::Seeds, 4),
            (sx + 1.6, sz + 4.4, ItemKind::Poop, 4),
            (sx + 0.0, sz + 4.8, ItemKind::MeatyStew, 2),
        ];
        for (dx, dz, item, count) in starter_drops {
            world.spawn_ground(dx, dz, item, count, 0);
        }
        world
    }

    /// Deterministic official DST cave `GROUND` tile ID lookup at `(x, z)`.
    pub fn cave_tile_at(x: f32, z: f32) -> u16 {
        use crate::caves::cave_tiles;
        if x * x + z * z <= 5.5 * 5.5 {
            cave_tiles::SINKHOLE
        } else if x > 8.0 && z.abs() < 10.0 {
            cave_tiles::UNDERROCK
        } else if x < -3.0 && z > 1.5 {
            cave_tiles::FUNGUS
        } else if x < -10.0 && z < -6.0 {
            cave_tiles::FUNGUSRED
        } else if x > 2.0 && z > 6.0 {
            cave_tiles::FUNGUSGREEN
        } else if z < -8.0 && x.abs() <= 10.0 {
            cave_tiles::MUD
        } else {
            cave_tiles::CAVE
        }
    }

    pub fn v09_allocate_item_uid(&mut self) -> u64 {
        if let Some(v09) = self.v09.as_mut() {
            let uid = v09.next_item_uid.max(1);
            v09.next_item_uid = uid.saturating_add(1);
            uid
        } else {
            0
        }
    }

    pub fn v09_sync_all_item_uids(&mut self) {
        if self.v09.is_none() {
            return;
        }
        let slots: Vec<u32> = self.players.iter().map(|p| p.player_slot).collect();
        for slot in slots {
            self.v09_sync_player_item_uids(slot);
        }
    }

    pub fn v09_sync_player_item_uids(&mut self, player_slot: u32) {
        let Some(player_idx) = self.players.iter().position(|p| p.player_slot == player_slot) else {
            return;
        };
        let Some(v09) = self.v09.as_mut() else {
            return;
        };
        let mut alloc = || {
            let uid = v09.next_item_uid.max(1);
            v09.next_item_uid = uid.saturating_add(1);
            uid
        };
        let player = &self.players[player_idx];
        let uids = v09.item_uids.entry(player_slot).or_default();
        if player.hands.item != ItemKind::None && player.hands.count > 0 {
            if uids.hands == 0 {
                uids.hands = alloc();
            }
        } else {
            uids.hands = 0;
        }
        if player.head_item != ItemKind::None {
            if uids.head == 0 {
                uids.head = alloc();
            }
        } else {
            uids.head = 0;
        }
        if player.body_item != ItemKind::None {
            if uids.body == 0 {
                uids.body = alloc();
            }
        } else {
            uids.body = 0;
        }
        for (i, s) in player.slots.iter().enumerate() {
            if s.item != ItemKind::None && s.count > 0 {
                if uids.slots[i] == 0 {
                    uids.slots[i] = alloc();
                }
            } else {
                uids.slots[i] = 0;
            }
        }
        uids.backpack.resize(player.backpack_slots.len(), 0);
        for (i, s) in player.backpack_slots.iter().enumerate() {
            if s.item != ItemKind::None && s.count > 0 {
                if uids.backpack[i] == 0 {
                    uids.backpack[i] = alloc();
                }
            } else {
                uids.backpack[i] = 0;
            }
        }
        let light = v09.player_lights.entry(player_slot).or_default();
        if player.hands.item == ItemKind::Lantern && light.lantern_fuel_s <= 0.0 && player.hands.uses > 0 {
            light.lantern_fuel_s = f32::from(player.hands.uses);
        }
        if player.head_item == ItemKind::MinerHat && light.miner_hat_fuel_s <= 0.0 && player.head_uses > 0 {
            light.miner_hat_fuel_s = f32::from(player.head_uses);
        }
    }

    /// Counts duplicate non-zero `item_uid`s across all active players on this shard.
    pub fn v09_duplicate_item_uid_count(&self) -> u16 {
        let Some(v09) = &self.v09 else {
            return 0;
        };
        let mut seen = std::collections::BTreeSet::new();
        let mut dups = 0u16;
        for player in &self.players {
            let Some(uids) = v09.item_uids.get(&player.player_slot) else {
                continue;
            };
            let iter = std::iter::once(uids.hands)
                .chain(std::iter::once(uids.head))
                .chain(std::iter::once(uids.body))
                .chain(uids.slots.iter().copied())
                .chain(uids.backpack.iter().copied());
            for uid in iter {
                if uid != 0 && !seen.insert(uid) {
                    dups = dups.saturating_add(1);
                }
            }
        }
        dups
    }

    pub fn v09_player_item_count_total(&self, player_slot: u32) -> u16 {
        let Some(player) = self.players.iter().find(|p| p.player_slot == player_slot) else {
            return 0;
        };
        let mut total = 0u32;
        if player.hands.item != ItemKind::None && player.hands.count > 0 {
            total += u32::from(player.hands.count);
        }
        if player.head_item != ItemKind::None {
            total += 1;
        }
        if player.body_item != ItemKind::None {
            total += 1;
        }
        for s in player.slots.iter().chain(player.backpack_slots.iter()) {
            if s.item != ItemKind::None && s.count > 0 {
                total += u32::from(s.count);
            }
        }
        total.min(u32::from(u16::MAX)) as u16
    }

    /// Returns `true` when `player_slot` is atomically frozen in `PendingOut` migration lock.
    pub fn v09_is_player_pending_out(&self, player_slot: u32) -> bool {
        self.v09
            .as_ref()
            .is_some_and(|v| v.pending_out_players.contains_key(&player_slot))
    }

    /// Exports an authoritative, conservation-hashed `PlayerMigrationPayload` for `player_slot`
    /// and atomically locks `player_slot` in `v09.pending_out_players` so live state cannot
    /// diverge while two-phase prepare is in flight.
    pub fn v09_export_player_migration_payload(
        &mut self,
        player_slot: u32,
        transfer_id: u64,
        target_shard: opendst_world::ShardKind,
        target_portal_id: u32,
        one_time_ticket: u64,
    ) -> Result<crate::caves::PlayerMigrationPayload, String> {
        if one_time_ticket == 0 {
            return Err("one_time_ticket must be non-zero".to_string());
        }
        if self.v09_is_player_pending_out(player_slot) {
            return Err(format!("player_slot {player_slot} is already locked PendingOut"));
        }
        self.v09_sync_player_item_uids(player_slot);
        let player = self
            .players
            .iter()
            .find(|p| p.player_slot == player_slot)
            .ok_or_else(|| format!("player_slot {player_slot} not active on shard"))?
            .clone();
        let v09 = self
            .v09
            .as_mut()
            .ok_or_else(|| "world is not a v0.9 shard".to_string())?;
        let player_id = u64::from(player_slot) + 1;
        let original_epoch = v09
            .migration_epoch_by_player
            .get(&player_id)
            .copied()
            .unwrap_or(0);
        let next_epoch = original_epoch.saturating_add(1);
        let uids = v09.item_uids.get(&player_slot).cloned().unwrap_or_default();
        let light = v09
            .player_lights
            .get(&player_slot)
            .copied()
            .unwrap_or_default();

        let mut inventory = Vec::new();
        for (i, s) in player.slots.iter().enumerate() {
            if s.item != ItemKind::None && s.count > 0 {
                inventory.push(crate::caves::MigratedItemStack::new(
                    uids.slots[i].max(1),
                    s.item as u16,
                    s.count,
                    s.uses,
                    s.freshness_permille,
                ));
            }
        }
        let mut backpack = Vec::new();
        for (i, s) in player.backpack_slots.iter().enumerate() {
            if s.item != ItemKind::None && s.count > 0 {
                let uid = uids.backpack.get(i).copied().unwrap_or(0).max(1);
                backpack.push(crate::caves::MigratedItemStack::new(
                    uid,
                    s.item as u16,
                    s.count,
                    s.uses,
                    s.freshness_permille,
                ));
            }
        }
        let hands = (player.hands.item != ItemKind::None && player.hands.count > 0).then(|| {
            crate::caves::MigratedItemStack::new(
                uids.hands.max(1),
                player.hands.item as u16,
                player.hands.count,
                player.hands.uses,
                player.hands.freshness_permille,
            )
        });
        let head = (player.head_item != ItemKind::None).then(|| {
            crate::caves::MigratedItemStack::new(
                uids.head.max(1),
                player.head_item as u16,
                1,
                player.head_uses,
                0,
            )
        });
        let body = (player.body_item != ItemKind::None).then(|| {
            crate::caves::MigratedItemStack::new(
                uids.body.max(1),
                player.body_item as u16,
                1,
                player.body_uses,
                0,
            )
        });

        let mut payload = crate::caves::PlayerMigrationPayload::new(
            player_id,
            v09.shard_kind,
            crate::caves::PlayerVitalsSnapshot {
                hp: player.health,
                max_hp: player.effective_max_health(),
                hunger: player.hunger,
                max_hunger: tuning::WILSON_HUNGER,
                sanity: player.sanity,
                max_sanity: tuning::WILSON_SANITY,
                wetness: player.wetness,
                charlie_hits: player.charlie_hits,
                kills: player.kills,
            },
            player.temperature_c,
            inventory,
            backpack,
            crate::caves::EquipmentSnapshot {
                hands,
                head,
                body,
                lantern_fuel_s: light.lantern_fuel_s,
                lantern_lit: light.lantern_lit,
                miner_hat_fuel_s: light.miner_hat_fuel_s,
                miner_hat_lit: light.miner_hat_lit,
                wormlight_s: light.wormlight_s,
            },
            crate::caves::TechProgressSnapshot {
                tech_tier: 0,
                prototyped_mask: player.prototyped_mask_v07 | u32::from(player.prototyped_mask),
            },
            self.clock.day,
            self.clock.time_in_day,
        );
        payload.transfer_id = transfer_id;
        payload.migration_epoch = next_epoch;
        payload.target_shard = target_shard;
        payload.target_portal_id = target_portal_id;
        payload.one_time_ticket = one_time_ticket;
        payload.refresh_conservation_hash();
        payload
            .verify_item_conservation()
            .map_err(|e| format!("export conservation failed: {e}"))?;

        // Atomically lock player in PendingOut at exact snapshot export instant.
        v09.pending_out_players.insert(
            player_slot,
            PendingOutFreeze {
                x: player.x,
                z: player.z,
                original_epoch,
            },
        );
        v09.pending_portal_requests.retain(|&(slot, _)| slot != player_slot);
        Ok(payload)
    }

    /// Removes a player atomically from this shard after two-phase prepare succeeds on target.
    pub fn v09_remove_migrated_player(&mut self, player_id: u64, target_shard_id: u16) -> bool {
        let Some(player_slot) = v09_player_id_to_slot(player_id) else {
            return false;
        };
        let before = self.players.len();
        self.players.retain(|p| p.player_slot != player_slot);
        if let Some(v09) = self.v09.as_mut() {
            v09.migrated_out_players.insert(player_id, target_shard_id);
            v09.pending_out_players.remove(&player_slot);
            v09.item_uids.remove(&player_slot);
            v09.player_lights.remove(&player_slot);
            v09.pending_portal_requests.retain(|&(slot, _)| slot != player_slot);
            if let Some(cave) = v09.cave_world.as_mut() {
                cave.remove_player(player_id);
            }
        }
        self.players.len() < before
    }

    fn v09_build_player_from_payload(
        &self,
        player_slot: u32,
        payload: &crate::caves::PlayerMigrationPayload,
        spawn_pos: (f32, f32),
    ) -> (PlayerSurvivalState, PlayerItemUids, PlayerLightState) {
        let (spawn_x, spawn_z) = spawn_pos;
        let mut player = PlayerSurvivalState::new(player_slot);
        player.x = spawn_x;
        player.z = spawn_z;
        player.health = payload.vitals.hp.clamp(1.0, tuning::WILSON_HEALTH);
        player.hunger = payload.vitals.hunger.clamp(0.0, tuning::WILSON_HUNGER);
        player.sanity = payload.vitals.sanity.clamp(0.0, tuning::WILSON_SANITY);
        player.wetness = payload.vitals.wetness.clamp(0.0, 100.0);
        player.temperature_c = payload.temperature;
        player.charlie_hits = payload.vitals.charlie_hits;
        player.kills = payload.vitals.kills;
        player.prototyped_mask_v07 = payload.tech.prototyped_mask;
        player.prototyped_mask = (payload.tech.prototyped_mask & 0xFFFF) as u16;
        player.alive = player.health > 0.0;
        player.in_light = true;
        player.dark_timer = 0.0;
        player.charlie_warning = false;
        player.current_tile_id = if self.scenario == SurvivalScenario::V09CavesUnder {
            Self::cave_tile_at(spawn_x, spawn_z)
        } else {
            opendst_world::worldsim::world_tiles::GRASS
        };

        let mut uids = PlayerItemUids::default();
        if let Some(h) = payload.equipment.hands {
            player.hands = InventorySlot {
                item: ItemKind::from_u8(h.item_kind as u8),
                count: h.count,
                uses: h.durability_uses,
                freshness_permille: h.freshness_permille,
                freshness_remainder: 0.0,
            };
            uids.hands = h.item_uid;
        }
        if let Some(hd) = payload.equipment.head {
            player.head_item = ItemKind::from_u8(hd.item_kind as u8);
            player.head_uses = hd.durability_uses;
            uids.head = hd.item_uid;
        }
        if let Some(bd) = payload.equipment.body {
            player.body_item = ItemKind::from_u8(bd.item_kind as u8);
            player.body_uses = bd.durability_uses;
            uids.body = bd.item_uid;
        }
        for (i, s) in payload.inventory.iter().take(tuning::INVENTORY_SLOTS).enumerate() {
            player.slots[i] = InventorySlot {
                item: ItemKind::from_u8(s.item_kind as u8),
                count: s.count,
                uses: s.durability_uses,
                freshness_permille: s.freshness_permille,
                freshness_remainder: 0.0,
            };
            uids.slots[i] = s.item_uid;
        }
        if player.body_item == ItemKind::Backpack {
            player.backpack_slots = vec![InventorySlot::default(); 8];
            uids.backpack = vec![0; 8];
            for (i, s) in payload.backpack.iter().take(8).enumerate() {
                player.backpack_slots[i] = InventorySlot {
                    item: ItemKind::from_u8(s.item_kind as u8),
                    count: s.count,
                    uses: s.durability_uses,
                    freshness_permille: s.freshness_permille,
                    freshness_remainder: 0.0,
                };
                uids.backpack[i] = s.item_uid;
            }
        }
        let light = PlayerLightState {
            lantern_fuel_s: payload.equipment.lantern_fuel_s,
            lantern_lit: payload.equipment.lantern_lit,
            miner_hat_fuel_s: payload.equipment.miner_hat_fuel_s,
            miner_hat_lit: payload.equipment.miner_hat_lit,
            wormlight_s: payload.equipment.wormlight_s,
        };
        (player, uids, light)
    }

    /// Imports an authoritative `PlayerMigrationPayload` onto this shard, enforcing strict
    /// monotonic `migration_epoch`, target shard identity, non-zero one-time ticket, zero
    /// duplicate `item_uid`s, and single-home exclusivity.
    pub fn v09_import_player_migration_payload(
        &mut self,
        payload: &crate::caves::PlayerMigrationPayload,
        target_portal_id: u32,
    ) -> Result<u32, String> {
        payload
            .verify_item_conservation()
            .map_err(|e| format!("import conservation failed: {e}"))?;
        let player_slot = v09_player_id_to_slot(payload.player_id).ok_or_else(|| {
            format!(
                "invalid player_id {} (must be 1..={})",
                payload.player_id,
                u64::from(u32::MAX) + 1
            )
        })?;
        if payload.one_time_ticket == 0 {
            return Err("one_time_ticket must be non-zero".to_string());
        }
        if self.players.iter().any(|p| p.player_slot == player_slot) {
            return Err(format!(
                "player_id {} already active on target shard",
                payload.player_id
            ));
        }
        {
            let v09 = self
                .v09
                .as_ref()
                .ok_or_else(|| "target world is not a v0.9 shard".to_string())?;
            if payload.target_shard != v09.shard_kind {
                return Err(format!(
                    "target_shard mismatch: payload targets {:?} but shard is {:?}",
                    payload.target_shard, v09.shard_kind
                ));
            }
            let last_epoch = v09
                .migration_epoch_by_player
                .get(&payload.player_id)
                .copied()
                .unwrap_or(0);
            if payload.migration_epoch <= last_epoch {
                return Err(format!(
                    "stale migration_epoch {} <= {last_epoch} for player {}",
                    payload.migration_epoch, payload.player_id
                ));
            }
        }

        let spawn_pos = self
            .entities
            .iter()
            .find_map(|e| match e.kind {
                SurvivalEntityKind::CaveEntrance { portal_id, .. }
                | SurvivalEntityKind::CaveExit { portal_id, .. }
                    if e.alive && portal_id == target_portal_id =>
                {
                    Some((e.x - 1.8, e.z + 1.2))
                }
                _ => None,
            })
            .unwrap_or((0.0, 1.5));

        let (player, uids, light) = self.v09_build_player_from_payload(player_slot, payload, spawn_pos);
        self.players.push(player);
        self.players.sort_by_key(|p| p.player_slot);

        let v09 = self.v09.as_mut().expect("checked above");
        for stack in payload.all_item_stacks() {
            if stack.item_uid >= v09.next_item_uid {
                v09.next_item_uid = stack.item_uid.saturating_add(1);
            }
        }
        v09.item_uids.insert(player_slot, uids);
        v09.player_lights.insert(player_slot, light);
        v09.migration_epoch_by_player
            .insert(payload.player_id, payload.migration_epoch);
        v09.migrations_completed = v09.migrations_completed.saturating_add(1);
        v09.migrated_out_players.remove(&payload.player_id);
        v09.pending_out_players.remove(&player_slot);
        v09.max_simultaneous_shards = 1;
        Ok(player_slot)
    }

    /// Cleanly rolls back a `PendingOut` player on their source shard, preserving exact
    /// pre-migration coordinates, inventory, vitals, and original `migration_epoch`.
    /// Only increments `v09.rollback_errors` on genuine integrity or recovery failures.
    pub fn v09_restore_rolled_back_player(
        &mut self,
        payload: &crate::caves::PlayerMigrationPayload,
    ) -> Result<u32, String> {
        let Some(player_slot) = v09_player_id_to_slot(payload.player_id) else {
            if let Some(v09) = self.v09.as_mut() {
                v09.rollback_errors = v09.rollback_errors.saturating_add(1);
            }
            return Err(format!("invalid rollback player_id {}", payload.player_id));
        };
        if self.v09.is_none() {
            return Err("world is not a v0.9 shard".to_string());
        }

        // Fast-path: player remained atomically locked in place during PendingOut.
        if let Some(player) = self.players.iter_mut().find(|p| p.player_slot == player_slot) {
            let v09 = self.v09.as_mut().expect("checked");
            if let Some(freeze) = v09.pending_out_players.remove(&player_slot) {
                player.x = freeze.x;
                player.z = freeze.z;
                v09.migrated_out_players.remove(&payload.player_id);
                if freeze.original_epoch > 0 {
                    v09.migration_epoch_by_player
                        .insert(payload.player_id, freeze.original_epoch);
                } else {
                    v09.migration_epoch_by_player.remove(&payload.player_id);
                }
                return Ok(player_slot);
            }
            // Active player was NOT locked PendingOut -> genuine rollback integrity anomaly.
            v09.rollback_errors = v09.rollback_errors.saturating_add(1);
            return Err(format!(
                "rollback integrity error: player_id {} active on source without PendingOut lock",
                payload.player_id
            ));
        }

        // Fallback restore when player was absent on disk (e.g., crash snapshot after removal):
        // restore exact pre-migration state without inflating migration_epoch or rollback_errors.
        if let Err(e) = payload.verify_item_conservation() {
            if let Some(v09) = self.v09.as_mut() {
                v09.rollback_errors = v09.rollback_errors.saturating_add(1);
            }
            return Err(format!("rollback conservation failed: {e}"));
        }
        let freeze = self
            .v09
            .as_mut()
            .and_then(|v| v.pending_out_players.remove(&player_slot));
        let spawn_pos = freeze.map(|f| (f.x, f.z)).unwrap_or((0.0, 1.5));
        let (player, uids, light) = self.v09_build_player_from_payload(player_slot, payload, spawn_pos);
        self.players.push(player);
        self.players.sort_by_key(|p| p.player_slot);

        let v09 = self.v09.as_mut().expect("checked");
        for stack in payload.all_item_stacks() {
            if stack.item_uid >= v09.next_item_uid {
                v09.next_item_uid = stack.item_uid.saturating_add(1);
            }
        }
        v09.item_uids.insert(player_slot, uids);
        v09.player_lights.insert(player_slot, light);
        let orig_epoch = freeze
            .map(|f| f.original_epoch)
            .unwrap_or_else(|| payload.migration_epoch.saturating_sub(1));
        if orig_epoch > 0 {
            v09.migration_epoch_by_player
                .insert(payload.player_id, orig_epoch);
        } else {
            v09.migration_epoch_by_player.remove(&payload.player_id);
        }
        v09.migrated_out_players.remove(&payload.player_id);
        v09.max_simultaneous_shards = 1;
        Ok(player_slot)
    }

    /// Cleanly rolls back a `PendingOut` player using either the in-place atomic lock
    /// or an optional persisted WAL payload.
    pub fn v09_rollback_pending_out_player(
        &mut self,
        player_id: u64,
        fallback_payload: Option<&crate::caves::PlayerMigrationPayload>,
    ) -> Result<u32, String> {
        let Some(player_slot) = v09_player_id_to_slot(player_id) else {
            if let Some(v09) = self.v09.as_mut() {
                v09.rollback_errors = v09.rollback_errors.saturating_add(1);
            }
            return Err(format!("invalid rollback player_id {player_id}"));
        };
        if let Some(player) = self.players.iter_mut().find(|p| p.player_slot == player_slot) {
            if let Some(v09) = self.v09.as_mut() {
                if let Some(freeze) = v09.pending_out_players.remove(&player_slot) {
                    player.x = freeze.x;
                    player.z = freeze.z;
                    v09.migrated_out_players.remove(&player_id);
                    if freeze.original_epoch > 0 {
                        v09.migration_epoch_by_player
                            .insert(player_id, freeze.original_epoch);
                    } else {
                        v09.migration_epoch_by_player.remove(&player_id);
                    }
                    return Ok(player_slot);
                }
            }
        }
        if let Some(payload) = fallback_payload {
            self.v09_restore_rolled_back_player(payload)
        } else {
            if let Some(v09) = self.v09.as_mut() {
                v09.rollback_errors = v09.rollback_errors.saturating_add(1);
            }
            Err(format!(
                "cannot roll back missing player_id {player_id} without WAL payload"
            ))
        }
    }

    /// Records or updates a durable WAL record in `v09.wal_entries`.
    pub fn v09_record_wal(&mut self, record: ShardWalRecord) {
        let Some(v09) = self.v09.as_mut() else {
            return;
        };
        if let Some(existing) = v09
            .wal_entries
            .iter_mut()
            .find(|r| r.transfer_id == record.transfer_id)
        {
            *existing = record;
        } else {
            v09.wal_entries.push(record);
        }
    }

    /// Merges durable WAL entries reloaded from `migration_wal.json` into `v09.wal_entries`
    /// on cold boot and brings in-memory `PendingOut` locks / `CommittedOut` removals up to date.
    pub fn v09_merge_wal_entries(&mut self, persisted: &[ShardWalRecord]) -> usize {
        fn state_rank(state: ShardWalState) -> u8 {
            match state {
                ShardWalState::PendingOut | ShardWalState::Staging => 1,
                ShardWalState::CommittedOut
                | ShardWalState::CommittedIn
                | ShardWalState::RolledBack => 2,
            }
        }
        let Some(v09) = self.v09.as_mut() else {
            return 0;
        };
        let mut applied = 0usize;
        for rec in persisted {
            if let Some(existing) = v09
                .wal_entries
                .iter_mut()
                .find(|r| r.transfer_id == rec.transfer_id)
            {
                let newer = state_rank(rec.state) > state_rank(existing.state)
                    || (state_rank(rec.state) == state_rank(existing.state)
                        && (rec.tick > existing.tick
                            || (existing.payload.is_none() && rec.payload.is_some())));
                if newer {
                    *existing = rec.clone();
                    applied += 1;
                }
            } else {
                v09.wal_entries.push(rec.clone());
                applied += 1;
            }
        }
        // Apply any CommittedOut records that ran after the last .odsv save, and lock any
        // PendingOut players so they cannot mutate before dual-shard reconciliation completes.
        let mut committed_out_to_remove: Vec<(u64, u16, u64)> = Vec::new();
        let mut pending_out_to_lock: Vec<(u32, u64)> = Vec::new();
        for rec in &v09.wal_entries {
            match rec.state {
                ShardWalState::CommittedOut if rec.source_shard == v09.shard_id => {
                    let cur_epoch = v09
                        .migration_epoch_by_player
                        .get(&rec.player_id)
                        .copied()
                        .unwrap_or(0);
                    if rec.migration_epoch > cur_epoch {
                        committed_out_to_remove.push((
                            rec.player_id,
                            rec.target_shard,
                            rec.migration_epoch,
                        ));
                    }
                }
                ShardWalState::PendingOut if rec.source_shard == v09.shard_id => {
                    if let Some(slot) = v09_player_id_to_slot(rec.player_id) {
                        pending_out_to_lock.push((slot, rec.migration_epoch.saturating_sub(1)));
                    }
                }
                _ => {}
            }
        }
        for (pid, target_shard, epoch) in committed_out_to_remove {
            if let Some(v09) = self.v09.as_mut() {
                v09.migration_epoch_by_player
                    .entry(pid)
                    .and_modify(|e| *e = (*e).max(epoch))
                    .or_insert(epoch);
            }
            self.v09_remove_migrated_player(pid, target_shard);
        }
        for (slot, orig_epoch) in pending_out_to_lock {
            if let Some(player) = self.players.iter().find(|p| p.player_slot == slot) {
                let (px, pz) = (player.x, player.z);
                if let Some(v09) = self.v09.as_mut() {
                    v09.pending_out_players
                        .entry(slot)
                        .or_insert(PendingOutFreeze {
                            x: px,
                            z: pz,
                            original_epoch: orig_epoch,
                        });
                }
            }
        }
        applied
    }

    /// Cold-boot WAL recovery:
    /// - Always purges uncommitted `Staging` entries on target immediately.
    /// - When `defer_pending_out_for_ipc == true`, keeps `PendingOut` players locked in
    ///   `v09.pending_out_players` and returns those WAL records for peer reconciliation
    ///   (`WalReconcileQuery` / `WalReconcileReply`) instead of unilaterally restoring.
    /// - When `defer_pending_out_for_ipc == false` (single-shard offline fallback), rolls back
    ///   `PendingOut` entries cleanly in place.
    pub fn v09_prepare_boot_wal_recovery(
        &mut self,
        defer_pending_out_for_ipc: bool,
    ) -> (usize, Vec<ShardWalRecord>) {
        let Some(v09) = self.v09.as_mut() else {
            return (0, Vec::new());
        };
        let mut to_rollback: Vec<(u64, Option<crate::caves::PlayerMigrationPayload>)> = Vec::new();
        let mut pending_reconcile: Vec<ShardWalRecord> = Vec::new();
        let mut pending_slots_to_lock: Vec<(u32, u64)> = Vec::new();
        let mut recovered = 0usize;
        for rec in &mut v09.wal_entries {
            match rec.state {
                ShardWalState::PendingOut => {
                    if defer_pending_out_for_ipc {
                        if let Some(slot) = v09_player_id_to_slot(rec.player_id) {
                            pending_slots_to_lock.push((slot, rec.migration_epoch.saturating_sub(1)));
                        }
                        pending_reconcile.push(rec.clone());
                    } else {
                        to_rollback.push((rec.player_id, rec.payload.take()));
                        rec.state = ShardWalState::RolledBack;
                        recovered += 1;
                    }
                }
                ShardWalState::Staging => {
                    rec.payload = None;
                    rec.state = ShardWalState::RolledBack;
                    recovered += 1;
                }
                ShardWalState::CommittedOut
                | ShardWalState::CommittedIn
                | ShardWalState::RolledBack => {
                    rec.payload = None;
                }
            }
        }
        for (slot, orig_epoch) in pending_slots_to_lock {
            if let Some(player) = self.players.iter().find(|p| p.player_slot == slot) {
                let (px, pz) = (player.x, player.z);
                if let Some(v09) = self.v09.as_mut() {
                    v09.pending_out_players
                        .entry(slot)
                        .or_insert(PendingOutFreeze {
                            x: px,
                            z: pz,
                            original_epoch: orig_epoch,
                        });
                }
            }
        }
        for (pid, payload) in to_rollback {
            let _ = self.v09_rollback_pending_out_player(pid, payload.as_ref());
        }
        (recovered, pending_reconcile)
    }

    /// Offline single-shard cold-boot crash recovery: purges uncommitted `Staging` and cleanly
    /// rolls back `PendingOut` when no peer IPC link is configured.
    pub fn v09_recover_incomplete_wal(&mut self) -> usize {
        self.v09_prepare_boot_wal_recovery(false).0
    }

    pub fn v09_take_pending_portal_requests(&mut self) -> Vec<(u32, u32)> {
        self.v09
            .as_mut()
            .map(|v09| std::mem::take(&mut v09.pending_portal_requests))
            .unwrap_or_default()
    }

    pub fn v09_portal_target(&self, portal_id: u32) -> Option<(u16, u32, opendst_world::ShardKind)> {
        self.entities.iter().find_map(|e| {
            if !e.alive {
                return None;
            }
            match e.kind {
                SurvivalEntityKind::CaveEntrance {
                    portal_id: pid,
                    target_shard_id,
                    target_portal_id,
                } if pid == portal_id => Some((target_shard_id, target_portal_id, opendst_world::ShardKind::Caves)),
                SurvivalEntityKind::CaveExit {
                    portal_id: pid,
                    target_shard_id,
                    target_portal_id,
                } if pid == portal_id => Some((target_shard_id, target_portal_id, opendst_world::ShardKind::Master)),
                _ => None,
            }
        })
    }

    pub fn v09_item_conservation_hash_for_player(&self, player_slot: u32) -> [u8; 16] {
        let Some(player) = self.players.iter().find(|p| p.player_slot == player_slot) else {
            return [0u8; 16];
        };
        let uids = self
            .v09
            .as_ref()
            .and_then(|v| v.item_uids.get(&player_slot))
            .cloned()
            .unwrap_or_default();
        let mut stacks: Vec<(u64, u16, u16, u16, u16)> = Vec::new();
        if player.hands.item != ItemKind::None && player.hands.count > 0 {
            stacks.push((uids.hands, player.hands.item as u16, player.hands.count, player.hands.uses, player.hands.freshness_permille));
        }
        if player.head_item != ItemKind::None {
            stacks.push((uids.head, player.head_item as u16, 1, player.head_uses, 0));
        }
        if player.body_item != ItemKind::None {
            stacks.push((uids.body, player.body_item as u16, 1, player.body_uses, 0));
        }
        for (i, s) in player.slots.iter().enumerate() {
            if s.item != ItemKind::None && s.count > 0 {
                stacks.push((uids.slots[i], s.item as u16, s.count, s.uses, s.freshness_permille));
            }
        }
        for (i, s) in player.backpack_slots.iter().enumerate() {
            if s.item != ItemKind::None && s.count > 0 {
                let uid = uids.backpack.get(i).copied().unwrap_or(0);
                stacks.push((uid, s.item as u16, s.count, s.uses, s.freshness_permille));
            }
        }
        stacks.sort_unstable();
        let mut hasher = crate::DigestHasher::new();
        hasher.write_u32(stacks.len() as u32);
        for (uid, kind, count, uses, fresh) in stacks {
            hasher.write_u64(uid);
            hasher.write_u16(kind);
            hasher.write_u16(count);
            hasher.write_u16(uses);
            hasher.write_u16(fresh);
        }
        let d = hasher.finish();
        let mut out = [0u8; 16];
        out[..8].copy_from_slice(&d.lo.to_le_bytes());
        out[8..].copy_from_slice(&d.hi.to_le_bytes());
        out
    }

    pub fn v09_hud_fields(&self, player_slot: u32) -> Option<V09CaveHudFields> {
        let v09 = self.v09.as_ref()?;
        let player = self.players.iter().find(|p| p.player_slot == player_slot)?;
        let player_id = u64::from(player_slot) + 1;
        let light = v09
            .player_lights
            .get(&player_slot)
            .copied()
            .unwrap_or_default();
        let active_portal_id = self
            .entities
            .iter()
            .filter_map(|e| {
                if !e.alive || distance_sq(player.x, player.z, e.x, e.z) > 2.8 * 2.8 {
                    return None;
                }
                match e.kind {
                    SurvivalEntityKind::CaveEntrance { portal_id, .. }
                    | SurvivalEntityKind::CaveExit { portal_id, .. } => Some(portal_id),
                    _ => None,
                }
            })
            .next()
            .unwrap_or(0);
        let (sinkhole_beam_active, quake_phase, bats_alive) = if let Some(cave) = &v09.cave_world {
            let beam = cave.sim_time_s >= crate::caves::tuning::CAVE_LIGHT_WAKE_TIME
                && cave.portals.iter().any(|p| p.emits_sinkhole_beam);
            let qphase = match cave.earthquake.phase {
                crate::caves::EarthquakePhase::Idle => 0,
                crate::caves::EarthquakePhase::Warning => 1,
                crate::caves::EarthquakePhase::Quaking => 2,
            };
            let bats = cave
                .bats
                .values()
                .filter(|b| b.state != crate::caves::BatState::Dead)
                .count()
                .min(u16::MAX as usize) as u16;
            (beam, qphase, bats)
        } else {
            (false, 0, 0)
        };
        Some(V09CaveHudFields {
            shard_id: v09.shard_id,
            shard_kind: crate::caves::shard_kind_code(v09.shard_kind),
            migration_epoch: v09.migration_epoch_by_player.get(&player_id).copied().unwrap_or(0),
            migrations_completed: v09.migrations_completed,
            active_portal_id,
            sinkhole_beam_active,
            in_cave_light: player.in_light,
            lantern_equipped: player.hands.item == ItemKind::Lantern,
            lantern_lit: player.hands.item == ItemKind::Lantern && light.lantern_lit && light.lantern_fuel_s > 0.0,
            lantern_fuel_s: light.lantern_fuel_s,
            miner_hat_equipped: player.head_item == ItemKind::MinerHat,
            miner_hat_lit: player.head_item == ItemKind::MinerHat && light.miner_hat_lit && light.miner_hat_fuel_s > 0.0,
            miner_hat_fuel_s: light.miner_hat_fuel_s,
            wormlight_remaining_s: light.wormlight_s,
            quake_phase,
            quake_count: v09.quake_count,
            quake_drops_spawned: v09.quake_drops_spawned,
            lightbulbs_picked: v09.lightbulbs_picked,
            bats_alive,
            bats_killed: v09.bats_killed,
            sanity_rate_x1000: v09.last_sanity_rate_x1000,
            item_count_total: self.v09_player_item_count_total(player_slot),
            duplicate_item_uids: self.v09_duplicate_item_uid_count(),
            max_simultaneous_shards: v09.max_simultaneous_shards,
            rollback_errors: v09.rollback_errors,
            item_conservation_hash: self.v09_item_conservation_hash_for_player(player_slot),
        })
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
                ambient_temp_c_x10: if self.v08.is_some() {
                    20
                } else if let Some(cave) = self.v09.as_ref().and_then(|v| v.cave_world.as_ref()) {
                    (cave.cave_ambient_temperature() * 10.0)
                        .round()
                        .clamp(-500.0, 1500.0) as i16
                } else {
                    200
                },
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
        let pending_out_slots: std::collections::BTreeSet<u32> = self
            .v09
            .as_ref()
            .map(|v| v.pending_out_players.keys().copied().collect())
            .unwrap_or_default();
        let is_v10_sleep = self.v10.is_some();
        for player in &mut self.players {
            player.move_x = 0.0;
            player.move_z = 0.0;
            if pending_out_slots.contains(&player.player_slot) {
                continue;
            }
            player.attack_cooldown_s = (player.attack_cooldown_s - safe_dt).max(0.0);
            if is_v10_sleep {
                player.sleep_timer_s = (player.sleep_timer_s - safe_dt).max(0.0);
            }
        }
        let mut cas_batch: Vec<PendingCasOp> = Vec::new();
        for command in commands {
            let slot = command_player_slot(command);
            if self.v09.is_some() {
                if !self.players.iter().any(|p| p.player_slot == slot)
                    || pending_out_slots.contains(&slot)
                {
                    continue;
                }
            } else {
                self.ensure_player(slot);
            }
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
                SurvivalCommand::UsePortal { portal_id, .. } => {
                    self.use_portal(slot, *portal_id);
                }
                SurvivalCommand::CaveLightAction { action, slot: item_slot, .. } => {
                    self.cave_light_action(slot, *action, *item_slot);
                }
                SurvivalCommand::SelectCharacter { character_id, .. } => {
                    self.select_character(slot, *character_id);
                }
                SurvivalCommand::UseCharacterPerk { action, param, .. } => {
                    self.use_character_perk(slot, *action, *param);
                }
                SurvivalCommand::DeployStructureAt { recipe_id, x, z, .. } => {
                    self.deploy_structure_at(slot, *recipe_id, *x, *z);
                }
                SurvivalCommand::SelectFullCharacter { character_id, .. } => {
                    self.select_full_character(slot, *character_id);
                }
                SurvivalCommand::UseExtendedPerk { action, param, .. } => {
                    self.use_extended_perk(slot, *action, *param);
                }
                SurvivalCommand::CookFullPot { ing0, ing1, ing2, ing3, portable, .. } => {
                    self.cook_full_pot(slot, *ing0, *ing1, *ing2, *ing3, *portable);
                }
                SurvivalCommand::EcosystemAction { action, target_id, param, .. } => {
                    self.ecosystem_action(slot, *action, *target_id, *param);
                }
                SurvivalCommand::FarmingRuinsAction { action, x_q, z_q, param, .. } => {
                    self.farming_ruins_action(slot, *action, *x_q, *z_q, *param);
                }
                SurvivalCommand::OceanBoatAction { action, dir_x_q, dir_z_q, param, .. } => {
                    self.ocean_boat_action(slot, *action, *dir_x_q, *dir_z_q, *param);
                }
                SurvivalCommand::LunarEndgameAction { action, param, .. } => {
                    self.lunar_endgame_action(slot, *action, *param);
                }
            }
        }
        if !cas_batch.is_empty() {
            self.apply_v08_container_cas_batch(&cas_batch);
        }

        let bound = if self.v07.is_some() || self.v08.is_some() || self.v09.is_some() {
            self.half_bound
        } else {
            118.0
        };
        let is_v08 = self.scenario == SurvivalScenario::V08RaidCoop;
        let is_v09_caves = self.scenario == SurvivalScenario::V09CavesUnder;
        let v10_map_dims = if self.v10.is_some() {
            self.v07.as_ref().map(|v| (v.map_width, v.map_height, v.tile_scale))
        } else {
            None
        };
        let mut anim_transitions_delta: u32 = 0;
        let mut reveal_positions: Vec<(f32, f32)> = Vec::new();
        for player in &mut self.players {
            if pending_out_slots.contains(&player.player_slot) {
                player.anim_state = EntityAnimState::Idle;
                continue;
            }
            let ghost_mobile = is_v08 && player.life_state == crate::bosses::PlayerLifeState::Ghost;
            if !player.alive && !ghost_mobile { continue; }
            if is_v08 && (player.freeze_timer_s > 0.0 || player.sleep_timer_s > 0.0) {
                player.anim_state = EntityAnimState::Idle;
                continue;
            }
            let road_mult = if let Some(v07) = &self.v07 {
                if v07.tile_at_world(player.x, player.z) == opendst_world::worldsim::world_tiles::ROAD {
                    1.3
                } else {
                    1.0
                }
            } else {
                1.0
            };
            let armor_slow = if player.body_item == ItemKind::ArmorMarble && player.body_uses > 0 {
                crate::data::tuning::ARMORMARBLE_SLOW
            } else {
                1.0
            };
            let step_speed = tuning::WILSON_RUN_SPEED * road_mult * armor_slow;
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
                    if is_v09_caves {
                        player.current_tile_id = Self::cave_tile_at(player.x, player.z);
                    }
                }
                if v10_map_dims.is_some() {
                    reveal_positions.push((player.x, player.z));
                }
            }
            if player.move_x.abs() >= player.move_z.abs() && player.move_x != 0.0 {
                player.facing = if player.move_x > 0.0 { 0 } else { 1 };
            } else if player.move_z != 0.0 {
                player.facing = if player.move_z < 0.0 { 2 } else { 3 };
            }
            if player.chop_anim_ticks > 0 { player.chop_anim_ticks -= 1; }
            let prev_anim = player.anim_state;
            player.anim_state = if v10_map_dims.is_some() {
                if player.sleep_timer_s > 0.0 {
                    EntityAnimState::Sleep
                } else if player.chop_anim_ticks > 0 {
                    EntityAnimState::Chop
                } else if player.attack_cooldown_s > 0.0 {
                    EntityAnimState::Attack
                } else if player.move_x != 0.0 || player.move_z != 0.0 {
                    EntityAnimState::Run
                } else {
                    EntityAnimState::Idle
                }
            } else if player.chop_anim_ticks > 0 {
                EntityAnimState::Chop
            } else if player.move_x != 0.0 || player.move_z != 0.0 {
                EntityAnimState::Run
            } else {
                EntityAnimState::Idle
            };
            if player.anim_state != prev_anim {
                anim_transitions_delta = anim_transitions_delta.saturating_add(1);
            }
        }
        if let (Some(v10), Some((mw, mh, ts))) = (self.v10.as_mut(), v10_map_dims) {
            v10.anim_state_transitions = v10.anim_state_transitions.saturating_add(anim_transitions_delta);
            for (rx, rz) in reveal_positions {
                v10.reveal_around_world_pos(rx, rz, mw, mh, ts);
            }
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

        let prev_phase = self.current_phase();
        self.tick = self.tick.saturating_add(1);
        let mut cook_finish_events: Vec<(u32, f32, f32)> = Vec::new();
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
                            cook_finish_events.push((entity.id, entity.x, entity.z));
                        }
                    }
                _ => {}
            }
        }
        if let Some(v10) = self.v10.as_mut() {
            for (eid, ex, ez) in cook_finish_events {
                v10.push_audio_event(self.tick, AudioEventKind::CookFinish, eid, ex, ez);
            }
        }

        let phase = self.current_phase();
        if let Some(v10) = self.v10.as_mut() {
            if phase != prev_phase || phase != v10.last_phase {
                let (px, pz) = self.players.first().map_or((0.0, 0.0), |p| (p.x, p.z));
                v10.last_phase = phase;
                v10.push_audio_event(self.tick, AudioEventKind::PhaseChange, 0, px, pz);
            }
        }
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
        let cave_ambient_temp = self
            .v09
            .as_ref()
            .and_then(|v| v.cave_world.as_ref())
            .map(|c| c.cave_ambient_temperature());
        let is_v10 = self.v10.is_some();
        let mut pending_audio: Vec<(AudioEventKind, u32, f32, f32)> = Vec::new();
        for player in &mut self.players {
            if !player.alive || pending_out_slots.contains(&player.player_slot) {
                continue;
            }
            let use_char_rules = is_v10 || player.character.kind != crate::characters::CharacterKind::Wilson;
            let max_hp = player.effective_max_health();
            let max_san = player.effective_max_sanity();
            let old_hunger = player.hunger;
            let hunger_rate = if use_char_rules {
                player.character.effective_hunger_drain_per_sec()
            } else {
                tuning::WILSON_HUNGER_RATE
            };
            let hunger_loss = hunger_rate * effective_dt;
            player.hunger = (player.hunger - hunger_loss).max(0.0);
            if old_hunger <= 0.0 {
                player.health = (player.health - tuning::STARVE_DAMAGE_RATE * effective_dt).max(0.0);
            } else if hunger_loss > old_hunger && hunger_rate > 0.0 {
                player.health = (player.health - tuning::STARVE_DAMAGE_RATE * (hunger_loss - old_hunger) / hunger_rate).max(0.0);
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
            let holding_lighter = player.hands.item == ItemKind::Lighter
                && player.character.kind == crate::characters::CharacterKind::Willow
                && player.character.willow.lit
                && player.character.willow.fuel_sec > 0.0;
            if player.head_item == ItemKind::TopHat && player.head_uses > 0 && effective_dt > 0.0 {
                // TopHat passive dapperness (+3.3/min = +0.055/s).
                player.sanity = (player.sanity + (3.3 / 60.0) * effective_dt).clamp(0.0, max_san);
            }
            if player.hands.item == ItemKind::NightSword && player.hands.uses > 0 && effective_dt > 0.0 {
                // Dark Sword minor sanity drain (-20/min = -1/3 per sec).
                let raw_drain = -(20.0 / 60.0) * effective_dt;
                let scaled = if use_char_rules {
                    player.character.effective_sanity_drain(raw_drain, false, false)
                } else {
                    raw_drain
                };
                player.sanity = (player.sanity + scaled).clamp(0.0, max_san);
            }
            let mut v09_personal_light = false;
            if let Some(v09) = self.v09.as_mut() {
                let light = v09.player_lights.entry(player.player_slot).or_default();
                if player.hands.item == ItemKind::Lantern && light.lantern_lit && light.lantern_fuel_s > 0.0 {
                    light.lantern_fuel_s = (light.lantern_fuel_s - effective_dt).max(0.0);
                    player.hands.uses = light.lantern_fuel_s.ceil() as u16;
                    if light.lantern_fuel_s <= 0.0 {
                        light.lantern_lit = false;
                    } else {
                        v09_personal_light = true;
                    }
                }
                if player.head_item == ItemKind::MinerHat && light.miner_hat_lit && light.miner_hat_fuel_s > 0.0 {
                    light.miner_hat_fuel_s = (light.miner_hat_fuel_s - effective_dt).max(0.0);
                    player.head_uses = light.miner_hat_fuel_s.ceil() as u16;
                    if light.miner_hat_fuel_s <= 0.0 {
                        light.miner_hat_lit = false;
                    } else {
                        v09_personal_light = true;
                    }
                }
                if light.wormlight_s > 0.0 {
                    light.wormlight_s = (light.wormlight_s - effective_dt).max(0.0);
                    if light.wormlight_s > 0.0 {
                        v09_personal_light = true;
                    }
                }
            }
            let mut rain_rate_now = 0.0f32;
            if let Some(env) = env_report {
                rain_rate_now = env.weather.rain_rate;
                let beard_bits = if use_char_rules
                    && player.character.kind == crate::characters::CharacterKind::Wilson
                {
                    player.character.wilson.beard_bits().min(u16::from(u8::MAX)) as u8
                } else {
                    0
                };
                let loadout = crate::climate::ThermalLoadout {
                    head: player.head_item.to_climate_gear(),
                    body: player.body_item.to_climate_gear(),
                    hands: player.hands.item.to_climate_gear(),
                    beard_bits,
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
                    player.health = (player.health + temp_res.health_delta).clamp(0.0, max_hp);
                }
                if wet_res.sanity_delta != 0.0 {
                    let s_delta = if use_char_rules {
                        player.character.effective_sanity_drain(wet_res.sanity_delta, false, false)
                    } else {
                        wet_res.sanity_delta
                    };
                    player.sanity = (player.sanity + s_delta).clamp(0.0, max_san);
                }
                if let Some(strike) = env.weather.lightning_strike {
                    pending_audio.push((AudioEventKind::Thunder, 0, strike.x, strike.z));
                    if !strike.absorbed_by_rod {
                        let radius = crate::climate::tuning::LIGHTNING_STRIKE_RADIUS as f32;
                        if distance_sq(player.x, player.z, strike.x, strike.z) <= radius * radius {
                            let dmg = crate::climate::tuning::LIGHTNING_DAMAGE as f32;
                            player.health = (player.health - dmg).max(0.0);
                        }
                    }
                }
            }
            if use_char_rules && effective_dt > 0.0 {
                let ctx = crate::characters::CharacterTickContext {
                    is_raining: rain_rate_now > 0.05,
                    rain_intensity: rain_rate_now,
                    wetness: player.wetness,
                    is_starving: player.hunger <= 0.0,
                    current_sanity: player.sanity,
                    ..Default::default()
                };
                let delta = player.character.step_perks(effective_dt, &ctx);
                if player.character.kind == crate::characters::CharacterKind::Willow
                    && player.hands.item == ItemKind::Lighter
                {
                    player.hands.uses = player.character.willow.fuel_sec.ceil() as u16;
                }
                if delta.health_delta != 0.0 {
                    let cur_max_hp = player.effective_max_health();
                    player.health = (player.health + delta.health_delta).clamp(0.0, cur_max_hp);
                }
                if delta.sanity_delta != 0.0 {
                    let cur_max_san = player.effective_max_sanity();
                    player.sanity = (player.sanity + delta.sanity_delta).clamp(0.0, cur_max_san);
                }
                if delta.wx78_spark_ticks > 0 || delta.beard_stage_advanced || delta.wolfgang_form_changed {
                    pending_audio.push((AudioEventKind::PerkProc, player.entity_id, player.x, player.z));
                }
            }
            if is_v09_caves {
                if let Some(amb_c) = cave_ambient_temp {
                    player.temperature_c += (amb_c - player.temperature_c) * (effective_dt * 0.05).min(1.0);
                }
                let in_cave_world_light = self
                    .v09
                    .as_ref()
                    .and_then(|v| v.cave_world.as_ref())
                    .is_some_and(|c| c.is_point_in_light(player.x, player.z));
                player.in_light = holding_torch
                    || holding_lighter
                    || v09_personal_light
                    || in_cave_world_light
                    || lights.iter().any(|&(x, z)| {
                        distance_sq(player.x, player.z, x, z)
                            <= tuning::CAMPFIRE_LIGHT_RADIUS * tuning::CAMPFIRE_LIGHT_RADIUS
                    });
                let sanity_rate = if player.in_light {
                    crate::caves::tuning::SANITY_NIGHT_LIGHT as f32
                } else {
                    crate::caves::tuning::SANITY_NIGHT_DARK as f32
                };
                player.sanity = (player.sanity + sanity_rate * effective_dt).clamp(0.0, max_san);
                if let Some(v09) = self.v09.as_mut() {
                    v09.last_sanity_rate_x1000 = (sanity_rate * 1000.0).round() as i16;
                }
            } else {
                player.in_light = !is_night
                    || holding_torch
                    || holding_lighter
                    || v09_personal_light
                    || lights.iter().any(|&(x, z)| distance_sq(player.x, player.z, x, z) <= tuning::CAMPFIRE_LIGHT_RADIUS * tuning::CAMPFIRE_LIGHT_RADIUS);
                if !player.in_light {
                    let raw = tuning::SANITY_NIGHT_DARK * effective_dt;
                    let delta = if use_char_rules {
                        player.character.effective_sanity_drain(raw, true, true)
                    } else {
                        raw
                    };
                    player.sanity = (player.sanity + delta).max(0.0);
                } else if is_dusk || is_night {
                    let raw = tuning::SANITY_NIGHT_MID * effective_dt;
                    let delta = if use_char_rules {
                        player.character.effective_sanity_drain(raw, true, false)
                    } else {
                        raw
                    };
                    player.sanity = (player.sanity + delta).max(0.0);
                }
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
        if let Some(v10) = self.v10.as_mut() {
            for (kind, eid, ex, ez) in pending_audio {
                v10.push_audio_event(self.tick, kind, eid, ex, ez);
            }
            v10.mob_sleep_timers.retain(|_, rem| {
                *rem = (*rem - effective_dt).max(0.0);
                *rem > 0.0
            });
        }
        if let (Some(v07), Some(p0)) = (self.v07.as_mut(), self.players.first()) {
            v07.climate.player_temp = p0.temp_state.clone();
            v07.climate.player_wetness = p0.wetness_state;
            v07.climate.heat_rock = p0.heat_rock;
        }
        self.tick_perishables(effective_dt, base_perish_mult);
        self.step_abigail_allies(safe_dt);
        self.step_mob_ai(safe_dt);
        if self.v08.is_some() {
            self.step_v08_raid(safe_dt, safe_scale);
        }
        if self.v09.is_some() {
            self.step_v09_caves(effective_dt);
            self.v09_sync_all_item_uids();
        }
        if self.phase2.is_some() {
            self.step_phase2(safe_dt, effective_dt);
        }
    }

    pub fn new_v21_roster_bosses(seed: u64) -> Self {
        Self::new_phase2_world(seed, SurvivalScenario::V21RosterBosses)
    }

    pub fn new_v22_eco_ruins(seed: u64) -> Self {
        Self::new_phase2_world(seed, SurvivalScenario::V22EcoRuins)
    }

    pub fn new_v23_ocean_lunar(seed: u64) -> Self {
        Self::new_phase2_world(seed, SurvivalScenario::V23OceanLunar)
    }

    pub fn new_full_dst(seed: u64) -> Self {
        Self::new_phase2_world(seed, SurvivalScenario::FullDst)
    }

    fn new_phase2_world(seed: u64, scenario: SurvivalScenario) -> Self {
        let mut world = Self::new_day1_clearing(seed);
        world.scenario = scenario;
        world.phase2 = Some(Phase2WorldData::new(seed, scenario));
        let lab_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: lab_id,
            x: 3.0,
            z: -2.5,
            kind: SurvivalEntityKind::ResearchLab,
            alive: true,
        });
        let firepit_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: firepit_id,
            x: -3.0,
            z: -2.5,
            kind: SurvivalEntityKind::Firepit {
                fuel: crate::data::tuning::FIREPIT_FUEL_START,
                max_fuel: crate::data::tuning::FIREPIT_FUEL_MAX,
            },
            alive: true,
        });
        if scenario == SurvivalScenario::FullDst {
            // Authentic clearing camp/savanna resources so every Phase 2 loop
            // (crafting/deploy, 81-recipe cooking, beefalo taming/saddling/mounting,
            // ancient altar repair, Antlion tribute/combat, ocean sailing) runs with
            // real gathering & consumption and zero spawn-camping.
            let cookpot_id = world.allocate_entity_id();
            world.entities.push(SurvivalEntity {
                id: cookpot_id,
                x: 3.2,
                z: 2.6,
                kind: SurvivalEntityKind::Cookpot {
                    slots: [ItemKind::None; 4],
                    cook_timer: 0.0,
                    cook_duration_s: 0.0,
                    cook_result: ItemKind::None,
                },
                alive: true,
            });
            for (x, z, gold) in [(6.5, 4.5, 1), (-6.5, 4.0, 1), (7.5, -5.5, 1)] {
                let id = world.allocate_entity_id();
                world.entities.push(SurvivalEntity {
                    id,
                    x,
                    z,
                    kind: SurvivalEntityKind::Rock {
                        rocks_left: crate::data::tuning::ROCKS_MINE as u8,
                        flint_left: 1,
                        gold_left: gold,
                    },
                    alive: true,
                });
            }
            for (x, z) in [(-2.0, 1.5), (2.0, 1.5), (1.0, -2.0)] {
                world.spawn_ground(x, z, ItemKind::Flint, 1, 0);
            }
            for (x, z) in [(-1.8, 2.2), (1.8, 2.4), (-2.8, 0.5)] {
                world.spawn_ground(x, z, ItemKind::Twigs, 2, 0);
            }
            for (x, z) in [(2.2, 0.4), (2.6, -0.8), (-1.2, 3.0), (-2.2, 3.2)] {
                world.spawn_ground(x, z, ItemKind::CutGrass, 2, 0);
            }
            for (x, z) in [(-2.5, -1.0), (1.5, -1.5), (3.0, 1.0)] {
                world.spawn_ground(x, z, ItemKind::Log, 2, 0);
            }
            for (x, z) in [(4.2, -1.2), (4.6, 0.8)] {
                world.spawn_ground(x, z, ItemKind::Rocks, 4, 0);
            }
            world.spawn_ground(1.2, 2.8, ItemKind::Berries, 4, 0);
            world.spawn_ground(-1.5, -3.2, ItemKind::Berries, 2, 0);
            world.spawn_ground(0.8, 3.2, ItemKind::Carrot, 2, 0);
            world.spawn_ground(-0.8, 3.0, ItemKind::Meat, 2, 0);
            world.spawn_ground(-4.2, 2.2, ItemKind::Nitre, 2, 0);
            world.spawn_ground(5.4, 0.4, ItemKind::BeefaloWool, 2, 0);
        }
        world
    }

    fn step_phase2(&mut self, safe_dt: f32, effective_dt: f32) {
        let phase = self.current_phase();
        let season = self
            .v07
            .as_ref()
            .map(|v| v.climate.clock.season)
            .unwrap_or(crate::climate::SeasonKind::Autumn);
        let is_night = phase == DayPhase::Night;
        let is_spring = season == crate::climate::SeasonKind::Spring;
        let targets: Vec<crate::bosses_ext::BossTargetInput> = self
            .players
            .iter()
            .map(|p| crate::bosses_ext::BossTargetInput {
                player_id: p.player_slot,
                x: p.x,
                z: p.z,
                alive: p.alive,
                armor: crate::bosses::ArmorKind::None,
                insulated_or_blocking: false,
            })
            .collect();
        let player_pos = self.players.first().map_or((0.0, 0.0), |p| (p.x, p.z));
        let in_light = self.players.first().is_some_and(|p| p.in_light);

        let mut boss_damage_to_players: Vec<(u32, f32)> = Vec::new();
        let mut boat_sync: Vec<(u32, f32, f32)> = Vec::new();
        if let Some(p2) = self.phase2.as_mut() {
            for p in &self.players {
                let Ok(slot_u8) = u8::try_from(p.player_slot) else { continue; };
                if let Some(ch) = p2.extended_characters.get_mut(&slot_u8) {
                    let ctx = crate::characters_ext::ExtTickContext {
                        dt_sec: safe_dt,
                        is_night_or_dark: is_night && !p.in_light,
                        monster_sanity_drain_per_sec: 0.0,
                        wetness_delta: 0.0,
                        is_spring,
                        on_marsh_turf: false,
                        merm_king_alive: false,
                        active_light_nearby: p.in_light,
                        ambient_cold_drain: 0.0,
                    };
                    let _ = ch.step_tick(&ctx);
                }
            }

            if !p2.extended_bosses.bosses.is_empty() && !targets.is_empty() {
                let outcome = p2.extended_bosses.step(safe_dt, &targets);
                for (pid, dmg) in outcome.player_damage {
                    if dmg.is_finite() && dmg > 0.0 {
                        boss_damage_to_players.push((pid, dmg));
                    }
                }
                for boss in p2.extended_bosses.bosses.values() {
                    if !boss.alive {
                        p2.bosses_defeated_mask |= 1u16 << (boss.kind as u8);
                    }
                }
            }

            p2.ecosystem.step(
                f64::from(safe_dt),
                season,
                phase,
                player_pos,
                false,
                in_light,
                &[],
            );
            let _ = p2.farming_full.step(effective_dt, season);
            let _ = p2.ruins.step(effective_dt);
            let _ = p2.ocean.tick(f64::from(safe_dt));
            if let Some(boat) = p2.ocean.boats.get(&1) {
                for p in &self.players {
                    if let Some((bx, bz)) = boat.passenger_world_pos(u64::from(p.player_slot)) {
                        if bx.is_finite() && bz.is_finite() {
                            boat_sync.push((p.player_slot, bx as f32, bz as f32));
                        }
                    }
                }
            }
            if let Some(mal) = &p2.ocean.malbatross {
                if mal.defeated {
                    p2.bosses_defeated_mask |= 1u16 << 6;
                }
            }
            let _ = p2.lunar.tick(f64::from(effective_dt));
            if p2.lunar.fuelweaver.as_ref().is_some_and(|fw| fw.defeated) {
                p2.bosses_defeated_mask |= 1u16 << 7;
            }
            if p2.lunar.champion.as_ref().is_some_and(|ch| ch.phase == crate::lunar::ChampionPhase::Defeated) {
                p2.bosses_defeated_mask |= 1u16 << 8;
            }
        }

        for (pid, dmg) in boss_damage_to_players {
            if let Some(p) = self.players.iter_mut().find(|p| p.player_slot == pid && p.alive) {
                p.health = (p.health - dmg).max(0.0);
                if p.health <= 0.0 {
                    p.alive = false;
                }
            }
        }
        for (pid, bx, bz) in boat_sync {
            if let Some(p) = self.players.iter_mut().find(|p| p.player_slot == pid && p.alive) {
                p.x = bx.clamp(-self.half_bound, self.half_bound);
                p.z = bz.clamp(-self.half_bound, self.half_bound);
            }
        }
    }

    fn deploy_structure_at(&mut self, player_slot: u32, recipe_id: u8, x: f32, z: f32) {
        if !x.is_finite() || !z.is_finite() {
            return;
        }
        let Some(recipe) = craft_recipe_from_code(recipe_id) else { return; };
        let is_deployable = matches!(
            recipe,
            CraftRecipe::Campfire
                | CraftRecipe::ResearchLab
                | CraftRecipe::ResearchLab2
                | CraftRecipe::ResearchLab4
                | CraftRecipe::Tent
                | CraftRecipe::Firepit
                | CraftRecipe::Cookpot
                | CraftRecipe::TreasureChest
                | CraftRecipe::IceBox
                | CraftRecipe::FarmPlot
        );
        if !is_deployable {
            return;
        }
        let Some(player_index) = self
            .players
            .iter()
            .position(|p| p.player_slot == player_slot && p.can_act_living())
        else {
            return;
        };
        let (px, pz) = (self.players[player_index].x, self.players[player_index].z);
        let dx = x - px;
        let dz = z - pz;
        if dx * dx + dz * dz > 16.0 * 16.0 {
            return;
        }
        let place_bound = (self.half_bound - 2.0).max(0.0);
        if x.abs() > place_bound || z.abs() > place_bound {
            return;
        }
        let ingredients = self.effective_recipe_ingredients(recipe);
        let req_tier = self.effective_recipe_tier(recipe);
        let (near_lab1, near_lab2, near_lab4) = self.nearby_station_tiers(px, pz);
        let station_satisfies = match req_tier {
            crate::data::TechTier::None => true,
            crate::data::TechTier::ScienceOne => near_lab1 || near_lab2,
            crate::data::TechTier::ScienceTwo => near_lab2,
            crate::data::TechTier::MagicOne => near_lab4,
        };
        let char_bonus_satisfies = req_tier == crate::data::TechTier::ScienceOne
            && self.players[player_index].character.profile().science_bonus_tier
                >= crate::characters::TechTier::ScienceOne;
        let code = recipe as u8;
        let prototype_bit64 = 1u64 << (code - 1);
        let already_prototyped = (self.players[player_index].prototyped_mask_u64 & prototype_bit64 != 0)
            || (code <= 32 && self.players[player_index].prototyped_mask_v07 & (1u32 << (code - 1)) != 0)
            || (code <= 16 && self.players[player_index].prototyped_mask & (1u16 << (code - 1)) != 0);
        let tier_allowed = req_tier == crate::data::TechTier::None
            || station_satisfies
            || char_bonus_satisfies
            || already_prototyped;
        if !tier_allowed || !has_all_items(&self.players[player_index], ingredients) {
            return;
        }
        remove_items(&mut self.players[player_index], ingredients);
        if !already_prototyped {
            self.players[player_index].prototyped_mask_u64 |= prototype_bit64;
            if code <= 32 {
                self.players[player_index].prototyped_mask_v07 |= 1u32 << (code - 1);
            }
            if code <= 16 {
                self.players[player_index].prototyped_mask |= 1u16 << (code - 1);
            }
        }
        let kind = match recipe {
            CraftRecipe::Campfire => {
                self.players[player_index].campfires_crafted =
                    self.players[player_index].campfires_crafted.saturating_add(1);
                SurvivalEntityKind::Campfire {
                    fuel: tuning::CAMPFIRE_FUEL_START,
                    max_fuel: tuning::CAMPFIRE_FUEL_MAX,
                }
            }
            CraftRecipe::ResearchLab => SurvivalEntityKind::ResearchLab,
            CraftRecipe::ResearchLab2 => SurvivalEntityKind::ResearchLab2,
            CraftRecipe::ResearchLab4 => SurvivalEntityKind::ResearchLab4,
            CraftRecipe::Tent => SurvivalEntityKind::Tent {
                uses_left: crate::data::tuning::TENT_USES as u16,
            },
            CraftRecipe::Firepit => SurvivalEntityKind::Firepit {
                fuel: crate::data::tuning::FIREPIT_FUEL_START,
                max_fuel: crate::data::tuning::FIREPIT_FUEL_MAX,
            },
            CraftRecipe::Cookpot => SurvivalEntityKind::Cookpot {
                slots: [ItemKind::None; 4],
                cook_timer: 0.0,
                cook_duration_s: 0.0,
                cook_result: ItemKind::None,
            },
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
        if let Some(p2) = self.phase2.as_mut() {
            p2.deployed_structures_count = p2.deployed_structures_count.saturating_add(1);
            p2.last_action_ok = true;
        }
    }

    pub fn player_effective_max_health(&self, player: &PlayerSurvivalState) -> f32 {
        if let (Ok(slot_u8), Some(p2)) = (u8::try_from(player.player_slot), self.phase2.as_ref()) {
            if let Some(ch) = p2.extended_characters.get(&slot_u8) {
                if (ch.id as u8) >= 6 && ch.max_health.is_finite() && ch.max_health > 0.0 {
                    let clamped = player
                        .health_penalty
                        .clamp(0.0, crate::bosses::tuning::MAXIMUM_HEALTH_PENALTY as f32);
                    return (ch.max_health * (1.0 - clamped)).max(1.0);
                }
            }
        }
        player.effective_max_health()
    }

    pub fn select_full_character(&mut self, player_slot: u32, character_id: u8) {
        let Some(roster_id) = crate::characters_ext::FullRosterId::from_u8(character_id) else {
            return;
        };
        let Ok(slot_u8) = u8::try_from(player_slot) else { return; };
        if !self.players.iter().any(|p| p.player_slot == player_slot && p.alive) {
            return;
        }
        let Some(p2) = self.phase2.as_mut() else { return; };
        let state = crate::characters_ext::ExtendedCharacterState::new(roster_id);
        let max_hp = state.max_health;
        let max_hu = state.max_hunger;
        let max_sa = state.max_sanity;
        p2.extended_characters.insert(slot_u8, state);
        p2.last_action_ok = true;
        if character_id <= 5 {
            self.select_character(player_slot, character_id);
        } else if let Some(p) = self.players.iter_mut().find(|p| p.player_slot == player_slot) {
            p.health = p.health.min(max_hp).max(1.0);
            p.hunger = p.hunger.min(max_hu);
            p.sanity = p.sanity.min(max_sa);
        }
    }

    fn use_extended_perk(&mut self, player_slot: u32, action: u8, param: u8) {
        let Some(player_idx) = self
            .players
            .iter()
            .position(|p| p.player_slot == player_slot && p.can_act_living())
        else {
            return;
        };
        let Ok(slot_u8) = u8::try_from(player_slot) else { return; };
        let px = self.players[player_idx].x;
        let pz = self.players[player_idx].z;
        let attack_ready = self.players[player_idx].attack_cooldown_s <= 0.0;
        let has_heat_rock = has_item(&self.players[player_idx], ItemKind::HeatRock, 1);
        let has_gold = has_item(&self.players[player_idx], ItemKind::GoldNugget, 1);
        let has_rocks = has_item(&self.players[player_idx], ItemKind::Rocks, 1);
        let ext_dmg = phase2_player_attack_damage(
            &self.players[player_idx],
            self.phase2.as_ref().and_then(|p2| p2.extended_characters.get(&slot_u8)),
        );
        let mut used_weapon = false;
        let mut consume_item: Option<(ItemKind, u16)> = None;
        let Some(p2) = self.phase2.as_mut() else { return; };
        let mut ok = false;
        match action {
            // 0: Woodie idol transform (0=normal, 1=werebeaver, 2=weregoose, 3=weremoose)
            0 => {
                if let Some(ch) = p2.extended_characters.get_mut(&slot_u8) {
                    if ch.id == crate::characters_ext::FullRosterId::Woodie {
                        if param == 0 {
                            ch.woodie.revert_to_human();
                            ok = true;
                        } else {
                            let form = match param {
                                1 => Some(crate::characters_ext::WoodieForm::Werebeaver),
                                2 => Some(crate::characters_ext::WoodieForm::Weregoose),
                                3 => Some(crate::characters_ext::WoodieForm::Weremoose),
                                _ => None,
                            };
                            if let Some(f) = form {
                                ok = ch.woodie.transform_idol(f).is_ok();
                            }
                        }
                    }
                }
            }
            // 1: Maxwell summon shadow puppet (0=worker, 1=miner, 2=duelist)
            1 => {
                if let Some(ch) = p2.extended_characters.get_mut(&slot_u8) {
                    if ch.id == crate::characters_ext::FullRosterId::Maxwell {
                        let kind = match param {
                            0 => Some(crate::characters_ext::ShadowPuppetKind::ShadowLogger),
                            1 => Some(crate::characters_ext::ShadowPuppetKind::ShadowMiner),
                            2 => Some(crate::characters_ext::ShadowPuppetKind::ShadowDuelist),
                            _ => None,
                        };
                        if let Some(k) = kind {
                            ok = ch.maxwell.summon_puppet(k).is_ok();
                        }
                    }
                }
            }
            // 2: Woodie plant tree / Wormwood plant seed (sanity-only, zero free heal)
            2 => {
                if let Some(ch) = p2.extended_characters.get_mut(&slot_u8) {
                    match ch.id {
                        crate::characters_ext::FullRosterId::Wormwood => {
                            let delta = ch.wormwood.plant_seed();
                            ch.sanity = (ch.sanity + delta).clamp(0.0, ch.max_sanity);
                            ok = true;
                        }
                        crate::characters_ext::FullRosterId::Woodie => {
                            let delta = ch.woodie.plant_tree();
                            ch.sanity = (ch.sanity + delta).clamp(0.0, ch.max_sanity);
                            ok = true;
                        }
                        _ => {}
                    }
                }
            }
            // 3: Warly apply spice buff metadata (0..=3)
            3 => {
                if let Some(ch) = p2.extended_characters.get_mut(&slot_u8) {
                    if ch.id == crate::characters_ext::FullRosterId::Warly {
                        let spice = match param {
                            0 => Some(crate::characters_ext::SpiceKind::None),
                            1 => Some(crate::characters_ext::SpiceKind::Chili),
                            2 => Some(crate::characters_ext::SpiceKind::Garlic),
                            3 => Some(crate::characters_ext::SpiceKind::Sugar),
                            _ => None,
                        };
                        if let Some(sp) = spice {
                            ch.warly.apply_spice(sp, 60.0);
                            ok = true;
                        }
                    }
                }
            }
            // 4: Walter feed Woby (zero free player heal)
            4 => {
                if let Some(ch) = p2.extended_characters.get_mut(&slot_u8) {
                    if ch.id == crate::characters_ext::FullRosterId::Walter {
                        ch.walter.feed_woby(15.0);
                        ok = true;
                    }
                }
            }
            // 5: Wanda backstep watch (positional cooldown, zero free heal)
            5 => {
                if let Some(ch) = p2.extended_characters.get_mut(&slot_u8) {
                    if ch.id == crate::characters_ext::FullRosterId::Wanda {
                        ok = ch.wanda.use_backstep_watch().is_ok();
                    }
                }
            }
            // 6: Wanda set backtrek anchor (no heal)
            6 => {
                if let Some(ch) = p2.extended_characters.get_mut(&slot_u8) {
                    if ch.id == crate::characters_ext::FullRosterId::Wanda {
                        ch.wanda.set_backtrek_anchor((px, 0.0, pz));
                        ok = true;
                    }
                }
            }
            // 7: Attack extended boss (param = boss kind 0..=5 or 255 = nearest alive)
            7 => {
                if attack_ready && ext_dmg > 0.0 {
                    let max_reach_sq = 6.5_f32 * 6.5_f32;
                    let target_id = p2
                        .extended_bosses
                        .bosses
                        .values()
                        .filter(|b| {
                            b.alive
                                && (param == u8::MAX || (b.kind as u8) == param)
                                && distance_sq(px, pz, b.x, b.z) <= max_reach_sq
                        })
                        .min_by(|a, b| {
                            let da = distance_sq(px, pz, a.x, a.z);
                            let db = distance_sq(px, pz, b.x, b.z);
                            da.total_cmp(&db)
                        })
                        .map(|b| b.id);
                    if let Some(bid) = target_id {
                        let _ = p2.extended_bosses.damage_boss(bid, ext_dmg, false);
                        if let Some(b) = p2.extended_bosses.bosses.get(&bid) {
                            if !b.alive {
                                p2.bosses_defeated_mask |= 1u16 << (b.kind as u8);
                            }
                        }
                        used_weapon = true;
                        ok = true;
                    }
                }
            }
            // 8: Antlion tribute (param: 0=trinket/gold/rocks, 1=frozen thermal stone)
            8 => {
                let max_reach_sq = 6.5_f32 * 6.5_f32;
                let antlion_id = p2
                    .extended_bosses
                    .bosses
                    .values()
                    .find(|b| {
                        b.alive
                            && b.kind == crate::bosses_ext::ExtendedBossKind::Antlion
                            && distance_sq(px, pz, b.x, b.z) <= max_reach_sq
                    })
                    .map(|b| b.id);
                if let Some(aid) = antlion_id {
                    let req = if param == 1 {
                        has_heat_rock.then_some((
                            crate::bosses_ext::AntlionTributeKind::ThermalStoneFrozen,
                            ItemKind::HeatRock,
                        ))
                    } else if has_gold {
                        Some((
                            crate::bosses_ext::AntlionTributeKind::Trinket { value_mult: 1.0 },
                            ItemKind::GoldNugget,
                        ))
                    } else if has_rocks {
                        Some((
                            crate::bosses_ext::AntlionTributeKind::Trinket { value_mult: 0.5 },
                            ItemKind::Rocks,
                        ))
                    } else {
                        None
                    };
                    if let Some((tribute, item_to_consume)) = req {
                        if p2.extended_bosses.give_antlion_tribute(aid, tribute).is_some() {
                            consume_item = Some((item_to_consume, 1));
                            ok = true;
                        }
                    }
                }
            }
            _ => {}
        }
        p2.last_action_ok = ok;
        if used_weapon {
            consume_weapon_use_and_set_cooldown(&mut self.players[player_idx]);
        }
        if let Some((item, cnt)) = consume_item {
            remove_items(&mut self.players[player_idx], &[(item, cnt)]);
        }
    }

    fn cook_full_pot(
        &mut self,
        player_slot: u32,
        ing0: u8,
        ing1: u8,
        ing2: u8,
        ing3: u8,
        portable: bool,
    ) {
        let Some(player_idx) = self
            .players
            .iter()
            .position(|p| p.player_slot == player_slot && p.can_act_living())
        else {
            return;
        };
        let Ok(slot_u8) = u8::try_from(player_slot) else { return; };
        let px = self.players[player_idx].x;
        let pz = self.players[player_idx].z;
        let is_warly = self
            .phase2
            .as_ref()
            .and_then(|p2| p2.extended_characters.get(&slot_u8))
            .is_some_and(|ch| ch.id == crate::characters_ext::FullRosterId::Warly);
        let near_cookpot = self.entities.iter().any(|e| {
            e.alive
                && matches!(e.kind, SurvivalEntityKind::Cookpot { .. })
                && distance_sq(px, pz, e.x, e.z) <= 5.0 * 5.0
        });
        if !(near_cookpot || (portable && is_warly)) {
            if let Some(p2) = self.phase2.as_mut() {
                p2.last_action_ok = false;
            }
            return;
        }
        let ings = crate::cooking_full::INGREDIENTS;
        let idxs = [ing0 as usize, ing1 as usize, ing2 as usize, ing3 as usize];
        if idxs.iter().any(|&i| i >= ings.len()) {
            if let Some(p2) = self.phase2.as_mut() {
                p2.last_action_ok = false;
            }
            return;
        }
        let names = [
            ings[idxs[0]].name,
            ings[idxs[1]].name,
            ings[idxs[2]].name,
            ings[idxs[3]].name,
        ];
        let mut required: std::collections::BTreeMap<u8, (ItemKind, u16)> =
            std::collections::BTreeMap::new();
        for name in names {
            let Some(item) = cooking_ingredient_to_item(name) else {
                if let Some(p2) = self.phase2.as_mut() {
                    p2.last_action_ok = false;
                }
                return;
            };
            let entry = required.entry(item as u8).or_insert((item, 0));
            entry.1 = entry.1.saturating_add(1);
        }
        if !required
            .values()
            .all(|&(item, cnt)| has_item(&self.players[player_idx], item, cnt))
        {
            if let Some(p2) = self.phase2.as_mut() {
                p2.last_action_ok = false;
            }
            return;
        }
        if self.phase2.is_none() {
            return;
        }
        let consume_list: Vec<(ItemKind, u16)> = required.into_values().collect();
        remove_items(&mut self.players[player_idx], &consume_list);
        let seed = self.seed ^ self.tick.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let outcome = crate::cooking_full::evaluate_crockpot(names, portable && is_warly, seed);
        let dish_code = crate::cooking_full::ALL_RECIPES
            .iter()
            .position(|r| r.name == outcome.dish)
            .unwrap_or(0) as u16;
        if let Some(p2) = self.phase2.as_mut() {
            p2.cooked_dishes_count = p2.cooked_dishes_count.saturating_add(1);
            p2.last_cooked_dish_code = dish_code;
            p2.last_action_ok = true;
        }
    }

    fn ecosystem_action(&mut self, player_slot: u32, action: u8, target_id: u32, param: u8) {
        let Some(player_idx) = self
            .players
            .iter()
            .position(|p| p.player_slot == player_slot && p.can_act_living())
        else {
            return;
        };
        let phase = self.current_phase();
        let season = self
            .v07
            .as_ref()
            .map(|v| v.climate.clock.season)
            .unwrap_or(crate::climate::SeasonKind::Autumn);
        let has_feed = has_item(&self.players[player_idx], ItemKind::Twigs, 1)
            || has_item(&self.players[player_idx], ItemKind::CutGrass, 1)
            || has_item(&self.players[player_idx], ItemKind::Berries, 1);
        let has_wool = has_item(&self.players[player_idx], ItemKind::BeefaloWool, 1);
        let has_trade_item = has_item(&self.players[player_idx], ItemKind::MonsterMeat, 1)
            || has_item(&self.players[player_idx], ItemKind::Berries, 1);
        let mut consume: Option<(ItemKind, u16)> = None;
        let mut grant_gold = 0u16;
        let mut ok = false;
        if let Some(p2) = self.phase2.as_mut() {
            match action {
                0 => {
                    if has_feed {
                        if let Some(b) = p2.ecosystem.beefalo_herd.iter_mut().find(|b| b.id == target_id) {
                            b.feed(12.5, param != 0);
                            ok = true;
                        }
                    }
                }
                1 => {
                    if let Some(b) = p2.ecosystem.beefalo_herd.iter_mut().find(|b| b.id == target_id) {
                        b.brush();
                        ok = true;
                    }
                }
                2 => {
                    if has_wool {
                        if let Some(b) = p2.ecosystem.beefalo_herd.iter_mut().find(|b| b.id == target_id) {
                            b.saddle = Some(crate::ecosystem::SaddleKind::Regular);
                            b.saddle_uses = 8;
                            consume = Some((ItemKind::BeefaloWool, 1));
                            ok = true;
                        }
                    }
                }
                3 => {
                    if let Some(b) = p2.ecosystem.beefalo_herd.iter_mut().find(|b| b.id == target_id) {
                        ok = b.mount().is_ok();
                    }
                }
                4 => {
                    if let Some(b) = p2.ecosystem.beefalo_herd.iter_mut().find(|b| b.id == target_id) {
                        b.dismount();
                        ok = true;
                    }
                }
                5 => {
                    if has_trade_item {
                        if let Some(pk) = p2.ecosystem.pig_king.as_mut() {
                            if let Ok(gold) = pk.trade("meat", phase) {
                                grant_gold = gold.min(u16::MAX as u32) as u16;
                                ok = true;
                            }
                        }
                    }
                }
                6 => {
                    ok = p2.ecosystem.bees.harvest_beebox(target_id, season).is_ok();
                }
                7 => {
                    ok = p2.ecosystem.ponds.iter().any(|p| p.id == target_id);
                }
                _ => {}
            }
            p2.last_action_ok = ok;
        }
        if let Some((item, cnt)) = consume {
            remove_items(&mut self.players[player_idx], &[(item, cnt)]);
        } else if action == 0 && ok {
            let player = &mut self.players[player_idx];
            if has_item(player, ItemKind::Twigs, 1) {
                remove_items(player, &[(ItemKind::Twigs, 1)]);
            } else if has_item(player, ItemKind::CutGrass, 1) {
                remove_items(player, &[(ItemKind::CutGrass, 1)]);
            } else if has_item(player, ItemKind::Berries, 1) {
                remove_items(player, &[(ItemKind::Berries, 1)]);
            }
        } else if action == 5 && ok {
            let player = &mut self.players[player_idx];
            if has_item(player, ItemKind::MonsterMeat, 1) {
                remove_items(player, &[(ItemKind::MonsterMeat, 1)]);
            } else if has_item(player, ItemKind::Berries, 1) {
                remove_items(player, &[(ItemKind::Berries, 1)]);
            }
            if grant_gold > 0 {
                let _ = add_item(player, ItemKind::GoldNugget, grant_gold, 0);
            }
        }
    }

    fn farming_ruins_action(&mut self, player_slot: u32, action: u8, x_q: i16, z_q: i16, param: u8) {
        let Some(player_idx) = self
            .players
            .iter()
            .position(|p| p.player_slot == player_slot && p.can_act_living())
        else {
            return;
        };
        if !(-64..=64).contains(&x_q) || !(-64..=64).contains(&z_q) {
            return;
        }
        let Ok(slot_u8) = u8::try_from(player_slot) else { return; };
        let tile = crate::farming_full::SoilTileCoord {
            x: i32::from(x_q),
            z: i32::from(z_q),
        };
        let has_seeds = has_item(&self.players[player_idx], ItemKind::Seeds, 1);
        let has_poop = has_item(&self.players[player_idx], ItemKind::Poop, 1);
        let has_spoiled = has_item(&self.players[player_idx], ItemKind::SpoiledFood, 1);
        let has_rocks: u16 = self.players[player_idx]
            .slots
            .iter()
            .chain(self.players[player_idx].backpack_slots.iter())
            .filter(|s| s.item == ItemKind::Rocks)
            .map(|s| s.count)
            .sum();
        let mut consume_item: Option<(ItemKind, u16)> = None;
        let mut ok = false;
        if let Some(p2) = self.phase2.as_mut() {
            match action {
                0 => {
                    p2.farming_full.till_tile(tile);
                    ok = true;
                }
                1 => {
                    if let Some(&crop) = crate::farming_full::FarmCropKind::ALL.get(usize::from(param)) {
                        if has_seeds {
                            ok = p2
                                .farming_full
                                .plant_crop(crop, tile, tile.x as f32 + 0.5, tile.z as f32 + 0.5)
                                .is_ok();
                            if ok {
                                consume_item = Some((ItemKind::Seeds, 1));
                            }
                        }
                    }
                }
                2 => {
                    let default_uses = crate::farming_full::WATERINGCAN_USES as u8;
                    let rem = *p2
                        .watering_can_uses
                        .entry(slot_u8)
                        .or_insert(default_uses);
                    let mut can = crate::farming_full::WateringCanState {
                        kind: crate::farming_full::WateringCanKind::Standard,
                        uses_left: u16::from(rem),
                    };
                    if p2.farming_full.water_tile_with_can(tile, &mut can).is_ok() {
                        p2.watering_can_uses
                            .insert(slot_u8, can.uses_left.min(u16::from(default_uses)) as u8);
                        ok = true;
                    }
                }
                3 => {
                    match param {
                        0 if has_poop => {
                            ok = p2
                                .farming_full
                                .apply_fertilizer(tile, crate::farming_full::FertilizerKind::Poop)
                                .is_ok();
                            if ok {
                                consume_item = Some((ItemKind::Poop, 1));
                            }
                        }
                        1 if has_spoiled => {
                            ok = p2
                                .farming_full
                                .apply_fertilizer(
                                    tile,
                                    crate::farming_full::FertilizerKind::SpoiledFood,
                                )
                                .is_ok();
                            if ok {
                                consume_item = Some((ItemKind::SpoiledFood, 1));
                            }
                        }
                        _ => {}
                    }
                }
                4 => {
                    ok = p2.farming_full.tend_in_radius(
                        tile.x as f32 + 0.5,
                        tile.z as f32 + 0.5,
                        6.0,
                        crate::farming_full::TendSource::PlayerTalk,
                    ) > 0;
                }
                5 => {
                    let target = p2
                        .farming_full
                        .plants
                        .iter()
                        .find(|(_, pl)| pl.stage.is_mature())
                        .map(|(&id, _)| id);
                    if let Some(id) = target {
                        if let Ok(outcome) = p2.farming_full.harvest_plant(id) {
                            if outcome.is_giant() {
                                p2.giant_crops_harvested = p2.giant_crops_harvested.saturating_add(1);
                            }
                            ok = true;
                        }
                    }
                }
                // 6: repair Ancient Altar consuming real Rocks (mapped as thulecite stand-in count)
                6 => {
                    let mut avail = u32::from(has_rocks);
                    let before = avail;
                    let _ = p2.ruins.repair_altar(&mut avail);
                    let used = (before - avail) as u16;
                    if used > 0 {
                        consume_item = Some((ItemKind::Rocks, used));
                        ok = true;
                    }
                }
                // 7: craft Ancient recipe against real inventory map
                7 => {
                    if let Some(&recipe) = crate::ruins::AncientRecipe::ALL.get(usize::from(param)) {
                        let mut inv = std::collections::BTreeMap::new();
                        if has_rocks > 0 {
                            inv.insert("thulecite".to_string(), u32::from(has_rocks));
                        }
                        if p2.ruins.craft_ancient(recipe, &mut inv, None).is_ok() {
                            let remaining = inv.get("thulecite").copied().unwrap_or(0);
                            let used = u32::from(has_rocks).saturating_sub(remaining) as u16;
                            if used > 0 {
                                consume_item = Some((ItemKind::Rocks, used));
                            }
                            p2.ancient_crafted_count = p2.ancient_crafted_count.saturating_add(1);
                            ok = true;
                        }
                    }
                }
                // 8: nightmare phase probe (server gates behind allow_scenario_commands!)
                8 => {
                    let phase = match param {
                        0 => crate::ruins::NightmarePhase::Calm,
                        1 => crate::ruins::NightmarePhase::Warn,
                        2 => crate::ruins::NightmarePhase::Wild,
                        3 => crate::ruins::NightmarePhase::Dawn,
                        _ => return,
                    };
                    p2.ruins.cycle.force_phase(phase, &mut p2.ruins.rng);
                    ok = true;
                }
                _ => {}
            }
            p2.last_action_ok = ok;
        }
        if let Some((item, cnt)) = consume_item {
            remove_items(&mut self.players[player_idx], &[(item, cnt)]);
        }
    }

    fn ocean_boat_action(
        &mut self,
        player_slot: u32,
        action: u8,
        dir_x_q: i16,
        dir_z_q: i16,
        param: u8,
    ) {
        let Some(player_idx) = self
            .players
            .iter()
            .position(|p| p.player_slot == player_slot && p.can_act_living())
        else {
            return;
        };
        let Ok(slot_u8) = u8::try_from(player_slot) else { return; };
        let pid = u64::from(player_slot);
        let (px, pz) = (f64::from(self.players[player_idx].x), f64::from(self.players[player_idx].z));
        let dx = f64::from(dir_x_q) / 32767.0;
        let dz = f64::from(dir_z_q) / 32767.0;
        if !dx.is_finite() || !dz.is_finite() {
            return;
        }
        let attack_ready = self.players[player_idx].attack_cooldown_s <= 0.0;
        let repair_item = if param != 0 { ItemKind::Boards } else { ItemKind::Log };
        let has_repair_item = has_item(&self.players[player_idx], repair_item, 1);
        let ext_dmg = phase2_player_attack_damage(
            &self.players[player_idx],
            self.phase2.as_ref().and_then(|p2| p2.extended_characters.get(&slot_u8)),
        );
        let mut new_pos: Option<(f32, f32)> = None;
        let mut consume_item: Option<(ItemKind, u16)> = None;
        let mut used_weapon = false;
        let mut ok = false;
        if let Some(p2) = self.phase2.as_mut() {
            match action {
                0 => {
                    if let Some(boat) = p2.ocean.boats.get_mut(&1) {
                        ok = boat.board_player(pid, px, pz).is_ok();
                    }
                }
                1 => {
                    if let Some(boat) = p2.ocean.boats.get_mut(&1) {
                        if let Ok((ox, oz)) = boat.disembark_player(pid) {
                            if ox.is_finite() && oz.is_finite() {
                                new_pos = Some((ox as f32, oz as f32));
                            }
                            ok = true;
                        }
                    }
                }
                2 => {
                    if let Some(boat) = p2.ocean.boats.get_mut(&1) {
                        ok = boat.paddle(dx, dz).is_ok();
                    }
                }
                3 => {
                    if let Some(boat) = p2.ocean.boats.get_mut(&1) {
                        ok = boat.set_mast_hoisted(param != 0).is_ok();
                    }
                }
                4 => {
                    if let Some(boat) = p2.ocean.boats.get_mut(&1) {
                        ok = boat.set_anchor_lowered(param != 0).is_ok();
                    }
                }
                5 => {
                    if let Some(boat) = p2.ocean.boats.get_mut(&1) {
                        let heading = dz.atan2(dx);
                        ok = boat.steer_heading(heading).is_ok();
                    }
                }
                6 => {
                    if has_repair_item {
                        if let Some(boat) = p2.ocean.boats.get_mut(&1) {
                            let d2 = (boat.x - px) * (boat.x - px) + (boat.z - pz) * (boat.z - pz);
                            let in_range = boat.passengers.contains_key(&pid) || d2 <= 8.0 * 8.0;
                            let needs_repair = !boat.leaks.is_empty() || boat.hull_hp < boat.max_hull_hp;
                            if in_range && needs_repair && boat.repair_leak(None, param != 0).is_ok() {
                                consume_item = Some((repair_item, 1));
                                ok = true;
                            }
                        }
                    }
                }
                7 => {
                    if attack_ready && ext_dmg > 0.0 {
                        let in_range = p2.ocean.malbatross.as_ref().is_some_and(|m| {
                            !m.defeated
                                && (m.x - px) * (m.x - px) + (m.z - pz) * (m.z - pz) <= 8.0 * 8.0
                        });
                        if in_range && p2.ocean.damage_malbatross(f64::from(ext_dmg)).is_ok() {
                            if p2.ocean.malbatross.as_ref().is_some_and(|m| m.defeated) {
                                p2.bosses_defeated_mask |= 1u16 << 6;
                            }
                            used_weapon = true;
                            ok = true;
                        }
                    }
                }
                _ => {}
            }
            p2.last_action_ok = ok;
        }
        if used_weapon {
            consume_weapon_use_and_set_cooldown(&mut self.players[player_idx]);
        }
        if let Some((item, cnt)) = consume_item {
            remove_items(&mut self.players[player_idx], &[(item, cnt)]);
        }
        if let Some((nx, nz)) = new_pos {
            self.players[player_idx].x = nx.clamp(-self.half_bound, self.half_bound);
            self.players[player_idx].z = nz.clamp(-self.half_bound, self.half_bound);
        }
    }

    fn lunar_endgame_action(&mut self, player_slot: u32, action: u8, param: u8) {
        let Some(player_idx) = self
            .players
            .iter()
            .position(|p| p.player_slot == player_slot && p.can_act_living())
        else {
            return;
        };
        let Ok(slot_u8) = u8::try_from(player_slot) else { return; };
        let px = f64::from(self.players[player_idx].x);
        let pz = f64::from(self.players[player_idx].z);
        let attack_ready = self.players[player_idx].attack_cooldown_s <= 0.0;
        let has_nitre = has_item(&self.players[player_idx], ItemKind::Nitre, 1);
        let ext_dmg = phase2_player_attack_damage(
            &self.players[player_idx],
            self.phase2.as_ref().and_then(|p2| p2.extended_characters.get(&slot_u8)),
        );
        let mut consume_item: Option<(ItemKind, u16)> = None;
        let mut used_weapon = false;
        let mut ok = false;
        if let Some(p2) = self.phase2.as_mut() {
            match action {
                0 => {
                    let _ = p2.lunar.step_player_turf(param);
                    ok = true;
                }
                1 => {
                    if has_nitre {
                        let near_spring = p2.lunar.hot_springs.get(&1).is_some_and(|s| {
                            (s.x - px) * (s.x - px) + (s.z - pz) * (s.z - pz) <= 6.0 * 6.0
                        });
                        if near_spring && p2.lunar.activate_bath_bomb(1).is_ok() {
                            consume_item = Some((ItemKind::Nitre, 1));
                            ok = true;
                        }
                    }
                }
                2 => {
                    ok = p2.lunar.soak_in_hot_spring(1, 0.5).is_ok();
                }
                3 => {
                    ok = p2.lunar.harvest_stone_fruit(1).is_ok();
                }
                4 => {
                    ok = p2.lunar.mine_moon_glass(1, 1.0).is_ok();
                }
                5 => {
                    let near_arena = px * px + pz * pz <= 8.0 * 8.0;
                    if attack_ready && ext_dmg > 0.0 && near_arena {
                        let spec = crate::lunar::PlanarDamageSpec {
                            physical: f64::from(ext_dmg),
                            planar: 0.0,
                            attacker_alignment: crate::lunar::Alignment::Neutral,
                        };
                        let def = crate::lunar::PlanarDefenseSpec {
                            armor_absorption: 0.0,
                            planar_defense: 0.0,
                            defender_alignment: crate::lunar::Alignment::Shadow,
                        };
                        let resolved = crate::lunar::resolve_planar_damage(spec, def);
                        let total = resolved.physical_taken + resolved.planar_taken;
                        if p2.lunar.damage_fuelweaver(total).is_ok() {
                            if p2.lunar.fuelweaver.as_ref().is_some_and(|fw| fw.defeated) {
                                p2.bosses_defeated_mask |= 1u16 << 7;
                            }
                            used_weapon = true;
                            ok = true;
                        }
                    }
                }
                6 => {
                    let near_arena = px * px + pz * pz <= 8.0 * 8.0;
                    if attack_ready && ext_dmg > 0.0 && near_arena {
                        let spec = crate::lunar::PlanarDamageSpec {
                            physical: f64::from(ext_dmg),
                            planar: 0.0,
                            attacker_alignment: crate::lunar::Alignment::Neutral,
                        };
                        let def = crate::lunar::PlanarDefenseSpec {
                            armor_absorption: 0.0,
                            planar_defense: 0.0,
                            defender_alignment: crate::lunar::Alignment::Lunar,
                        };
                        let resolved = crate::lunar::resolve_planar_damage(spec, def);
                        let total = resolved.physical_taken + resolved.planar_taken;
                        if p2.lunar.damage_champion(total).is_ok() {
                            if p2
                                .lunar
                                .champion
                                .as_ref()
                                .is_some_and(|c| c.phase == crate::lunar::ChampionPhase::Defeated)
                            {
                                p2.bosses_defeated_mask |= 1u16 << 8;
                            }
                            used_weapon = true;
                            ok = true;
                        }
                    }
                }
                // 7: moon phase probe (server gates behind allow_scenario_commands!)
                7 => {
                    p2.lunar.moon.day = u32::from(param % 20);
                    ok = true;
                }
                _ => {}
            }
            p2.last_action_ok = ok;
        }
        if used_weapon {
            consume_weapon_use_and_set_cooldown(&mut self.players[player_idx]);
        }
        if let Some((item, cnt)) = consume_item {
            remove_items(&mut self.players[player_idx], &[(item, cnt)]);
        }
    }

    pub fn phase2_hud_fields(&self, player_slot: u32) -> Option<Phase2WorldHudFields> {
        let p2 = self.phase2.as_ref()?;
        let slot_u8 = u8::try_from(player_slot).ok()?;
        let full_character_id = p2
            .extended_characters
            .get(&slot_u8)
            .map(|c| c.id as u8)
            .unwrap_or(0);
        let active_boss = p2
            .extended_bosses
            .bosses
            .values()
            .find(|b| b.alive && b.kind != crate::bosses_ext::ExtendedBossKind::Toadstool);
        let (active_boss_kind, active_boss_hp, active_boss_max_hp, active_boss_phase) =
            match active_boss {
                Some(b) => {
                    let phase = match &b.state {
                        crate::bosses_ext::BossSpecificState::Dragonfly(d) => d.phase as u8,
                        crate::bosses_ext::BossSpecificState::MooseGoose(d) => d.phase as u8,
                        crate::bosses_ext::BossSpecificState::Antlion(d) => d.phase as u8,
                        crate::bosses_ext::BossSpecificState::BeeQueen(d) => d.phase,
                        crate::bosses_ext::BossSpecificState::AncientGuardian(d) => d.combat_phase,
                        crate::bosses_ext::BossSpecificState::Klaus(d) => d.phase,
                        crate::bosses_ext::BossSpecificState::Toadstool(d) => d.combat_phase,
                    };
                    (b.kind as u8, b.hp.clamp(0.0, 1_000_000.0), b.max_hp.clamp(0.0, 1_000_000.0), phase.min(15))
                }
                None => (u8::MAX, 0.0, 0.0, 0),
            };
        let beefalo = p2.ecosystem.beefalo_herd.first();
        let beefalo_mounted = beefalo.is_some_and(|b| b.mounted);
        let beefalo_domestication_permille = beefalo
            .map(|b| (b.domestication.clamp(0.0, 1.0) * 1000.0).round() as u16)
            .unwrap_or(0);
        let boat = p2.ocean.boats.get(&1);
        let on_boat = boat.is_some_and(|b| b.passengers.contains_key(&u64::from(player_slot)));
        let boat_hull_hp = boat.map(|b| (b.hull_hp as f32).clamp(0.0, 10_000.0)).unwrap_or(0.0);
        let boat_leaks = boat.map(|b| b.leaks.len().min(u8::MAX as usize) as u8).unwrap_or(0);
        let enlightenment_pct = (p2.lunar.lunacy.ratio().clamp(0.0, 1.0) * 100.0).round() as u8;
        let fuelweaver_hp = p2
            .lunar
            .fuelweaver
            .as_ref()
            .map(|fw| (fw.hp as f32).clamp(0.0, 100_000.0))
            .unwrap_or(0.0);
        let (champion_phase, champion_hp) = p2
            .lunar
            .champion
            .as_ref()
            .map(|c| (c.phase as u8, (c.hp as f32).clamp(0.0, 100_000.0)))
            .unwrap_or((0, 0.0));
        Some(Phase2WorldHudFields {
            full_character_id,
            active_boss_kind,
            active_boss_hp,
            active_boss_max_hp,
            active_boss_phase,
            bosses_defeated_mask: p2.bosses_defeated_mask & 0x01FF,
            beefalo_mounted,
            beefalo_domestication_permille,
            cooked_dishes_count: p2.cooked_dishes_count,
            giant_crops_harvested: p2.giant_crops_harvested,
            nightmare_phase: p2.ruins.cycle.phase as u8,
            ancient_altar_repaired: matches!(p2.ruins.altar, crate::ruins::AncientAltarState::Repaired),
            on_boat,
            boat_hull_hp,
            boat_leaks,
            moon_phase: p2.lunar.moon.phase() as u8,
            enlightenment_pct,
            fuelweaver_hp,
            champion_phase,
            champion_hp,
            deployed_structures_count: p2.deployed_structures_count,
        })
    }

    fn use_portal(&mut self, player_slot: u32, requested_portal_id: u32) {
        let Some(player) = self
            .players
            .iter()
            .find(|p| p.player_slot == player_slot && p.can_act_living())
        else {
            return;
        };
        let (px, pz) = (player.x, player.z);
        let portal = self
            .entities
            .iter()
            .filter_map(|e| {
                if !e.alive {
                    return None;
                }
                let pid = match e.kind {
                    SurvivalEntityKind::CaveEntrance { portal_id, .. }
                    | SurvivalEntityKind::CaveExit { portal_id, .. } => portal_id,
                    _ => return None,
                };
                if requested_portal_id != 0 && pid != requested_portal_id {
                    return None;
                }
                let dsq = distance_sq(px, pz, e.x, e.z);
                (dsq <= 2.8 * 2.8).then_some((dsq, pid))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        if let (Some((_, pid)), Some(v09)) = (portal, self.v09.as_mut()) {
            if !v09.pending_portal_requests.contains(&(player_slot, pid)) {
                v09.pending_portal_requests.push((player_slot, pid));
            }
        }
    }

    fn cave_light_action(&mut self, player_slot: u32, action: u8, item_slot: u8) {
        let Some(player_idx) = self
            .players
            .iter()
            .position(|p| p.player_slot == player_slot && p.can_act_living())
        else {
            return;
        };
        if self.v09.is_none() {
            return;
        }
        match action {
            0 => {
                let hands_item = self.players[player_idx].hands.item;
                let head_item = self.players[player_idx].head_item;
                let v09 = self.v09.as_mut().expect("checked");
                let light = v09.player_lights.entry(player_slot).or_default();
                if hands_item == ItemKind::Lantern {
                    if light.lantern_lit {
                        light.lantern_lit = false;
                    } else if light.lantern_fuel_s > 0.0 {
                        light.lantern_lit = true;
                    }
                } else if head_item == ItemKind::MinerHat {
                    if light.miner_hat_lit {
                        light.miner_hat_lit = false;
                    } else if light.miner_hat_fuel_s > 0.0 {
                        light.miner_hat_lit = true;
                    }
                }
            }
            1 => {
                let preferred = if item_slot == u8::MAX {
                    0
                } else {
                    usize::from(item_slot)
                };
                let Some(found_slot) =
                    find_item_slot_prefer(&self.players[player_idx], ItemKind::Lightbulb, preferred)
                else {
                    return;
                };
                let hands_lantern = self.players[player_idx].hands.item == ItemKind::Lantern;
                let head_miner = self.players[player_idx].head_item == ItemKind::MinerHat;
                if !hands_lantern && !head_miner {
                    return;
                }
                self.consume_any_slot(player_idx, found_slot);
                let refuel_s = (crate::caves::tuning::LANTERN_LIGHTTIME
                    * crate::caves::engine_defaults::LIGHTBULB_REFUEL_FRACTION)
                    as f32;
                let max_fuel = crate::caves::tuning::LANTERN_LIGHTTIME as f32;
                let v09 = self.v09.as_mut().expect("checked");
                let light = v09.player_lights.entry(player_slot).or_default();
                if hands_lantern {
                    light.lantern_fuel_s = (light.lantern_fuel_s + refuel_s).min(max_fuel);
                    self.players[player_idx].hands.uses = light.lantern_fuel_s.ceil() as u16;
                } else if head_miner {
                    light.miner_hat_fuel_s = (light.miner_hat_fuel_s + refuel_s).min(max_fuel);
                    self.players[player_idx].head_uses = light.miner_hat_fuel_s.ceil() as u16;
                }
            }
            2 => {
                if self.players[player_idx].hands.item != ItemKind::Lantern {
                    return;
                }
                let (px, pz) = (self.players[player_idx].x, self.players[player_idx].z);
                let fuel = self
                    .v09
                    .as_mut()
                    .and_then(|v| v.player_lights.get_mut(&player_slot))
                    .map(|l| {
                        l.lantern_lit = false;
                        let f = l.lantern_fuel_s;
                        l.lantern_fuel_s = 0.0;
                        f
                    })
                    .unwrap_or(0.0);
                if fuel <= 0.0 {
                    return;
                }
                self.players[player_idx].hands = InventorySlot::default();
                if let Some(v09) = self.v09.as_mut() {
                    if let Some(uids) = v09.item_uids.get_mut(&player_slot) {
                        uids.hands = 0;
                    }
                    if let Some(cave) = v09.cave_world.as_mut() {
                        let gid = cave.ground_lights.keys().next_back().copied().unwrap_or(0) + 1;
                        cave.ground_lights.insert(
                            gid,
                            crate::caves::GroundLightSource {
                                id: gid,
                                x: px,
                                z: pz,
                                radius: crate::caves::engine_defaults::LANTERN_LIGHT_RADIUS,
                                fuel_s: fuel,
                                infinite: false,
                            },
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn step_v09_caves(&mut self, effective_dt: f32) {
        if effective_dt <= 0.0 {
            return;
        }
        let has_cave = self
            .v09
            .as_ref()
            .is_some_and(|v| v.cave_world.is_some());
        if !has_cave {
            return;
        }
        let player_snapshots: Vec<(u64, f32, f32, f32, bool)> = self
            .players
            .iter()
            .filter(|p| !self.v09_is_player_pending_out(p.player_slot))
            .map(|p| (u64::from(p.player_slot) + 1, p.x, p.z, p.health, p.alive))
            .collect();
        let events = {
            let v09 = self.v09.as_mut().expect("v09");
            let cave = v09.cave_world.as_mut().expect("cave_world");
            let active_ids: std::collections::BTreeSet<u64> =
                player_snapshots.iter().map(|(pid, ..)| *pid).collect();
            cave.players.retain(|pid, _| active_ids.contains(pid));
            for &(pid, x, z, hp, alive) in &player_snapshots {
                let cp = cave
                    .players
                    .entry(pid)
                    .or_insert_with(|| crate::caves::CavePlayerState::new(pid, x, z));
                cp.x = x;
                cp.z = z;
                cp.vitals.hp = if alive { hp.max(1.0) } else { 0.0 };
                cp.darkness_seconds = 0.0;
                cp.charlie_warned = false;
                cp.wormlight_s = 1.0;
            }
            cave.step(effective_dt)
        };

        for ev in events {
            match ev {
                crate::caves::CaveEvent::EarthquakeStarted { .. } => {
                    if let Some(v09) = self.v09.as_mut() {
                        v09.quake_count = v09.quake_count.saturating_add(1);
                    }
                }
                crate::caves::CaveEvent::QuakeDebrisLanded { kind, x, z, .. } => {
                    if let Some(v09) = self.v09.as_mut() {
                        v09.quake_drops_spawned = v09.quake_drops_spawned.saturating_add(1);
                    }
                    let drop_item = match kind {
                        crate::caves::QuakeDropKind::Rocks => Some(ItemKind::Rocks),
                        crate::caves::QuakeDropKind::Flint => Some(ItemKind::Flint),
                        crate::caves::QuakeDropKind::Nitre => Some(ItemKind::Nitre),
                        crate::caves::QuakeDropKind::GoldNugget => Some(ItemKind::GoldNugget),
                        crate::caves::QuakeDropKind::Marble => Some(ItemKind::Marble),
                        crate::caves::QuakeDropKind::RedGem => Some(ItemKind::RedGem),
                        crate::caves::QuakeDropKind::BlueGem => Some(ItemKind::BlueGem),
                        crate::caves::QuakeDropKind::CaveinBoulder => {
                            let id = self.allocate_entity_id();
                            self.entities.push(SurvivalEntity {
                                id,
                                x,
                                z,
                                kind: SurvivalEntityKind::CaveInBoulder {
                                    boulder_id: id,
                                    mines_left: crate::caves::tuning::CAVEIN_BOULDER_MINE as u8,
                                },
                                alive: true,
                            });
                            None
                        }
                    };
                    if let Some(item) = drop_item {
                        self.spawn_ground(x, z, item, 1, 0);
                    }
                }
                crate::caves::CaveEvent::BatAttackedPlayer { player_id, damage, .. }
                | crate::caves::CaveEvent::WormAttackedPlayer { player_id, damage, .. }
                | crate::caves::CaveEvent::MonkeyAttackedPlayer { player_id, damage, .. }
                | crate::caves::CaveEvent::QuakeDebrisHitPlayer { player_id, damage, .. } => {
                    let Some(slot) = v09_player_id_to_slot(player_id) else {
                        continue;
                    };
                    if self.v09_is_player_pending_out(slot) {
                        continue;
                    }
                    if let Some(p) = self.players.iter_mut().find(|p| p.player_slot == slot && p.alive) {
                        apply_player_damage(p, damage, false);
                        if p.health <= 0.0 {
                            p.alive = false;
                        }
                    }
                }
                crate::caves::CaveEvent::MonkeyFlungPoop { player_id, sanity_delta, .. } => {
                    let Some(slot) = v09_player_id_to_slot(player_id) else {
                        continue;
                    };
                    if self.v09_is_player_pending_out(slot) {
                        continue;
                    }
                    if let Some(p) = self.players.iter_mut().find(|p| p.player_slot == slot && p.alive) {
                        p.sanity = (p.sanity + sanity_delta).clamp(0.0, tuning::WILSON_SANITY);
                    }
                }
                _ => {}
            }
        }
    }

    fn try_attack_v09_target(
        &mut self,
        player_index: usize,
        _player_slot: u32,
        entity_id: u32,
        player_pos: (f32, f32),
        damage: f32,
    ) -> bool {
        let player_id = u64::from(self.players[player_index].player_slot) + 1;
        let reach_sq = 3.8 * 3.8;
        enum Target {
            Bat(u32, f32, f32),
            Worm(u32, f32, f32),
            Monkey(u32, f32, f32),
        }
        let target = {
            let Some(cave) = self.v09.as_ref().and_then(|v| v.cave_world.as_ref()) else {
                return false;
            };
            if (30_000..31_000).contains(&entity_id) {
                let bid = entity_id - 30_000;
                cave.bats
                    .get(&bid)
                    .filter(|b| {
                        b.state != crate::caves::BatState::Dead
                            && distance_sq(player_pos.0, player_pos.1, b.x, b.z) <= reach_sq
                    })
                    .map(|b| Target::Bat(bid, b.x, b.z))
            } else if (31_000..32_000).contains(&entity_id) {
                let wid = entity_id - 31_000;
                cave.worms
                    .get(&wid)
                    .filter(|w| {
                        w.state != crate::caves::DepthWormState::Dead
                            && distance_sq(player_pos.0, player_pos.1, w.x, w.z) <= 4.5 * 4.5
                    })
                    .map(|w| Target::Worm(wid, w.x, w.z))
            } else if (32_000..33_000).contains(&entity_id) {
                let mid = entity_id - 32_000;
                cave.monkeys
                    .get(&mid)
                    .filter(|m| {
                        m.state != crate::caves::MonkeyState::Dead
                            && distance_sq(player_pos.0, player_pos.1, m.x, m.z) <= reach_sq
                    })
                    .map(|m| Target::Monkey(mid, m.x, m.z))
            } else {
                None
            }
        };
        let Some(target) = target else {
            return false;
        };
        if self.players[player_index].hands.item != ItemKind::None
            && self.players[player_index].hands.item != ItemKind::Lantern
        {
            self.players[player_index].hands.uses = self.players[player_index].hands.uses.saturating_sub(1);
            if self.players[player_index].hands.uses == 0 {
                self.players[player_index].hands = InventorySlot::default();
            }
        }
        self.players[player_index].attack_cooldown_s = crate::data::tuning::WILSON_ATTACK_PERIOD;
        self.players[player_index].chop_anim_ticks = 6;
        match target {
            Target::Bat(bid, bx, bz) => {
                let killed = self
                    .v09
                    .as_mut()
                    .and_then(|v| v.cave_world.as_mut())
                    .and_then(|c| c.damage_bat(bid, damage, Some(player_id)).ok())
                    .unwrap_or(false);
                if killed {
                    self.players[player_index].kills = self.players[player_index].kills.saturating_add(1);
                    if let Some(v09) = self.v09.as_mut() {
                        v09.bats_killed = v09.bats_killed.saturating_add(1);
                    }
                    self.spawn_ground(bx, bz, ItemKind::BatWing, 1, 0);
                    self.spawn_ground(bx + 0.5, bz, ItemKind::Guano, 1, 0);
                }
            }
            Target::Worm(wid, wx, wz) => {
                let killed = self
                    .v09
                    .as_mut()
                    .and_then(|v| v.cave_world.as_mut())
                    .and_then(|c| c.damage_worm(wid, damage, Some(player_id)).ok())
                    .unwrap_or(false);
                if killed {
                    self.players[player_index].kills = self.players[player_index].kills.saturating_add(1);
                    self.spawn_ground(wx, wz, ItemKind::Wormlight, 1, 0);
                    self.spawn_ground(wx + 0.5, wz, ItemKind::MonsterMeat, 2, 0);
                }
            }
            Target::Monkey(mid, mx, mz) => {
                let killed = self
                    .v09
                    .as_mut()
                    .and_then(|v| v.cave_world.as_mut())
                    .and_then(|c| c.damage_monkey(mid, damage, Some(player_id)).ok())
                    .unwrap_or(false);
                if killed {
                    self.players[player_index].kills = self.players[player_index].kills.saturating_add(1);
                    self.spawn_ground(mx, mz, ItemKind::Meat, 1, 0);
                }
            }
        }
        true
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
                SurvivalEntityKind::FlowerCave { flower_id } => self
                    .v09
                    .as_ref()
                    .and_then(|v| v.cave_world.as_ref())
                    .and_then(|c| c.flower_caves.get(flower_id))
                    .is_some_and(|fc| fc.bulbs_available > 0),
                SurvivalEntityKind::CaveInBoulder { mines_left, .. } => {
                    *mines_left > 0 && hands_item == ItemKind::Pickaxe && hands_uses > 0
                }
                SurvivalEntityKind::CaveEntrance { .. } | SurvivalEntityKind::CaveExit { .. } => {
                    distance_sq(px, pz, entity.x, entity.z) <= 2.5 * 2.5
                }
                SurvivalEntityKind::Tent { uses_left } => *uses_left > 0,
                SurvivalEntityKind::ResearchLab
                | SurvivalEntityKind::ResearchLab2
                | SurvivalEntityKind::ResearchLab4
                | SurvivalEntityKind::Abigail { .. }
                | SurvivalEntityKind::SpiderDen
                | SurvivalEntityKind::PigHouse
                | SurvivalEntityKind::Spider { .. }
                | SurvivalEntityKind::Pigman { .. }
                | SurvivalEntityKind::Hound { .. }
                | SurvivalEntityKind::TreasureChest { .. }
                | SurvivalEntityKind::IceBox { .. }
                | SurvivalEntityKind::ResurrectionStone { .. }
                | SurvivalEntityKind::BatCave { .. } => false,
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
                self.emit_audio_event(AudioEventKind::Chop, self.entities[index].id, x, z);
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
                self.emit_audio_event(AudioEventKind::Mine, self.entities[index].id, x, z);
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
            SurvivalEntityKind::FlowerCave { flower_id } => {
                let picked_ok = self
                    .v09
                    .as_mut()
                    .and_then(|v| v.cave_world.as_mut())
                    .and_then(|c| c.flower_caves.get_mut(&flower_id))
                    .is_some_and(|fc| {
                        if fc.bulbs_available > 0 {
                            fc.bulbs_available -= 1;
                            if fc.bulbs_available == 0 {
                                fc.regrow_timer_s = crate::caves::tuning::FLOWER_CAVE_REGROW_TIME as f32;
                            }
                            true
                        } else {
                            false
                        }
                    });
                if picked_ok {
                    self.add_or_drop(player_slot, ItemKind::Lightbulb, 1, 0, x, z);
                    self.player_mut(player_slot).items_picked =
                        self.player_mut(player_slot).items_picked.saturating_add(1);
                    if let Some(v09) = self.v09.as_mut() {
                        v09.lightbulbs_picked = v09.lightbulbs_picked.saturating_add(1);
                    }
                    self.v09_sync_player_item_uids(player_slot);
                }
            }
            SurvivalEntityKind::CaveInBoulder { mines_left, .. } => {
                if self
                    .players
                    .iter()
                    .find(|p| p.player_slot == player_slot)
                    .is_none_or(|p| p.hands.item != ItemKind::Pickaxe || p.hands.uses == 0)
                {
                    return;
                }
                let remaining = mines_left.saturating_sub(1);
                let player = self.player_mut(player_slot);
                player.hands.uses -= 1;
                player.chop_anim_ticks = 6;
                if player.hands.uses == 0 {
                    player.hands = InventorySlot::default();
                }
                if let SurvivalEntityKind::CaveInBoulder { mines_left, .. } = &mut self.entities[index].kind {
                    *mines_left = remaining;
                }
                if remaining == 0 {
                    self.entities[index].alive = false;
                    self.add_or_drop(player_slot, ItemKind::Rocks, 2, 0, x, z);
                    self.add_or_drop(player_slot, ItemKind::Flint, 1, 0, x, z);
                    self.v09_sync_player_item_uids(player_slot);
                }
            }
            SurvivalEntityKind::CaveEntrance { portal_id, .. }
            | SurvivalEntityKind::CaveExit { portal_id, .. } => {
                self.use_portal(player_slot, portal_id);
            }
            SurvivalEntityKind::Tent { .. } => {
                self.try_sleep_tent(player_slot);
            }
            _ => {}
        }
    }

    fn refuel(&mut self, player_slot: u32, entity_index: usize) {
        let player = self.player_mut(player_slot);
        let (item, base_amount) = if has_item(player, ItemKind::Log, 1) { (ItemKind::Log, tuning::FUEL_MED) }
            else if has_item(player, ItemKind::Twigs, 1) { (ItemKind::Twigs, tuning::FUEL_SMALL) }
            else if has_item(player, ItemKind::CutGrass, 1) { (ItemKind::CutGrass, tuning::FUEL_SMALL) }
            else if has_item(player, ItemKind::Charcoal, 1) { (ItemKind::Charcoal, tuning::FUEL_MED) }
            else { return; };
        let amount = player.character.effective_campfire_fuel(base_amount);
        remove_items(player, &[(item, 1)]);
        let is_willow = player.character.kind == crate::characters::CharacterKind::Willow;
        let (ex, ez, eid) = (self.entities[entity_index].x, self.entities[entity_index].z, self.entities[entity_index].id);
        match &mut self.entities[entity_index].kind {
            SurvivalEntityKind::Campfire { fuel, max_fuel } | SurvivalEntityKind::Firepit { fuel, max_fuel } => {
                *fuel = (*fuel + amount).min(*max_fuel);
            }
            _ => {}
        }
        if is_willow {
            if let Some(v10) = self.v10.as_mut() {
                v10.characters_verified_mask |= 1 << (crate::characters::CharacterKind::Willow as u8);
            }
            self.emit_audio_event(AudioEventKind::PerkProc, eid, ex, ez);
        }
    }

    fn add_or_drop(&mut self, player_slot: u32, item: ItemKind, count: u16, uses: u16, x: f32, z: f32) {
        let leftover = add_item(self.player_mut(player_slot), item, count, uses);
        if leftover > 0 { self.spawn_ground(x, z, item, leftover, uses); }
    }

    fn effective_recipe_tier(&self, recipe: CraftRecipe) -> crate::data::TechTier {
        if self.v10.is_some() && matches!(recipe, CraftRecipe::IceBox | CraftRecipe::Umbrella) {
            crate::data::TechTier::ScienceTwo
        } else {
            recipe.tech_tier()
        }
    }

    fn effective_recipe_ingredients(&self, recipe: CraftRecipe) -> &'static [(ItemKind, u16)] {
        if self.v10.is_some() && recipe == CraftRecipe::IceBox {
            &[(ItemKind::GoldNugget, 2), (ItemKind::Gears, 1), (ItemKind::Boards, 1)]
        } else {
            recipe_ingredients(recipe)
        }
    }

    fn nearby_station_tiers(&self, px: f32, pz: f32) -> (bool, bool, bool) {
        let mut near_lab1 = false;
        let mut near_lab2 = false;
        let mut near_lab4 = false;
        for entity in &self.entities {
            if !entity.alive || distance_sq(px, pz, entity.x, entity.z) > 4.5 * 4.5 {
                continue;
            }
            match entity.kind {
                SurvivalEntityKind::ResearchLab => near_lab1 = true,
                SurvivalEntityKind::ResearchLab2 => near_lab2 = true,
                SurvivalEntityKind::ResearchLab4 => near_lab4 = true,
                _ => {}
            }
        }
        (near_lab1, near_lab2, near_lab4)
    }

    fn craft(&mut self, player_slot: u32, recipe: CraftRecipe) {
        let Some(player_index) = self.players.iter().position(|player| player.player_slot == player_slot && player.can_act_living()) else { return; };
        if recipe == CraftRecipe::Reviver
            && self.players[player_index].health <= crate::bosses::engine_defaults::TELLTALE_HEART_SELF_HP_COST
        {
            return;
        }
        if recipe == CraftRecipe::BookHorticulture
            && self.players[player_index].character.kind != crate::characters::CharacterKind::Wickerbottom
        {
            return;
        }
        let ingredients = self.effective_recipe_ingredients(recipe);
        let req_tier = self.effective_recipe_tier(recipe);
        let (px, pz) = (self.players[player_index].x, self.players[player_index].z);
        let (near_lab1, near_lab2, near_lab4) = self.nearby_station_tiers(px, pz);
        let station_satisfies = match req_tier {
            crate::data::TechTier::None => true,
            crate::data::TechTier::ScienceOne => near_lab1 || near_lab2,
            crate::data::TechTier::ScienceTwo => near_lab2,
            crate::data::TechTier::MagicOne => near_lab4,
        };
        let char_bonus_satisfies = req_tier == crate::data::TechTier::ScienceOne
            && self.players[player_index].character.profile().science_bonus_tier >= crate::characters::TechTier::ScienceOne;
        let code = recipe as u8;
        let prototype_bit64 = 1u64 << (code - 1);
        let already_prototyped = (self.players[player_index].prototyped_mask_u64 & prototype_bit64 != 0)
            || (code <= 32 && self.players[player_index].prototyped_mask_v07 & (1u32 << (code - 1)) != 0)
            || (code <= 16 && self.players[player_index].prototyped_mask & (1u16 << (code - 1)) != 0);
        let tier_allowed = req_tier == crate::data::TechTier::None
            || station_satisfies
            || char_bonus_satisfies
            || already_prototyped;
        if !tier_allowed || !has_all_items(&self.players[player_index], ingredients) { return; }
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
        let mut did_prototype = false;
        let mut actual_prototype_sanity_bonus = 0.0f32;
        if req_tier != crate::data::TechTier::None
            && (station_satisfies || char_bonus_satisfies)
            && !already_prototyped
        {
            self.players[player_index].prototyped_mask_u64 |= prototype_bit64;
            if code <= 32 {
                self.players[player_index].prototyped_mask_v07 |= 1u32 << (code - 1);
            }
            if code <= 16 {
                self.players[player_index].prototyped_mask |= 1u16 << (code - 1);
            }
            let sanity_before = self.players[player_index].sanity;
            let max_san = self.players[player_index].effective_max_sanity();
            self.players[player_index].sanity =
                (sanity_before + crate::data::tuning::SANITY_MED).min(max_san);
            actual_prototype_sanity_bonus = (self.players[player_index].sanity - sanity_before).max(0.0);
            did_prototype = true;
        }
        if did_prototype {
            if let Some(v10) = self.v10.as_mut() {
                v10.prototype_sanity_bonus_awarded = actual_prototype_sanity_bonus;
            }
            let eid = self.players[player_index].entity_id;
            self.emit_audio_event(AudioEventKind::Prototype, eid, px, pz);
            if req_tier == crate::data::TechTier::MagicOne && near_lab4 {
                self.roll_magic_prototyper_rabbit(px, pz);
            }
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
            | CraftRecipe::ResearchLab2
            | CraftRecipe::ResearchLab4
            | CraftRecipe::Tent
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
                    CraftRecipe::ResearchLab2 => SurvivalEntityKind::ResearchLab2,
                    CraftRecipe::ResearchLab4 => SurvivalEntityKind::ResearchLab4,
                    CraftRecipe::Tent => SurvivalEntityKind::Tent { uses_left: crate::data::tuning::TENT_USES as u16 },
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
                if recipe == CraftRecipe::ResearchLab4 {
                    self.roll_magic_prototyper_rabbit(x, z);
                }
            }
            _ => {
                let item = recipe_item(recipe);
                let uses = item_uses(item);
                let _ = add_item(&mut self.players[player_index], item, 1, uses);
                if item == ItemKind::HamBat {
                    // Fresh HamBat starts at 1000 permille freshness for damage decay scaling.
                    for slot in &mut self.players[player_index].slots {
                        if slot.item == ItemKind::HamBat && slot.freshness_permille == 0 {
                            slot.freshness_permille = 1000;
                            break;
                        }
                    }
                }
                if item == ItemKind::Lantern {
                    if let Some(v09) = self.v09.as_mut() {
                        v09.player_lights.entry(player_slot).or_default().lantern_fuel_s =
                            crate::caves::tuning::LANTERN_LIGHTTIME as f32;
                    }
                } else if item == ItemKind::MinerHat {
                    if let Some(v09) = self.v09.as_mut() {
                        v09.player_lights.entry(player_slot).or_default().miner_hat_fuel_s =
                            crate::caves::tuning::MINERHAT_LIGHTTIME as f32;
                    }
                }
                self.v09_sync_player_item_uids(player_slot);
            }
        }
    }

    fn roll_magic_prototyper_rabbit(&mut self, x: f32, z: f32) {
        let roll = ((self.next_random() % 10_000) as f64) / 10_000.0;
        if roll < crate::data::tuning::MAGIC_PROTOTYPER_SPAWN_RABBIT_CHANCE {
            self.spawn_ground(x + 0.8, z + 0.4, ItemKind::Rabbit, 1, 0);
            if let Some(v10) = self.v10.as_mut() {
                v10.rabbits_spawned_by_magic_prototyper =
                    v10.rabbits_spawned_by_magic_prototyper.saturating_add(1);
            }
            self.emit_audio_event(AudioEventKind::PerkProc, 0, x, z);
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

        // Head equipment slot (v0.7 + v0.9 MinerHat + v1.0 TopHat/FootballHat).
        if matches!(
            item.item,
            ItemKind::WinterHat
                | ItemKind::BeefaloHat
                | ItemKind::EarmuffsHat
                | ItemKind::StrawHat
                | ItemKind::RainHat
                | ItemKind::MinerHat
                | ItemKind::TopHat
                | ItemKind::FootballHat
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
            if let Some(v09) = self.v09.as_mut() {
                let uids = v09.item_uids.entry(player_slot).or_default();
                let slot_uid = if in_backpack {
                    uids.backpack.get_mut(bp_index)
                } else {
                    uids.slots.get_mut(slot_index)
                };
                if let Some(su) = slot_uid {
                    std::mem::swap(&mut uids.head, su);
                }
                if item.item == ItemKind::MinerHat {
                    let light = v09.player_lights.entry(player_slot).or_default();
                    if light.miner_hat_fuel_s <= 0.0 {
                        light.miner_hat_fuel_s = f32::from(self.players[player_index].head_uses);
                    }
                    if light.miner_hat_fuel_s > 0.0 {
                        light.miner_hat_lit = true;
                    }
                }
            }
            return;
        }

        // Hands equipment slot (v0.5–v0.8 + v0.9 Lantern + v1.0 Lighter/HamBat/NightSword).
        if matches!(
            item.item,
            ItemKind::Axe
                | ItemKind::Pickaxe
                | ItemKind::Spear
                | ItemKind::Torch
                | ItemKind::Umbrella
                | ItemKind::Lantern
                | ItemKind::Lighter
                | ItemKind::HamBat
                | ItemKind::NightSword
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
            if item.item == ItemKind::Lighter
                && self.players[player_index].character.kind == crate::characters::CharacterKind::Willow
            {
                let _ = self.players[player_index].character.set_lighter_lit(true);
                if let Some(v10) = self.v10.as_mut() {
                    v10.characters_verified_mask |= 1 << (crate::characters::CharacterKind::Willow as u8);
                }
            }
            if let Some(v09) = self.v09.as_mut() {
                let uids = v09.item_uids.entry(player_slot).or_default();
                let slot_uid = if in_backpack {
                    uids.backpack.get_mut(bp_index)
                } else {
                    uids.slots.get_mut(slot_index)
                };
                if let Some(su) = slot_uid {
                    std::mem::swap(&mut uids.hands, su);
                }
                if item.item == ItemKind::Lantern {
                    let light = v09.player_lights.entry(player_slot).or_default();
                    if light.lantern_fuel_s <= 0.0 {
                        light.lantern_fuel_s = f32::from(equipped.uses);
                    }
                    if light.lantern_fuel_s > 0.0 {
                        light.lantern_lit = true;
                    }
                }
            }
            return;
        }

        // Body equipment slot (ArmorWood, ArmorGrass, RainCoat, Backpack, ArmorMarble, ArmorSanity).
        if matches!(
            item.item,
            ItemKind::ArmorWood
                | ItemKind::ArmorGrass
                | ItemKind::RainCoat
                | ItemKind::Backpack
                | ItemKind::ArmorMarble
                | ItemKind::ArmorSanity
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
                let scaled_fuel = self.players[player_index]
                    .character
                    .effective_campfire_fuel(fuel_amount);
                let is_willow = self.players[player_index].character.kind
                    == crate::characters::CharacterKind::Willow;
                self.consume_any_slot(player_index, slot_index);
                match &mut self.entities[fire_index].kind {
                    SurvivalEntityKind::Campfire { fuel, max_fuel }
                    | SurvivalEntityKind::Firepit { fuel, max_fuel } => {
                        *fuel = (*fuel + scaled_fuel).min(*max_fuel);
                    }
                    _ => {}
                }
                if is_willow {
                    if let Some(v10) = self.v10.as_mut() {
                        v10.characters_verified_mask |=
                            1 << (crate::characters::CharacterKind::Willow as u8);
                    }
                    self.emit_audio_event(AudioEventKind::PerkProc, self.entities[fire_index].id, px, pz);
                }
                return;
            }
        }
        if item.item == ItemKind::Gears
            && self.players[player_index].character.kind == crate::characters::CharacterKind::Wx78
        {
            self.consume_any_slot(player_index, slot_index);
            if let Ok(outcome) = self.players[player_index].character.wx78_eat_gear() {
                let max_hp = self.players[player_index].effective_max_health();
                self.players[player_index].health =
                    (self.players[player_index].health + outcome.health_restored).min(max_hp);
                if let Some(v10) = self.v10.as_mut() {
                    v10.characters_verified_mask |=
                        1 << (crate::characters::CharacterKind::Wx78 as u8);
                }
                let eid = self.players[player_index].entity_id;
                self.emit_audio_event(AudioEventKind::PerkProc, eid, px, pz);
            }
            return;
        }
        if item.item == ItemKind::AbigailFlower {
            self.summon_or_toggle_abigail(player_slot);
            return;
        }
        if item.item == ItemKind::BookHorticulture {
            self.read_book_horticulture(player_slot);
            return;
        }
        if item.item == ItemKind::PanFlute {
            self.play_panflute(player_slot);
            return;
        }
        if item.item == ItemKind::Reviver {
            self.revive_interact(player_slot, 0, u32::MAX);
            return;
        }
        if item.item == ItemKind::Lightbulb {
            let needs_refuel = self.v09.as_ref().is_some_and(|v| {
                let l = v.player_lights.get(&player_slot).copied().unwrap_or_default();
                let max_f = crate::caves::tuning::LANTERN_LIGHTTIME as f32;
                (self.players[player_index].hands.item == ItemKind::Lantern && l.lantern_fuel_s < max_f)
                    || (self.players[player_index].head_item == ItemKind::MinerHat && l.miner_hat_fuel_s < max_f)
            });
            if needs_refuel {
                self.cave_light_action(player_slot, 1, slot);
                return;
            }
        }
        if item.item == ItemKind::SpiderGland {
            self.consume_any_slot(player_index, slot_index);
            let max_hp = self.players[player_index].effective_max_health();
            self.players[player_index].health = (self.players[player_index].health + crate::data::tuning::HEALING_MEDSMALL).min(max_hp);
            return;
        }
        if let Some((hunger, health, sanity)) = food_values(item.item) {
            let freshness = if item.item == ItemKind::SpoiledFood {
                crate::characters::FoodFreshness::Spoiled
            } else if item.freshness_permille > 0 && item.freshness_permille < 200 {
                crate::characters::FoodFreshness::Spoiled
            } else if item.freshness_permille > 0 && item.freshness_permille < 500 {
                crate::characters::FoodFreshness::Stale
            } else {
                crate::characters::FoodFreshness::Fresh
            };
            self.consume_any_slot(player_index, slot_index);
            let use_char = self.v10.is_some()
                || self.players[player_index].character.kind != crate::characters::CharacterKind::Wilson;
            let player = &mut self.players[player_index];
            let (eff_hp, eff_hun, eff_san) = if use_char {
                let eval = player.character.evaluate_food_intake(health, hunger, sanity, freshness);
                (eval.health_delta, eval.hunger_delta, eval.sanity_delta)
            } else {
                (health, hunger, sanity)
            };
            let max_hun = player.effective_max_hunger();
            let max_san = player.effective_max_sanity();
            if player.character.kind == crate::characters::CharacterKind::Wolfgang {
                let raw_hunger = (player.hunger + eff_hun).clamp(0.0, 300.0);
                let _ = player.character.sync_wolfgang_classic_hunger(raw_hunger);
                player.hunger = raw_hunger.min(max_hun);
            } else {
                player.hunger = (player.hunger + eff_hun).min(max_hun);
            }
            let max_hp = player.effective_max_health();
            player.health = (player.health + eff_hp).clamp(0.0, max_hp);
            player.sanity = (player.sanity + eff_san).clamp(0.0, max_san);
            if item.item == ItemKind::Wormlight {
                if let Some(v09) = self.v09.as_mut() {
                    v09.player_lights.entry(player_slot).or_default().wormlight_s =
                        crate::caves::tuning::WORMLIGHT_DURATION as f32;
                }
            }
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
        if let Some(cave) = self.v09.as_ref().and_then(|v| v.cave_world.as_ref()) {
            for bat in cave.bats.values() {
                if bat.state == crate::caves::BatState::Dead { continue; }
                let dist = distance_sq(px, pz, bat.x, bat.z);
                if dist <= 3.8 * 3.8 {
                    let candidate = (dist, 30_000 + bat.id);
                    if best.is_none_or(|b| candidate.0 < b.0 || (candidate.0 == b.0 && candidate.1 < b.1)) {
                        best = Some(candidate);
                    }
                }
            }
            for worm in cave.worms.values() {
                if worm.state == crate::caves::DepthWormState::Dead { continue; }
                let dist = distance_sq(px, pz, worm.x, worm.z);
                if dist <= 4.5 * 4.5 {
                    let candidate = (dist, 31_000 + worm.id);
                    if best.is_none_or(|b| candidate.0 < b.0 || (candidate.0 == b.0 && candidate.1 < b.1)) {
                        best = Some(candidate);
                    }
                }
            }
            for monkey in cave.monkeys.values() {
                if monkey.state == crate::caves::MonkeyState::Dead { continue; }
                let dist = distance_sq(px, pz, monkey.x, monkey.z);
                if dist <= 3.8 * 3.8 {
                    let candidate = (dist, 32_000 + monkey.id);
                    if best.is_none_or(|b| candidate.0 < b.0 || (candidate.0 == b.0 && candidate.1 < b.1)) {
                        best = Some(candidate);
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
        let player_eid = self.players[player_index].entity_id;
        let base_damage = if self.players[player_index].hands.item == ItemKind::HamBat {
            let fresh = if self.players[player_index].hands.freshness_permille == 0 {
                1.0
            } else {
                (f32::from(self.players[player_index].hands.freshness_permille) / 1000.0).clamp(0.0, 1.0)
            };
            let min_mod = crate::data::tuning::HAMBAT_MIN_DAMAGE_MODIFIER;
            crate::data::tuning::HAMBAT_DAMAGE * (min_mod + (1.0 - min_mod) * fresh)
        } else {
            item_damage(self.players[player_index].hands.item)
        };
        let char_mult = self.players[player_index].character.effective_damage_mult();
        let damage = base_damage * char_mult;
        if damage <= 0.0 { return; }

        if self.v08.is_some() {
            if self.try_attack_v08_target(player_index, player_slot, entity_id, player_pos, damage) {
                self.emit_audio_event(AudioEventKind::Swing, player_eid, player_pos.0, player_pos.1);
                self.emit_audio_event(AudioEventKind::Hit, entity_id, player_pos.0, player_pos.1);
                return;
            }
        }
        if self.v09.is_some() {
            if self.try_attack_v09_target(player_index, player_slot, entity_id, player_pos, damage) {
                self.emit_audio_event(AudioEventKind::Swing, player_eid, player_pos.0, player_pos.1);
                self.emit_audio_event(AudioEventKind::Hit, entity_id, player_pos.0, player_pos.1);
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
        if self.players[player_index].character.kind == crate::characters::CharacterKind::Wolfgang {
            let _ = self.players[player_index].character.wolfgang_attack_hit(false, false);
        }
        let target_pos = (self.entities[entity_index].x, self.entities[entity_index].z);
        self.emit_audio_event(AudioEventKind::Swing, player_eid, player_pos.0, player_pos.1);
        self.emit_audio_event(AudioEventKind::Hit, entity_id, target_pos.0, target_pos.1);
        if let Some(v10) = self.v10.as_mut() {
            v10.mob_sleep_timers.remove(&entity_id);
        }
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
        let pending_out_slots: std::collections::BTreeSet<u32> = self
            .v09
            .as_ref()
            .map(|v| v.pending_out_players.keys().copied().collect())
            .unwrap_or_default();
        for player in &mut self.players {
            if pending_out_slots.contains(&player.player_slot) {
                continue;
            }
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
            .filter(|(_, player)| player.alive && !self.v09_is_player_pending_out(player.player_slot))
            .map(|(index, player)| (index, player.x, player.z)).collect();
        let pig_target_dist_sq = crate::data::tuning::PIG_TARGET_DIST * crate::data::tuning::PIG_TARGET_DIST;
        enum MobTarget {
            Player(usize),
            HostileMob(usize),
            None,
        }
        for entity_index in 0..self.entities.len() {
            if !self.entities[entity_index].alive { continue; }
            let eid = self.entities[entity_index].id;
            if self.v10.as_ref().is_some_and(|v10| v10.mob_sleep_timers.get(&eid).copied().unwrap_or(0.0) > 0.0) {
                continue;
            }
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
                SurvivalEntityKind::CaveEntrance { .. } => PromptKind::EnterCave,
                SurvivalEntityKind::CaveExit { .. } => PromptKind::ExitCave,
                SurvivalEntityKind::FlowerCave { flower_id }
                    if self
                        .v09
                        .as_ref()
                        .and_then(|v| v.cave_world.as_ref())
                        .and_then(|c| c.flower_caves.get(flower_id))
                        .is_some_and(|fc| fc.bulbs_available > 0) =>
                {
                    PromptKind::PickFlowerCave
                }
                SurvivalEntityKind::CaveInBoulder { mines_left, .. } if *mines_left > 0 => {
                    if player.hands.item == ItemKind::Pickaxe && player.hands.uses > 0 {
                        PromptKind::MineCaveBoulder
                    } else {
                        PromptKind::NeedPickaxeForRock
                    }
                }
                SurvivalEntityKind::Tent { uses_left } if *uses_left > 0 => PromptKind::SleepTent,
                _ => return None,
            };
            Some((distance, entity.id, prompt))
        }).min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
            .map(|(_, id, prompt)| (prompt, id)).unwrap_or((PromptKind::None, 0))
    }

    pub fn craftable_mask(&self, player_slot: u32) -> u16 {
        let Some(player) = self.players.iter().find(|player| player.player_slot == player_slot) else { return 0; };
        let (near_lab1, near_lab2, _) = self.nearby_station_tiers(player.x, player.z);
        let has_sci1 = near_lab1
            || near_lab2
            || player.character.profile().science_bonus_tier >= crate::characters::TechTier::ScienceOne;
        let mut mask = 0u16;
        for code in 1..=16 {
            let recipe = craft_recipe_from_code(code).expect("all recipe codes 1..=16 are assigned");
            let bit = 1u16 << (code - 1);
            let tier_ok = recipe.tech_tier() == crate::data::TechTier::None
                || has_sci1
                || player.prototyped_mask & bit != 0
                || player.prototyped_mask_v07 & (1u32 << (code - 1)) != 0
                || player.prototyped_mask_u64 & (1u64 << (code - 1)) != 0;
            if tier_ok && has_all_items(player, self.effective_recipe_ingredients(recipe)) { mask |= bit; }
        }
        mask
    }

    pub fn tech_tier(&self, player_slot: u32) -> crate::data::TechTier {
        let Some(player) = self.players.iter().find(|player| player.player_slot == player_slot) else { return crate::data::TechTier::None; };
        let (near_lab1, near_lab2, near_lab4) = self.nearby_station_tiers(player.x, player.z);
        let station_tier = if near_lab4 {
            crate::characters::TechTier::MagicOne
        } else if near_lab2 {
            crate::characters::TechTier::ScienceTwo
        } else if near_lab1 {
            crate::characters::TechTier::ScienceOne
        } else {
            crate::characters::TechTier::None
        };
        match player.character.effective_tech_tier(station_tier) {
            crate::characters::TechTier::None => crate::data::TechTier::None,
            crate::characters::TechTier::ScienceOne => crate::data::TechTier::ScienceOne,
            crate::characters::TechTier::ScienceTwo => crate::data::TechTier::ScienceTwo,
            crate::characters::TechTier::MagicOne => crate::data::TechTier::MagicOne,
        }
    }

    fn emit_audio_event(&mut self, kind: AudioEventKind, entity_id: u32, x: f32, z: f32) {
        if let Some(v10) = self.v10.as_mut() {
            v10.push_audio_event(self.tick, kind, entity_id, x, z);
        }
    }

    /// Selects one of the 6 playable Stage 6 characters (`0..=5`) for `player_slot`.
    pub fn select_character(&mut self, player_slot: u32, character_id: u8) {
        let Some(kind) = crate::characters::CharacterKind::from_u8(character_id) else { return; };
        let Some(player_idx) = self.players.iter().position(|p| p.player_slot == player_slot) else { return; };
        // Despawn any Abigail belonging to this player if switching away from Wendy.
        if kind != crate::characters::CharacterKind::Wendy {
            for ent in &mut self.entities {
                if matches!(ent.kind, SurvivalEntityKind::Abigail { owner_slot, .. } if owner_slot == player_slot) {
                    ent.alive = false;
                }
            }
        }
        let (px, pz, eid) = {
            let p = &mut self.players[player_idx];
            p.character = crate::characters::CharacterState::new(kind);
            p.health = p.effective_max_health();
            p.hunger = p.effective_max_hunger();
            p.sanity = p.effective_max_sanity();
            match kind {
                crate::characters::CharacterKind::Willow => {
                    if !has_item(p, ItemKind::Lighter, 1) && p.hands.item != ItemKind::Lighter {
                        let _ = add_item(p, ItemKind::Lighter, 1, crate::characters::tuning::LIGHTER_FUEL as u16);
                    }
                }
                crate::characters::CharacterKind::Wendy => {
                    if !has_item(p, ItemKind::AbigailFlower, 1) {
                        let _ = add_item(p, ItemKind::AbigailFlower, 1, 0);
                    }
                }
                crate::characters::CharacterKind::Wickerbottom => {
                    if !has_item(p, ItemKind::BookHorticulture, 1) {
                        let _ = add_item(p, ItemKind::BookHorticulture, 1, crate::characters::tuning::BOOK_USES_LARGE as u16);
                    }
                }
                _ => {}
            }
            (p.x, p.z, p.entity_id)
        };
        self.emit_audio_event(AudioEventKind::PerkProc, eid, px, pz);
    }

    /// Invokes a character perk (`action=0` primary signature perk, `1=tent_sleep`, `2=panflute`,
    /// `3=v10_probe` gated in `V10Parity`).
    pub fn use_character_perk(&mut self, player_slot: u32, action: u8, param: u8) {
        let Some(player_idx) = self.players.iter().position(|p| p.player_slot == player_slot && p.can_act_living()) else { return; };
        match action {
            0 => {
                let kind = self.players[player_idx].character.kind;
                let (px, pz, eid) = (self.players[player_idx].x, self.players[player_idx].z, self.players[player_idx].entity_id);
                match kind {
                    crate::characters::CharacterKind::Wilson => {
                        // Authentic gameplay perk: shave beard only when grown (>= 4 days).
                        if self.players[player_idx].character.wilson.beard_days() >= 4 {
                            if let Ok(outcome) = self.players[player_idx].character.shave_beard() {
                                let max_san = self.players[player_idx].effective_max_sanity();
                                self.players[player_idx].sanity =
                                    (self.players[player_idx].sanity + outcome.sanity_gain).min(max_san);
                                if let Some(v10) = self.v10.as_mut() {
                                    v10.characters_verified_mask |= 1 << (kind as u8);
                                }
                                self.emit_audio_event(AudioEventKind::PerkProc, eid, px, pz);
                            }
                        }
                    }
                    crate::characters::CharacterKind::Willow => {
                        // Equip Lighter if carried and toggle lit; verify fire immunity (WILLOW_FIRE_DAMAGE = 0.0).
                        if self.players[player_idx].hands.item != ItemKind::Lighter {
                            if let Some(slot_i) = self.players[player_idx].slots.iter().position(|s| s.item == ItemKind::Lighter && s.count > 0) {
                                let old = self.players[player_idx].hands;
                                self.players[player_idx].hands = self.players[player_idx].slots[slot_i];
                                self.players[player_idx].slots[slot_i] = old;
                            }
                        }
                        let new_lit = if param == 2 { false } else { true };
                        let _ = self.players[player_idx].character.set_lighter_lit(new_lit);
                        let fire_dmg = self.players[player_idx].character.effective_fire_damage(20.0);
                        if fire_dmg == 0.0 && self.players[player_idx].character.willow.fuel_sec > 0.0 {
                            if let Some(v10) = self.v10.as_mut() {
                                v10.characters_verified_mask |= 1 << (kind as u8);
                            }
                        }
                        self.emit_audio_event(AudioEventKind::PerkProc, eid, px, pz);
                    }
                    crate::characters::CharacterKind::Wolfgang => {
                        // Authentic gameplay perk: sync form strictly from real current hunger —
                        // NEVER grant free health or hunger refills!
                        let real_hunger = self.players[player_idx].hunger;
                        let _ = self.players[player_idx].character.sync_wolfgang_classic_hunger(real_hunger);
                        let max_hp = self.players[player_idx].effective_max_health();
                        let max_hun = self.players[player_idx].effective_max_hunger();
                        self.players[player_idx].health = self.players[player_idx].health.min(max_hp);
                        self.players[player_idx].hunger = self.players[player_idx].hunger.min(max_hun);
                        self.emit_audio_event(AudioEventKind::PerkProc, eid, px, pz);
                    }
                    crate::characters::CharacterKind::Wendy => {
                        self.summon_or_toggle_abigail(player_slot);
                    }
                    crate::characters::CharacterKind::Wx78 => {
                        // Authentic gameplay perk: eat actual Gears item from inventory only.
                        if let Some(gear_slot) = self.players[player_idx].slots.iter().position(|s| s.item == ItemKind::Gears && s.count > 0) {
                            self.use_slot(player_slot, gear_slot as u8);
                        }
                    }
                    crate::characters::CharacterKind::Wickerbottom => {
                        self.read_book_horticulture(player_slot);
                    }
                }
            }
            1 => self.try_sleep_tent(player_slot),
            2 => self.play_panflute(player_slot),
            3 => {
                if self.v10.is_none() { return; }
                let (px, pz, eid) = (self.players[player_idx].x, self.players[player_idx].z, self.players[player_idx].entity_id);
                match param {
                    0 => {
                        if let Some(v07) = self.v07.as_mut() {
                            v07.climate.weather.rain_rate = 0.0;
                            v07.climate.weather.is_raining = false;
                        }
                        self.players[player_idx].wetness = 0.0;
                        self.players[player_idx].wetness_state.moisture = 0.0;
                    }
                    1 => {
                        if let Some(v07) = self.v07.as_mut() {
                            v07.climate.weather.rain_rate = 1.0;
                            v07.climate.weather.is_raining = true;
                        }
                        self.players[player_idx].wetness = 60.0;
                        self.players[player_idx].wetness_state.moisture = 60.0;
                        self.emit_audio_event(AudioEventKind::Thunder, eid, px, pz);
                    }
                    2 => {
                        let dmg = self.players[player_idx].character.effective_fire_damage(15.0);
                        if dmg > 0.0 {
                            apply_player_damage(&mut self.players[player_idx], dmg, false);
                        }
                        self.emit_audio_event(AudioEventKind::PerkProc, eid, px, pz);
                    }
                    3 => {
                        // Synthetic Wilson day-skip beard growth probe (V10Parity + allow_scenario_commands).
                        if self.players[player_idx].character.kind == crate::characters::CharacterKind::Wilson {
                            self.players[player_idx].character.wilson.advance_days(4);
                            if self.players[player_idx].character.effective_winter_insulation() > 0.0 {
                                if let Some(v10) = self.v10.as_mut() {
                                    v10.characters_verified_mask |= 1 << (crate::characters::CharacterKind::Wilson as u8);
                                }
                            }
                            self.emit_audio_event(AudioEventKind::PerkProc, eid, px, pz);
                        }
                    }
                    4 => {
                        // Synthetic Wolfgang Mighty form probe (V10Parity + allow_scenario_commands).
                        if self.players[player_idx].character.kind == crate::characters::CharacterKind::Wolfgang {
                            let _ = self.players[player_idx].character.sync_wolfgang_classic_hunger(250.0);
                            let max_hp = self.players[player_idx].effective_max_health();
                            let max_hun = self.players[player_idx].effective_max_hunger();
                            self.players[player_idx].health = max_hp;
                            self.players[player_idx].hunger = 250.0f32.min(max_hun);
                            if let Some(v10) = self.v10.as_mut() {
                                v10.characters_verified_mask |= 1 << (crate::characters::CharacterKind::Wolfgang as u8);
                            }
                            self.emit_audio_event(AudioEventKind::PerkProc, eid, px, pz);
                        }
                    }
                    5 => {
                        // Synthetic Wolfgang Wimpy form probe (V10Parity + allow_scenario_commands).
                        if self.players[player_idx].character.kind == crate::characters::CharacterKind::Wolfgang {
                            let _ = self.players[player_idx].character.sync_wolfgang_classic_hunger(80.0);
                            let max_hp = self.players[player_idx].effective_max_health();
                            let max_hun = self.players[player_idx].effective_max_hunger();
                            self.players[player_idx].health = self.players[player_idx].health.min(max_hp);
                            self.players[player_idx].hunger = 80.0f32.min(max_hun);
                            self.emit_audio_event(AudioEventKind::PerkProc, eid, px, pz);
                        }
                    }
                    6 => {
                        // Synthetic WX-78 artificial rain-hurt probe (V10Parity + allow_scenario_commands).
                        if self.players[player_idx].character.kind == crate::characters::CharacterKind::Wx78 {
                            let (_, hp_delta, _) = self.players[player_idx].character.wx78.tick(1.0, true, 60.0);
                            if hp_delta < 0.0 {
                                self.players[player_idx].health = (self.players[player_idx].health + hp_delta).max(1.0);
                                if let Some(v10) = self.v10.as_mut() {
                                    v10.characters_verified_mask |= 1 << (crate::characters::CharacterKind::Wx78 as u8);
                                }
                                self.emit_audio_event(AudioEventKind::PerkProc, eid, px, pz);
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn summon_or_toggle_abigail(&mut self, player_slot: u32) {
        let Some(player_idx) = self.players.iter().position(|p| p.player_slot == player_slot && p.can_act_living()) else { return; };
        if self.players[player_idx].character.kind != crate::characters::CharacterKind::Wendy {
            return;
        }
        let currently_summoned = self.players[player_idx].character.wendy.summoned;
        let (px, pz, eid) = (self.players[player_idx].x, self.players[player_idx].z, self.players[player_idx].entity_id);
        if currently_summoned {
            let _ = self.players[player_idx].character.dismiss_abigail();
            for ent in &mut self.entities {
                if matches!(ent.kind, SurvivalEntityKind::Abigail { owner_slot, .. } if owner_slot == player_slot) {
                    ent.alive = false;
                }
            }
        } else {
            let _ = self.players[player_idx].character.summon_abigail();
            let abigail_hp = crate::characters::tuning::ABIGAIL_HEALTH as f32;
            self.players[player_idx].character.wendy.bond_level = 3;
            self.players[player_idx].character.wendy.health = abigail_hp;
            if let Some(existing) = self.entities.iter_mut().find(|e| matches!(e.kind, SurvivalEntityKind::Abigail { owner_slot, .. } if owner_slot == player_slot)) {
                existing.alive = true;
                existing.x = px + 1.2;
                existing.z = pz + 0.5;
                existing.kind = SurvivalEntityKind::Abigail {
                    owner_slot: player_slot,
                    hp: abigail_hp,
                    max_hp: abigail_hp,
                    pulse_timer_s: 0.0,
                };
            } else {
                let id = self.allocate_entity_id();
                self.entities.push(SurvivalEntity {
                    id,
                    x: px + 1.2,
                    z: pz + 0.5,
                    kind: SurvivalEntityKind::Abigail {
                        owner_slot: player_slot,
                        hp: abigail_hp,
                        max_hp: abigail_hp,
                        pulse_timer_s: 0.0,
                    },
                    alive: true,
                });
            }
            if let Some(v10) = self.v10.as_mut() {
                v10.characters_verified_mask |= 1 << (crate::characters::CharacterKind::Wendy as u8);
            }
        }
        self.emit_audio_event(AudioEventKind::PerkProc, eid, px, pz);
    }

    fn step_abigail_allies(&mut self, dt: f32) {
        if dt <= 0.0 { return; }
        let abigail_speed = crate::characters::tuning::ABIGAIL_SPEED as f32;
        let pulse_period = crate::characters::tuning::ABIGAIL_DMG_PERIOD as f32;
        let pulse_damage = (crate::characters::tuning::ABIGAIL_DAMAGE_PER_SECOND * crate::characters::tuning::ABIGAIL_DMG_PERIOD) as f32;
        let mut pulses: Vec<(usize, f32, f32, u32)> = Vec::new();
        for idx in 0..self.entities.len() {
            if !self.entities[idx].alive { continue; }
            let SurvivalEntityKind::Abigail { owner_slot, mut pulse_timer_s, .. } = self.entities[idx].kind else { continue; };
            let Some((ox, oz)) = self.players.iter().find(|p| p.player_slot == owner_slot && p.alive).map(|p| (p.x, p.z)) else {
                self.entities[idx].alive = false;
                continue;
            };
            let (ax, az) = (self.entities[idx].x, self.entities[idx].z);
            // Chase closest hostile within 10 units of owner, else follow owner.
            let target_pos = self.entities.iter().filter_map(|e| {
                if !e.alive || !matches!(e.kind, SurvivalEntityKind::Spider { .. } | SurvivalEntityKind::Hound { .. }) {
                    return None;
                }
                let d2 = distance_sq(ox, oz, e.x, e.z);
                (d2 <= 10.0 * 10.0).then_some((d2, e.id, e.x, e.z))
            }).min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
                .map(|(_, _, tx, tz)| (tx, tz))
                .unwrap_or((ox + 1.2, oz + 0.5));
            let dx = target_pos.0 - ax;
            let dz = target_pos.1 - az;
            let dist = (dx * dx + dz * dz).sqrt();
            if dist > 0.5 {
                let step = (abigail_speed * dt).min(dist);
                self.entities[idx].x += (dx / dist) * step;
                self.entities[idx].z += (dz / dist) * step;
            }
            pulse_timer_s += dt;
            if pulse_timer_s >= pulse_period {
                pulse_timer_s -= pulse_period;
                pulses.push((idx, self.entities[idx].x, self.entities[idx].z, self.entities[idx].id));
            }
            if let SurvivalEntityKind::Abigail { pulse_timer_s: ref mut pt, .. } = self.entities[idx].kind {
                *pt = pulse_timer_s;
            }
        }
        for (_, ax, az, aeid) in pulses {
            let mut hit_any = false;
            let mut loot_drops: Vec<(f32, f32, ItemKind, u16)> = Vec::new();
            for ent in &mut self.entities {
                if !ent.alive || distance_sq(ax, az, ent.x, ent.z) > 4.5 * 4.5 { continue; }
                let (species, brain) = match &mut ent.kind {
                    SurvivalEntityKind::Spider { brain } => (crate::ai::MobKind::Spider, brain),
                    SurvivalEntityKind::Hound { brain } => (crate::ai::MobKind::Hound, brain),
                    _ => continue,
                };
                brain.on_attacked(pulse_damage, (ax, az));
                hit_any = true;
                if brain.health <= 0.0 {
                    ent.alive = false;
                    for (item, count) in mob_loot(species) {
                        loot_drops.push((ent.x, ent.z, item, count));
                    }
                }
            }
            for (lx, lz, item, count) in loot_drops {
                self.spawn_ground(lx, lz, item, count, 0);
            }
            if hit_any {
                self.emit_audio_event(AudioEventKind::Hit, aeid, ax, az);
            }
        }
    }

    fn read_book_horticulture(&mut self, player_slot: u32) {
        let Some(player_idx) = self.players.iter().position(|p| p.player_slot == player_slot && p.can_act_living()) else { return; };
        if self.players[player_idx].character.kind != crate::characters::CharacterKind::Wickerbottom {
            return;
        }
        let Some(book_slot) = self.players[player_idx]
            .slots
            .iter()
            .position(|s| s.item == ItemKind::BookHorticulture && s.count > 0)
        else {
            return;
        };
        if self.players[player_idx].slots[book_slot].uses == 0 {
            self.players[player_idx].slots[book_slot].uses =
                crate::characters::tuning::BOOK_USES_LARGE as u16;
        }
        if self.players[player_idx].character.wickerbottom.horticulture_book_uses == 0 {
            self.players[player_idx].character.wickerbottom.horticulture_book_uses =
                self.players[player_idx].slots[book_slot].uses.min(u8::MAX as u16) as u8;
        }
        let Ok(outcome) = self.players[player_idx].character.wickerbottom_read_horticulture() else {
            return;
        };
        self.players[player_idx].slots[book_slot].uses =
            self.players[player_idx].slots[book_slot].uses.saturating_sub(1);
        if self.players[player_idx].slots[book_slot].uses == 0 {
            self.players[player_idx].slots[book_slot] = InventorySlot::default();
        }
        let (px, pz, eid) = (self.players[player_idx].x, self.players[player_idx].z, self.players[player_idx].entity_id);
        let max_san = self.players[player_idx].effective_max_sanity();
        self.players[player_idx].sanity = (self.players[player_idx].sanity + outcome.sanity_delta).clamp(0.0, max_san);
        let radius_sq = outcome.growth_radius * outcome.growth_radius;
        let mut grown: u16 = 0;
        if let Some(v07) = self.v07.as_mut() {
            for plot in &mut v07.climate.farm_plots {
                if grown >= outcome.max_targets { break; }
                if distance_sq(px, pz, plot.x, plot.z) <= radius_sq
                    && matches!(plot.stage, crate::climate::FarmStage::Planted | crate::climate::FarmStage::Growing)
                {
                    plot.stage = crate::climate::FarmStage::Ready;
                    plot.growth_pct = 1.0;
                    grown += 1;
                }
            }
        }
        for ent in &mut self.entities {
            if grown >= outcome.max_targets { break; }
            if !ent.alive || distance_sq(px, pz, ent.x, ent.z) > radius_sq { continue; }
            match &mut ent.kind {
                SurvivalEntityKind::BerryBush { regrow_secs }
                | SurvivalEntityKind::Sapling { regrow_secs }
                | SurvivalEntityKind::Grass { regrow_secs } if *regrow_secs > 0.0 => {
                    *regrow_secs = 0.0;
                    grown += 1;
                }
                _ => {}
            }
        }
        if let Some(v10) = self.v10.as_mut() {
            v10.wickerbottom_book_uses = v10.wickerbottom_book_uses.saturating_add(1);
            v10.characters_verified_mask |= 1 << (crate::characters::CharacterKind::Wickerbottom as u8);
        }
        self.emit_audio_event(AudioEventKind::PerkProc, eid, px, pz);
    }

    fn try_sleep_tent(&mut self, player_slot: u32) {
        let Some(player_idx) = self.players.iter().position(|p| p.player_slot == player_slot && p.can_act_living()) else { return; };
        let (px, pz, eid) = (self.players[player_idx].x, self.players[player_idx].z, self.players[player_idx].entity_id);
        let tent_idx = self.entities.iter().position(|e| {
            e.alive
                && matches!(e.kind, SurvivalEntityKind::Tent { uses_left } if uses_left > 0)
                && distance_sq(px, pz, e.x, e.z) <= 4.5 * 4.5
        });
        let Some(tent_idx) = tent_idx else { return; };
        if self.players[player_idx].character.try_sleep().is_err() {
            if let Some(v10) = self.v10.as_mut() {
                v10.tent_blocked_wickerbottom = true;
                v10.characters_verified_mask |= 1 << (crate::characters::CharacterKind::Wickerbottom as u8);
            }
            self.emit_audio_event(AudioEventKind::PerkProc, eid, px, pz);
            return;
        }
        if let SurvivalEntityKind::Tent { uses_left } = &mut self.entities[tent_idx].kind {
            *uses_left = uses_left.saturating_sub(1);
            if *uses_left == 0 {
                self.entities[tent_idx].alive = false;
            }
        }
        let max_hp = self.players[player_idx].effective_max_health();
        let max_san = self.players[player_idx].effective_max_sanity();
        self.players[player_idx].health = (self.players[player_idx].health + crate::data::tuning::HEALING_HUGE).min(max_hp);
        self.players[player_idx].sanity = (self.players[player_idx].sanity + crate::data::tuning::SANITY_HUGE).min(max_san);
        if self.v10.is_some() {
            self.players[player_idx].sleep_timer_s = 0.45;
            self.players[player_idx].anim_state = EntityAnimState::Sleep;
        }
        self.emit_audio_event(AudioEventKind::PerkProc, eid, px, pz);
    }

    fn play_panflute(&mut self, player_slot: u32) {
        let Some(player_idx) = self.players.iter().position(|p| p.player_slot == player_slot && p.can_act_living()) else { return; };
        let flute_slot = self.players[player_idx].slots.iter().position(|s| s.item == ItemKind::PanFlute && s.count > 0);
        let Some(slot_i) = flute_slot else { return; };
        if self.players[player_idx].slots[slot_i].uses == 0 {
            self.players[player_idx].slots[slot_i].uses = crate::data::tuning::PANFLUTE_USES as u16;
        }
        self.players[player_idx].slots[slot_i].uses = self.players[player_idx].slots[slot_i].uses.saturating_sub(1);
        if self.players[player_idx].slots[slot_i].uses == 0 {
            self.players[player_idx].slots[slot_i] = InventorySlot::default();
        }
        let (px, pz, eid) = (self.players[player_idx].x, self.players[player_idx].z, self.players[player_idx].entity_id);
        let range_sq = crate::data::tuning::PANFLUTE_SLEEPRANGE * crate::data::tuning::PANFLUTE_SLEEPRANGE;
        let sleep_s = crate::data::tuning::PANFLUTE_SLEEPTIME;
        let sleeping_ids: Vec<u32> = self.entities.iter().filter_map(|e| {
            if !e.alive || !matches!(e.kind, SurvivalEntityKind::Spider { .. } | SurvivalEntityKind::Pigman { .. } | SurvivalEntityKind::Hound { .. }) {
                return None;
            }
            (distance_sq(px, pz, e.x, e.z) <= range_sq).then_some(e.id)
        }).collect();
        if let Some(v10) = self.v10.as_mut() {
            v10.panflute_used = true;
            for sid in sleeping_ids {
                v10.mob_sleep_timers.insert(sid, sleep_s);
            }
        }
        self.emit_audio_event(AudioEventKind::PerkProc, eid, px, pz);
    }

    pub fn v10_hud_fields(&self, player_slot: u32) -> Option<V10ParityHudFields> {
        let v10 = self.v10.as_ref()?;
        let player = self.players.iter().find(|p| p.player_slot == player_slot)?;
        let has_researchlab2 = self.entities.iter().any(|e| e.alive && matches!(e.kind, SurvivalEntityKind::ResearchLab2));
        let has_researchlab4 = self.entities.iter().any(|e| e.alive && matches!(e.kind, SurvivalEntityKind::ResearchLab4));
        let abigail_ent = self.entities.iter().find_map(|e| {
            if !e.alive { return None; }
            match e.kind {
                SurvivalEntityKind::Abigail { owner_slot, hp, .. } if owner_slot == player_slot => Some(hp),
                _ => None,
            }
        });
        let abigail_active = abigail_ent.is_some() || player.character.wendy.summoned;
        let abigail_hp = abigail_ent.unwrap_or(if player.character.wendy.summoned {
            player.character.wendy.health
        } else {
            0.0
        });
        let highest_tech_tier = {
            let cur = self.tech_tier(player_slot) as u8;
            let world_max = if has_researchlab4 { 3 } else if has_researchlab2 { 2 } else { 1 };
            cur.max(if has_researchlab4 || has_researchlab2 { world_max } else { cur })
        };
        let proto64 = player.prototyped_mask_u64
            | u64::from(player.prototyped_mask_v07)
            | u64::from(player.prototyped_mask);
        Some(V10ParityHudFields {
            character_id: player.character.kind as u8,
            max_health: player.effective_max_health(),
            max_hunger: player.effective_max_hunger(),
            max_sanity: player.effective_max_sanity(),
            wolfgang_form: player.character.wolfgang.form as u8,
            abigail_active,
            abigail_hp,
            wx78_gears_eaten: player.character.wx78.gears_eaten,
            lighter_fuel_s: player.character.willow.fuel_sec,
            beard_days: player.character.wilson.beard_days(),
            prototyped_mask_u64: proto64,
            highest_tech_tier,
            has_researchlab2,
            has_researchlab4,
            audio_events_emitted: v10.audio_events_emitted,
            last_audio_event_kind: v10.last_audio_event_kind,
            characters_verified_mask: v10.characters_verified_mask,
            anim_state_transitions: v10.anim_state_transitions,
            revealed_chunks_count: v10.revealed_chunks_count(),
            wickerbottom_book_uses: v10.wickerbottom_book_uses,
            panflute_used: v10.panflute_used,
            tent_blocked_wickerbottom: v10.tent_blocked_wickerbottom,
            last_prototype_sanity_bonus_x10: (v10.prototype_sanity_bonus_awarded.clamp(0.0, 100.0) * 10.0).round() as u16,
        })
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
                SurvivalEntityKind::CaveEntrance { .. } => (86, EntityAnimState::Idle, 100, 0),
                SurvivalEntityKind::CaveExit { .. } => {
                    let beam = self
                        .v09
                        .as_ref()
                        .and_then(|v| v.cave_world.as_ref())
                        .is_some_and(|c| c.sim_time_s >= crate::caves::tuning::CAVE_LIGHT_WAKE_TIME);
                    (
                        87,
                        if beam { EntityAnimState::LitLarge } else { EntityAnimState::Idle },
                        100,
                        if beam { 220 } else { 0 },
                    )
                }
                SurvivalEntityKind::FlowerCave { flower_id } => {
                    let (anim, pct, lit) = self
                        .v09
                        .as_ref()
                        .and_then(|v| v.cave_world.as_ref())
                        .and_then(|c| c.flower_caves.get(flower_id))
                        .map_or((EntityAnimState::Depleted, 0, 0), |fc| {
                            let a = if fc.bulbs_available == 0 {
                                EntityAnimState::Depleted
                            } else if fc.lit {
                                EntityAnimState::LitMed
                            } else {
                                EntityAnimState::Idle
                            };
                            (a, percentage(f32::from(fc.bulbs_available), f32::from(fc.bulbs_max)), if fc.lit { 180 } else { 0 })
                        });
                    (88, anim, pct, lit)
                }
                SurvivalEntityKind::BatCave { .. } => (89, EntityAnimState::Idle, 100, 0),
                SurvivalEntityKind::CaveInBoulder { mines_left, .. } => (
                    90,
                    EntityAnimState::Idle,
                    percentage(f32::from(*mines_left), crate::caves::tuning::CAVEIN_BOULDER_MINE as f32),
                    0,
                ),
                SurvivalEntityKind::ResearchLab2 => (114, EntityAnimState::Idle, 100, 0),
                SurvivalEntityKind::ResearchLab4 => (115, EntityAnimState::Idle, 100, 0),
                SurvivalEntityKind::Tent { uses_left } => (
                    116,
                    EntityAnimState::Idle,
                    percentage(f32::from(*uses_left), crate::data::tuning::TENT_USES),
                    0,
                ),
                SurvivalEntityKind::Abigail { hp, max_hp, .. } => (
                    117,
                    EntityAnimState::Run,
                    percentage(*hp, *max_hp),
                    140,
                ),
            };
            result.push(SurvivalNetEntity { entity_id: entity.id, x: entity.x, z: entity.z, prefab_id, sg_and_facing: pack_sg_facing(anim, 0), hp_pct, light_intensity_u8: light });
        }
        if let Some(cave) = self.v09.as_ref().and_then(|v| v.cave_world.as_ref()) {
            for bat in cave.bats.values() {
                if bat.state == crate::caves::BatState::Dead { continue; }
                let anim = match bat.state {
                    crate::caves::BatState::AttackCooldown { .. } => EntityAnimState::Chop,
                    crate::caves::BatState::Chase { .. } | crate::caves::BatState::Escape { .. } => EntityAnimState::Run,
                    crate::caves::BatState::Idle | crate::caves::BatState::Dead => EntityAnimState::Idle,
                };
                result.push(SurvivalNetEntity {
                    entity_id: 30_000 + bat.id,
                    x: bat.x,
                    z: bat.z,
                    prefab_id: 91,
                    sg_and_facing: pack_sg_facing(anim, 0),
                    hp_pct: percentage(bat.hp, crate::caves::tuning::BAT_HEALTH as f32),
                    light_intensity_u8: 0,
                });
            }
            for worm in cave.worms.values() {
                if worm.state == crate::caves::DepthWormState::Dead { continue; }
                let anim = match worm.state {
                    crate::caves::DepthWormState::Lure { .. } => EntityAnimState::LitMed,
                    crate::caves::DepthWormState::AttackWindup { .. } | crate::caves::DepthWormState::AttackCooldown { .. } => EntityAnimState::Chop,
                    crate::caves::DepthWormState::Chase { .. } | crate::caves::DepthWormState::EmergeAmbush { .. } => EntityAnimState::Run,
                    _ => EntityAnimState::Idle,
                };
                result.push(SurvivalNetEntity {
                    entity_id: 31_000 + worm.id,
                    x: worm.x,
                    z: worm.z,
                    prefab_id: 92,
                    sg_and_facing: pack_sg_facing(anim, 0),
                    hp_pct: percentage(worm.hp, crate::caves::tuning::WORM_HEALTH as f32),
                    light_intensity_u8: if worm.lure_light_radius() > 0.0 { 160 } else { 0 },
                });
            }
            for monkey in cave.monkeys.values() {
                if monkey.state == crate::caves::MonkeyState::Dead { continue; }
                let anim = match monkey.state {
                    crate::caves::MonkeyState::AttackCooldown { .. } => EntityAnimState::Chop,
                    crate::caves::MonkeyState::Wander
                    | crate::caves::MonkeyState::StealItem { .. }
                    | crate::caves::MonkeyState::Chase { .. }
                    | crate::caves::MonkeyState::Flee { .. } => EntityAnimState::Run,
                    crate::caves::MonkeyState::Dead => EntityAnimState::Idle,
                };
                result.push(SurvivalNetEntity {
                    entity_id: 32_000 + monkey.id,
                    x: monkey.x,
                    z: monkey.z,
                    prefab_id: 93,
                    sg_and_facing: pack_sg_facing(anim, 0),
                    hp_pct: percentage(monkey.hp, crate::caves::tuning::MONKEY_HEALTH as f32),
                    light_intensity_u8: 0,
                });
            }
            for gl in cave.ground_lights.values() {
                if !gl.infinite && gl.fuel_s <= 0.0 { continue; }
                result.push(SurvivalNetEntity {
                    entity_id: 33_000 + gl.id,
                    x: gl.x,
                    z: gl.z,
                    prefab_id: 94,
                    sg_and_facing: pack_sg_facing(EntityAnimState::LitLarge, 0),
                    hp_pct: percentage(gl.fuel_s, crate::caves::tuning::LANTERN_LIGHTTIME as f32),
                    light_intensity_u8: 220,
                });
            }
            for deb in &cave.earthquake.pending_debris {
                result.push(SurvivalNetEntity {
                    entity_id: 34_000 + (deb.id as u32),
                    x: deb.x,
                    z: deb.z,
                    prefab_id: 95,
                    sg_and_facing: pack_sg_facing(EntityAnimState::Idle, 0),
                    hp_pct: 100,
                    light_intensity_u8: 0,
                });
            }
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
        let expects_v07 = matches!(
            self.scenario,
            SurvivalScenario::V07World | SurvivalScenario::V10Parity
        );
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
        let expects_v09 = matches!(
            self.scenario,
            SurvivalScenario::V09CavesMaster | SurvivalScenario::V09CavesUnder
        );
        if expects_v09 != self.v09.is_some() {
            return Err(format!(
                "scenario {:?} incompatible with v09.is_some() == {}",
                self.scenario,
                self.v09.is_some()
            ));
        }
        let expects_v10 = self.scenario == SurvivalScenario::V10Parity;
        if expects_v10 != self.v10.is_some() {
            return Err(format!(
                "scenario {:?} incompatible with v10.is_some() == {}",
                self.scenario,
                self.v10.is_some()
            ));
        }
        let expects_phase2 = matches!(
            self.scenario,
            SurvivalScenario::V21RosterBosses
                | SurvivalScenario::V22EcoRuins
                | SurvivalScenario::V23OceanLunar
                | SurvivalScenario::FullDst
        );
        if expects_phase2 != self.phase2.is_some() {
            return Err(format!(
                "scenario {:?} incompatible with phase2.is_some() == {}",
                self.scenario,
                self.phase2.is_some()
            ));
        }
        if let Some(v07) = &self.v07 {
            v07.validate_invariants()?;
        }
        if let Some(v08) = &self.v08 {
            v08.validate_invariants()?;
        }
        if let Some(v09) = &self.v09 {
            v09.validate_invariants()?;
            if self.scenario == SurvivalScenario::V09CavesUnder && v09.cave_world.is_none() {
                return Err("v09_caves_under missing cave_world".into());
            }
            if self.v09_duplicate_item_uid_count() != 0 {
                return Err("v09 duplicate item_uid detected".into());
            }
        }
        if let Some(v10) = &self.v10 {
            v10.validate_invariants()?;
        }
        if let Some(phase2) = &self.phase2 {
            phase2.validate_invariants()?;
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

    /// Computes the Schema v8 authoritative world digest including ALL v0.5–v1.0 state
    /// (multi-character state, `prototyped_mask_u64`, `researchlab2`/`researchlab4`/`tent`/`abigail`,
    /// minimap `revealed_chunks`, `AudioEvent` ring buffer, and all v0.5–v0.9 fields).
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
            // Stage 6 character & expanded 64-bit prototype state
            hasher.write_u64(player.prototyped_mask_u64);
            let char_digest = player.character.digest();
            hasher.write_u64(char_digest.lo);
            hasher.write_u64(char_digest.hi);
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
                SurvivalEntityKind::CaveEntrance { portal_id, target_shard_id, target_portal_id } => {
                    hasher.write_u8(19);
                    hasher.write_u32(*portal_id);
                    hasher.write_u16(*target_shard_id);
                    hasher.write_u32(*target_portal_id);
                }
                SurvivalEntityKind::CaveExit { portal_id, target_shard_id, target_portal_id } => {
                    hasher.write_u8(20);
                    hasher.write_u32(*portal_id);
                    hasher.write_u16(*target_shard_id);
                    hasher.write_u32(*target_portal_id);
                }
                SurvivalEntityKind::FlowerCave { flower_id } => {
                    hasher.write_u8(21);
                    hasher.write_u32(*flower_id);
                }
                SurvivalEntityKind::BatCave { spawner_id } => {
                    hasher.write_u8(22);
                    hasher.write_u32(*spawner_id);
                }
                SurvivalEntityKind::CaveInBoulder { boulder_id, mines_left } => {
                    hasher.write_u8(23);
                    hasher.write_u32(*boulder_id);
                    hasher.write_u8(*mines_left);
                }
                SurvivalEntityKind::ResearchLab2 => { hasher.write_u8(24); }
                SurvivalEntityKind::ResearchLab4 => { hasher.write_u8(25); }
                SurvivalEntityKind::Tent { uses_left } => {
                    hasher.write_u8(26);
                    hasher.write_u16(*uses_left);
                }
                SurvivalEntityKind::Abigail { owner_slot, hp, max_hp, pulse_timer_s } => {
                    hasher.write_u8(27);
                    hasher.write_u32(*owner_slot);
                    hasher.write_f32(*hp);
                    hasher.write_f32(*max_hp);
                    hasher.write_f32(*pulse_timer_s);
                }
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
        if let Some(v09) = &self.v09 {
            hasher.write_u8(1);
            v09.digest_into(&mut hasher);
        }
        if let Some(v10) = &self.v10 {
            hasher.write_u8(1);
            v10.digest_into(&mut hasher);
        }
        if let Some(phase2) = &self.phase2 {
            hasher.write_u8(1);
            phase2.digest_into(&mut hasher);
        }
        hasher.write_u32(self.next_entity_id);
        hasher.write_u64(self.rng_state);
        let digest = hasher.finish();
        let mut bytes = [0u8; 16];
        bytes[..8].copy_from_slice(&digest.lo.to_le_bytes());
        bytes[8..].copy_from_slice(&digest.hi.to_le_bytes());
        bytes
    }

    /// Computes the exact Stage 5 (v0.9) Schema v7 digest for legacy ODSV v7 save verification.
    pub fn survival_digest_v7(&self) -> [u8; 16] {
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
                SurvivalEntityKind::CaveEntrance { portal_id, target_shard_id, target_portal_id } => {
                    hasher.write_u8(19);
                    hasher.write_u32(*portal_id);
                    hasher.write_u16(*target_shard_id);
                    hasher.write_u32(*target_portal_id);
                }
                SurvivalEntityKind::CaveExit { portal_id, target_shard_id, target_portal_id } => {
                    hasher.write_u8(20);
                    hasher.write_u32(*portal_id);
                    hasher.write_u16(*target_shard_id);
                    hasher.write_u32(*target_portal_id);
                }
                SurvivalEntityKind::FlowerCave { flower_id } => {
                    hasher.write_u8(21);
                    hasher.write_u32(*flower_id);
                }
                SurvivalEntityKind::BatCave { spawner_id } => {
                    hasher.write_u8(22);
                    hasher.write_u32(*spawner_id);
                }
                SurvivalEntityKind::CaveInBoulder { boulder_id, mines_left } => {
                    hasher.write_u8(23);
                    hasher.write_u32(*boulder_id);
                    hasher.write_u8(*mines_left);
                }
                _ => {}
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
        if let Some(v09) = &self.v09 {
            hasher.write_u8(1);
            v09.digest_into(&mut hasher);
        }
        hasher.write_u32(self.next_entity_id);
        hasher.write_u64(self.rng_state);
        let digest = hasher.finish();
        let mut bytes = [0u8; 16];
        bytes[..8].copy_from_slice(&digest.lo.to_le_bytes());
        bytes[8..].copy_from_slice(&digest.hi.to_le_bytes());
        bytes
    }

    /// Computes the exact Stage 4 (v0.8) Schema v6 digest for legacy ODSV v6 save verification.
    pub fn survival_digest_v6(&self) -> [u8; 16] {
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
                _ => {}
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
                SurvivalEntityKind::ResurrectionStone { .. }
                | SurvivalEntityKind::CaveEntrance { .. }
                | SurvivalEntityKind::CaveExit { .. }
                | SurvivalEntityKind::FlowerCave { .. }
                | SurvivalEntityKind::BatCave { .. }
                | SurvivalEntityKind::CaveInBoulder { .. }
                | SurvivalEntityKind::ResearchLab2
                | SurvivalEntityKind::ResearchLab4
                | SurvivalEntityKind::Tent { .. }
                | SurvivalEntityKind::Abigail { .. } => {}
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
        | SurvivalCommand::ScenarioRaidTrigger { player_slot, .. }
        | SurvivalCommand::UsePortal { player_slot, .. }
        | SurvivalCommand::CaveLightAction { player_slot, .. }
        | SurvivalCommand::SelectCharacter { player_slot, .. }
        | SurvivalCommand::UseCharacterPerk { player_slot, .. }
        | SurvivalCommand::DeployStructureAt { player_slot, .. }
        | SurvivalCommand::SelectFullCharacter { player_slot, .. }
        | SurvivalCommand::UseExtendedPerk { player_slot, .. }
        | SurvivalCommand::CookFullPot { player_slot, .. }
        | SurvivalCommand::EcosystemAction { player_slot, .. }
        | SurvivalCommand::FarmingRuinsAction { player_slot, .. }
        | SurvivalCommand::OceanBoatAction { player_slot, .. }
        | SurvivalCommand::LunarEndgameAction { player_slot, .. } => *player_slot,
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
        CraftRecipe::Lantern => &[(ItemKind::Lightbulb, 2), (ItemKind::Twigs, 3), (ItemKind::Rope, 2)],
        CraftRecipe::MinerHat => &[(ItemKind::StrawHat, 1), (ItemKind::GoldNugget, 1), (ItemKind::Lightbulb, 1)],
        CraftRecipe::ElectricalDoodad => &[(ItemKind::GoldNugget, 2), (ItemKind::CutStone, 1)],
        CraftRecipe::ResearchLab2 => &[(ItemKind::Boards, 4), (ItemKind::CutStone, 2), (ItemKind::ElectricalDoodad, 2)],
        CraftRecipe::ResearchLab4 => &[(ItemKind::Rabbit, 4), (ItemKind::Boards, 4), (ItemKind::TopHat, 1)],
        CraftRecipe::TopHat => &[(ItemKind::Silk, 6)],
        CraftRecipe::FootballHat => &[(ItemKind::PigSkin, 1), (ItemKind::Rope, 1)],
        CraftRecipe::HamBat => &[(ItemKind::PigSkin, 1), (ItemKind::Twigs, 2), (ItemKind::Meat, 2)],
        CraftRecipe::ArmorMarble => &[(ItemKind::Marble, 12), (ItemKind::Rope, 4)],
        CraftRecipe::Tent => &[(ItemKind::Silk, 6), (ItemKind::Twigs, 4), (ItemKind::Rope, 3)],
        CraftRecipe::NightSword => &[(ItemKind::LivingLog, 1), (ItemKind::NightmareFuel, 5)],
        CraftRecipe::ArmorSanity => &[(ItemKind::NightmareFuel, 5), (ItemKind::Papyrus, 3)],
        CraftRecipe::PanFlute => &[(ItemKind::CutReeds, 5), (ItemKind::Mandrake, 1), (ItemKind::Rope, 1)],
        CraftRecipe::BookHorticulture => &[(ItemKind::Papyrus, 2), (ItemKind::Seeds, 1), (ItemKind::Poop, 1)],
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
        CraftRecipe::Lantern => ItemKind::Lantern,
        CraftRecipe::MinerHat => ItemKind::MinerHat,
        CraftRecipe::ElectricalDoodad => ItemKind::ElectricalDoodad,
        CraftRecipe::TopHat => ItemKind::TopHat,
        CraftRecipe::FootballHat => ItemKind::FootballHat,
        CraftRecipe::HamBat => ItemKind::HamBat,
        CraftRecipe::ArmorMarble => ItemKind::ArmorMarble,
        CraftRecipe::NightSword => ItemKind::NightSword,
        CraftRecipe::ArmorSanity => ItemKind::ArmorSanity,
        CraftRecipe::PanFlute => ItemKind::PanFlute,
        CraftRecipe::BookHorticulture => ItemKind::BookHorticulture,
        CraftRecipe::Campfire
        | CraftRecipe::ResearchLab
        | CraftRecipe::ResearchLab2
        | CraftRecipe::ResearchLab4
        | CraftRecipe::Tent
        | CraftRecipe::Firepit
        | CraftRecipe::Cookpot
        | CraftRecipe::TreasureChest
        | CraftRecipe::IceBox
        | CraftRecipe::FarmPlot => ItemKind::None,
    }
}

pub fn craft_recipe_from_code(code: u8) -> Option<CraftRecipe> {
    CraftRecipe::from_code(code)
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
            ItemKind::Lantern => crate::caves::tuning::LANTERN_LIGHTTIME as u16,
            ItemKind::MinerHat => crate::caves::tuning::MINERHAT_LIGHTTIME as u16,
            ItemKind::TopHat => crate::data::tuning::TOPHAT_PERISHTIME as u16,
            ItemKind::PanFlute => crate::data::tuning::PANFLUTE_USES as u16,
            ItemKind::BookHorticulture => crate::characters::tuning::BOOK_USES_LARGE as u16,
            _ => 0,
        }
    }
}

fn item_damage(item: ItemKind) -> f32 {
    crate::data::weapon_def(item).map_or(crate::data::tuning::UNARMED_DAMAGE, |weapon| weapon.damage)
}

fn phase2_player_attack_damage(
    player: &PlayerSurvivalState,
    ext: Option<&crate::characters_ext::ExtendedCharacterState>,
) -> f32 {
    let base_damage = if player.hands.item == ItemKind::HamBat {
        let fresh = if player.hands.freshness_permille == 0 {
            1.0
        } else {
            (f32::from(player.hands.freshness_permille) / 1000.0).clamp(0.0, 1.0)
        };
        let min_mod = crate::data::tuning::HAMBAT_MIN_DAMAGE_MODIFIER;
        crate::data::tuning::HAMBAT_DAMAGE * (min_mod + (1.0 - min_mod) * fresh)
    } else {
        item_damage(player.hands.item)
    };
    let char_mult = match ext {
        Some(ch) if (ch.id as u8) >= 6 => match ch.id {
            crate::characters_ext::FullRosterId::Wanda => ch.wanda.regular_damage_mult(),
            crate::characters_ext::FullRosterId::Warly => {
                (crate::characters_ext::oracle_spec(ch.id).damage_mult as f32)
                    * ch.warly.spice_damage_mult()
            }
            _ => crate::characters_ext::oracle_spec(ch.id).damage_mult as f32,
        },
        _ => player.character.effective_damage_mult(),
    };
    let dmg = base_damage * char_mult;
    if dmg.is_finite() && dmg > 0.0 { dmg } else { 0.0 }
}

fn consume_weapon_use_and_set_cooldown(player: &mut PlayerSurvivalState) {
    if player.hands.item != ItemKind::None && player.hands.item != ItemKind::Lantern {
        player.hands.uses = player.hands.uses.saturating_sub(1);
        if player.hands.uses == 0 {
            player.hands = InventorySlot::default();
        }
    }
    player.attack_cooldown_s = crate::data::tuning::WILSON_ATTACK_PERIOD;
}

fn cooking_ingredient_to_item(name: &str) -> Option<ItemKind> {
    match name {
        "meat" => Some(ItemKind::Meat),
        "cookedmeat" => Some(ItemKind::CookedMeat),
        "monstermeat" => Some(ItemKind::MonsterMeat),
        "cookedmonstermeat" => Some(ItemKind::CookedMonsterMeat),
        "batwing" => Some(ItemKind::BatWing),
        "berries" => Some(ItemKind::Berries),
        "berries_cooked" => Some(ItemKind::BerriesCooked),
        "wormlight" => Some(ItemKind::Wormlight),
        "carrot" => Some(ItemKind::Carrot),
        "carrot_cooked" => Some(ItemKind::CarrotCooked),
        "mandrake" => Some(ItemKind::Mandrake),
        "seeds" => Some(ItemKind::Seeds),
        "twigs" => Some(ItemKind::Twigs),
        "nightmarefuel" => Some(ItemKind::NightmareFuel),
        _ => None,
    }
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
    if !bypass_armor && player.head_uses > 0 {
        if let Some(armor) = crate::data::armor_def(player.head_item) {
            let absorbed = (health_damage * armor.absorption).min(f32::from(player.head_uses));
            health_damage -= absorbed;
            player.head_uses = player.head_uses.saturating_sub(absorbed.ceil() as u16);
            if player.head_uses == 0 {
                player.head_item = ItemKind::None;
            }
        }
    }
    if !bypass_armor && player.body_uses > 0 {
        let absorb = crate::data::armor_def(player.body_item).map_or(0.0, |armor| armor.absorption);
        let absorbed = (health_damage * absorb).min(f32::from(player.body_uses));
        health_damage -= absorbed;
        if player.body_item == ItemKind::ArmorSanity && absorbed > 0.0 {
            let sanity_cost = absorbed * crate::data::tuning::ARMOR_SANITY_DMG_AS_SANITY;
            player.sanity = (player.sanity - sanity_cost).max(0.0);
        }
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
            | ItemKind::Lantern
            | ItemKind::MinerHat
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

    #[test]
    fn v09_dual_shard_caves_roundtrip_conservation_lighting_quake_and_bat_combat() {
        let mut master = Day1World::new_v09_caves_master(1337);
        let mut caves = Day1World::new_v09_caves_under(1337);
        assert_eq!(master.players.len(), 1);
        assert!(caves.players.is_empty(), "Caves must start empty to enforce single-home invariant");
        assert_eq!(master.v09_duplicate_item_uid_count(), 0);

        let p_enter = master
            .v09_export_player_migration_payload(0, 1, opendst_world::ShardKind::Caves, 101, 0x1111)
            .unwrap();
        assert_eq!(p_enter.migration_epoch, 1);
        assert!(master.v09_remove_migrated_player(p_enter.player_id, 1));
        assert!(master.players.is_empty());
        caves.v09_import_player_migration_payload(&p_enter, 101).unwrap();
        assert_eq!(caves.players.len(), 1);
        assert_eq!(caves.v09_duplicate_item_uid_count(), 0);

        caves.players[0].x = 4.0;
        caves.players[0].z = 1.5;
        caves.step_tick(1.0 / 30.0, 8.0, &[SurvivalCommand::SmartAction { player_slot: 0 }]);
        caves.step_tick(1.0 / 30.0, 8.0, &[SurvivalCommand::SmartAction { player_slot: 0 }]);
        assert_eq!(caves.v09.as_ref().unwrap().lightbulbs_picked, 2);

        caves.players[0].x = -3.0;
        caves.players[0].z = -2.0;
        caves.step_tick(
            1.0 / 30.0,
            8.0,
            &[SurvivalCommand::CraftRecipe {
                player_slot: 0,
                recipe: CraftRecipe::Lantern,
            }],
        );
        let lantern_slot = caves.players[0]
            .slots
            .iter()
            .position(|s| s.item == ItemKind::Lantern)
            .expect("Lantern must be crafted");
        caves.step_tick(
            1.0 / 30.0,
            8.0,
            &[SurvivalCommand::UseSlot {
                player_slot: 0,
                slot: lantern_slot as u8,
            }],
        );
        let hud = caves.v09_hud_fields(0).unwrap();
        assert!(hud.lantern_equipped && hud.lantern_lit && hud.in_cave_light);
        assert_eq!(caves.players[0].charlie_hits, 0);
        assert_eq!(hud.sanity_rate_x1000, -83, "lit cave sanity rate should be -83 m/s");

        for _ in 0..80 {
            caves.step_tick(1.0 / 30.0, 8.0, &[]);
        }
        assert!(caves.v09.as_ref().unwrap().quake_count >= 1);
        assert!(caves.v09.as_ref().unwrap().quake_drops_spawned >= 1);

        let spear_slot = caves.players[0]
            .slots
            .iter()
            .position(|s| s.item == ItemKind::Spear)
            .expect("Spear in inventory");
        caves.step_tick(1.0 / 30.0, 8.0, &[SurvivalCommand::UseSlot { player_slot: 0, slot: spear_slot as u8 }]);
        let (bx, bz) = {
            let b = caves.v09.as_ref().unwrap().cave_world.as_ref().unwrap().bats.values().next().unwrap();
            (b.x, b.z)
        };
        caves.players[0].x = bx;
        caves.players[0].z = bz;
        for _ in 0..30 {
            caves.step_tick(1.0 / 30.0, 1.0, &[SurvivalCommand::AttackNearest { player_slot: 0 }]);
        }
        assert!(caves.v09.as_ref().unwrap().bats_killed >= 1);
        assert_eq!(caves.v09_duplicate_item_uid_count(), 0);

        let p_exit = caves
            .v09_export_player_migration_payload(0, 2, opendst_world::ShardKind::Master, 1, 0x2222)
            .unwrap();
        assert_eq!(p_exit.migration_epoch, 2);
        assert!(caves.v09_remove_migrated_player(p_exit.player_id, 0));
        master.v09_import_player_migration_payload(&p_exit, 1).unwrap();
        assert_eq!(master.players.len(), 1);
        assert!(caves.players.is_empty());
        assert_eq!(master.v09_duplicate_item_uid_count(), 0);
        assert_eq!(master.v09_hud_fields(0).unwrap().migration_epoch, 2);
        assert_eq!(master.players[0].charlie_hits, 0);
    }

    #[test]
    fn v09_pending_out_atomic_lock_blocks_commands_pickups_and_damage() {
        let mut world = Day1World::new_v09_caves_master(1337);
        world.players[0].x = 2.5;
        world.players[0].z = -1.25;
        world.players[0].hunger = 10.0;
        // Put world into deep night so Charlie and sanity drain would normally hit, and place a ground item + spider right next to player.
        world.clock.time_in_day =
            f32::from(tuning::DAY_SEGMENTS + tuning::DUSK_SEGMENTS) * tuning::SEG_TIME + 5.0;
        world.spawn_ground(2.5, -1.25, ItemKind::Flint, 3, 0);
        let spider_id = world.allocate_entity_id();
        world.entities.push(SurvivalEntity {
            id: spider_id,
            x: 2.6,
            z: -1.25,
            kind: SurvivalEntityKind::Spider {
                brain: crate::ai::MobBrain::new(crate::ai::MobKind::Spider, 2.6, -1.25),
            },
            alive: true,
        });
        let lantern_slot = world.players[0]
            .slots
            .iter()
            .position(|s| s.item == ItemKind::Twigs)
            .unwrap();
        let digest_before_lock = world.survival_digest();

        let payload = world
            .v09_export_player_migration_payload(
                0,
                42,
                opendst_world::ShardKind::Caves,
                101,
                0xCAFE_BEEF,
            )
            .expect("export payload");
        assert!(world.v09_is_player_pending_out(0));
        assert_ne!(
            world.survival_digest(),
            digest_before_lock,
            "pending_out_players lock must be included in survival_digest"
        );
        // Second concurrent export while locked must be rejected.
        assert!(world
            .v09_export_player_migration_payload(
                0,
                43,
                opendst_world::ShardKind::Caves,
                101,
                0xCAFE_BABE,
            )
            .is_err());

        let snap_player = world.players[0].clone();
        let snap_items = world.v09_player_item_count_total(0);
        let snap_hash = world.v09_item_conservation_hash_for_player(0);
        let snap_ground_flint: u16 = world
            .entities
            .iter()
            .filter_map(|e| match e.kind {
                SurvivalEntityKind::GroundItem { item: ItemKind::Flint, count, .. } if e.alive => {
                    Some(count)
                }
                _ => None,
            })
            .sum();

        // Hammer the locked player with commands, movement, pickups, crafting, portal use, darkness, starvation & spider AI.
        for _ in 0..120 {
            world.step_tick(
                1.0 / 30.0,
                8.0,
                &[
                    SurvivalCommand::MoveIntent { player_slot: 0, x: 1.0, z: 1.0 },
                    SurvivalCommand::SmartAction { player_slot: 0 },
                    SurvivalCommand::UseSlot { player_slot: 0, slot: lantern_slot as u8 },
                    SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::Torch },
                    SurvivalCommand::AttackEntity { player_slot: 0, entity_id: spider_id },
                    SurvivalCommand::UsePortal { player_slot: 0, portal_id: 1 },
                ],
            );
        }

        let after_player = &world.players[0];
        assert_eq!(after_player.x, snap_player.x, "locked player x must not move");
        assert_eq!(after_player.z, snap_player.z, "locked player z must not move");
        assert_eq!(after_player.health, snap_player.health, "locked player must not take damage/starve");
        assert_eq!(after_player.hunger, snap_player.hunger, "locked player hunger must not drain");
        assert_eq!(after_player.sanity, snap_player.sanity, "locked player sanity must not drain");
        assert_eq!(after_player.charlie_hits, 0, "locked player must not suffer Charlie hits");
        assert_eq!(after_player.slots, snap_player.slots, "locked player inventory must not mutate");
        assert_eq!(world.v09_player_item_count_total(0), snap_items);
        assert_eq!(world.v09_item_conservation_hash_for_player(0), snap_hash);
        let after_ground_flint: u16 = world
            .entities
            .iter()
            .filter_map(|e| match e.kind {
                SurvivalEntityKind::GroundItem { item: ItemKind::Flint, count, .. } if e.alive => {
                    Some(count)
                }
                _ => None,
            })
            .sum();
        assert_eq!(after_ground_flint, snap_ground_flint, "locked player must not pick up ground items");

        // Digest must change when pending_out_players lock is active vs cleared.
        let digest_locked = world.survival_digest();
        assert_ne!(digest_locked, digest_before_lock);

        // Removing on CommittedOut clears the lock cleanly.
        assert!(world.v09_remove_migrated_player(payload.player_id, 1));
        assert!(!world.v09_is_player_pending_out(0));
        assert!(world.players.is_empty());
    }

    #[test]
    fn v09_clean_rollback_preserves_position_epoch_and_zero_rollback_errors() {
        let mut world = Day1World::new_v09_caves_master(1337);
        world.players[0].x = 3.75;
        world.players[0].z = -2.25;
        world
            .v09
            .as_mut()
            .unwrap()
            .migration_epoch_by_player
            .insert(1, 4);

        let payload = world
            .v09_export_player_migration_payload(
                0,
                77,
                opendst_world::ShardKind::Caves,
                101,
                0x5555,
            )
            .unwrap();
        assert_eq!(payload.migration_epoch, 5);
        assert!(world.v09_is_player_pending_out(0));

        // Clean in-place rollback (timeout / target rejection): exact coords, original epoch 4, rollback_errors == 0.
        let slot = world
            .v09_rollback_pending_out_player(payload.player_id, Some(&payload))
            .unwrap();
        assert_eq!(slot, 0);
        assert!(!world.v09_is_player_pending_out(0));
        assert_eq!(world.players[0].x, 3.75);
        assert_eq!(world.players[0].z, -2.25);
        assert_eq!(world.v09.as_ref().unwrap().migration_epoch_by_player.get(&1), Some(&4));
        assert_eq!(world.v09.as_ref().unwrap().rollback_errors, 0);

        // Fallback restore when player is absent from players vec: still preserves original epoch & 0 rollback_errors.
        let payload2 = world
            .v09_export_player_migration_payload(
                0,
                78,
                opendst_world::ShardKind::Caves,
                101,
                0x6666,
            )
            .unwrap();
        world.players.clear();
        let slot2 = world.v09_restore_rolled_back_player(&payload2).unwrap();
        assert_eq!(slot2, 0);
        assert_eq!(world.players[0].x, 3.75);
        assert_eq!(world.players[0].z, -2.25);
        assert_eq!(world.v09.as_ref().unwrap().migration_epoch_by_player.get(&1), Some(&4));
        assert_eq!(world.v09.as_ref().unwrap().rollback_errors, 0);

        // Genuine integrity error (tampered conservation hash during missing-player restore) DOES increment rollback_errors.
        let mut tampered = payload2;
        tampered.item_conservation_hash.lo ^= 0xDEAD_BEEF;
        world.players.clear();
        assert!(world.v09_restore_rolled_back_player(&tampered).is_err());
        assert_eq!(world.v09.as_ref().unwrap().rollback_errors, 1);
    }

    #[test]
    fn v09_checked_player_id_and_strict_import_validation() {
        assert_eq!(v09_player_id_to_slot(0), None);
        assert_eq!(v09_player_id_to_slot(1), Some(0));
        assert_eq!(v09_player_id_to_slot(u64::from(u32::MAX) + 1), Some(u32::MAX));
        assert_eq!(v09_player_id_to_slot(u64::from(u32::MAX) + 2), None);

        let mut master = Day1World::new_v09_caves_master(1337);
        let mut caves = Day1World::new_v09_caves_under(1337);
        // Zero ticket rejected at export.
        assert!(master
            .v09_export_player_migration_payload(0, 1, opendst_world::ShardKind::Caves, 101, 0)
            .is_err());

        let base = master
            .v09_export_player_migration_payload(0, 1, opendst_world::ShardKind::Caves, 101, 0x1234)
            .unwrap();

        // player_id == 0 rejected
        let mut bad_zero = base.clone();
        bad_zero.player_id = 0;
        bad_zero.refresh_conservation_hash();
        assert!(caves.v09_import_player_migration_payload(&bad_zero, 101).is_err());

        // player_id overflow (> u32::MAX + 1) rejected
        let mut bad_big = base.clone();
        bad_big.player_id = u64::from(u32::MAX) + 2;
        bad_big.refresh_conservation_hash();
        assert!(caves.v09_import_player_migration_payload(&bad_big, 101).is_err());

        // Mismatched target_shard rejected
        let mut bad_shard = base.clone();
        bad_shard.target_shard = opendst_world::ShardKind::Master;
        bad_shard.refresh_conservation_hash();
        assert!(caves.v09_import_player_migration_payload(&bad_shard, 101).is_err());

        // Zero one_time_ticket rejected at import
        let mut bad_ticket = base.clone();
        bad_ticket.one_time_ticket = 0;
        bad_ticket.refresh_conservation_hash();
        assert!(caves.v09_import_player_migration_payload(&bad_ticket, 101).is_err());
    }

    #[test]
    fn v10_parity_six_characters_tech_stations_recipes_and_audio_hooks() {
        let mut world = Day1World::new_v10_parity(1337);
        assert_eq!(world.scenario, SurvivalScenario::V10Parity);
        assert!(world.validate_invariants().is_ok());
        assert!(world.v10_hud_fields(0).unwrap().revealed_chunks_count > 0);

        // Give player Zone A materials first (10 distinct stacks -> 5 open inventory slots).
        for (item, count) in [
            (ItemKind::GoldNugget, 10),
            (ItemKind::CutStone, 8),
            (ItemKind::Boards, 12),
            (ItemKind::Silk, 18),
            (ItemKind::Rabbit, 6),
            (ItemKind::PigSkin, 4),
            (ItemKind::Twigs, 16),
            (ItemKind::Meat, 4),
            (ItemKind::Rope, 12),
            (ItemKind::Gears, 4),
        ] {
            let _ = add_item(&mut world.players[0], item, count, 0);
        }

        // Move beside starter ResearchLab and craft ElectricalDoodad x2 -> ResearchLab2 (Alchemy Engine).
        let (lx, lz) = world
            .entities
            .iter()
            .find_map(|e| matches!(e.kind, SurvivalEntityKind::ResearchLab).then_some((e.x, e.z)))
            .expect("starter researchlab");
        world.players[0].x = lx - 1.0;
        world.players[0].z = lz;
        world.players[0].sanity = 100.0;
        world.step_tick(1.0 / 30.0, 1.0, &[
            SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::ElectricalDoodad },
            SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::ElectricalDoodad },
            SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::ResearchLab2 },
        ]);
        let h1 = world.v10_hud_fields(0).unwrap();
        assert!(h1.has_researchlab2, "Alchemy Engine (researchlab2) must be built");
        assert!((world.v10.as_ref().unwrap().prototype_sanity_bonus_awarded - 15.0).abs() < 1e-4);
        assert_eq!(h1.last_prototype_sanity_bonus_x10, 150);
        assert!(h1.audio_events_emitted >= 1);

        // Stand beside ResearchLab2, prototype TopHat, HamBat, FootballHat, Tent, IceBox, then build ResearchLab4.
        let (l2x, l2z) = world
            .entities
            .iter()
            .find_map(|e| matches!(e.kind, SurvivalEntityKind::ResearchLab2).then_some((e.x, e.z)))
            .unwrap();
        world.players[0].x = l2x - 1.0;
        world.players[0].z = l2z;
        assert_eq!(world.tech_tier(0), crate::data::TechTier::ScienceTwo);
        world.step_tick(1.0 / 30.0, 1.0, &[
            SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::TopHat },
            SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::HamBat },
            SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::FootballHat },
            SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::Tent },
            SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::IceBox },
            SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::ResearchLab4 },
        ]);
        let h2 = world.v10_hud_fields(0).unwrap();
        assert!(h2.has_researchlab4, "Prestihatitator (researchlab4) must be built");

        // Clear temporary ScienceTwo items to make room and add MagicOne materials.
        world.players[0].slots = [InventorySlot::default(); tuning::INVENTORY_SLOTS];
        for (item, count) in [
            (ItemKind::LivingLog, 2),
            (ItemKind::NightmareFuel, 12),
            (ItemKind::Papyrus, 6),
            (ItemKind::CutReeds, 6),
            (ItemKind::Mandrake, 1),
            (ItemKind::Rope, 4),
            (ItemKind::Gears, 2),
        ] {
            let _ = add_item(&mut world.players[0], item, count, 0);
        }

        // Stand beside ResearchLab4 and prototype NightSword, ArmorSanity, PanFlute (MAGIC_ONE).
        let (l4x, l4z) = world
            .entities
            .iter()
            .find_map(|e| matches!(e.kind, SurvivalEntityKind::ResearchLab4).then_some((e.x, e.z)))
            .unwrap();
        world.players[0].x = l4x - 1.0;
        world.players[0].z = l4z;
        assert_eq!(world.tech_tier(0), crate::data::TechTier::MagicOne);
        world.step_tick(1.0 / 30.0, 1.0, &[
            SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::NightSword },
            SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::ArmorSanity },
            SurvivalCommand::CraftRecipe { player_slot: 0, recipe: CraftRecipe::PanFlute },
        ]);
        let h3 = world.v10_hud_fields(0).unwrap();
        assert_ne!(h3.prototyped_mask_u64 & (1u64 << (CraftRecipe::NightSword as u8 - 1)), 0);
        assert_ne!(h3.prototyped_mask_u64 & (1u64 << (CraftRecipe::PanFlute as u8 - 1)), 0);

        // Play PanFlute and verify sleep timer applied to Spider.
        world.step_tick(1.0 / 30.0, 1.0, &[
            SurvivalCommand::UseCharacterPerk { player_slot: 0, action: 2, param: 0 },
        ]);
        assert!(world.v10_hud_fields(0).unwrap().panflute_used);

        // Exercise ALL 6 classic characters and verify authentic vitals + perks!
        // 0: Wilson beard growth & insulation (via gated v10_probe action=3, param=3)
        world.step_tick(1.0 / 30.0, 1.0, &[
            SurvivalCommand::SelectCharacter { player_slot: 0, character_id: 0 },
            SurvivalCommand::UseCharacterPerk { player_slot: 0, action: 3, param: 3 },
        ]);
        let hw = world.v10_hud_fields(0).unwrap();
        assert_eq!((hw.max_health, hw.max_hunger, hw.max_sanity), (150.0, 150.0, 200.0));
        assert!(hw.beard_days >= 4);

        // 1: Willow (120 max sanity, Lighter 600s fuel, 0.0 fire dmg)
        world.step_tick(1.0 / 30.0, 1.0, &[
            SurvivalCommand::SelectCharacter { player_slot: 0, character_id: 1 },
            SurvivalCommand::UseCharacterPerk { player_slot: 0, action: 0, param: 0 },
        ]);
        let hwi = world.v10_hud_fields(0).unwrap();
        assert_eq!((hwi.max_health, hwi.max_hunger, hwi.max_sanity), (150.0, 150.0, 120.0));
        assert!(hwi.lighter_fuel_s > 590.0);

        // 2: Wolfgang (Normal 200/200/200 -> Mighty 300 HP via gated v10_probe action=3, param=4)
        world.step_tick(1.0 / 30.0, 1.0, &[
            SurvivalCommand::SelectCharacter { player_slot: 0, character_id: 2 },
        ]);
        let hwo0 = world.v10_hud_fields(0).unwrap();
        assert_eq!((hwo0.max_health, hwo0.max_hunger, hwo0.max_sanity), (200.0, 200.0, 200.0));
        world.step_tick(1.0 / 30.0, 1.0, &[
            SurvivalCommand::UseCharacterPerk { player_slot: 0, action: 3, param: 4 },
        ]);
        let hwo1 = world.v10_hud_fields(0).unwrap();
        assert_eq!(hwo1.wolfgang_form, 2);
        assert_eq!(hwo1.max_health, 300.0);

        // 3: Wendy (150/150/200, Abigail summon 600 HP)
        world.step_tick(1.0 / 30.0, 1.0, &[
            SurvivalCommand::SelectCharacter { player_slot: 0, character_id: 3 },
            SurvivalCommand::UseCharacterPerk { player_slot: 0, action: 0, param: 0 },
        ]);
        let hwe = world.v10_hud_fields(0).unwrap();
        assert_eq!((hwe.max_health, hwe.max_hunger, hwe.max_sanity), (150.0, 150.0, 200.0));
        assert!(hwe.abigail_active && (hwe.abigail_hp - 600.0).abs() < 1e-3);

        // 4: WX-78 (150/150/150 floor -> eat Gears -> upgraded caps + rain moisture dmg)
        world.step_tick(1.0 / 30.0, 1.0, &[
            SurvivalCommand::SelectCharacter { player_slot: 0, character_id: 4 },
        ]);
        let hwx0 = world.v10_hud_fields(0).unwrap();
        assert_eq!((hwx0.max_health, hwx0.max_hunger, hwx0.max_sanity), (150.0, 150.0, 150.0));
        world.step_tick(1.0 / 30.0, 1.0, &[
            SurvivalCommand::UseCharacterPerk { player_slot: 0, action: 0, param: 0 },
        ]);
        let hwx1 = world.v10_hud_fields(0).unwrap();
        assert_eq!(hwx1.wx78_gears_eaten, 1);
        assert!(hwx1.max_health > 150.0);

        // 5: Wickerbottom (125/150/250, built-in ScienceOne, BookHorticulture, blocked from Tent)
        let (tx, tz) = world
            .entities
            .iter()
            .find_map(|e| matches!(e.kind, SurvivalEntityKind::Tent { .. }).then_some((e.x, e.z)))
            .unwrap();
        world.players[0].x = tx - 1.0;
        world.players[0].z = tz;
        world.step_tick(1.0 / 30.0, 1.0, &[
            SurvivalCommand::SelectCharacter { player_slot: 0, character_id: 5 },
            SurvivalCommand::UseCharacterPerk { player_slot: 0, action: 0, param: 0 },
            SurvivalCommand::UseCharacterPerk { player_slot: 0, action: 1, param: 0 },
        ]);
        let hwk = world.v10_hud_fields(0).unwrap();
        assert_eq!((hwk.max_health, hwk.max_hunger, hwk.max_sanity), (125.0, 150.0, 250.0));
        assert!(hwk.wickerbottom_book_uses >= 1);
        assert!(hwk.tent_blocked_wickerbottom);
        assert_eq!(hwk.characters_verified_mask, 0x3F, "all 6 characters must be verified");

        // Digest determinism check.
        let d_a = world.survival_digest();
        let d_b = world.survival_digest();
        assert_eq!(d_a, d_b);
    }

    #[test]
    fn wolfgang_action0_never_heals_or_refills_hunger_in_any_scenario() {
        let mut worlds = [
            Day1World::new_day1_clearing(1337),
            Day1World::new_v06_clearing(1337),
            Day1World::new_v07_world(1337),
            Day1World::new_v08_raid_coop(1337),
            Day1World::new_v09_caves_master(1337),
            Day1World::new_v10_parity(1337),
        ];
        for world in &mut worlds {
            world.select_character(0, 2); // Wolfgang
            world.players[0].health = 42.0;
            world.players[0].hunger = 95.0; // Wimpy threshold (<100)
            for param in [0u8, 1, 2, 4] {
                let hp_before = world.players[0].health;
                let hun_before = world.players[0].hunger;
                world.use_character_perk(0, 0, param);
                assert!(
                    world.players[0].health <= hp_before + 1e-6,
                    "scenario={:?} param={param}: action=0 must NEVER heal Wolfgang (before={hp_before}, after={})",
                    world.scenario,
                    world.players[0].health
                );
                assert!(
                    world.players[0].hunger <= hun_before + 1e-6,
                    "scenario={:?} param={param}: action=0 must NEVER refill Wolfgang hunger (before={hun_before}, after={})",
                    world.scenario,
                    world.players[0].hunger
                );
            }
            // Outside V10Parity, even action=3 must be a strict no-op.
            if world.scenario != SurvivalScenario::V10Parity {
                let hp_before = world.players[0].health;
                let hun_before = world.players[0].hunger;
                world.use_character_perk(0, 3, 4);
                assert_eq!(world.players[0].health, hp_before);
                assert_eq!(world.players[0].hunger, hun_before);
            }
        }
    }

    #[test]
    fn action0_perks_are_authentic_for_wilson_wx78_and_wickerbottom() {
        let mut world = Day1World::new_v10_parity(1337);
        // Wilson action=0 must NEVER skip days when beard has not grown.
        world.select_character(0, 0);
        world.use_character_perk(0, 0, 4);
        assert_eq!(world.players[0].character.wilson.beard_days(), 0);
        assert_eq!(world.v10.as_ref().unwrap().characters_verified_mask & (1 << 0), 0);
        // After authentic beard growth (>= 4 days), action=0 shaves beard cleanly.
        world.players[0].character.wilson.advance_days(4);
        world.players[0].sanity = 100.0;
        world.use_character_perk(0, 0, 0);
        assert_eq!(world.players[0].character.wilson.beard_days(), 0);
        assert!(world.players[0].sanity > 100.0);

        // WX-78 action=0 without Gears must NOT run artificial rain-hurt probe.
        world.select_character(0, 4);
        world.players[0].slots = [InventorySlot::default(); tuning::INVENTORY_SLOTS];
        let hp_before = world.players[0].health;
        world.use_character_perk(0, 0, 1);
        assert_eq!(world.players[0].health, hp_before);
        assert_eq!(world.v10.as_ref().unwrap().characters_verified_mask & (1 << 4), 0);

        // Wickerbottom action=0 requires actual BookHorticulture in inventory and consumes 1 use.
        world.select_character(0, 5);
        world.players[0].slots = [InventorySlot::default(); tuning::INVENTORY_SLOTS];
        world.use_character_perk(0, 0, 0);
        assert_eq!(world.v10.as_ref().unwrap().wickerbottom_book_uses, 0);
        let _ = add_item(&mut world.players[0], ItemKind::BookHorticulture, 1, 2);
        world.players[0].slots[0].uses = 2;
        world.use_character_perk(0, 0, 0);
        assert_eq!(world.v10.as_ref().unwrap().wickerbottom_book_uses, 1);
        assert_eq!(world.players[0].slots[0].uses, 1);
        world.use_character_perk(0, 0, 0);
        assert_eq!(world.v10.as_ref().unwrap().wickerbottom_book_uses, 2);
        assert_eq!(world.players[0].slots[0].item, ItemKind::None);
        // Once book is consumed, reading again is a no-op!
        world.use_character_perk(0, 0, 0);
        assert_eq!(world.v10.as_ref().unwrap().wickerbottom_book_uses, 2);
    }

    #[test]
    fn craft_recipe_canonical_names_all_36_match_without_drift() {
        let expected: [(u8, &str); 36] = [
            (1, "axe"),
            (2, "campfire"),
            (3, "pickaxe"),
            (4, "torch"),
            (5, "armorgrass"),
            (6, "researchlab"),
            (7, "firepit"),
            (8, "rope"),
            (9, "boards"),
            (10, "cutstone"),
            (11, "spear"),
            (12, "armorwood"),
            (13, "cookpot"),
            (14, "backpack"),
            (15, "winterhat"),
            (16, "beefalohat"),
            (17, "umbrella"),
            (18, "heatrock"),
            (19, "treasurechest"),
            (20, "icebox"),
            (21, "farmplot"),
            (22, "reviver"),
            (23, "lantern"),
            (24, "minerhat"),
            (25, "electricaldoodad"),
            (26, "researchlab2"),
            (27, "researchlab4"),
            (28, "tophat"),
            (29, "footballhat"),
            (30, "hambat"),
            (31, "armormarble"),
            (32, "tent"),
            (33, "nightsword"),
            (34, "armorsanity"),
            (35, "panflute"),
            (36, "bookhorticulture"),
        ];
        assert_eq!(CraftRecipe::canonical_name_for_code(0), None);
        assert_eq!(CraftRecipe::canonical_name_for_code(37), None);
        for (code, name) in expected {
            let recipe = CraftRecipe::from_code(code).expect("valid recipe code");
            assert_eq!(recipe as u8, code);
            assert_eq!(recipe.canonical_name(), name);
            assert_eq!(CraftRecipe::canonical_name_for_code(code), Some(name));
        }
    }

    #[test]
    fn prototype_sanity_bonus_records_exact_real_delta_without_hardcoding() {
        let mut world = Day1World::new_v10_parity(1337);
        let (lx, lz) = world
            .entities
            .iter()
            .find_map(|e| matches!(e.kind, SurvivalEntityKind::ResearchLab).then_some((e.x, e.z)))
            .unwrap();
        world.players[0].x = lx - 1.0;
        world.players[0].z = lz;
        let _ = add_item(&mut world.players[0], ItemKind::GoldNugget, 4, 0);
        let _ = add_item(&mut world.players[0], ItemKind::CutStone, 4, 0);
        let _ = add_item(&mut world.players[0], ItemKind::CutGrass, 12, 0);
        let _ = add_item(&mut world.players[0], ItemKind::Log, 8, 0);

        // Full sanity -> real bonus is 0.0 (NOT hardcoded 15.0!).
        world.players[0].sanity = world.players[0].effective_max_sanity();
        world.craft(0, CraftRecipe::Rope);
        assert_eq!(world.v10_hud_fields(0).unwrap().last_prototype_sanity_bonus_x10, 0);

        // Partial headroom (8.0 below max) -> real bonus is 8.0 (80 tenths).
        world.players[0].sanity = world.players[0].effective_max_sanity() - 8.0;
        world.craft(0, CraftRecipe::Boards);
        assert_eq!(world.v10_hud_fields(0).unwrap().last_prototype_sanity_bonus_x10, 80);

        // Ample headroom -> exact +15.0 (150 tenths).
        world.players[0].sanity = 100.0;
        world.craft(0, CraftRecipe::ElectricalDoodad);
        assert_eq!(world.v10_hud_fields(0).unwrap().last_prototype_sanity_bonus_x10, 150);
    }

    #[test]
    fn phase2_r1_security_and_invariant_regressions() {
        let mut world = Day1World::new_full_dst(2026);
        let tile = crate::farming_full::SoilTileCoord { x: 0, z: 0 };

        // #8: i16::MIN must not panic/overflow/wrap in farming_ruins_action.
        world.farming_ruins_action(0, 0, i16::MIN, i16::MIN, 0);
        assert!(!world.phase2.as_ref().unwrap().farming_full.tiles.contains_key(&crate::farming_full::SoilTileCoord { x: i32::from(i16::MIN), z: i32::from(i16::MIN) }));

        // #9: Ancient Altar action=7 must deduct real Rocks consumed as thulecite.
        world.phase2.as_mut().unwrap().ruins.altar = crate::ruins::AncientAltarState::Repaired;
        world.players[0].slots = [InventorySlot::default(); tuning::INVENTORY_SLOTS];
        let _ = add_item(&mut world.players[0], ItemKind::Rocks, 20, 0);
        let wall_idx = crate::ruins::AncientRecipe::ALL
            .iter()
            .position(|r| *r == crate::ruins::AncientRecipe::WallRuinsItem)
            .unwrap() as u8;
        world.farming_ruins_action(0, 7, 0, 0, wall_idx);
        assert!(world.phase2.as_ref().unwrap().last_action_ok);
        let remaining_rocks: u16 = world.players[0]
            .slots
            .iter()
            .filter(|s| s.item == ItemKind::Rocks)
            .map(|s| s.count)
            .sum();
        assert_eq!(remaining_rocks, 19);
        assert_eq!(world.phase2.as_ref().unwrap().ancient_crafted_count, 1);

        // #10: Watering can charges persist & deplete; fertilize requires real items and rejects compost.
        world.farming_ruins_action(0, 0, 0, 0, 0);
        for _ in 0..crate::farming_full::WATERINGCAN_USES {
            world.farming_ruins_action(0, 2, 0, 0, 0);
            assert!(world.phase2.as_ref().unwrap().last_action_ok);
        }
        assert_eq!(world.phase2.as_ref().unwrap().watering_can_uses.get(&0), Some(&0));
        world.farming_ruins_action(0, 2, 0, 0, 0);
        assert!(!world.phase2.as_ref().unwrap().last_action_ok);
        // Fertilize without items fails; compost (param=2) fails; SpoiledFood consumes 1.
        world.farming_ruins_action(0, 3, 0, 0, 1);
        assert!(!world.phase2.as_ref().unwrap().last_action_ok);
        world.farming_ruins_action(0, 3, 0, 0, 2);
        assert!(!world.phase2.as_ref().unwrap().last_action_ok);
        let compost_before = world
            .phase2
            .as_ref()
            .unwrap()
            .farming_full
            .tiles
            .get(&tile)
            .unwrap()
            .compost;
        let _ = add_item(&mut world.players[0], ItemKind::SpoiledFood, 1, 0);
        world.farming_ruins_action(0, 3, 0, 0, 1);
        assert!(world.phase2.as_ref().unwrap().last_action_ok);
        assert!(!has_item(&world.players[0], ItemKind::SpoiledFood, 1));
        assert_eq!(
            world
                .phase2
                .as_ref()
                .unwrap()
                .farming_full
                .tiles
                .get(&tile)
                .unwrap()
                .compost,
            compost_before + 4
        );

        // #11: Character ownership on use_extended_perk (0..=6), range/cooldown on bosses, CookPot/Warly + ingredients.
        world.select_full_character(0, 17); // Wanda
        world.use_extended_perk(0, 0, 1); // Woodie perk must fail for Wanda
        assert!(!world.phase2.as_ref().unwrap().last_action_ok);
        world.use_extended_perk(0, 3, 1); // Warly perk must fail for Wanda
        assert!(!world.phase2.as_ref().unwrap().last_action_ok);
        world.use_extended_perk(0, 6, 0); // Wanda backtrek anchor succeeds
        assert!(world.phase2.as_ref().unwrap().last_action_ok);

        // Boss attack out of range fails; in range uses weapon + cooldown.
        world.use_extended_perk(0, 7, 0); // Dragonfly at (52, 0) in FullDst outer biome
        assert!(!world.phase2.as_ref().unwrap().last_action_ok);
        world.players[0].x = 52.0;
        world.players[0].z = 0.0;
        world.players[0].hands = InventorySlot { item: ItemKind::Spear, count: 1, uses: 10, freshness_permille: 0, freshness_remainder: 0.0 };
        world.players[0].attack_cooldown_s = 0.0;
        world.use_extended_perk(0, 7, 0);
        assert!(world.phase2.as_ref().unwrap().last_action_ok);
        assert_eq!(world.players[0].hands.uses, 9);
        assert!(world.players[0].attack_cooldown_s > 0.0);
        world.use_extended_perk(0, 7, 0); // On cooldown -> rejected
        assert!(!world.phase2.as_ref().unwrap().last_action_ok);

        // Antlion tribute requires range + real item.
        world.players[0].x = 18.0;
        world.players[0].z = -14.0;
        world.players[0].slots = [InventorySlot::default(); tuning::INVENTORY_SLOTS];
        world.use_extended_perk(0, 8, 0);
        assert!(!world.phase2.as_ref().unwrap().last_action_ok);
        let _ = add_item(&mut world.players[0], ItemKind::Rocks, 1, 0);
        world.use_extended_perk(0, 8, 0);
        assert!(world.phase2.as_ref().unwrap().last_action_ok);
        assert!(!has_item(&world.players[0], ItemKind::Rocks, 1));

        // CookFullPot: Wanda cannot use portable pot without CookPot; Warly can with real ingredients!
        let meat_idx = crate::cooking_full::INGREDIENTS.iter().position(|i| i.name == "meat").unwrap() as u8;
        let berry_idx = crate::cooking_full::INGREDIENTS.iter().position(|i| i.name == "berries").unwrap() as u8;
        world.cook_full_pot(0, meat_idx, berry_idx, berry_idx, berry_idx, true);
        assert!(!world.phase2.as_ref().unwrap().last_action_ok);
        world.select_full_character(0, crate::characters_ext::FullRosterId::Warly as u8);
        world.cook_full_pot(0, meat_idx, berry_idx, berry_idx, berry_idx, true); // Missing items
        assert!(!world.phase2.as_ref().unwrap().last_action_ok);
        let _ = add_item(&mut world.players[0], ItemKind::Meat, 1, 0);
        let _ = add_item(&mut world.players[0], ItemKind::Berries, 3, 0);
        world.cook_full_pot(0, meat_idx, berry_idx, berry_idx, berry_idx, true);
        assert!(world.phase2.as_ref().unwrap().last_action_ok);
        assert_eq!(world.phase2.as_ref().unwrap().cooked_dishes_count, 1);
        assert!(!has_item(&world.players[0], ItemKind::Meat, 1));
        assert!(!has_item(&world.players[0], ItemKind::Berries, 1));

        // Ocean repair leak & Malbatross require real items / range / cooldown.
        world.players[0].x = 0.0;
        world.players[0].z = 0.0;
        world.phase2.as_mut().unwrap().ocean.boats.get_mut(&1).unwrap().hull_hp = 100.0;
        world.ocean_boat_action(0, 6, 0, 0, 0); // No log -> rejected
        assert!(!world.phase2.as_ref().unwrap().last_action_ok);
        let _ = add_item(&mut world.players[0], ItemKind::Log, 1, 0);
        world.ocean_boat_action(0, 6, 0, 0, 0);
        assert!(world.phase2.as_ref().unwrap().last_action_ok);
        assert!(!has_item(&world.players[0], ItemKind::Log, 1));
        world.players[0].attack_cooldown_s = 0.0;
        world.ocean_boat_action(0, 7, 0, 0, 0); // Malbatross at (20, 12) -> out of range
        assert!(!world.phase2.as_ref().unwrap().last_action_ok);

        // Lunar bath bomb requires proximity + Nitre; Fuelweaver/Champion require proximity + cooldown.
        world.lunar_endgame_action(0, 1, 0); // No Nitre -> rejected
        assert!(!world.phase2.as_ref().unwrap().last_action_ok);
        let _ = add_item(&mut world.players[0], ItemKind::Nitre, 1, 0);
        world.players[0].x = -6.0;
        world.players[0].z = 4.0;
        world.lunar_endgame_action(0, 1, 0);
        assert!(world.phase2.as_ref().unwrap().last_action_ok);
        assert!(!has_item(&world.players[0], ItemKind::Nitre, 1));
        world.players[0].x = 20.0;
        world.players[0].z = 20.0;
        world.players[0].attack_cooldown_s = 0.0;
        world.lunar_endgame_action(0, 5, 0); // Out of arena range
        assert!(!world.phase2.as_ref().unwrap().last_action_ok);
        world.players[0].x = 0.0;
        world.players[0].z = 0.0;
        world.lunar_endgame_action(0, 5, 0);
        assert!(world.phase2.as_ref().unwrap().last_action_ok);
        assert!(world.players[0].attack_cooldown_s > 0.0);

        // #12: select_full_character rejects dead player & player_effective_max_health reads ext max_health.
        world.select_full_character(0, crate::characters_ext::FullRosterId::Wanda as u8);
        assert_eq!(
            world.player_effective_max_health(&world.players[0]),
            crate::characters_ext::ExtendedCharacterState::new(crate::characters_ext::FullRosterId::Wanda).max_health
        );
        let prev_id = world.phase2.as_ref().unwrap().extended_characters.get(&0).unwrap().id;
        world.players[0].alive = false;
        world.players[0].health = 0.0;
        world.select_full_character(0, crate::characters_ext::FullRosterId::Woodie as u8);
        assert_eq!(world.players[0].health, 0.0);
        assert_eq!(world.phase2.as_ref().unwrap().extended_characters.get(&0).unwrap().id, prev_id);

        // #13: validate_invariants catches out-of-range health, boss hp, boat hull_hp, lunacy.
        assert!(world.phase2.as_ref().unwrap().validate_invariants().is_ok());
        {
            let mut bad = world.phase2.clone().unwrap();
            bad.extended_characters.get_mut(&0).unwrap().health = 9999.0;
            assert!(bad.validate_invariants().is_err());
        }
        {
            let mut bad = world.phase2.clone().unwrap();
            bad.extended_bosses.bosses.values_mut().next().unwrap().hp = 1_000_000.0;
            assert!(bad.validate_invariants().is_err());
        }
        {
            let mut bad = world.phase2.clone().unwrap();
            bad.ocean.boats.get_mut(&1).unwrap().hull_hp = 9999.0;
            assert!(bad.validate_invariants().is_err());
        }
        {
            let mut bad = world.phase2.clone().unwrap();
            bad.lunar.lunacy.value = -0.1;
            assert!(bad.validate_invariants().is_err());
        }
        {
            let mut bad = world.phase2.clone().unwrap();
            bad.watering_can_uses.insert(0, (crate::farming_full::WATERINGCAN_USES as u8) + 1);
            assert!(bad.validate_invariants().is_err());
        }
        {
            let mut bad = world.phase2.clone().unwrap();
            let template = bad.extended_bosses.bosses.values().next().unwrap().clone();
            let mut next_id = bad.extended_bosses.bosses.keys().copied().max().unwrap_or(0) + 1;
            while bad.extended_bosses.bosses.len() <= 256 {
                let mut cloned = template.clone();
                cloned.id = next_id;
                bad.extended_bosses.bosses.insert(next_id, cloned);
                next_id += 1;
            }
            assert!(bad.validate_invariants().is_err());
        }
        {
            let mut bad = world.phase2.clone().unwrap();
            bad.lunar.moon.day = 100_001;
            assert!(bad.validate_invariants().is_err());
        }
        {
            let mut bad = world.phase2.clone().unwrap();
            bad.lunar.moon.elapsed_in_day_s = crate::lunar::tuning::TOTAL_DAY_TIME + 1.0;
            assert!(bad.validate_invariants().is_err());
        }
    }
}
