//! Typed, pure-Rust item, recipe, food, combat, and tuning data for v0.6.

use serde::{Deserialize, Serialize};

use crate::survival::{self, ItemKind};

pub mod tuning {
    // v0.5-compatible entries.
    pub const UNARMED_DAMAGE: f32 = 10.0;
    pub const WILSON_ATTACK_PERIOD: f32 = 0.4;
    pub const SPEAR_DAMAGE: f32 = 34.0;
    pub const SPEAR_USES: f32 = 150.0;
    pub const AXE_DAMAGE: f32 = 27.2;
    pub const PICKAXE_USES: f32 = 33.0;
    pub const TORCH_DAMAGE: f32 = 17.0;
    pub const TORCH_FUEL: f32 = 75.0;

    pub const ARMORWOOD: f32 = 315.0;
    pub const ARMORWOOD_ABSORPTION: f32 = 0.8;
    pub const ARMORGRASS: f32 = 157.5;
    pub const ARMORGRASS_ABSORPTION: f32 = 0.6;

    pub const ROCKS_MINE: f32 = 6.0;
    pub const ROCKS_MINE_MED: f32 = 4.0;
    pub const ROCKS_MINE_LOW: f32 = 2.0;

    pub const SPIDER_HEALTH: f32 = 100.0;
    pub const SPIDER_DAMAGE: f32 = 20.0;
    pub const SPIDER_ATTACK_PERIOD: f32 = 3.0;
    pub const SPIDER_TARGET_DIST: f32 = 4.0;
    pub const SPIDER_WALK_SPEED: f32 = 3.0;
    pub const SPIDER_RUN_SPEED: f32 = 5.0;
    pub const SPIDER_INVESTIGATETARGET_DIST: f32 = 6.0;
    pub const SPIDERDEN_RELEASE_TIME: f32 = 5.0;
    pub const SPIDERDEN_REGEN_TIME: f32 = 90.0;

    pub const PIG_HEALTH: f32 = 250.0;
    pub const PIG_DAMAGE: f32 = 33.0;
    pub const PIG_ATTACK_PERIOD: f32 = 3.0;
    pub const PIG_TARGET_DIST: f32 = 16.0;
    pub const PIG_WALK_SPEED: f32 = 3.0;
    pub const PIG_RUN_SPEED: f32 = 5.0;

    pub const HOUND_HEALTH: f32 = 150.0;
    pub const HOUND_DAMAGE: f32 = 20.0;
    pub const HOUND_ATTACK_PERIOD: f32 = 2.0;
    pub const HOUND_SPEED: f32 = 10.0;
    pub const HOUND_TARGET_DIST: f32 = 20.0;

    pub const HEALING_TINY: f32 = 1.0;
    pub const HEALING_SMALL: f32 = 3.0;
    pub const HEALING_MEDSMALL: f32 = 8.0;
    pub const HEALING_MED: f32 = 20.0;
    pub const HEALING_MEDLARGE: f32 = 30.0;
    pub const HEALING_LARGE: f32 = 40.0;
    pub const HEALING_HUGE: f32 = 60.0;

    pub const CALORIES_TINY: f32 = 9.375;
    pub const CALORIES_SMALL: f32 = 12.5;
    pub const CALORIES_MEDSMALL: f32 = 18.75;
    pub const CALORIES_MED: f32 = 25.0;
    pub const CALORIES_LARGE: f32 = 37.5;
    pub const CALORIES_HUGE: f32 = 75.0;
    pub const CALORIES_SUPERHUGE: f32 = 150.0;

    pub const SANITY_SUPERTINY: f32 = 1.0;
    pub const SANITY_TINY: f32 = 5.0;
    pub const SANITY_SMALL: f32 = 10.0;
    pub const SANITY_MED: f32 = 15.0;
    pub const SANITY_MEDLARGE: f32 = 20.0;
    pub const SANITY_LARGE: f32 = 33.0;
    pub const SANITY_HUGE: f32 = 50.0;

    pub const PERISH_ONE_DAY: f32 = 480.0;
    pub const PERISH_SUPERFAST: f32 = 1440.0;
    pub const PERISH_FAST: f32 = 2880.0;
    pub const PERISH_MED: f32 = 4800.0;
    pub const PERISH_SLOW: f32 = 7200.0;
    pub const PERISH_PRESERVED: f32 = 9600.0;

    pub const FIREPIT_FUEL_START: f32 = 180.0;
    pub const FIREPIT_FUEL_MAX: f32 = 360.0;
    pub const BASE_COOK_TIME: f32 = 19.998;

    pub const STACK_SIZE_LARGEITEM: f32 = 10.0;
    pub const STACK_SIZE_MEDITEM: f32 = 20.0;
    pub const STACK_SIZE_SMALLITEM: f32 = 40.0;

    // Stage 6 (v1.0) tech prototyper & core station item oracle constants (exact Steam DST values).
    pub const MAGIC_PROTOTYPER_SPAWN_RABBIT_CHANCE: f64 = 0.1;
    pub const HAMBAT_DAMAGE: f32 = 59.5;
    pub const HAMBAT_USES: f32 = 100.0;
    pub const HAMBAT_MIN_DAMAGE_MODIFIER: f32 = 0.5;
    pub const ARMOR_FOOTBALLHAT: f32 = 315.0;
    pub const ARMOR_FOOTBALLHAT_ABSORPTION: f32 = 0.8;
    pub const ARMORMARBLE: f32 = 735.0;
    pub const ARMORMARBLE_ABSORPTION: f32 = 0.95;
    pub const ARMORMARBLE_SLOW: f32 = 0.7;
    pub const NIGHTSWORD_DAMAGE: f32 = 68.0;
    pub const NIGHTSWORD_USES: f32 = 100.0;
    pub const ARMOR_SANITY: f32 = 525.0;
    pub const ARMOR_SANITY_ABSORPTION: f32 = 0.95;
    pub const ARMOR_SANITY_DMG_AS_SANITY: f32 = 0.1;
    pub const TOPHAT_PERISHTIME: f32 = 3840.0;
    pub const TENT_USES: f32 = 15.0;
    pub const PERISH_FRIDGE_MULT: f32 = 0.5;
    pub const UMBRELLA_USES: f32 = 20.0;
    pub const PANFLUTE_USES: f32 = 10.0;
    pub const PANFLUTE_SLEEPRANGE: f32 = 15.0;
    pub const PANFLUTE_SLEEPTIME: f32 = 20.0;
}

pub use tuning::*;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoodTags {
    pub meat: f32,
    pub monster: f32,
    pub fruit: f32,
    pub veggie: f32,
    pub inedible: f32,
}

impl FoodTags {
    pub const NONE: Self = Self {
        meat: 0.0,
        monster: 0.0,
        fruit: 0.0,
        veggie: 0.0,
        inedible: 0.0,
    };
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoodDef {
    pub health: f32,
    pub hunger: f32,
    pub sanity: f32,
    pub perish_time_s: Option<f32>,
    pub tags: FoodTags,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeaponDef {
    pub damage: f32,
    pub uses: u16,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArmorDef {
    pub durability: f32,
    pub absorption: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ItemDef {
    pub kind: ItemKind,
    pub prefab_name: &'static str,
    pub max_stack: u16,
    pub food: Option<FoodDef>,
    pub weapon: Option<WeaponDef>,
    pub armor: Option<ArmorDef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum MobKind {
    Spider = 0,
    Pigman = 1,
    Hound = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MobHome {
    None,
    SpiderDen,
    PigHouse,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MobDef {
    pub kind: MobKind,
    pub health: f32,
    pub damage: f32,
    pub attack_period_s: f32,
    pub target_dist: f32,
    pub investigate_dist: Option<f32>,
    pub walk_speed: f32,
    pub run_speed: f32,
    pub home: MobHome,
}

pub const MOB_DEFS: [MobDef; 3] = [
    MobDef {
        kind: MobKind::Spider,
        health: tuning::SPIDER_HEALTH,
        damage: tuning::SPIDER_DAMAGE,
        attack_period_s: tuning::SPIDER_ATTACK_PERIOD,
        target_dist: tuning::SPIDER_TARGET_DIST,
        investigate_dist: Some(tuning::SPIDER_INVESTIGATETARGET_DIST),
        walk_speed: tuning::SPIDER_WALK_SPEED,
        run_speed: tuning::SPIDER_RUN_SPEED,
        home: MobHome::SpiderDen,
    },
    MobDef {
        kind: MobKind::Pigman,
        health: tuning::PIG_HEALTH,
        damage: tuning::PIG_DAMAGE,
        attack_period_s: tuning::PIG_ATTACK_PERIOD,
        target_dist: tuning::PIG_TARGET_DIST,
        investigate_dist: None,
        walk_speed: tuning::PIG_WALK_SPEED,
        run_speed: tuning::PIG_RUN_SPEED,
        home: MobHome::PigHouse,
    },
    MobDef {
        kind: MobKind::Hound,
        health: tuning::HOUND_HEALTH,
        damage: tuning::HOUND_DAMAGE,
        attack_period_s: tuning::HOUND_ATTACK_PERIOD,
        target_dist: tuning::HOUND_TARGET_DIST,
        investigate_dist: None,
        walk_speed: tuning::HOUND_SPEED,
        run_speed: tuning::HOUND_SPEED,
        home: MobHome::None,
    },
];

pub fn mob_def(kind: MobKind) -> MobDef {
    MOB_DEFS[kind as usize]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum TechTier {
    None = 0,
    ScienceOne = 1,
    ScienceTwo = 2,
    MagicOne = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum RecipeId {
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecipeOutput {
    Item(ItemKind),
    Structure(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecipeDef {
    pub id: RecipeId,
    pub output: RecipeOutput,
    pub ingredients: &'static [(ItemKind, u16)],
    pub tier: TechTier,
}

const AXE_INGREDIENTS: &[(ItemKind, u16)] = &[(ItemKind::Twigs, 1), (ItemKind::Flint, 1)];
const CAMPFIRE_INGREDIENTS: &[(ItemKind, u16)] = &[(ItemKind::CutGrass, 3), (ItemKind::Log, 2)];
const PICKAXE_INGREDIENTS: &[(ItemKind, u16)] = &[(ItemKind::Twigs, 2), (ItemKind::Flint, 2)];
const TORCH_INGREDIENTS: &[(ItemKind, u16)] = &[(ItemKind::CutGrass, 2), (ItemKind::Twigs, 2)];
const ARMOR_GRASS_INGREDIENTS: &[(ItemKind, u16)] =
    &[(ItemKind::CutGrass, 10), (ItemKind::Twigs, 2)];
const RESEARCH_LAB_INGREDIENTS: &[(ItemKind, u16)] = &[
    (ItemKind::GoldNugget, 1),
    (ItemKind::Log, 4),
    (ItemKind::Rocks, 4),
];
const FIREPIT_INGREDIENTS: &[(ItemKind, u16)] = &[(ItemKind::Log, 2), (ItemKind::Rocks, 12)];
const ROPE_INGREDIENTS: &[(ItemKind, u16)] = &[(ItemKind::CutGrass, 3)];
const BOARDS_INGREDIENTS: &[(ItemKind, u16)] = &[(ItemKind::Log, 4)];
const CUT_STONE_INGREDIENTS: &[(ItemKind, u16)] = &[(ItemKind::Rocks, 3)];
const SPEAR_INGREDIENTS: &[(ItemKind, u16)] = &[
    (ItemKind::Twigs, 2),
    (ItemKind::Rope, 1),
    (ItemKind::Flint, 1),
];
const ARMOR_WOOD_INGREDIENTS: &[(ItemKind, u16)] = &[(ItemKind::Log, 8), (ItemKind::Rope, 2)];
const COOKPOT_INGREDIENTS: &[(ItemKind, u16)] = &[
    (ItemKind::CutStone, 3),
    (ItemKind::Charcoal, 6),
    (ItemKind::Twigs, 6),
];

pub const RECIPES: [RecipeDef; 13] = [
    RecipeDef {
        id: RecipeId::Axe,
        output: RecipeOutput::Item(ItemKind::Axe),
        ingredients: AXE_INGREDIENTS,
        tier: TechTier::None,
    },
    RecipeDef {
        id: RecipeId::Campfire,
        output: RecipeOutput::Structure("campfire"),
        ingredients: CAMPFIRE_INGREDIENTS,
        tier: TechTier::None,
    },
    RecipeDef {
        id: RecipeId::Pickaxe,
        output: RecipeOutput::Item(ItemKind::Pickaxe),
        ingredients: PICKAXE_INGREDIENTS,
        tier: TechTier::None,
    },
    RecipeDef {
        id: RecipeId::Torch,
        output: RecipeOutput::Item(ItemKind::Torch),
        ingredients: TORCH_INGREDIENTS,
        tier: TechTier::None,
    },
    RecipeDef {
        id: RecipeId::ArmorGrass,
        output: RecipeOutput::Item(ItemKind::ArmorGrass),
        ingredients: ARMOR_GRASS_INGREDIENTS,
        tier: TechTier::None,
    },
    RecipeDef {
        id: RecipeId::ResearchLab,
        output: RecipeOutput::Structure("researchlab"),
        ingredients: RESEARCH_LAB_INGREDIENTS,
        tier: TechTier::None,
    },
    RecipeDef {
        id: RecipeId::Firepit,
        output: RecipeOutput::Structure("firepit"),
        ingredients: FIREPIT_INGREDIENTS,
        tier: TechTier::None,
    },
    RecipeDef {
        id: RecipeId::Rope,
        output: RecipeOutput::Item(ItemKind::Rope),
        ingredients: ROPE_INGREDIENTS,
        tier: TechTier::ScienceOne,
    },
    RecipeDef {
        id: RecipeId::Boards,
        output: RecipeOutput::Item(ItemKind::Boards),
        ingredients: BOARDS_INGREDIENTS,
        tier: TechTier::ScienceOne,
    },
    RecipeDef {
        id: RecipeId::CutStone,
        output: RecipeOutput::Item(ItemKind::CutStone),
        ingredients: CUT_STONE_INGREDIENTS,
        tier: TechTier::ScienceOne,
    },
    RecipeDef {
        id: RecipeId::Spear,
        output: RecipeOutput::Item(ItemKind::Spear),
        ingredients: SPEAR_INGREDIENTS,
        tier: TechTier::ScienceOne,
    },
    RecipeDef {
        id: RecipeId::ArmorWood,
        output: RecipeOutput::Item(ItemKind::ArmorWood),
        ingredients: ARMOR_WOOD_INGREDIENTS,
        tier: TechTier::ScienceOne,
    },
    RecipeDef {
        id: RecipeId::Cookpot,
        output: RecipeOutput::Structure("cookpot"),
        ingredients: COOKPOT_INGREDIENTS,
        tier: TechTier::ScienceOne,
    },
];

pub fn recipe_def(id: RecipeId) -> &'static RecipeDef {
    &RECIPES[id as usize - 1]
}

pub fn food_def(kind: ItemKind) -> Option<FoodDef> {
    item_def(kind).food
}

pub fn weapon_def(kind: ItemKind) -> Option<WeaponDef> {
    item_def(kind).weapon
}

pub fn armor_def(kind: ItemKind) -> Option<ArmorDef> {
    item_def(kind).armor
}

pub fn item_def(kind: ItemKind) -> ItemDef {
    use ItemKind as I;

    let mut def = ItemDef {
        kind,
        prefab_name: kind.prefab_name(),
        max_stack: kind.max_stack(),
        food: None,
        weapon: None,
        armor: None,
    };
    match kind {
        I::Axe => {
            def.weapon = Some(WeaponDef {
                damage: tuning::AXE_DAMAGE,
                uses: survival::tuning::AXE_USES,
            });
        }
        I::Pickaxe => {
            def.weapon = Some(WeaponDef {
                damage: tuning::AXE_DAMAGE,
                uses: tuning::PICKAXE_USES as u16,
            });
        }
        I::Torch => {
            def.weapon = Some(WeaponDef {
                damage: tuning::TORCH_DAMAGE,
                uses: tuning::TORCH_FUEL as u16,
            });
        }
        I::Spear => {
            def.weapon = Some(WeaponDef {
                damage: tuning::SPEAR_DAMAGE,
                uses: tuning::SPEAR_USES as u16,
            });
        }
        I::ArmorWood => {
            def.armor = Some(ArmorDef {
                durability: tuning::ARMORWOOD,
                absorption: tuning::ARMORWOOD_ABSORPTION,
            });
        }
        I::ArmorGrass => {
            def.armor = Some(ArmorDef {
                durability: tuning::ARMORGRASS,
                absorption: tuning::ARMORGRASS_ABSORPTION,
            });
        }
        I::Berries | I::BerriesCooked => {
            def.food = Some(FoodDef {
                health: 0.0,
                hunger: if kind == I::Berries {
                    tuning::CALORIES_TINY
                } else {
                    tuning::CALORIES_SMALL
                },
                sanity: 0.0,
                perish_time_s: Some(tuning::PERISH_FAST),
                tags: FoodTags {
                    fruit: 0.5,
                    ..FoodTags::NONE
                },
            });
        }
        I::Meat | I::CookedMeat => {
            def.food = Some(FoodDef {
                health: if kind == I::CookedMeat { 1.0 } else { -3.0 },
                hunger: tuning::CALORIES_MED,
                sanity: 0.0,
                perish_time_s: Some(tuning::PERISH_FAST),
                tags: FoodTags {
                    meat: 1.0,
                    ..FoodTags::NONE
                },
            });
        }
        I::MonsterMeat | I::CookedMonsterMeat => {
            def.food = Some(FoodDef {
                health: if kind == I::CookedMonsterMeat {
                    -3.0
                } else {
                    -20.0
                },
                hunger: tuning::CALORIES_MEDSMALL,
                sanity: -10.0,
                perish_time_s: Some(tuning::PERISH_FAST),
                tags: FoodTags {
                    meat: 1.0,
                    monster: 1.0,
                    ..FoodTags::NONE
                },
            });
        }
        I::Meatballs => {
            def.food = Some(prepared_food(3.0, 62.5, 5.0));
        }
        I::MeatyStew => {
            def.food = Some(prepared_food(12.0, 150.0, 5.0));
        }
        I::Ratatouille => {
            def.food = Some(prepared_food(3.0, 25.0, 5.0));
        }
        I::FistfulOfJam => {
            def.food = Some(prepared_food(3.0, 37.5, 5.0));
        }
        I::MonsterLasagna => {
            def.food = Some(prepared_food(-20.0, 37.5, -20.0));
        }
        I::WetGoop => {
            def.food = Some(prepared_food(0.0, 0.0, 0.0));
        }
        I::Carrot | I::CarrotCooked => {
            def.food = Some(FoodDef {
                health: if kind == I::CarrotCooked {
                    tuning::HEALING_SMALL
                } else {
                    tuning::HEALING_TINY
                },
                hunger: tuning::CALORIES_SMALL,
                sanity: 0.0,
                perish_time_s: Some(if kind == I::CarrotCooked {
                    tuning::PERISH_FAST
                } else {
                    tuning::PERISH_MED
                }),
                tags: FoodTags {
                    veggie: 1.0,
                    ..FoodTags::NONE
                },
            });
        }
        I::Seeds => {
            def.food = Some(FoodDef {
                health: 0.0,
                hunger: tuning::CALORIES_TINY * 0.5,
                sanity: 0.0,
                perish_time_s: Some(crate::climate::tuning::PERISH_SUPERSLOW as f32),
                tags: FoodTags::NONE,
            });
        }
        I::Umbrella => {
            def.weapon = Some(WeaponDef {
                damage: tuning::TORCH_DAMAGE,
                uses: crate::climate::tuning::UMBRELLA_USES as u16,
            });
        }
        I::Lightbulb => {
            def.food = Some(FoodDef {
                health: tuning::HEALING_TINY,
                hunger: tuning::CALORIES_TINY,
                sanity: 0.0,
                perish_time_s: Some(tuning::PERISH_FAST),
                tags: FoodTags::NONE,
            });
        }
        I::Wormlight => {
            def.food = Some(FoodDef {
                health: tuning::HEALING_MEDSMALL,
                hunger: tuning::CALORIES_MED,
                sanity: -tuning::SANITY_SMALL,
                perish_time_s: Some(tuning::PERISH_MED),
                tags: FoodTags {
                    fruit: 1.0,
                    ..FoodTags::NONE
                },
            });
        }
        I::BatWing => {
            def.food = Some(FoodDef {
                health: tuning::HEALING_SMALL,
                hunger: tuning::CALORIES_SMALL,
                sanity: -tuning::SANITY_SMALL,
                perish_time_s: Some(tuning::PERISH_FAST),
                tags: FoodTags {
                    meat: 0.5,
                    ..FoodTags::NONE
                },
            });
        }
        I::Lighter => {
            def.weapon = Some(WeaponDef {
                damage: crate::characters::tuning::LIGHTER_DAMAGE as f32,
                uses: crate::characters::tuning::LIGHTER_FUEL as u16,
            });
        }
        I::FootballHat => {
            def.armor = Some(ArmorDef {
                durability: tuning::ARMOR_FOOTBALLHAT,
                absorption: tuning::ARMOR_FOOTBALLHAT_ABSORPTION,
            });
        }
        I::HamBat => {
            def.weapon = Some(WeaponDef {
                damage: tuning::HAMBAT_DAMAGE,
                uses: tuning::HAMBAT_USES as u16,
            });
        }
        I::ArmorMarble => {
            def.armor = Some(ArmorDef {
                durability: tuning::ARMORMARBLE,
                absorption: tuning::ARMORMARBLE_ABSORPTION,
            });
        }
        I::NightSword => {
            def.weapon = Some(WeaponDef {
                damage: tuning::NIGHTSWORD_DAMAGE,
                uses: tuning::NIGHTSWORD_USES as u16,
            });
        }
        I::ArmorSanity => {
            def.armor = Some(ArmorDef {
                durability: tuning::ARMOR_SANITY,
                absorption: tuning::ARMOR_SANITY_ABSORPTION,
            });
        }
        I::None
        | I::Twigs
        | I::CutGrass
        | I::Flint
        | I::Log
        | I::Pinecone
        | I::Rocks
        | I::GoldNugget
        | I::Rope
        | I::Boards
        | I::CutStone
        | I::Silk
        | I::SpiderGland
        | I::Charcoal
        | I::SpoiledFood
        | I::WinterHat
        | I::BeefaloHat
        | I::EarmuffsHat
        | I::StrawHat
        | I::RainHat
        | I::RainCoat
        | I::HeatRock
        | I::Backpack
        | I::Poop
        | I::BeefaloWool
        | I::PigSkin
        | I::Houndstooth
        | I::DeerclopsEyeball
        | I::BeargerFur
        | I::Reviver
        | I::RedGem
        | I::BlueGem
        | I::Lantern
        | I::MinerHat
        | I::Guano
        | I::Nitre
        | I::Marble
        | I::AbigailFlower
        | I::Gears
        | I::BookHorticulture
        | I::ElectricalDoodad
        | I::TopHat
        | I::PanFlute
        | I::LivingLog
        | I::NightmareFuel
        | I::Papyrus
        | I::CutReeds
        | I::Mandrake
        | I::Rabbit => {}
    }
    def
}

fn prepared_food(health: f32, hunger: f32, sanity: f32) -> FoodDef {
    FoodDef {
        health,
        hunger,
        sanity,
        perish_time_s: Some(tuning::PERISH_MED),
        tags: FoodTags::NONE,
    }
}

/// Returns the 22 v0.5 entries and 46 selected v0.6 additions, without duplicate keys.
pub fn v06_tuning_entries() -> Vec<(&'static str, f64)> {
    let mut entries = survival::tuning::engine_tuning_entries().to_vec();
    entries.extend([
        ("UNARMED_DAMAGE", f64::from(tuning::UNARMED_DAMAGE)),
        (
            "WILSON_ATTACK_PERIOD",
            f64::from(tuning::WILSON_ATTACK_PERIOD),
        ),
        ("SPEAR_DAMAGE", f64::from(tuning::SPEAR_DAMAGE)),
        ("SPEAR_USES", f64::from(tuning::SPEAR_USES)),
        ("AXE_DAMAGE", f64::from(tuning::AXE_DAMAGE)),
        // AXE_USES is already present in the v0.5 baseline above.
        ("PICKAXE_USES", f64::from(tuning::PICKAXE_USES)),
        ("TORCH_DAMAGE", f64::from(tuning::TORCH_DAMAGE)),
        ("TORCH_FUEL", f64::from(tuning::TORCH_FUEL)),
        ("ARMORWOOD", f64::from(tuning::ARMORWOOD)),
        (
            "ARMORWOOD_ABSORPTION",
            f64::from(tuning::ARMORWOOD_ABSORPTION),
        ),
        ("ARMORGRASS", f64::from(tuning::ARMORGRASS)),
        (
            "ARMORGRASS_ABSORPTION",
            f64::from(tuning::ARMORGRASS_ABSORPTION),
        ),
        ("ROCKS_MINE", f64::from(tuning::ROCKS_MINE)),
        ("ROCKS_MINE_MED", f64::from(tuning::ROCKS_MINE_MED)),
        ("ROCKS_MINE_LOW", f64::from(tuning::ROCKS_MINE_LOW)),
        ("SPIDER_HEALTH", f64::from(tuning::SPIDER_HEALTH)),
        ("SPIDER_DAMAGE", f64::from(tuning::SPIDER_DAMAGE)),
        (
            "SPIDER_ATTACK_PERIOD",
            f64::from(tuning::SPIDER_ATTACK_PERIOD),
        ),
        ("SPIDER_TARGET_DIST", f64::from(tuning::SPIDER_TARGET_DIST)),
        ("SPIDER_WALK_SPEED", f64::from(tuning::SPIDER_WALK_SPEED)),
        ("SPIDER_RUN_SPEED", f64::from(tuning::SPIDER_RUN_SPEED)),
        (
            "SPIDER_INVESTIGATETARGET_DIST",
            f64::from(tuning::SPIDER_INVESTIGATETARGET_DIST),
        ),
        (
            "SPIDERDEN_RELEASE_TIME",
            f64::from(tuning::SPIDERDEN_RELEASE_TIME),
        ),
        (
            "SPIDERDEN_REGEN_TIME",
            f64::from(tuning::SPIDERDEN_REGEN_TIME),
        ),
        ("PIG_HEALTH", f64::from(tuning::PIG_HEALTH)),
        ("PIG_DAMAGE", f64::from(tuning::PIG_DAMAGE)),
        ("PIG_ATTACK_PERIOD", f64::from(tuning::PIG_ATTACK_PERIOD)),
        ("PIG_TARGET_DIST", f64::from(tuning::PIG_TARGET_DIST)),
        ("PIG_WALK_SPEED", f64::from(tuning::PIG_WALK_SPEED)),
        ("PIG_RUN_SPEED", f64::from(tuning::PIG_RUN_SPEED)),
        ("HOUND_HEALTH", f64::from(tuning::HOUND_HEALTH)),
        ("HOUND_DAMAGE", f64::from(tuning::HOUND_DAMAGE)),
        (
            "HOUND_ATTACK_PERIOD",
            f64::from(tuning::HOUND_ATTACK_PERIOD),
        ),
        ("HOUND_SPEED", f64::from(tuning::HOUND_SPEED)),
        ("HOUND_TARGET_DIST", f64::from(tuning::HOUND_TARGET_DIST)),
        ("HEALING_MED", f64::from(tuning::HEALING_MED)),
        ("SANITY_MED", f64::from(tuning::SANITY_MED)),
        ("PERISH_ONE_DAY", f64::from(tuning::PERISH_ONE_DAY)),
        ("PERISH_FAST", f64::from(tuning::PERISH_FAST)),
        ("PERISH_MED", f64::from(tuning::PERISH_MED)),
        ("PERISH_SLOW", f64::from(tuning::PERISH_SLOW)),
        ("FIREPIT_FUEL_START", f64::from(tuning::FIREPIT_FUEL_START)),
        ("FIREPIT_FUEL_MAX", f64::from(tuning::FIREPIT_FUEL_MAX)),
        ("BASE_COOK_TIME", f64::from(tuning::BASE_COOK_TIME)),
        ("CALORIES_MED", f64::from(tuning::CALORIES_MED)),
        ("HEALING_SMALL", f64::from(tuning::HEALING_SMALL)),
    ]);
    entries
}

/// Returns all verified Stage 3 oracle tuning entries: all 68 v0.6 entries (22 v0.5 baseline +
/// 46 v0.6 combat/AI/tech keys) merged and deduplicated with all 99 new Stage 3 climate/farming
/// keys from [`crate::climate::tuning::v07_oracle_tuning_entries`] (`>= 121` exact oracle keys;
/// strictly excludes derived constants like `OVERHEAT_KILL_TIME`).
pub fn v07_tuning_entries() -> Vec<(&'static str, f64)> {
    let mut entries = v06_tuning_entries();
    let mut seen: std::collections::HashSet<&'static str> =
        entries.iter().map(|(k, _)| *k).collect();
    for (key, value) in crate::climate::tuning::v07_oracle_tuning_entries() {
        if seen.insert(key) {
            entries.push((key, value));
        }
    }
    entries
}

/// Returns all 55 verified official Steam DST Stage 4 oracle tuning constants from
/// [`crate::bosses::v08_oracle_tuning_entries`] matching `docs/V08_SPEC.md` §1 and
/// `tools/v08_e2e_verify.py`.
pub fn v08_tuning_entries() -> Vec<(&'static str, f64)> {
    crate::bosses::v08_oracle_tuning_entries()
}

/// Returns all 72 verified official Steam DST Stage 5 cave oracle tuning constants from
/// [`crate::caves::v09_tuning_entries`] matching `docs/V09_SPEC.md` §1 and
/// `tools/v09_e2e_verify.py` (strictly excluding non-oracle engine defaults).
pub fn v09_tuning_entries() -> Vec<(&'static str, f64)> {
    crate::caves::v09_tuning_entries()
}

/// Returns the exact 91 official Steam DST Stage 6 (`v1.0`) oracle tuning constants specified in
/// `docs/V10_SPEC.md` §1 and verified by `tools/v10_e2e_verify.py` (`67` playable character
/// constants + `24` tech prototyper & station item constants).
pub fn v10_tuning_entries() -> Vec<(&'static str, f64)> {
    use crate::characters::tuning as ct;
    vec![
        // Wilson (7)
        ("WILSON_HEALTH", ct::WILSON_HEALTH),
        ("WILSON_HUNGER", ct::WILSON_HUNGER),
        ("WILSON_SANITY", ct::WILSON_SANITY),
        ("WILSON_HUNGER_RATE", ct::WILSON_HUNGER_RATE),
        ("WILSON_WALK_SPEED", ct::WILSON_WALK_SPEED),
        ("WILSON_RUN_SPEED", ct::WILSON_RUN_SPEED),
        ("WILSON_ATTACK_PERIOD", ct::WILSON_ATTACK_PERIOD),
        // Willow (9)
        ("WILLOW_HEALTH", ct::WILLOW_HEALTH),
        ("WILLOW_HUNGER", ct::WILLOW_HUNGER),
        ("WILLOW_SANITY", ct::WILLOW_SANITY),
        ("WILLOW_SANITY_MODIFIER", ct::WILLOW_SANITY_MODIFIER),
        ("WILLOW_FIRE_DAMAGE", ct::WILLOW_FIRE_DAMAGE),
        ("WILLOW_LIGHTFIRE_SANITY_THRESH", ct::WILLOW_LIGHTFIRE_SANITY_THRESH),
        ("WILLOW_CAMPFIRE_FUEL_MULT", ct::WILLOW_CAMPFIRE_FUEL_MULT),
        ("LIGHTER_FUEL", ct::LIGHTER_FUEL),
        ("LIGHTER_DAMAGE", ct::LIGHTER_DAMAGE),
        // Wolfgang (22)
        ("WOLFGANG_HEALTH", ct::WOLFGANG_HEALTH),
        ("WOLFGANG_HEALTH_MIGHTY", ct::WOLFGANG_HEALTH_MIGHTY),
        ("WOLFGANG_HEALTH_NORMAL", ct::WOLFGANG_HEALTH_NORMAL),
        ("WOLFGANG_HEALTH_WIMPY", ct::WOLFGANG_HEALTH_WIMPY),
        ("WOLFGANG_HUNGER", ct::WOLFGANG_HUNGER),
        ("WOLFGANG_START_HUNGER", ct::WOLFGANG_START_HUNGER),
        ("WOLFGANG_HUNGER_RATE_MULT_MIGHTY", ct::WOLFGANG_HUNGER_RATE_MULT_MIGHTY),
        ("WOLFGANG_HUNGER_RATE_MULT_NORMAL", ct::WOLFGANG_HUNGER_RATE_MULT_NORMAL),
        ("WOLFGANG_HUNGER_RATE_MULT_WIMPY", ct::WOLFGANG_HUNGER_RATE_MULT_WIMPY),
        ("WOLFGANG_SANITY", ct::WOLFGANG_SANITY),
        ("WOLFGANG_SANITY_DRAIN", ct::WOLFGANG_SANITY_DRAIN),
        ("WOLFGANG_SANITY_NIGHT_DRAIN", ct::WOLFGANG_SANITY_NIGHT_DRAIN),
        ("WOLFGANG_SANITY_NIGHT_DRAIN_SMALL", ct::WOLFGANG_SANITY_NIGHT_DRAIN_SMALL),
        ("WOLFGANG_ATTACKMULT_MIGHTY_MAX", ct::WOLFGANG_ATTACKMULT_MIGHTY_MAX),
        ("WOLFGANG_ATTACKMULT_MIGHTY_MIN", ct::WOLFGANG_ATTACKMULT_MIGHTY_MIN),
        ("WOLFGANG_ATTACKMULT_NORMAL", ct::WOLFGANG_ATTACKMULT_NORMAL),
        ("WOLFGANG_ATTACKMULT_WIMPY_MAX", ct::WOLFGANG_ATTACKMULT_WIMPY_MAX),
        ("WOLFGANG_ATTACKMULT_WIMPY_MIN", ct::WOLFGANG_ATTACKMULT_WIMPY_MIN),
        ("WOLFGANG_START_MIGHTY_THRESH", ct::WOLFGANG_START_MIGHTY_THRESH),
        ("WOLFGANG_END_MIGHTY_THRESH", ct::WOLFGANG_END_MIGHTY_THRESH),
        ("WOLFGANG_START_WIMPY_THRESH", ct::WOLFGANG_START_WIMPY_THRESH),
        ("WOLFGANG_END_WIMPY_THRESH", ct::WOLFGANG_END_WIMPY_THRESH),
        // Wendy (9)
        ("WENDY_HEALTH", ct::WENDY_HEALTH),
        ("WENDY_HUNGER", ct::WENDY_HUNGER),
        ("WENDY_SANITY", ct::WENDY_SANITY),
        ("WENDY_DAMAGE_MULT", ct::WENDY_DAMAGE_MULT),
        ("WENDY_SANITY_MULT", ct::WENDY_SANITY_MULT),
        ("ABIGAIL_HEALTH", ct::ABIGAIL_HEALTH),
        ("ABIGAIL_DAMAGE_PER_SECOND", ct::ABIGAIL_DAMAGE_PER_SECOND),
        ("ABIGAIL_DMG_PERIOD", ct::ABIGAIL_DMG_PERIOD),
        ("ABIGAIL_SPEED", ct::ABIGAIL_SPEED),
        // WX-78 (13)
        ("WX78_HEALTH", ct::WX78_HEALTH),
        ("WX78_HUNGER", ct::WX78_HUNGER),
        ("WX78_SANITY", ct::WX78_SANITY),
        ("WX78_MAX_HEALTH", ct::WX78_MAX_HEALTH),
        ("WX78_MAX_HUNGER", ct::WX78_MAX_HUNGER),
        ("WX78_MAX_SANITY", ct::WX78_MAX_SANITY),
        ("WX78_MIN_HEALTH", ct::WX78_MIN_HEALTH),
        ("WX78_MIN_HUNGER", ct::WX78_MIN_HUNGER),
        ("WX78_MIN_SANITY", ct::WX78_MIN_SANITY),
        ("WX78_RAIN_HURT_RATE", ct::WX78_RAIN_HURT_RATE),
        ("WX78_MAX_MOISTURE_DAMAGE", ct::WX78_MAX_MOISTURE_DAMAGE),
        ("WX78_MIN_MOISTURE_DAMAGE", ct::WX78_MIN_MOISTURE_DAMAGE),
        ("REPAIR_GEARS_HEALTH", ct::REPAIR_GEARS_HEALTH),
        // Wickerbottom (7)
        ("WICKERBOTTOM_HEALTH", ct::WICKERBOTTOM_HEALTH),
        ("WICKERBOTTOM_HUNGER", ct::WICKERBOTTOM_HUNGER),
        ("WICKERBOTTOM_SANITY", ct::WICKERBOTTOM_SANITY),
        ("WICKERBOTTOM_STALE_FOOD_HEALTH", ct::WICKERBOTTOM_STALE_FOOD_HEALTH),
        ("WICKERBOTTOM_STALE_FOOD_HUNGER", ct::WICKERBOTTOM_STALE_FOOD_HUNGER),
        ("WICKERBOTTOM_SPOILED_FOOD_HEALTH", ct::WICKERBOTTOM_SPOILED_FOOD_HEALTH),
        ("WICKERBOTTOM_SPOILED_FOOD_HUNGER", ct::WICKERBOTTOM_SPOILED_FOOD_HUNGER),
        // Tech Prototyper & Core Station Items (24)
        ("MAGIC_PROTOTYPER_SPAWN_RABBIT_CHANCE", tuning::MAGIC_PROTOTYPER_SPAWN_RABBIT_CHANCE),
        ("SANITY_MED", f64::from(tuning::SANITY_MED)),
        ("SANITY_LARGE", f64::from(tuning::SANITY_LARGE)),
        ("SANITY_HUGE", f64::from(tuning::SANITY_HUGE)),
        ("HAMBAT_DAMAGE", f64::from(tuning::HAMBAT_DAMAGE)),
        ("HAMBAT_USES", f64::from(tuning::HAMBAT_USES)),
        ("HAMBAT_MIN_DAMAGE_MODIFIER", f64::from(tuning::HAMBAT_MIN_DAMAGE_MODIFIER)),
        ("ARMOR_FOOTBALLHAT", f64::from(tuning::ARMOR_FOOTBALLHAT)),
        ("ARMOR_FOOTBALLHAT_ABSORPTION", f64::from(tuning::ARMOR_FOOTBALLHAT_ABSORPTION)),
        ("ARMORMARBLE", f64::from(tuning::ARMORMARBLE)),
        ("ARMORMARBLE_ABSORPTION", f64::from(tuning::ARMORMARBLE_ABSORPTION)),
        ("ARMORMARBLE_SLOW", f64::from(tuning::ARMORMARBLE_SLOW)),
        ("NIGHTSWORD_DAMAGE", f64::from(tuning::NIGHTSWORD_DAMAGE)),
        ("NIGHTSWORD_USES", f64::from(tuning::NIGHTSWORD_USES)),
        ("ARMOR_SANITY", f64::from(tuning::ARMOR_SANITY)),
        ("ARMOR_SANITY_ABSORPTION", f64::from(tuning::ARMOR_SANITY_ABSORPTION)),
        ("ARMOR_SANITY_DMG_AS_SANITY", f64::from(tuning::ARMOR_SANITY_DMG_AS_SANITY)),
        ("TOPHAT_PERISHTIME", f64::from(tuning::TOPHAT_PERISHTIME)),
        ("TENT_USES", f64::from(tuning::TENT_USES)),
        ("PERISH_FRIDGE_MULT", f64::from(tuning::PERISH_FRIDGE_MULT)),
        ("UMBRELLA_USES", f64::from(tuning::UMBRELLA_USES)),
        ("PANFLUTE_USES", f64::from(tuning::PANFLUTE_USES)),
        ("PANFLUTE_SLEEPRANGE", f64::from(tuning::PANFLUTE_SLEEPRANGE)),
        ("PANFLUTE_SLEEPTIME", f64::from(tuning::PANFLUTE_SLEEPTIME)),
    ]
}

pub fn evaluate_crockpot(ingredients: [ItemKind; 4]) -> (ItemKind, f32) {
    use ItemKind as I;

    let mut tags = FoodTags::NONE;
    for ingredient in ingredients {
        match ingredient {
            I::Meat | I::CookedMeat => tags.meat += 1.0,
            I::MonsterMeat | I::CookedMonsterMeat => {
                tags.meat += 1.0;
                tags.monster += 1.0;
            }
            I::Berries | I::BerriesCooked => tags.fruit += 0.5,
            I::Carrot | I::CarrotCooked => tags.veggie += 1.0,
            I::Twigs => tags.inedible += 1.0,
            _ => {}
        }
    }

    let (result, cook_time_multiplier) = if tags.monster >= 2.0 && tags.inedible == 0.0 {
        (I::MonsterLasagna, 0.5)
    } else if tags.meat >= 3.0 && tags.inedible == 0.0 {
        (I::MeatyStew, 0.75)
    } else if tags.meat > 0.0 && tags.inedible == 0.0 {
        (I::Meatballs, 0.75)
    } else if tags.fruit > 0.0 && tags.meat == 0.0 && tags.veggie == 0.0 && tags.inedible == 0.0 {
        (I::FistfulOfJam, 0.5)
    } else if tags.veggie > 0.0 && tags.meat == 0.0 && tags.inedible == 0.0 {
        (I::Ratatouille, 0.5)
    } else {
        (I::WetGoop, 0.25)
    };
    (result, tuning::BASE_COOK_TIME * cook_time_multiplier)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tuning_table_has_expected_size_and_v05_values() {
        let values = v06_tuning_entries();
        assert_eq!(values.len(), 68);
        let unique_keys: std::collections::HashSet<_> =
            values.iter().map(|(key, _)| *key).collect();
        assert_eq!(unique_keys.len(), 68);
        assert!(values.contains(&("AXE_USES", 100.0)));
        assert!(values.contains(&("HEALING_TINY", 1.0)));
        assert!(values.contains(&("CALORIES_TINY", 9.375)));
        assert!(values.contains(&("SPIDER_HEALTH", 100.0)));
        assert!(values.contains(&("BASE_COOK_TIME", f64::from(tuning::BASE_COOK_TIME))));
        assert!(values.contains(&("SANITY_MED", 15.0)));
        assert!(values.contains(&("FIREPIT_FUEL_MAX", 360.0)));
    }

    #[test]
    fn v07_tuning_table_contains_all_v05_baseline_and_99_stage3_keys() {
        let values = v07_tuning_entries();
        assert!(values.len() >= 121, "expected >= 121 entries, got {}", values.len());
        assert_eq!(values.len(), 167);
        let unique_keys: std::collections::HashSet<_> =
            values.iter().map(|(key, _)| *key).collect();
        assert_eq!(unique_keys.len(), values.len(), "v07_tuning_entries must not contain duplicates");
        assert!(
            !unique_keys.contains("OVERHEAT_KILL_TIME"),
            "derived OVERHEAT_KILL_TIME must not be in strict oracle list"
        );
        for (key, _) in survival::tuning::engine_tuning_entries() {
            assert!(unique_keys.contains(key), "missing v0.5 baseline key {key}");
        }
        for (key, _) in crate::climate::tuning::v07_oracle_tuning_entries() {
            assert!(unique_keys.contains(key), "missing Stage 3 key {key}");
        }
    }

    #[test]
    fn v08_tuning_table_exports_55_unique_finite_stage4_oracle_keys() {
        let values = v08_tuning_entries();
        assert_eq!(values.len(), 55, "expected exact 55 Stage 4 oracle constants");
        let mut seen = std::collections::HashSet::new();
        for &(key, val) in &values {
            assert!(seen.insert(key), "duplicate Stage 4 oracle key {key}");
            assert!(val.is_finite(), "non-finite value for Stage 4 key {key}: {val}");
        }
        assert_eq!(seen.len(), 55);
        assert!(values.contains(&("DEERCLOPS_HEALTH", 4000.0)));
        assert!(values.contains(&("BEARGER_HEALTH", 6000.0)));
        assert!(values.contains(&("HOUND_HEALTH", 150.0)));
        assert!(values.contains(&("REVIVE_CORPSE_ACTION_TIME", 6.0)));
        assert!(values.contains(&("SANITY_AURA_SEACH_RANGE", 20.0)));
        assert!(values.contains(&("FREEZING_KILL_TIME", 120.0)));
    }

    #[test]
    fn v09_tuning_table_exports_72_unique_finite_stage5_oracle_keys() {
        let values = v09_tuning_entries();
        assert!(
            values.len() >= 33,
            "expected >= 33 Stage 5 oracle constants, got {}",
            values.len()
        );
        assert_eq!(values.len(), 72, "expected exact 72 Stage 5 oracle constants");
        let mut seen = std::collections::HashSet::new();
        for &(key, val) in &values {
            assert!(seen.insert(key), "duplicate Stage 5 oracle key {key}");
            assert!(val.is_finite(), "non-finite value for Stage 5 key {key}: {val}");
        }
        assert_eq!(seen.len(), 72);
        assert!(values.contains(&("LANTERN_LIGHTTIME", 468.0)));
        assert!(values.contains(&("MINERHAT_LIGHTTIME", 468.0)));
        assert!(values.contains(&("BAT_HEALTH", 50.0)));
        assert!(values.contains(&("WORM_HEALTH", 900.0)));
        assert!(values.contains(&("MONKEY_HEALTH", 125.0)));
        assert!(values.contains(&("CAVES_TEMP_MULT", 0.6)));
        assert!(values.contains(&("CAVE_LIGHT_WAKE_TIME", 4.0)));
        for forbidden in [
            "LIGHTBULB_LIGHTTIME",
            "PERISH_CAVE_LIGHT_MULT",
            "QUAKING_COOLDOWN",
            "QUAKING_TIME",
            "QUAKE_DURATION",
            "WORM_WALK_SPEED",
            "MONKEY_WALK_SPEED",
            "MONKEY_RUN_SPEED",
        ] {
        assert!(
            !seen.contains(forbidden),
            "non-oracle engine default {forbidden} must not appear in v09_tuning_entries()"
        );
        }
    }

    #[test]
    fn v10_tuning_table_exports_91_unique_finite_stage6_oracle_keys() {
        let values = v10_tuning_entries();
        assert_eq!(values.len(), 91, "expected exact 91 Stage 6 oracle constants");
        let mut seen = std::collections::HashSet::new();
        for &(key, val) in &values {
            assert!(seen.insert(key), "duplicate Stage 6 oracle key {key}");
            assert!(val.is_finite(), "non-finite value for Stage 6 key {key}: {val}");
        }
        assert_eq!(seen.len(), 91);
        assert!(values.contains(&("WILSON_HEALTH", 150.0)));
        assert!(values.contains(&("WILLOW_SANITY", 120.0)));
        assert!(values.contains(&("WOLFGANG_HEALTH_MIGHTY", 300.0)));
        assert!(values.contains(&("ABIGAIL_HEALTH", 600.0)));
        assert!(values.contains(&("WX78_MIN_HEALTH", 150.0)));
        assert!(values.contains(&("WX78_MAX_HEALTH", 400.0)));
        assert!(values.contains(&("WICKERBOTTOM_SANITY", 250.0)));
        assert!(values.contains(&("MAGIC_PROTOTYPER_SPAWN_RABBIT_CHANCE", 0.1)));
        assert!(values.contains(&("HAMBAT_DAMAGE", 59.5)));
        assert!(values.contains(&("NIGHTSWORD_DAMAGE", 68.0)));
        assert!(values.contains(&("PANFLUTE_SLEEPTIME", 20.0)));
    }

    #[test]
    fn crockpot_priority_and_twigs_match_spec() {
        assert_eq!(
            evaluate_crockpot([
                ItemKind::MonsterMeat,
                ItemKind::MonsterMeat,
                ItemKind::Berries,
                ItemKind::None,
            ]),
            (ItemKind::MonsterLasagna, tuning::BASE_COOK_TIME * 0.5)
        );
        assert_eq!(
            evaluate_crockpot([
                ItemKind::Meat,
                ItemKind::Meat,
                ItemKind::Meat,
                ItemKind::Berries,
            ]),
            (ItemKind::MeatyStew, tuning::BASE_COOK_TIME * 0.75)
        );
        assert_eq!(
            evaluate_crockpot([
                ItemKind::Meat,
                ItemKind::Berries,
                ItemKind::Berries,
                ItemKind::None,
            ]),
            (ItemKind::Meatballs, tuning::BASE_COOK_TIME * 0.75)
        );
        assert_eq!(
            evaluate_crockpot([
                ItemKind::Berries,
                ItemKind::Berries,
                ItemKind::None,
                ItemKind::None,
            ]),
            (ItemKind::FistfulOfJam, tuning::BASE_COOK_TIME * 0.5)
        );
        assert_eq!(
            evaluate_crockpot([
                ItemKind::Meat,
                ItemKind::Twigs,
                ItemKind::None,
                ItemKind::None,
            ]),
            (ItemKind::WetGoop, tuning::BASE_COOK_TIME * 0.25)
        );
    }
}
