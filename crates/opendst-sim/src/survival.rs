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
});

impl Default for ItemKind {
    fn default() -> Self {
        Self::None
    }
}

impl ItemKind {
    pub const fn max_stack(&self) -> u16 {
        match self {
            Self::Twigs | Self::CutGrass | Self::Flint | Self::Berries | Self::Pinecone
            | Self::Rocks | Self::GoldNugget | Self::Rope | Self::CutStone | Self::Meat
            | Self::CookedMeat | Self::MonsterMeat | Self::CookedMonsterMeat
            | Self::BerriesCooked | Self::Silk | Self::SpiderGland | Self::Charcoal
            | Self::SpoiledFood => 40,
            Self::Log | Self::Boards => 20,
            Self::Axe | Self::Pickaxe | Self::Torch | Self::Spear | Self::ArmorWood
            | Self::ArmorGrass => 1,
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
});

impl CraftRecipe {
    pub const fn tech_tier(self) -> crate::data::TechTier {
        match self {
            Self::Axe | Self::Campfire | Self::Pickaxe | Self::Torch | Self::ArmorGrass
            | Self::ResearchLab | Self::Firepit => crate::data::TechTier::None,
            Self::Rope | Self::Boards | Self::CutStone | Self::Spear | Self::ArmorWood
            | Self::Cookpot => crate::data::TechTier::ScienceOne,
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
        }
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

    pub fn ensure_player(&mut self, player_slot: u32) -> &mut PlayerSurvivalState {
        if let Some(index) = self.players.iter().position(|player| player.player_slot == player_slot) {
            return &mut self.players[index];
        }
        self.players.push(PlayerSurvivalState::new(player_slot));
        self.players.sort_by_key(|player| player.player_slot);
        let index = self.players.iter().position(|player| player.player_slot == player_slot).expect("inserted player");
        &mut self.players[index]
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
        let mut order: Vec<usize> = (0..commands.len()).collect();
        order.sort_by_key(|&index| (command_player_slot(&commands[index]), index));
        for index in order {
            let command = &commands[index];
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
            }
        }

        for player in &mut self.players {
            if !player.alive { continue; }
            let next_x = (player.x + player.move_x * tuning::WILSON_RUN_SPEED * safe_dt).clamp(-118.0, 118.0);
            let next_z = (player.z + player.move_z * tuning::WILSON_RUN_SPEED * safe_dt).clamp(-118.0, 118.0);
            if next_x.is_finite() && next_z.is_finite() {
                player.x = next_x;
                player.z = next_z;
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

        self.clock.advance(effective_dt);
        self.tick = self.tick.saturating_add(1);
        for entity in &mut self.entities {
            if !entity.alive { continue; }
            match &mut entity.kind {
                SurvivalEntityKind::Campfire { fuel, .. } if *fuel > 0.0 => *fuel = (*fuel - effective_dt).max(0.0),
                SurvivalEntityKind::Firepit { fuel, .. } if *fuel > 0.0 => *fuel = (*fuel - effective_dt).max(0.0),
                SurvivalEntityKind::Sapling { regrow_secs }
                | SurvivalEntityKind::Grass { regrow_secs }
                | SurvivalEntityKind::BerryBush { regrow_secs } if *regrow_secs > 0.0 => *regrow_secs = (*regrow_secs - effective_dt).max(0.0),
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

        let phase = self.clock.phase();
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
                let burn = effective_dt + player.hands.freshness_remainder;
                let whole = burn.floor();
                player.hands.freshness_remainder = burn - whole;
                player.hands.uses = player.hands.uses.saturating_sub(whole.min(u16::MAX as f32) as u16);
                if player.hands.uses == 0 {
                    player.hands = InventorySlot::default();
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
                    if player.health <= 0.0 { player.alive = false; }
                }
            }
            if player.health <= 0.0 { player.alive = false; }
        }
        self.tick_perishables(effective_dt);
        self.step_mob_ai(safe_dt);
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
        let Some(player_index) = self.players.iter().position(|p| p.player_slot == player_slot && p.alive) else { return; };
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
        let (px, pz, hands_item, hands_uses, can_refuel) = match self.players.iter().find(|player| player.player_slot == player_slot) {
            Some(player) if player.alive => (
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
                SurvivalEntityKind::ResearchLab
                | SurvivalEntityKind::SpiderDen
                | SurvivalEntityKind::PigHouse
                | SurvivalEntityKind::Spider { .. }
                | SurvivalEntityKind::Pigman { .. }
                | SurvivalEntityKind::Hound { .. } => false,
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
        let Some(player_index) = self.players.iter().position(|player| player.player_slot == player_slot && player.alive) else { return; };
        let ingredients = recipe_ingredients(recipe);
        let (px, pz) = (self.players[player_index].x, self.players[player_index].z);
        let near_lab = self.entities.iter().any(|entity| entity.alive
            && matches!(entity.kind, SurvivalEntityKind::ResearchLab)
            && distance_sq(px, pz, entity.x, entity.z) <= 4.5 * 4.5);
        let prototype_bit = 1u16 << (recipe as u8 - 1);
        let tier_one_allowed = recipe.tech_tier() == crate::data::TechTier::None
            || near_lab || self.players[player_index].prototyped_mask & prototype_bit != 0;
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
        if recipe.tech_tier() == crate::data::TechTier::ScienceOne
            && near_lab && self.players[player_index].prototyped_mask & prototype_bit == 0
        {
            self.players[player_index].prototyped_mask |= prototype_bit;
            self.players[player_index].sanity = (self.players[player_index].sanity + crate::data::tuning::SANITY_MED).min(tuning::WILSON_SANITY);
        }
        match recipe {
            CraftRecipe::Axe => {
                let axe = InventorySlot { item: ItemKind::Axe, count: 1, uses: tuning::AXE_USES, freshness_permille: 0, freshness_remainder: 0.0 };
                if self.players[player_index].hands.item == ItemKind::None { self.players[player_index].hands = axe; }
                else { let _ = add_item(&mut self.players[player_index], ItemKind::Axe, 1, tuning::AXE_USES); }
                self.players[player_index].axes_crafted = self.players[player_index].axes_crafted.saturating_add(1);
            }
            CraftRecipe::Campfire | CraftRecipe::ResearchLab | CraftRecipe::Firepit | CraftRecipe::Cookpot => {
                let (px, pz, facing) = { let p = &self.players[player_index]; (p.x, p.z, p.facing) };
                let (dx, dz) = facing_delta(facing);
                let x = (px + dx * 2.2).clamp(-118.0, 118.0);
                let z = (pz + dz * 2.2).clamp(-118.0, 118.0);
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

    fn use_slot(&mut self, player_slot: u32, slot: u8) {
        let slot_index = usize::from(slot);
        if slot_index >= tuning::INVENTORY_SLOTS { return; }
        let Some(player_index) = self.players.iter().position(|player| player.player_slot == player_slot && player.alive) else { return; };
        let slot_item = self.players[player_index].slots[slot_index].item;
        if self.nearest_cookpot(self.players[player_index].x, self.players[player_index].z).is_some()
            && is_cookpot_ingredient(slot_item)
        {
            let before = self.players[player_index].slots[slot_index].count;
            self.cookpot_insert(player_slot, slot);
            if self.players[player_index].slots[slot_index].count < before { return; }
        }
        let item = self.players[player_index].slots[slot_index];
        if item.count == 0 { return; }
        if matches!(item.item, ItemKind::Axe | ItemKind::Pickaxe | ItemKind::Spear | ItemKind::Torch) {
            self.players[player_index].slots[slot_index] = self.players[player_index].hands;
            self.players[player_index].hands = item;
            return;
        }
        if matches!(item.item, ItemKind::ArmorWood | ItemKind::ArmorGrass) {
            let old_item = self.players[player_index].body_item;
            let old_uses = self.players[player_index].body_uses;
            self.players[player_index].body_item = item.item;
            self.players[player_index].body_uses = if item.uses > 0 { item.uses } else { item_uses(item.item) };
            if old_item == ItemKind::None {
                self.players[player_index].slots[slot_index] = InventorySlot::default();
            } else {
                self.players[player_index].slots[slot_index] = InventorySlot { item: old_item, count: 1, uses: old_uses, freshness_permille: 0, freshness_remainder: 0.0 };
            }
            return;
        }
        let (px, pz) = (self.players[player_index].x, self.players[player_index].z);
        if let Some((cooked, fuel_index)) = self.nearby_roaster(px, pz, item.item) {
            let mut source = self.players[player_index].slots[slot_index];
            if source.count == 1 {
                source.item = cooked;
                source.uses = 0;
                source.freshness_permille = 1000;
                source.freshness_remainder = 0.0;
                self.players[player_index].slots[slot_index] = source;
            } else {
                self.players[player_index].slots[slot_index].count -= 1;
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
                self.consume_slot(player_index, slot_index);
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
        if item.item == ItemKind::SpiderGland {
            self.consume_slot(player_index, slot_index);
            self.players[player_index].health = (self.players[player_index].health + crate::data::tuning::HEALING_MEDSMALL).min(tuning::WILSON_HEALTH);
            return;
        }
        if let Some((hunger, health, sanity)) = food_values(item.item) {
            self.consume_slot(player_index, slot_index);
            let player = &mut self.players[player_index];
            player.hunger = (player.hunger + hunger).min(tuning::WILSON_HUNGER);
            player.health = (player.health + health).clamp(0.0, tuning::WILSON_HEALTH);
            player.sanity = (player.sanity + sanity).clamp(0.0, tuning::WILSON_SANITY);
        }
    }

    fn consume_slot(&mut self, player_index: usize, slot_index: usize) {
        let slot = &mut self.players[player_index].slots[slot_index];
        slot.count -= 1;
        if slot.count == 0 { *slot = InventorySlot::default(); }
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
        let Some(player) = self.players.iter().find(|player| player.player_slot == player_slot && player.alive) else { return; };
        let candidate = self.entities.iter().filter_map(|entity| {
            if !entity.alive || !matches!(entity.kind, SurvivalEntityKind::Spider { .. } | SurvivalEntityKind::Pigman { .. } | SurvivalEntityKind::Hound { .. }) { return None; }
            let dist = distance_sq(player.x, player.z, entity.x, entity.z);
            (dist <= 3.0 * 3.0).then_some((dist, entity.id))
        }).min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        if let Some((_, entity_id)) = candidate { self.attack_entity(player_slot, entity_id); }
    }

    fn attack_entity(&mut self, player_slot: u32, entity_id: u32) {
        let Some(player_index) = self.players.iter().position(|player| player.player_slot == player_slot && player.alive) else { return; };
        if self.players[player_index].attack_cooldown_s > 0.0 { return; }
        let Some(entity_index) = self.entities.iter().position(|entity| entity.id == entity_id && entity.alive
            && matches!(entity.kind, SurvivalEntityKind::Spider { .. } | SurvivalEntityKind::Pigman { .. } | SurvivalEntityKind::Hound { .. })) else { return; };
        let player_pos = (self.players[player_index].x, self.players[player_index].z);
        if distance_sq(player_pos.0, player_pos.1, self.entities[entity_index].x, self.entities[entity_index].z) > 3.0 * 3.0 { return; }
        let damage = item_damage(self.players[player_index].hands.item);
        if damage <= 0.0 { return; }
        let attacker = self.players[player_index].hands.item;
        if self.players[player_index].hands.item != ItemKind::None {
            self.players[player_index].hands.uses = self.players[player_index].hands.uses.saturating_sub(1);
            if self.players[player_index].hands.uses == 0 { self.players[player_index].hands = InventorySlot::default(); }
        }
        self.players[player_index].attack_cooldown_s = crate::data::tuning::WILSON_ATTACK_PERIOD;
        match &mut self.entities[entity_index].kind {
            SurvivalEntityKind::Spider { brain } | SurvivalEntityKind::Pigman { brain } | SurvivalEntityKind::Hound { brain } => {
                brain.on_attacked(damage, player_pos);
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

    fn tick_perishables(&mut self, dt: f32) {
        if dt <= 0.0 { return; }
        for player in &mut self.players {
            for slot in player.slots.iter_mut().chain(std::iter::once(&mut player.hands)) {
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
        let phase = self.clock.phase();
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

            let (target, target_pos, target_alive, provoked) = if let Some((idx, tx, tz)) = hostile_mob_target {
                (MobTarget::HostileMob(idx), (tx, tz), true, true)
            } else if let Some((idx, tx, tz)) = player_target {
                (MobTarget::Player(idx), (tx, tz), true, false)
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
                        let entity = &mut self.entities[entity_index];
                        entity.x = (entity.x + dx * speed * dt).clamp(-118.0, 118.0);
                        entity.z = (entity.z + dz * speed * dt).clamp(-118.0, 118.0);
                    }
                    crate::ai::BrainAction::Attack { damage } => {
                        match target {
                            MobTarget::Player(target_index) => {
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
                                            brain.aggro = false;
                                            brain.state = crate::ai::StateGraph::Idle;
                                            brain.timer = 0.0;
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
        for code in 1..=13 {
            let recipe = craft_recipe_from_code(code).expect("all v0.6 recipe codes are assigned");
            let bit = 1u16 << (code - 1);
            let tier_ok = recipe.tech_tier() == crate::data::TechTier::None
                || near_lab || player.prototyped_mask & bit != 0;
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
        let mut result = Vec::with_capacity(self.players.len() + self.entities.len());
        for player in &self.players {
            if !player.alive { continue; }
            result.push(SurvivalNetEntity {
                entity_id: player.entity_id,
                x: player.x,
                z: player.z,
                prefab_id: 1,
                sg_and_facing: pack_sg_facing(player.anim_state, player.facing),
                hp_pct: percentage(player.health, tuning::WILSON_HEALTH),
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
            };
            result.push(SurvivalNetEntity { entity_id: entity.id, x: entity.x, z: entity.z, prefab_id, sg_and_facing: pack_sg_facing(anim, 0), hp_pct, light_intensity_u8: light });
        }
        result.sort_by_key(|entity| entity.entity_id);
        result
    }

    pub fn survival_digest(&self) -> [u8; 16] {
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
        | SurvivalCommand::CookpotInsert { player_slot, .. } => *player_slot,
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
        CraftRecipe::Campfire | CraftRecipe::ResearchLab | CraftRecipe::Firepit | CraftRecipe::Cookpot => ItemKind::None,
    }
}

fn craft_recipe_from_code(code: u8) -> Option<CraftRecipe> {
    match code {
        1 => Some(CraftRecipe::Axe), 2 => Some(CraftRecipe::Campfire), 3 => Some(CraftRecipe::Pickaxe),
        4 => Some(CraftRecipe::Torch), 5 => Some(CraftRecipe::ArmorGrass), 6 => Some(CraftRecipe::ResearchLab),
        7 => Some(CraftRecipe::Firepit), 8 => Some(CraftRecipe::Rope), 9 => Some(CraftRecipe::Boards),
        10 => Some(CraftRecipe::CutStone), 11 => Some(CraftRecipe::Spear), 12 => Some(CraftRecipe::ArmorWood),
        13 => Some(CraftRecipe::Cookpot), _ => None,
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
        0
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
    player.slots.iter().filter(|slot| slot.item == item).map(|slot| slot.count).sum::<u16>() >= count
}

fn has_all_items(player: &PlayerSurvivalState, ingredients: &[(ItemKind, u16)]) -> bool {
    ingredients.iter().all(|&(item, count)| has_item(player, item, count))
}

fn remove_items(player: &mut PlayerSurvivalState, ingredients: &[(ItemKind, u16)]) {
    for &(item, mut count) in ingredients {
        for slot in &mut player.slots {
            if slot.item != item || count == 0 { continue; }
            let removed = slot.count.min(count);
            slot.count -= removed;
            count -= removed;
            if slot.count == 0 { *slot = InventorySlot::default(); }
        }
    }
}

fn add_item(player: &mut PlayerSurvivalState, item: ItemKind, count: u16, uses: u16) -> u16 {
    if item == ItemKind::None || count == 0 { return count; }
    let max_stack = item.max_stack();
    let mut remaining = count;
    if item != ItemKind::Axe {
        for slot in &mut player.slots {
            if slot.item == item && slot.count < max_stack {
                let added = remaining.min(max_stack - slot.count);
                if perish_time(item).is_some() {
                    let old_count = u32::from(slot.count);
                    let new_count = u32::from(added);
                    let old_fresh = u32::from(slot.freshness_permille.min(1000));
                    let total = old_count + new_count;
                    slot.freshness_permille = ((old_count * old_fresh + new_count * 1000) / total) as u16;
                    slot.freshness_remainder *= (old_count as f32) / (total as f32);
                }
                slot.count += added;
                remaining -= added;
                if remaining == 0 { return 0; }
            }
        }
    }
    for slot in &mut player.slots {
        if slot.item == ItemKind::None {
            let added = remaining.min(max_stack);
            *slot = InventorySlot {
                item,
                count: added,
                uses: if matches!(item, ItemKind::Axe | ItemKind::Pickaxe | ItemKind::Spear | ItemKind::Torch | ItemKind::ArmorWood | ItemKind::ArmorGrass) { uses } else { 0 },
                freshness_permille: if perish_time(item).is_some() { 1000 } else { 0 },
                freshness_remainder: 0.0,
            };
            remaining -= added;
            if remaining == 0 { return 0; }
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
}
