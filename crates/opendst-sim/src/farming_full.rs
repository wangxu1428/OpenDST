//! Full DST Reap-What-You-Sow farming simulation: 14 crops, 4 weeds, 3-nutrient soil tile grid,
//! 7 authentic stress checks, giant crops, fertilizers, watering cans, and deterministic 128-bit digests.

use crate::climate::SeasonKind;
use crate::digest::{DigestHasher, WorldDigest};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

// Oracle constants from `tuning_evaluated.json`.
pub const FARM_PLANT_CONSUME_NUTRIENT_LOW: i16 = 2;
pub const FARM_PLANT_CONSUME_NUTRIENT_MED: i16 = 4;
pub const FARM_PLANT_CONSUME_NUTRIENT_HIGH: i16 = 8;

pub const FARM_PLANT_DRINK_LOW: f32 = 0.0075;
pub const FARM_PLANT_DRINK_MED: f32 = 0.02;
pub const FARM_PLANT_DRINK_HIGH: f32 = 0.035;

pub const FARM_PLANT_DROUGHT_TOLERANCE: f32 = 0.1;
pub const FARM_PLANT_KILLJOY_RADIUS: f32 = 6.0;
pub const FARM_PLANT_KILLJOY_TOLERANCE: u8 = 0;
pub const FARM_PLANT_SAME_FAMILY_MIN: usize = 4;
pub const FARM_PLANT_SAME_FAMILY_RADIUS: f32 = 4.0;
pub const FARM_PLANT_MAX_PER_TILE: usize = 10;
pub const FARM_PLANT_RANDOMSEED_WEED_CHANCE: f32 = 0.2;

pub const STARTING_NUTRIENTS_MIN: u8 = 20;
pub const STARTING_NUTRIENTS_MAX: u8 = 40;
pub const MAX_SOIL_NUTRIENT: u8 = 100;
pub const MAX_SOIL_MOISTURE: f32 = 100.0;

pub const WATERINGCAN_USES: u16 = 40;
pub const WATERINGCAN_WATER_AMOUNT: f32 = 25.0;
pub const PREMIUMWATERINGCAN_USES: u16 = 160;
pub const PREMIUMWATERINGCAN_WATER_AMOUNT: f32 = 25.0;

pub const SOIL_TILE_SIZE: f32 = 4.0;

/// Deterministic xorshift64* PRNG for farming simulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FarmRng {
    state: u64,
}

impl FarmRng {
    pub const fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed },
        }
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32)
    }

    pub fn range_u8(&mut self, min: u8, max_inclusive: u8) -> u8 {
        if min >= max_inclusive {
            return min;
        }
        let span = (max_inclusive - min) as u64 + 1;
        min + (self.next_u64() % span) as u8
    }

    pub fn range_f32(&mut self, min: f32, max: f32) -> f32 {
        min + (max - min) * self.next_f32()
    }
}

/// 3-nutrient soil vector aligned with DST indices:
/// `FORMULA_NUTRIENTS_INDEX = 1`, `COMPOST_NUTRIENTS_INDEX = 2`, `MANURE_NUTRIENTS_INDEX = 3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Nutrients {
    pub growth_formula: i16,
    pub compost: i16,
    pub manure: i16,
}

impl Nutrients {
    pub const ZERO: Self = Self {
        growth_formula: 0,
        compost: 0,
        manure: 0,
    };

    pub const fn new(growth_formula: i16, compost: i16, manure: i16) -> Self {
        Self {
            growth_formula,
            compost,
            manure,
        }
    }

    pub const fn as_array(self) -> [i16; 3] {
        [self.growth_formula, self.compost, self.manure]
    }

    pub const fn add(self, rhs: Self) -> Self {
        Self {
            growth_formula: self.growth_formula + rhs.growth_formula,
            compost: self.compost + rhs.compost,
            manure: self.manure + rhs.manure,
        }
    }

    pub const fn scale(self, factor: i16) -> Self {
        Self {
            growth_formula: self.growth_formula * factor,
            compost: self.compost * factor,
            manure: self.manure * factor,
        }
    }

    pub const fn is_balanced(self) -> bool {
        self.growth_formula == 0 && self.compost == 0 && self.manure == 0
    }
}

/// All 14 official DST Reap-What-You-Sow crops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum FarmCropKind {
    Carrot = 0,
    Corn = 1,
    Potato = 2,
    Tomato = 3,
    Asparagus = 4,
    Eggplant = 5,
    Pumpkin = 6,
    Watermelon = 7,
    Dragonfruit = 8,
    Durian = 9,
    Garlic = 10,
    Onion = 11,
    Pepper = 12,
    Pomegranate = 13,
}

impl FarmCropKind {
    pub const ALL: [Self; 14] = [
        Self::Carrot,
        Self::Corn,
        Self::Potato,
        Self::Tomato,
        Self::Asparagus,
        Self::Eggplant,
        Self::Pumpkin,
        Self::Watermelon,
        Self::Dragonfruit,
        Self::Durian,
        Self::Garlic,
        Self::Onion,
        Self::Pepper,
        Self::Pomegranate,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Carrot => "carrot",
            Self::Corn => "corn",
            Self::Potato => "potato",
            Self::Tomato => "tomato",
            Self::Asparagus => "asparagus",
            Self::Eggplant => "eggplant",
            Self::Pumpkin => "pumpkin",
            Self::Watermelon => "watermelon",
            Self::Dragonfruit => "dragonfruit",
            Self::Durian => "durian",
            Self::Garlic => "garlic",
            Self::Onion => "onion",
            Self::Pepper => "pepper",
            Self::Pomegranate => "pomegranate",
        }
    }

    /// Per-stage nutrient delta `(growth_formula, compost, manure)`.
    /// Negative values consume from the soil; positive values replenish it.
    pub const fn nutrient_delta(self) -> Nutrients {
        match self {
            Self::Carrot => Nutrients::new(2, -4, 2),
            Self::Corn => Nutrients::new(2, 2, -4),
            Self::Potato => Nutrients::new(-4, 2, 2),
            Self::Tomato => Nutrients::new(4, -2, -2),
            Self::Asparagus => Nutrients::new(2, 2, -4),
            Self::Eggplant => Nutrients::new(-4, 2, 2),
            Self::Pumpkin => Nutrients::new(2, -4, 2),
            Self::Watermelon => Nutrients::new(-2, 4, -2),
            Self::Dragonfruit => Nutrients::new(4, 4, -8),
            Self::Durian => Nutrients::new(4, 4, -8),
            Self::Garlic => Nutrients::new(4, -8, 4),
            Self::Onion => Nutrients::new(-8, 4, 4),
            Self::Pepper => Nutrients::new(4, 4, -8),
            Self::Pomegranate => Nutrients::new(4, -8, 4),
        }
    }

    pub const fn drink_rate(self) -> f32 {
        match self {
            Self::Carrot | Self::Corn | Self::Asparagus | Self::Durian | Self::Garlic | Self::Pepper => {
                FARM_PLANT_DRINK_LOW
            }
            Self::Potato | Self::Eggplant | Self::Pumpkin | Self::Dragonfruit | Self::Onion | Self::Pomegranate => {
                FARM_PLANT_DRINK_MED
            }
            Self::Tomato | Self::Watermelon => FARM_PLANT_DRINK_HIGH,
        }
    }

    pub const fn preferred_seasons(self) -> &'static [SeasonKind] {
        match self {
            Self::Carrot | Self::Potato => &[SeasonKind::Autumn, SeasonKind::Winter, SeasonKind::Spring],
            Self::Corn | Self::Onion => &[SeasonKind::Autumn, SeasonKind::Spring, SeasonKind::Summer],
            Self::Tomato => &[SeasonKind::Autumn, SeasonKind::Spring, SeasonKind::Summer],
            Self::Asparagus => &[SeasonKind::Winter, SeasonKind::Spring],
            Self::Eggplant => &[SeasonKind::Autumn, SeasonKind::Spring],
            Self::Pumpkin => &[SeasonKind::Autumn, SeasonKind::Winter],
            Self::Watermelon | Self::Dragonfruit | Self::Pomegranate => &[SeasonKind::Spring, SeasonKind::Summer],
            Self::Durian => &[SeasonKind::Spring],
            Self::Garlic => &[
                SeasonKind::Autumn,
                SeasonKind::Winter,
                SeasonKind::Spring,
                SeasonKind::Summer,
            ],
            Self::Pepper => &[SeasonKind::Autumn, SeasonKind::Summer],
        }
    }

    pub fn prefers_season(self, season: SeasonKind) -> bool {
        self.preferred_seasons().contains(&season)
    }

    pub const fn stage_duration_secs(self) -> f32 {
        match self {
            Self::Carrot | Self::Potato | Self::Tomato | Self::Corn => 180.0,
            Self::Asparagus | Self::Eggplant | Self::Pumpkin | Self::Watermelon => 200.0,
            Self::Dragonfruit | Self::Durian | Self::Garlic | Self::Onion | Self::Pepper | Self::Pomegranate => 240.0,
        }
    }

    pub const fn giant_weight_range_kg(self) -> (f32, f32) {
        match self {
            Self::Carrot => (120.0, 260.0),
            Self::Corn => (180.0, 320.0),
            Self::Potato => (220.0, 410.0),
            Self::Tomato => (200.0, 390.0),
            Self::Asparagus => (150.0, 290.0),
            Self::Eggplant => (240.0, 460.0),
            Self::Pumpkin => (350.0, 680.0),
            Self::Watermelon => (360.0, 720.0),
            Self::Dragonfruit => (280.0, 540.0),
            Self::Durian => (300.0, 580.0),
            Self::Garlic => (140.0, 280.0),
            Self::Onion => (190.0, 360.0),
            Self::Pepper => (130.0, 270.0),
            Self::Pomegranate => (260.0, 500.0),
        }
    }
}

/// All 4 official DST farm weeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum WeedKind {
    ForgetMeLots = 0,
    FireNettles = 1,
    Tillweed = 2,
    SpinyBindweed = 3,
}

impl WeedKind {
    pub const ALL: [Self; 4] = [
        Self::ForgetMeLots,
        Self::FireNettles,
        Self::Tillweed,
        Self::SpinyBindweed,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ForgetMeLots => "forgetmelots",
            Self::FireNettles => "firenettles",
            Self::Tillweed => "tillweed",
            Self::SpinyBindweed => "spinybindweed",
        }
    }

    pub const fn nutrient_delta(self) -> Nutrients {
        Nutrients::new(-2, -2, -2)
    }

    pub const fn stage_duration_secs(self) -> f32 {
        160.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlantSpecies {
    Crop(FarmCropKind),
    Weed(WeedKind),
}

impl PlantSpecies {
    pub const fn is_weed(self) -> bool {
        matches!(self, Self::Weed(_))
    }

    pub const fn nutrient_delta(self) -> Nutrients {
        match self {
            Self::Crop(c) => c.nutrient_delta(),
            Self::Weed(w) => w.nutrient_delta(),
        }
    }

    pub const fn drink_rate(self) -> f32 {
        match self {
            Self::Crop(c) => c.drink_rate(),
            Self::Weed(_) => FARM_PLANT_DRINK_LOW,
        }
    }

    pub const fn stage_duration_secs(self) -> f32 {
        match self {
            Self::Crop(c) => c.stage_duration_secs(),
            Self::Weed(w) => w.stage_duration_secs(),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Crop(c) => c.as_str(),
            Self::Weed(w) => w.as_str(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum FarmGrowthStage {
    Seed = 0,
    Sprout = 1,
    Small = 2,
    Med = 3,
    Full = 4,
    Giant = 5,
    Spoiled = 6,
}

impl FarmGrowthStage {
    pub const fn is_mature(self) -> bool {
        matches!(self, Self::Full | Self::Giant)
    }

    pub const fn is_killjoy(self) -> bool {
        matches!(self, Self::Spoiled)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum FertilizerKind {
    Poop = 0,
    SpoiledFood = 1,
    Compost = 2,
    Fertilizer = 3,
    SoilAmender = 4,
    GlommerFuel = 5,
    RottenEgg = 6,
}

impl FertilizerKind {
    pub const fn nutrients(self) -> Nutrients {
        match self {
            Self::Poop => Nutrients::new(0, 0, 8),
            Self::SpoiledFood => Nutrients::new(0, 4, 0),
            Self::Compost => Nutrients::new(0, 8, 0),
            Self::Fertilizer => Nutrients::new(0, 0, 16),
            Self::SoilAmender => Nutrients::new(16, 0, 0),
            Self::GlommerFuel => Nutrients::new(8, 8, 8),
            Self::RottenEgg => Nutrients::new(8, 0, 0),
        }
    }

    pub const fn default_uses(self) -> u16 {
        match self {
            Self::Fertilizer => 10,
            Self::SoilAmender => 5,
            Self::Poop | Self::SpoiledFood | Self::Compost | Self::GlommerFuel | Self::RottenEgg => 1,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Poop => "poop",
            Self::SpoiledFood => "spoiled_food",
            Self::Compost => "compost",
            Self::Fertilizer => "fertilizer",
            Self::SoilAmender => "soil_amender",
            Self::GlommerFuel => "glommerfuel",
            Self::RottenEgg => "rottenegg",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum WateringCanKind {
    Standard = 0,
    Premium = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WateringCanState {
    pub kind: WateringCanKind,
    pub uses_left: u16,
}

impl WateringCanState {
    pub const fn new(kind: WateringCanKind) -> Self {
        let uses_left = match kind {
            WateringCanKind::Standard => WATERINGCAN_USES,
            WateringCanKind::Premium => PREMIUMWATERINGCAN_USES,
        };
        Self { kind, uses_left }
    }

    pub const fn water_amount(self) -> f32 {
        match self.kind {
            WateringCanKind::Standard => WATERINGCAN_WATER_AMOUNT,
            WateringCanKind::Premium => PREMIUMWATERINGCAN_WATER_AMOUNT,
        }
    }

    pub fn refill(&mut self) {
        self.uses_left = match self.kind {
            WateringCanKind::Standard => WATERINGCAN_USES,
            WateringCanKind::Premium => PREMIUMWATERINGCAN_USES,
        };
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum TendSource {
    PlayerTalk = 0,
    OneManBand = 1,
    FriendlyFruitFly = 2,
}

/// The 7 authentic DST stress checks evaluated on every growth stage transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StressCheckFlags {
    pub nutrient_deficit: bool,
    pub moisture_deficit: bool,
    pub killjoy_nearby: bool,
    pub missing_family: bool,
    pub overcrowded: bool,
    pub wrong_season: bool,
    pub unhappy: bool,
}

impl StressCheckFlags {
    pub const fn count(self) -> u8 {
        (self.nutrient_deficit as u8)
            + (self.moisture_deficit as u8)
            + (self.killjoy_nearby as u8)
            + (self.missing_family as u8)
            + (self.overcrowded as u8)
            + (self.wrong_season as u8)
            + (self.unhappy as u8)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SoilTileCoord {
    pub x: i32,
    pub z: i32,
}

impl SoilTileCoord {
    pub const fn new(x: i32, z: i32) -> Self {
        Self { x, z }
    }

    pub fn from_world(pos_x: f32, pos_z: f32) -> Self {
        Self {
            x: (pos_x / SOIL_TILE_SIZE).floor() as i32,
            z: (pos_z / SOIL_TILE_SIZE).floor() as i32,
        }
    }
}

/// Soil tile tracking the 3 authentic DST nutrients (`0..=100`) and moisture (`0..=100`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SoilTile {
    pub coord: SoilTileCoord,
    pub growth_formula: u8,
    pub compost: u8,
    pub manure: u8,
    pub moisture: f32,
    pub tilled: bool,
}

impl SoilTile {
    pub const fn new(coord: SoilTileCoord, growth_formula: u8, compost: u8, manure: u8, moisture: f32) -> Self {
        Self {
            coord,
            growth_formula: if growth_formula > MAX_SOIL_NUTRIENT {
                MAX_SOIL_NUTRIENT
            } else {
                growth_formula
            },
            compost: if compost > MAX_SOIL_NUTRIENT {
                MAX_SOIL_NUTRIENT
            } else {
                compost
            },
            manure: if manure > MAX_SOIL_NUTRIENT {
                MAX_SOIL_NUTRIENT
            } else {
                manure
            },
            moisture: if moisture < 0.0 {
                0.0
            } else if moisture > MAX_SOIL_MOISTURE {
                MAX_SOIL_MOISTURE
            } else {
                moisture
            },
            tilled: true,
        }
    }

    pub const fn nutrients(&self) -> Nutrients {
        Nutrients::new(self.growth_formula as i16, self.compost as i16, self.manure as i16)
    }

    pub fn can_satisfy(&self, delta: Nutrients) -> bool {
        (delta.growth_formula >= 0 || self.growth_formula as i16 + delta.growth_formula >= 0)
            && (delta.compost >= 0 || self.compost as i16 + delta.compost >= 0)
            && (delta.manure >= 0 || self.manure as i16 + delta.manure >= 0)
    }

    /// Apply a nutrient delta, clamping each axis to `0..=100`. Returns `true` if all negative draws were satisfied.
    pub fn apply_nutrient_delta(&mut self, delta: Nutrients) -> bool {
        let satisfied = self.can_satisfy(delta);
        self.growth_formula = (self.growth_formula as i16 + delta.growth_formula).clamp(0, MAX_SOIL_NUTRIENT as i16) as u8;
        self.compost = (self.compost as i16 + delta.compost).clamp(0, MAX_SOIL_NUTRIENT as i16) as u8;
        self.manure = (self.manure as i16 + delta.manure).clamp(0, MAX_SOIL_NUTRIENT as i16) as u8;
        satisfied
    }

    pub fn apply_fertilizer(&mut self, fertilizer: FertilizerKind) {
        let _ = self.apply_nutrient_delta(fertilizer.nutrients());
    }

    pub fn water(&mut self, amount: f32) -> f32 {
        let prev = self.moisture;
        self.moisture = (self.moisture + amount.max(0.0)).clamp(0.0, MAX_SOIL_MOISTURE);
        self.moisture - prev
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FarmPlant {
    pub id: u64,
    pub species: PlantSpecies,
    pub tile: SoilTileCoord,
    pub pos_x: f32,
    pub pos_z: f32,
    pub stage: FarmGrowthStage,
    pub stage_progress: f32,
    pub stress_points: u8,
    pub last_stress: StressCheckFlags,
    pub tended_this_stage: bool,
    pub happy_source: Option<TendSource>,
    pub giant_weight_kg: Option<f32>,
    #[serde(default)]
    pub giant_harvested: bool,
    pub waxed: bool,
    pub dry_time_secs: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum HarvestOutcome {
    Giant {
        crop: FarmCropKind,
        weight_kg: f32,
        waxable_trophy: bool,
    },
    NormalWithTwoSeeds {
        crop: FarmCropKind,
    },
    NormalWithOneSeed {
        crop: FarmCropKind,
    },
    NormalNoSeeds {
        crop: FarmCropKind,
    },
    WeedHarvest {
        weed: WeedKind,
    },
}

impl HarvestOutcome {
    pub const fn seed_count(self) -> u8 {
        match self {
            Self::Giant { .. } => 0, // Must smash giant for 2-3 veggies + 2-3 seeds.
            Self::NormalWithTwoSeeds { .. } => 2,
            Self::NormalWithOneSeed { .. } => 1,
            Self::NormalNoSeeds { .. } | Self::WeedHarvest { .. } => 0,
        }
    }

    pub const fn is_giant(self) -> bool {
        matches!(self, Self::Giant { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmashYield {
    pub veggies: u8,
    pub seeds: u8,
    pub waxable_trophy: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FarmEvent {
    StageAdvanced {
        plant_id: u64,
        new_stage: FarmGrowthStage,
        added_stress: u8,
        total_stress: u8,
        checks: StressCheckFlags,
    },
    GiantGrown {
        plant_id: u64,
        crop: FarmCropKind,
        weight_kg: f32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FarmFullError {
    TileNotTilled,
    PlantNotFound,
    NotMature,
    NotGiant,
    AlreadyWaxed,
    AlreadyHarvested,
    WateringCanEmpty,
    TileOverLimit,
}

impl fmt::Display for FarmFullError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for FarmFullError {}

/// Authoritative farming world using `BTreeMap` for strictly deterministic iteration & digests.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FarmWorld {
    pub rng: FarmRng,
    pub next_plant_id: u64,
    pub tiles: BTreeMap<SoilTileCoord, SoilTile>,
    pub plants: BTreeMap<u64, FarmPlant>,
}

impl FarmWorld {
    pub fn new(seed: u64) -> Self {
        Self {
            rng: FarmRng::new(seed),
            next_plant_id: 1,
            tiles: BTreeMap::new(),
            plants: BTreeMap::new(),
        }
    }

    pub fn till_tile(&mut self, coord: SoilTileCoord) -> &mut SoilTile {
        let rng = &mut self.rng;
        self.tiles.entry(coord).or_insert_with(|| {
            let f = rng.range_u8(STARTING_NUTRIENTS_MIN, STARTING_NUTRIENTS_MAX);
            let c = rng.range_u8(STARTING_NUTRIENTS_MIN, STARTING_NUTRIENTS_MAX);
            let m = rng.range_u8(STARTING_NUTRIENTS_MIN, STARTING_NUTRIENTS_MAX);
            SoilTile::new(coord, f, c, m, 50.0)
        })
    }

    pub fn till_tile_with_values(
        &mut self,
        coord: SoilTileCoord,
        growth_formula: u8,
        compost: u8,
        manure: u8,
        moisture: f32,
    ) -> &mut SoilTile {
        let tile = SoilTile::new(coord, growth_formula, compost, manure, moisture);
        self.tiles.insert(coord, tile);
        self.tiles.get_mut(&coord).expect("inserted tile exists")
    }

    fn spawn_plant(
        &mut self,
        species: PlantSpecies,
        tile: SoilTileCoord,
        pos_x: f32,
        pos_z: f32,
    ) -> Result<u64, FarmFullError> {
        if !self.tiles.contains_key(&tile) {
            return Err(FarmFullError::TileNotTilled);
        }
        let id = self.next_plant_id;
        self.next_plant_id += 1;
        let plant = FarmPlant {
            id,
            species,
            tile,
            pos_x,
            pos_z,
            stage: FarmGrowthStage::Seed,
            stage_progress: 0.0,
            stress_points: 0,
            last_stress: StressCheckFlags::default(),
            tended_this_stage: false,
            happy_source: None,
            giant_weight_kg: None,
            giant_harvested: false,
            waxed: false,
            dry_time_secs: 0.0,
        };
        self.plants.insert(id, plant);
        Ok(id)
    }

    pub fn plant_crop(
        &mut self,
        crop: FarmCropKind,
        tile: SoilTileCoord,
        pos_x: f32,
        pos_z: f32,
    ) -> Result<u64, FarmFullError> {
        self.spawn_plant(PlantSpecies::Crop(crop), tile, pos_x, pos_z)
    }

    pub fn plant_weed(
        &mut self,
        weed: WeedKind,
        tile: SoilTileCoord,
        pos_x: f32,
        pos_z: f32,
    ) -> Result<u64, FarmFullError> {
        self.spawn_plant(PlantSpecies::Weed(weed), tile, pos_x, pos_z)
    }

    /// Plants a random seed with the authentic 20% weed chance (`FARM_PLANT_RANDOMSEED_WEED_CHANCE`).
    pub fn plant_random_seed(
        &mut self,
        tile: SoilTileCoord,
        pos_x: f32,
        pos_z: f32,
    ) -> Result<u64, FarmFullError> {
        let roll = self.rng.next_f32();
        let species = if roll < FARM_PLANT_RANDOMSEED_WEED_CHANCE {
            let idx = (self.rng.next_u64() as usize) % WeedKind::ALL.len();
            PlantSpecies::Weed(WeedKind::ALL[idx])
        } else {
            let idx = (self.rng.next_u64() as usize) % FarmCropKind::ALL.len();
            PlantSpecies::Crop(FarmCropKind::ALL[idx])
        };
        self.spawn_plant(species, tile, pos_x, pos_z)
    }

    pub fn tend_plant(&mut self, id: u64, source: TendSource) -> Result<(), FarmFullError> {
        let plant = self.plants.get_mut(&id).ok_or(FarmFullError::PlantNotFound)?;
        plant.tended_this_stage = true;
        plant.happy_source = Some(source);
        Ok(())
    }

    /// Tend all plants within `radius` (used by One-Man Band and Friendly Fruit Fly).
    pub fn tend_in_radius(&mut self, x: f32, z: f32, radius: f32, source: TendSource) -> usize {
        let r2 = radius * radius;
        let mut count = 0;
        for plant in self.plants.values_mut() {
            let dx = plant.pos_x - x;
            let dz = plant.pos_z - z;
            if dx * dx + dz * dz <= r2 {
                plant.tended_this_stage = true;
                plant.happy_source = Some(source);
                count += 1;
            }
        }
        count
    }

    pub fn apply_fertilizer(&mut self, tile: SoilTileCoord, fert: FertilizerKind) -> Result<(), FarmFullError> {
        let t = self.tiles.get_mut(&tile).ok_or(FarmFullError::TileNotTilled)?;
        t.apply_fertilizer(fert);
        Ok(())
    }

    pub fn water_tile_with_can(
        &mut self,
        tile: SoilTileCoord,
        can: &mut WateringCanState,
    ) -> Result<f32, FarmFullError> {
        if can.uses_left == 0 {
            return Err(FarmFullError::WateringCanEmpty);
        }
        let t = self.tiles.get_mut(&tile).ok_or(FarmFullError::TileNotTilled)?;
        can.uses_left -= 1;
        Ok(t.water(can.water_amount()))
    }

    /// Compute all 7 authentic DST stress checks for a plant without mutating state.
    pub fn evaluate_stress_checks(&self, plant_id: u64, season: SeasonKind) -> Result<StressCheckFlags, FarmFullError> {
        let plant = self.plants.get(&plant_id).ok_or(FarmFullError::PlantNotFound)?;
        let tile = self.tiles.get(&plant.tile).ok_or(FarmFullError::TileNotTilled)?;

        // 1. Nutrient balance check
        let delta = plant.species.nutrient_delta();
        let nutrient_deficit = !tile.can_satisfy(delta);

        // 2. Soil moisture check (drought tolerance 10% of stage duration)
        let stage_dur = plant.species.stage_duration_secs();
        let moisture_deficit = tile.moisture <= 0.0 || plant.dry_time_secs > stage_dur * FARM_PLANT_DROUGHT_TOLERANCE;

        // 3. Killjoy check (nearby weeds or spoiled plants within 6.0 units)
        let kj_r2 = FARM_PLANT_KILLJOY_RADIUS * FARM_PLANT_KILLJOY_RADIUS;
        let mut killjoys: u8 = 0;

        // 4. Family check (>= 4 same-species plants within 4.0 units, inclusive of self)
        let fam_r2 = FARM_PLANT_SAME_FAMILY_RADIUS * FARM_PLANT_SAME_FAMILY_RADIUS;
        let mut family_count: usize = 0;

        // 5. Overcrowding check (<= 10 plants on the same tile)
        let mut tile_count: usize = 0;

        for other in self.plants.values() {
            if other.tile == plant.tile {
                tile_count += 1;
            }
            let dx = other.pos_x - plant.pos_x;
            let dz = other.pos_z - plant.pos_z;
            let d2 = dx * dx + dz * dz;
            if other.id != plant.id && d2 <= kj_r2 && (other.species.is_weed() || other.stage.is_killjoy()) {
                killjoys = killjoys.saturating_add(1);
            }
            if other.species == plant.species && d2 <= fam_r2 {
                family_count += 1;
            }
        }
        let killjoy_nearby = killjoys > FARM_PLANT_KILLJOY_TOLERANCE;
        let missing_family = matches!(plant.species, PlantSpecies::Crop(_)) && family_count < FARM_PLANT_SAME_FAMILY_MIN;
        let overcrowded = tile_count > FARM_PLANT_MAX_PER_TILE;

        // 6. Preferred season match
        let wrong_season = match plant.species {
            PlantSpecies::Crop(c) => !c.prefers_season(season),
            PlantSpecies::Weed(_) => false,
        };

        // 7. Happiness (tended / talked to / One-Man Band / Friendly Fruit Fly)
        let unhappy = matches!(plant.species, PlantSpecies::Crop(_)) && !plant.tended_this_stage;

        Ok(StressCheckFlags {
            nutrient_deficit,
            moisture_deficit,
            killjoy_nearby,
            missing_family,
            overcrowded,
            wrong_season,
            unhappy,
        })
    }

    /// Advance all growing plants by `dt_secs` under `season`.
    pub fn step(&mut self, dt_secs: f32, season: SeasonKind) -> Vec<FarmEvent> {
        let mut events = Vec::new();
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return events;
        }

        // Moisture drain per active plant on each tile.
        let mut moisture_drain: BTreeMap<SoilTileCoord, f32> = BTreeMap::new();
        for plant in self.plants.values() {
            if !plant.stage.is_mature() && plant.stage != FarmGrowthStage::Spoiled {
                *moisture_drain.entry(plant.tile).or_insert(0.0) += plant.species.drink_rate() * dt_secs;
            }
        }
        for (coord, drain) in moisture_drain {
            if let Some(tile) = self.tiles.get_mut(&coord) {
                tile.moisture = (tile.moisture - drain).max(0.0);
            }
        }

        let ids: Vec<u64> = self.plants.keys().copied().collect();
        for id in ids {
            let (should_advance, tile_coord, delta, next_stage, species) = {
                let Some(plant) = self.plants.get_mut(&id) else {
                    continue;
                };
                if plant.stage.is_mature() || plant.stage == FarmGrowthStage::Spoiled {
                    continue;
                }
                if let Some(tile) = self.tiles.get(&plant.tile) {
                    if tile.moisture <= 0.0 {
                        plant.dry_time_secs += dt_secs;
                    }
                }
                plant.stage_progress += dt_secs;
                let dur = plant.species.stage_duration_secs();
                if plant.stage_progress < dur {
                    continue;
                }
                let next = match plant.stage {
                    FarmGrowthStage::Seed => FarmGrowthStage::Sprout,
                    FarmGrowthStage::Sprout => FarmGrowthStage::Small,
                    FarmGrowthStage::Small => FarmGrowthStage::Med,
                    FarmGrowthStage::Med => FarmGrowthStage::Full,
                    _ => plant.stage,
                };
                (true, plant.tile, plant.species.nutrient_delta(), next, plant.species)
            };

            if !should_advance {
                continue;
            }

            // Evaluate the 7 stress checks before applying this stage's nutrient delta.
            let checks = self.evaluate_stress_checks(id, season).unwrap_or_default();
            let added = if matches!(species, PlantSpecies::Crop(_)) {
                checks.count()
            } else {
                0
            };

            if let Some(tile) = self.tiles.get_mut(&tile_coord) {
                let _ = tile.apply_nutrient_delta(delta);
            }

            let Some(plant) = self.plants.get_mut(&id) else {
                continue;
            };
            plant.stage_progress = (plant.stage_progress - plant.species.stage_duration_secs()).max(0.0);
            plant.stress_points = plant.stress_points.saturating_add(added);
            plant.last_stress = checks;
            plant.tended_this_stage = false;
            plant.happy_source = None;
            plant.dry_time_secs = 0.0;

            let mut final_stage = next_stage;
            if next_stage == FarmGrowthStage::Full {
                if let PlantSpecies::Crop(crop) = plant.species {
                    if plant.stress_points <= 1 {
                        final_stage = FarmGrowthStage::Giant;
                        let (w_min, w_max) = crop.giant_weight_range_kg();
                        let weight_kg = self.rng.range_f32(w_min, w_max);
                        plant.giant_weight_kg = Some(weight_kg);
                        events.push(FarmEvent::GiantGrown {
                            plant_id: id,
                            crop,
                            weight_kg,
                        });
                    }
                }
            }

            plant.stage = final_stage;
            events.push(FarmEvent::StageAdvanced {
                plant_id: id,
                new_stage: final_stage,
                added_stress: added,
                total_stress: plant.stress_points,
                checks,
            });
        }

        events
    }

    pub fn harvest_outcome_for(crop: FarmCropKind, stress_points: u8, giant_weight_kg: Option<f32>) -> HarvestOutcome {
        match stress_points {
            0..=1 => HarvestOutcome::Giant {
                crop,
                weight_kg: giant_weight_kg.unwrap_or(crop.giant_weight_range_kg().0),
                waxable_trophy: true,
            },
            2..=6 => HarvestOutcome::NormalWithTwoSeeds { crop },
            7..=11 => HarvestOutcome::NormalWithOneSeed { crop },
            _ => HarvestOutcome::NormalNoSeeds { crop },
        }
    }

    pub fn harvest_plant(&mut self, id: u64) -> Result<HarvestOutcome, FarmFullError> {
        let (outcome, is_giant) = {
            let plant = self.plants.get(&id).ok_or(FarmFullError::PlantNotFound)?;
            if !plant.stage.is_mature() {
                return Err(FarmFullError::NotMature);
            }
            let outcome = match plant.species {
                PlantSpecies::Crop(crop) => {
                    Self::harvest_outcome_for(crop, plant.stress_points, plant.giant_weight_kg)
                }
                PlantSpecies::Weed(weed) => HarvestOutcome::WeedHarvest { weed },
            };
            let is_giant = outcome.is_giant();
            if is_giant && plant.giant_harvested {
                return Err(FarmFullError::AlreadyHarvested);
            }
            (outcome, is_giant)
        };
        if is_giant {
            if let Some(plant) = self.plants.get_mut(&id) {
                plant.giant_harvested = true;
            }
        } else {
            self.plants.remove(&id);
        }
        Ok(outcome)
    }

    /// Smash a grown giant crop into 2-3 veggies + 2-3 seeds.
    pub fn smash_giant(&mut self, id: u64) -> Result<SmashYield, FarmFullError> {
        let plant = self.plants.get(&id).ok_or(FarmFullError::PlantNotFound)?;
        if plant.stage != FarmGrowthStage::Giant {
            return Err(FarmFullError::NotGiant);
        }
        self.plants.remove(&id);
        Ok(SmashYield {
            veggies: self.rng.range_u8(2, 3),
            seeds: self.rng.range_u8(2, 3),
            waxable_trophy: true,
        })
    }

    pub fn wax_giant(&mut self, id: u64) -> Result<(), FarmFullError> {
        let plant = self.plants.get_mut(&id).ok_or(FarmFullError::PlantNotFound)?;
        if plant.stage != FarmGrowthStage::Giant {
            return Err(FarmFullError::NotGiant);
        }
        if plant.waxed {
            return Err(FarmFullError::AlreadyWaxed);
        }
        plant.waxed = true;
        Ok(())
    }

    pub fn remove_plant(&mut self, id: u64) -> Option<FarmPlant> {
        self.plants.remove(&id)
    }

    /// Deterministic 128-bit digest of the entire farming world.
    pub fn state_digest(&self) -> WorldDigest {
        let mut h = DigestHasher::new();
        h.write_u64(self.rng.state);
        h.write_u64(self.next_plant_id);
        h.write_u32(self.tiles.len() as u32);
        for (coord, tile) in &self.tiles {
            h.write_u32(coord.x as u32);
            h.write_u32(coord.z as u32);
            h.write_u8(tile.growth_formula);
            h.write_u8(tile.compost);
            h.write_u8(tile.manure);
            h.write_f32(tile.moisture);
            h.write_u8(tile.tilled as u8);
        }
        h.write_u32(self.plants.len() as u32);
        for plant in self.plants.values() {
            h.write_u64(plant.id);
            h.write_str(plant.species.as_str());
            h.write_u32(plant.tile.x as u32);
            h.write_u32(plant.tile.z as u32);
            h.write_f32(plant.pos_x);
            h.write_f32(plant.pos_z);
            h.write_u8(plant.stage as u8);
            h.write_f32(plant.stage_progress);
            h.write_u8(plant.stress_points);
            let ls = plant.last_stress;
            let stress_bits = (ls.nutrient_deficit as u8)
                | ((ls.moisture_deficit as u8) << 1)
                | ((ls.killjoy_nearby as u8) << 2)
                | ((ls.missing_family as u8) << 3)
                | ((ls.overcrowded as u8) << 4)
                | ((ls.wrong_season as u8) << 5)
                | ((ls.unhappy as u8) << 6);
            h.write_u8(stress_bits);
            h.write_u8(plant.tended_this_stage as u8);
            h.write_u8(plant.happy_source.map_or(u8::MAX, |s| s as u8));
            h.write_u8(plant.giant_harvested as u8);
            h.write_u8(plant.waxed as u8);
            h.write_f32(plant.dry_time_secs);
            if let Some(w) = plant.giant_weight_kg {
                h.write_u8(1);
                h.write_f32(w);
            } else {
                h.write_u8(0);
            }
        }
        h.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_14_crops_and_4_weeds_present_and_zero_sum_nutrients() {
        assert_eq!(FarmCropKind::ALL.len(), 14);
        assert_eq!(WeedKind::ALL.len(), 4);
        for crop in FarmCropKind::ALL {
            let n = crop.nutrient_delta();
            assert_eq!(
                n.growth_formula + n.compost + n.manure,
                0,
                "DST crop {} must have zero-sum nutrient profile",
                crop.as_str()
            );
        }
    }

    #[test]
    fn companion_planting_nutrient_equilibrium() {
        // Tomato (+4, -2, -2) + Potato (-4, +2, +2) = (0, 0, 0)
        let tp = FarmCropKind::Tomato.nutrient_delta().add(FarmCropKind::Potato.nutrient_delta());
        assert!(tp.is_balanced(), "Tomato+Potato must balance: {tp:?}");

        // Pumpkin (+2, -4, +2) + Corn (+2, +2, -4) + Potato (-4, +2, +2) = (0, 0, 0)
        let pcp = FarmCropKind::Pumpkin
            .nutrient_delta()
            .add(FarmCropKind::Corn.nutrient_delta())
            .add(FarmCropKind::Potato.nutrient_delta());
        assert!(pcp.is_balanced(), "Pumpkin+Corn+Potato must balance: {pcp:?}");

        // Dragonfruit (+4, +4, -8) + Onion (-8, +4, +4) + Garlic (+4, -8, +4) = (0, 0, 0)
        let dog = FarmCropKind::Dragonfruit
            .nutrient_delta()
            .add(FarmCropKind::Onion.nutrient_delta())
            .add(FarmCropKind::Garlic.nutrient_delta());
        assert!(dog.is_balanced(), "Dragonfruit+Onion+Garlic must balance: {dog:?}");

        // Pepper (+4, +4, -8) + Onion (-8, +4, +4) + Garlic (+4, -8, +4) = (0, 0, 0)
        let pog = FarmCropKind::Pepper
            .nutrient_delta()
            .add(FarmCropKind::Onion.nutrient_delta())
            .add(FarmCropKind::Garlic.nutrient_delta());
        assert!(pog.is_balanced(), "Pepper+Onion+Garlic must balance: {pog:?}");

        // Watermelon (-2, +4, -2) + Pumpkin (+2, -4, +2) = (0, 0, 0)
        let wp = FarmCropKind::Watermelon
            .nutrient_delta()
            .add(FarmCropKind::Pumpkin.nutrient_delta());
        assert!(wp.is_balanced(), "Watermelon+Pumpkin must balance: {wp:?}");

        // Simulate 4 full stages on a single tile with 4 Tomatoes + 4 Potatoes: soil stays unchanged.
        let mut world = FarmWorld::new(42);
        let tile = SoilTileCoord::new(0, 0);
        world.till_tile_with_values(tile, 50, 50, 50, 100.0);
        for i in 0..4 {
            world.plant_crop(FarmCropKind::Tomato, tile, i as f32 * 0.5, 0.0).unwrap();
            world.plant_crop(FarmCropKind::Potato, tile, i as f32 * 0.5, 0.5).unwrap();
        }
        let mut can = WateringCanState::new(WateringCanKind::Premium);
        for _ in 0..4 {
            world.tend_in_radius(1.0, 0.25, 10.0, TendSource::OneManBand);
            let _ = world.water_tile_with_can(tile, &mut can);
            let _ = world.step(180.0, SeasonKind::Autumn);
        }
        let t = world.tiles.get(&tile).unwrap();
        assert_eq!((t.growth_formula, t.compost, t.manure), (50, 50, 50));
        // All 8 plants grew giant!
        for p in world.plants.values() {
            assert_eq!(p.stage, FarmGrowthStage::Giant);
            assert_eq!(p.stress_points, 0);
        }
    }

    #[test]
    fn stress_thresholds_and_giant_smash() {
        let crop = FarmCropKind::Pumpkin;
        assert!(FarmWorld::harvest_outcome_for(crop, 0, Some(420.0)).is_giant());
        assert!(FarmWorld::harvest_outcome_for(crop, 1, Some(420.0)).is_giant());
        assert_eq!(FarmWorld::harvest_outcome_for(crop, 2, None).seed_count(), 2);
        assert_eq!(FarmWorld::harvest_outcome_for(crop, 6, None).seed_count(), 2);
        assert_eq!(FarmWorld::harvest_outcome_for(crop, 7, None).seed_count(), 1);
        assert_eq!(FarmWorld::harvest_outcome_for(crop, 11, None).seed_count(), 1);
        assert_eq!(FarmWorld::harvest_outcome_for(crop, 12, None).seed_count(), 0);
        assert_eq!(FarmWorld::harvest_outcome_for(crop, 28, None).seed_count(), 0);

        let mut world = FarmWorld::new(7);
        let tile = SoilTileCoord::new(1, 1);
        world.till_tile_with_values(tile, 40, 40, 40, 90.0);
        let ids: Vec<u64> = (0..4)
            .map(|i| world.plant_crop(crop, tile, i as f32 * 0.5, 0.0).unwrap())
            .collect();
        for _ in 0..4 {
            world.tend_in_radius(0.5, 0.0, 5.0, TendSource::FriendlyFruitFly);
            world.step(crop.stage_duration_secs(), SeasonKind::Autumn);
        }
        let giant_id = ids[0];
        let harvest = world.harvest_plant(giant_id).unwrap();
        assert!(harvest.is_giant());
        assert_eq!(world.harvest_plant(giant_id), Err(FarmFullError::AlreadyHarvested));
        world.wax_giant(giant_id).unwrap();
        assert_eq!(world.wax_giant(giant_id), Err(FarmFullError::AlreadyWaxed));
        let smash = world.smash_giant(giant_id).unwrap();
        assert!((2..=3).contains(&smash.veggies));
        assert!((2..=3).contains(&smash.seeds));
        assert!(smash.waxable_trophy);
    }

    #[test]
    fn all_seven_stress_checks_trigger_and_fertilizers_work() {
        let mut world = FarmWorld::new(99);
        let tile = SoilTileCoord::new(0, 0);
        // Zero nutrients and zero moisture.
        world.till_tile_with_values(tile, 0, 0, 0, 0.0);
        // 10 extra weeds/plants on same tile to force overcrowding (>10) + killjoy.
        for i in 0..10 {
            world.plant_weed(WeedKind::FireNettles, tile, i as f32 * 0.1, 0.0).unwrap();
        }
        let id = world.plant_crop(FarmCropKind::Watermelon, tile, 0.0, 0.0).unwrap();
        // Do NOT tend; wrong season (Winter for Watermelon); isolated (only 1 Watermelon).
        let checks = world.evaluate_stress_checks(id, SeasonKind::Winter).unwrap();
        assert!(checks.nutrient_deficit);
        assert!(checks.moisture_deficit);
        assert!(checks.killjoy_nearby);
        assert!(checks.missing_family);
        assert!(checks.overcrowded);
        assert!(checks.wrong_season);
        assert!(checks.unhappy);
        assert_eq!(checks.count(), 7);

        // Apply fertilizers and verify nutrient increments.
        world.apply_fertilizer(tile, FertilizerKind::SoilAmender).unwrap();
        world.apply_fertilizer(tile, FertilizerKind::Compost).unwrap();
        world.apply_fertilizer(tile, FertilizerKind::Fertilizer).unwrap();
        world.apply_fertilizer(tile, FertilizerKind::GlommerFuel).unwrap();
        world.apply_fertilizer(tile, FertilizerKind::Poop).unwrap();
        world.apply_fertilizer(tile, FertilizerKind::SpoiledFood).unwrap();
        world.apply_fertilizer(tile, FertilizerKind::RottenEgg).unwrap();
        let t = world.tiles.get(&tile).unwrap();
        assert_eq!(t.growth_formula, 16 + 8 + 8);
        assert_eq!(t.compost, 8 + 8 + 4);
        assert_eq!(t.manure, 16 + 8 + 8);
    }

    #[test]
    fn deterministic_state_digest() {
        let build = || {
            let mut w = FarmWorld::new(12345);
            let t = SoilTileCoord::new(2, -1);
            w.till_tile(t);
            let _ = w.plant_random_seed(t, 8.5, -3.5).unwrap();
            let _ = w.step(60.0, SeasonKind::Spring);
            w.state_digest()
        };
        assert_eq!(build(), build());
    }

    #[test]
    fn non_finite_step_noop_and_digest_covers_happy_and_stress() {
        let mut w = FarmWorld::new(77);
        let t = SoilTileCoord::new(0, 0);
        w.till_tile(t);
        let pid = w.plant_crop(FarmCropKind::Carrot, t, 0.5, 0.5).unwrap();
        let before = w.state_digest();
        assert!(w.step(f32::NAN, SeasonKind::Autumn).is_empty());
        assert!(w.step(f32::INFINITY, SeasonKind::Autumn).is_empty());
        assert!(w.step(-1.0, SeasonKind::Autumn).is_empty());
        assert_eq!(w.state_digest(), before);

        w.plants.get_mut(&pid).unwrap().happy_source = Some(TendSource::OneManBand);
        let d_happy = w.state_digest();
        assert_ne!(before, d_happy);

        w.plants.get_mut(&pid).unwrap().last_stress.moisture_deficit = true;
        let d_stress = w.state_digest();
        assert_ne!(d_happy, d_stress);
    }
}
