//! Complete 81-recipe pure-Rust DST Crockpot cooking engine.
//!
//! Covers all 68 vanilla recipes, 11 Warly portable crockpot recipes, and 2 nonfood recipes,
//! verified verbatim against `.cache/dst_oracle/preparedfoods_full.json`.
//! Zero Lua, zero global RNG, 100% deterministic.

use crate::digest::{DigestHasher, WorldDigest};
use serde::{Deserialize, Serialize};

/// Total recipe count in the DST crockpot registry (68 vanilla + 11 Warly + 2 nonfood).
pub const TOTAL_RECIPE_COUNT: usize = 81;
/// Vanilla crockpot dish count.
pub const VANILLA_RECIPE_COUNT: usize = 68;
/// Warly portable crockpot-only dish count.
pub const WARLY_RECIPE_COUNT: usize = 11;
/// Nonfood crockpot recipe count (`batnosehat`, `dustmeringue`).
pub const NONFOOD_RECIPE_COUNT: usize = 2;

/// Source table for a crockpot recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RecipeSource {
    Vanilla,
    WarlyPortable,
    NonFood,
}

/// Official DST `FOODTYPE` classification for prepared dishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DishFoodType {
    Veggie,
    Meat,
    Goodies,
    Roughage,
    Elemental,
    None,
}

impl DishFoodType {
    pub const fn as_oracle_str(self) -> Option<&'static str> {
        match self {
            Self::Veggie => Some("VEGGIE"),
            Self::Meat => Some("MEAT"),
            Self::Goodies => Some("GOODIES"),
            Self::Roughage => Some("ROUGHAGE"),
            Self::Elemental => Some("ELEMENTAL"),
            Self::None => None,
        }
    }
}

/// Full 15-tag DST ingredient food-tag vector.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct IngredientTags {
    pub meat: f32,
    pub veggie: f32,
    pub fruit: f32,
    pub egg: f32,
    pub sweetener: f32,
    pub dairy: f32,
    pub fish: f32,
    pub monster: f32,
    pub inedible: f32,
    pub frozen: f32,
    pub fat: f32,
    pub magic: f32,
    pub decoration: f32,
    pub seed: f32,
    pub precooked: f32,
}

impl IngredientTags {
    pub const fn zero() -> Self {
        Self {
            meat: 0.0,
            veggie: 0.0,
            fruit: 0.0,
            egg: 0.0,
            sweetener: 0.0,
            dairy: 0.0,
            fish: 0.0,
            monster: 0.0,
            inedible: 0.0,
            frozen: 0.0,
            fat: 0.0,
            magic: 0.0,
            decoration: 0.0,
            seed: 0.0,
            precooked: 0.0,
        }
    }

    pub fn add(&mut self, other: &Self) {
        self.meat += other.meat;
        self.veggie += other.veggie;
        self.fruit += other.fruit;
        self.egg += other.egg;
        self.sweetener += other.sweetener;
        self.dairy += other.dairy;
        self.fish += other.fish;
        self.monster += other.monster;
        self.inedible += other.inedible;
        self.frozen += other.frozen;
        self.fat += other.fat;
        self.magic += other.magic;
        self.decoration += other.decoration;
        self.seed += other.seed;
        self.precooked += other.precooked;
    }

    pub fn get(&self, tag: &str) -> f32 {
        match tag {
            "meat" => self.meat,
            "veggie" => self.veggie,
            "fruit" => self.fruit,
            "egg" => self.egg,
            "sweetener" => self.sweetener,
            "dairy" => self.dairy,
            "fish" => self.fish,
            "monster" => self.monster,
            "inedible" => self.inedible,
            "frozen" => self.frozen,
            "fat" => self.fat,
            "magic" => self.magic,
            "decoration" => self.decoration,
            "seed" => self.seed,
            "precooked" => self.precooked,
            _ => 0.0,
        }
    }
}

/// Ingredient metadata entry.
#[derive(Debug, Clone, Copy)]
pub struct IngredientDef {
    pub name: &'static str,
    pub tags: IngredientTags,
}

const fn t_meat(v: f32) -> IngredientTags {
    let mut t = IngredientTags::zero();
    t.meat = v;
    t
}
const fn t_meat_cooked(v: f32) -> IngredientTags {
    let mut t = IngredientTags::zero();
    t.meat = v;
    t.precooked = 1.0;
    t
}
const fn t_veggie(v: f32) -> IngredientTags {
    let mut t = IngredientTags::zero();
    t.veggie = v;
    t
}
const fn t_veggie_cooked(v: f32) -> IngredientTags {
    let mut t = IngredientTags::zero();
    t.veggie = v;
    t.precooked = 1.0;
    t
}
const fn t_fruit(v: f32) -> IngredientTags {
    let mut t = IngredientTags::zero();
    t.fruit = v;
    t
}
const fn t_fruit_cooked(v: f32) -> IngredientTags {
    let mut t = IngredientTags::zero();
    t.fruit = v;
    t.precooked = 1.0;
    t
}
const fn t_monster_meat(cooked: bool) -> IngredientTags {
    let mut t = IngredientTags::zero();
    t.meat = 1.0;
    t.monster = 1.0;
    if cooked {
        t.precooked = 1.0;
    }
    t
}
const fn t_fish(meat: f32, fish: f32, cooked: bool) -> IngredientTags {
    let mut t = IngredientTags::zero();
    t.meat = meat;
    t.fish = fish;
    if cooked {
        t.precooked = 1.0;
    }
    t
}
const fn t_egg(egg: f32, cooked: bool) -> IngredientTags {
    let mut t = IngredientTags::zero();
    t.egg = egg;
    if cooked {
        t.precooked = 1.0;
    }
    t
}
const fn t_sweetener(v: f32) -> IngredientTags {
    let mut t = IngredientTags::zero();
    t.sweetener = v;
    t
}
const fn t_dairy(dairy: f32, fat: f32) -> IngredientTags {
    let mut t = IngredientTags::zero();
    t.dairy = dairy;
    t.fat = fat;
    t
}
const fn t_inedible(v: f32) -> IngredientTags {
    let mut t = IngredientTags::zero();
    t.inedible = v;
    t
}
const fn t_frozen(v: f32) -> IngredientTags {
    let mut t = IngredientTags::zero();
    t.frozen = v;
    t
}
const fn t_seed(v: f32, cooked: bool) -> IngredientTags {
    let mut t = IngredientTags::zero();
    t.seed = v;
    if cooked {
        t.precooked = 1.0;
    }
    t
}
const fn t_magic_veggie() -> IngredientTags {
    let mut t = IngredientTags::zero();
    t.veggie = 1.0;
    t.magic = 1.0;
    t
}
const fn t_magic_inedible() -> IngredientTags {
    let mut t = IngredientTags::zero();
    t.magic = 1.0;
    t.inedible = 1.0;
    t
}
const fn t_decoration(v: f32) -> IngredientTags {
    let mut t = IngredientTags::zero();
    t.decoration = v;
    t
}
const fn t_durian(cooked: bool) -> IngredientTags {
    let mut t = IngredientTags::zero();
    t.fruit = 1.0;
    t.monster = 1.0;
    if cooked {
        t.precooked = 1.0;
    }
    t
}
const fn t_corn_fish() -> IngredientTags {
    let mut t = IngredientTags::zero();
    t.veggie = 1.0;
    t.fish = 0.5;
    t.meat = 0.5;
    t
}

/// Complete ingredient food-tag table (110+ raw, cooked, and dried DST ingredients).
pub const INGREDIENTS: &[IngredientDef] = &[
    // Meats
    IngredientDef { name: "meat", tags: t_meat(1.0) },
    IngredientDef { name: "cookedmeat", tags: t_meat_cooked(1.0) },
    IngredientDef { name: "meat_dried", tags: t_meat_cooked(1.0) },
    IngredientDef { name: "smallmeat", tags: t_meat(0.5) },
    IngredientDef { name: "cookedsmallmeat", tags: t_meat_cooked(0.5) },
    IngredientDef { name: "smallmeat_dried", tags: t_meat_cooked(0.5) },
    IngredientDef { name: "monstermeat", tags: t_monster_meat(false) },
    IngredientDef { name: "cookedmonstermeat", tags: t_monster_meat(true) },
    IngredientDef { name: "monstermeat_dried", tags: t_monster_meat(true) },
    IngredientDef { name: "drumstick", tags: t_meat(0.5) },
    IngredientDef { name: "drumstick_cooked", tags: t_meat_cooked(0.5) },
    IngredientDef { name: "froglegs", tags: t_meat(0.5) },
    IngredientDef { name: "froglegs_cooked", tags: t_meat_cooked(0.5) },
    IngredientDef { name: "batwing", tags: t_meat(0.5) },
    IngredientDef { name: "batwing_cooked", tags: t_meat_cooked(0.5) },
    IngredientDef { name: "batnose", tags: t_meat(0.5) },
    IngredientDef { name: "batnose_cooked", tags: t_meat_cooked(0.5) },
    IngredientDef { name: "mole", tags: t_meat(0.5) },
    IngredientDef { name: "plantmeat", tags: t_meat(1.0) },
    IngredientDef { name: "plantmeat_cooked", tags: t_meat_cooked(1.0) },
    IngredientDef { name: "trunk_summer", tags: t_meat(1.0) },
    IngredientDef { name: "trunk_winter", tags: t_meat(1.0) },
    IngredientDef { name: "trunk_cooked", tags: t_meat_cooked(1.0) },
    // Fish & seafood
    IngredientDef { name: "fish", tags: t_fish(0.5, 1.0, false) },
    IngredientDef { name: "fish_cooked", tags: t_fish(0.5, 1.0, true) },
    IngredientDef { name: "pondfish", tags: t_fish(0.5, 0.5, false) },
    IngredientDef { name: "fishmeat", tags: t_fish(1.0, 1.0, false) },
    IngredientDef { name: "fishmeat_cooked", tags: t_fish(1.0, 1.0, true) },
    IngredientDef { name: "fishmeat_small", tags: t_fish(0.5, 0.5, false) },
    IngredientDef { name: "fishmeat_small_cooked", tags: t_fish(0.5, 0.5, true) },
    IngredientDef { name: "eel", tags: t_fish(0.5, 1.0, false) },
    IngredientDef { name: "eel_cooked", tags: t_fish(0.5, 1.0, true) },
    IngredientDef { name: "pondeel", tags: t_fish(0.5, 1.0, false) },
    IngredientDef { name: "wobster_sheller_land", tags: t_fish(1.0, 1.0, false) },
    IngredientDef { name: "barnacle", tags: t_fish(0.25, 0.25, false) },
    IngredientDef { name: "barnacle_cooked", tags: t_fish(0.25, 0.25, true) },
    IngredientDef { name: "oceanfish_small_5_inv", tags: t_corn_fish() },
    IngredientDef { name: "oceanfish_medium_5_inv", tags: t_corn_fish() },
    // Eggs
    IngredientDef { name: "bird_egg", tags: t_egg(1.0, false) },
    IngredientDef { name: "bird_egg_cooked", tags: t_egg(1.0, true) },
    IngredientDef { name: "tallbirdegg", tags: t_egg(4.0, false) },
    IngredientDef { name: "tallbirdegg_cooked", tags: t_egg(4.0, true) },
    // Fruits
    IngredientDef { name: "berries", tags: t_fruit(0.5) },
    IngredientDef { name: "berries_cooked", tags: t_fruit_cooked(0.5) },
    IngredientDef { name: "berries_juicy", tags: t_fruit(0.5) },
    IngredientDef { name: "berries_juicy_cooked", tags: t_fruit_cooked(0.5) },
    IngredientDef { name: "dragonfruit", tags: t_fruit(1.0) },
    IngredientDef { name: "dragonfruit_cooked", tags: t_fruit_cooked(1.0) },
    IngredientDef { name: "pomegranate", tags: t_fruit(1.0) },
    IngredientDef { name: "pomegranate_cooked", tags: t_fruit_cooked(1.0) },
    IngredientDef { name: "watermelon", tags: t_fruit(1.0) },
    IngredientDef { name: "watermelon_cooked", tags: t_fruit_cooked(1.0) },
    IngredientDef { name: "cave_banana", tags: t_fruit(1.0) },
    IngredientDef { name: "cave_banana_cooked", tags: t_fruit_cooked(1.0) },
    IngredientDef { name: "durian", tags: t_durian(false) },
    IngredientDef { name: "durian_cooked", tags: t_durian(true) },
    IngredientDef { name: "fig", tags: t_fruit(0.5) },
    IngredientDef { name: "fig_cooked", tags: t_fruit_cooked(0.5) },
    IngredientDef { name: "wormlight", tags: t_fruit(1.0) },
    IngredientDef { name: "wormlight_lesser", tags: t_fruit(0.5) },
    // Veggies & fungi
    IngredientDef { name: "carrot", tags: t_veggie(1.0) },
    IngredientDef { name: "carrot_cooked", tags: t_veggie_cooked(1.0) },
    IngredientDef { name: "corn", tags: t_veggie(1.0) },
    IngredientDef { name: "corn_cooked", tags: t_veggie_cooked(1.0) },
    IngredientDef { name: "pumpkin", tags: t_veggie(1.0) },
    IngredientDef { name: "pumpkin_cooked", tags: t_veggie_cooked(1.0) },
    IngredientDef { name: "eggplant", tags: t_veggie(1.0) },
    IngredientDef { name: "eggplant_cooked", tags: t_veggie_cooked(1.0) },
    IngredientDef { name: "potato", tags: t_veggie(1.0) },
    IngredientDef { name: "potato_cooked", tags: t_veggie_cooked(1.0) },
    IngredientDef { name: "tomato", tags: t_veggie(1.0) },
    IngredientDef { name: "tomato_cooked", tags: t_veggie_cooked(1.0) },
    IngredientDef { name: "onion", tags: t_veggie(1.0) },
    IngredientDef { name: "onion_cooked", tags: t_veggie_cooked(1.0) },
    IngredientDef { name: "garlic", tags: t_veggie(1.0) },
    IngredientDef { name: "garlic_cooked", tags: t_veggie_cooked(1.0) },
    IngredientDef { name: "pepper", tags: t_veggie(1.0) },
    IngredientDef { name: "pepper_cooked", tags: t_veggie_cooked(1.0) },
    IngredientDef { name: "asparagus", tags: t_veggie(1.0) },
    IngredientDef { name: "asparagus_cooked", tags: t_veggie_cooked(1.0) },
    IngredientDef { name: "cactus_meat", tags: t_veggie(1.0) },
    IngredientDef { name: "cactus_meat_cooked", tags: t_veggie_cooked(1.0) },
    IngredientDef { name: "cactus_flower", tags: t_veggie(0.5) },
    IngredientDef { name: "rock_avocado_fruit_ripe", tags: t_veggie(1.0) },
    IngredientDef { name: "rock_avocado_fruit_ripe_cooked", tags: t_veggie_cooked(1.0) },
    IngredientDef { name: "red_cap", tags: t_veggie(0.5) },
    IngredientDef { name: "red_cap_cooked", tags: t_veggie_cooked(0.5) },
    IngredientDef { name: "green_cap", tags: t_veggie(0.5) },
    IngredientDef { name: "green_cap_cooked", tags: t_veggie_cooked(0.5) },
    IngredientDef { name: "blue_cap", tags: t_veggie(0.5) },
    IngredientDef { name: "blue_cap_cooked", tags: t_veggie_cooked(0.5) },
    IngredientDef { name: "moon_cap", tags: t_veggie(0.5) },
    IngredientDef { name: "moon_cap_cooked", tags: t_veggie_cooked(0.5) },
    IngredientDef { name: "kelp", tags: t_veggie(0.5) },
    IngredientDef { name: "kelp_cooked", tags: t_veggie_cooked(0.5) },
    IngredientDef { name: "kelp_dried", tags: t_veggie_cooked(0.5) },
    IngredientDef { name: "cutlichen", tags: t_veggie(1.0) },
    IngredientDef { name: "mandrake", tags: t_magic_veggie() },
    // Sweeteners, dairy, fat, frozen
    IngredientDef { name: "honey", tags: t_sweetener(1.0) },
    IngredientDef { name: "honeycomb", tags: t_sweetener(1.0) },
    IngredientDef { name: "royal_jelly", tags: t_sweetener(3.0) },
    IngredientDef { name: "butter", tags: t_dairy(1.0, 1.0) },
    IngredientDef { name: "goatmilk", tags: t_dairy(1.0, 0.0) },
    IngredientDef { name: "ice", tags: t_frozen(1.0) },
    // Seeds, inedibles, magic, decoration
    IngredientDef { name: "acorn", tags: t_seed(1.0, false) },
    IngredientDef { name: "acorn_cooked", tags: t_seed(1.0, true) },
    IngredientDef { name: "seeds", tags: t_seed(1.0, false) },
    IngredientDef { name: "seeds_cooked", tags: t_seed(1.0, true) },
    IngredientDef { name: "twigs", tags: t_inedible(1.0) },
    IngredientDef { name: "boneshard", tags: t_inedible(1.0) },
    IngredientDef { name: "lightninggoathorn", tags: t_inedible(1.0) },
    IngredientDef { name: "nightmarefuel", tags: t_magic_inedible() },
    IngredientDef { name: "butterflywings", tags: t_decoration(2.0) },
    IngredientDef { name: "moonbutterflywings", tags: t_decoration(2.0) },
    IngredientDef { name: "forgetmelots", tags: t_decoration(1.0) },
    IngredientDef { name: "forgetmelots_dried", tags: t_decoration(1.0) },
    IngredientDef { name: "refined_dust", tags: t_decoration(2.0) },
];

/// Look up food tags for an ingredient prefab name (case-insensitive, trimmed).
pub fn ingredient_tags(name: &str) -> Option<IngredientTags> {
    let key = name.trim();
    INGREDIENTS
        .iter()
        .find(|def| def.name.eq_ignore_ascii_case(key))
        .map(|def| def.tags)
}

/// Number of registered DST ingredients in the tag table.
pub const fn ingredient_count() -> usize {
    INGREDIENTS.len()
}

/// Precomputed crockpot slot summary passed to recipe predicates.
#[derive(Debug, Clone)]
pub struct PotContents<'a> {
    pub tags: IngredientTags,
    pub names: [&'a str; 4],
}

impl<'a> PotContents<'a> {
    pub fn from_ingredients(raw: [&'a str; 4]) -> Self {
        let mut tags = IngredientTags::zero();
        for item in raw {
            if let Some(item_tags) = ingredient_tags(item) {
                tags.add(&item_tags);
            }
        }
        Self { tags, names: raw }
    }

    #[inline]
    pub fn tag(&self, name: &str) -> f32 {
        self.tags.get(name)
    }

    #[inline]
    pub fn count(&self, name: &str) -> usize {
        self.names
            .iter()
            .filter(|n| n.trim().eq_ignore_ascii_case(name))
            .count()
    }

    #[inline]
    pub fn has(&self, name: &str) -> bool {
        self.count(name) > 0
    }

    #[inline]
    pub fn count_any(&self, names: &[&str]) -> usize {
        self.names
            .iter()
            .filter(|slot| {
                let s = slot.trim();
                names.iter().any(|cand| s.eq_ignore_ascii_case(cand))
            })
            .count()
    }
}

/// Static recipe definition matching DST `preparedfoods_full.json`.
#[derive(Clone, Copy)]
pub struct RecipeDef {
    pub name: &'static str,
    pub source: RecipeSource,
    pub warly_only: bool,
    pub hunger: f64,
    pub health: f64,
    pub sanity: f64,
    pub perishtime: Option<f64>,
    pub cooktime: f64,
    pub priority: i32,
    pub weight: f64,
    pub foodtype: DishFoodType,
    pub tags: &'static [&'static str],
    pub test: fn(&PotContents<'_>) -> bool,
}

/// All 81 DST crockpot recipes (68 vanilla + 11 Warly portable + 2 nonfood).
pub const ALL_RECIPES: [RecipeDef; TOTAL_RECIPE_COUNT] = [
    RecipeDef {
        name: "butterflymuffin",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 20.0,
        sanity: 5.0,
        perishtime: Some(7200.0),
        cooktime: 2.0,
        priority: 1,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &[],
        test: |p| (p.has("butterflywings") || p.has("moonbutterflywings")) && p.tag("meat") == 0.0 && p.tag("veggie") >= 0.5,
    },
    RecipeDef {
        name: "frogglebunwich",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 20.0,
        sanity: 5.0,
        perishtime: Some(7200.0),
        cooktime: 2.0,
        priority: 1,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| (p.has("froglegs") || p.has("froglegs_cooked")) && p.tag("veggie") >= 0.5,
    },
    RecipeDef {
        name: "taffy",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 25.0,
        health: -3.0,
        sanity: 15.0,
        perishtime: Some(7200.0),
        cooktime: 2.0,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Goodies,
        tags: &["honeyed"],
        test: |p| p.tag("sweetener") >= 3.0 && p.tag("meat") == 0.0,
    },
    RecipeDef {
        name: "pumpkincookie",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 0.0,
        sanity: 15.0,
        perishtime: Some(4800.0),
        cooktime: 2.0,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &["honeyed"],
        test: |p| (p.has("pumpkin") || p.has("pumpkin_cooked")) && p.tag("sweetener") >= 2.0,
    },
    RecipeDef {
        name: "stuffedeggplant",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 3.0,
        sanity: 5.0,
        perishtime: Some(7200.0),
        cooktime: 2.0,
        priority: 1,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &[],
        test: |p| (p.has("eggplant") || p.has("eggplant_cooked")) && p.tag("veggie") > 1.0,
    },
    RecipeDef {
        name: "fishsticks",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 40.0,
        sanity: 5.0,
        perishtime: Some(4800.0),
        cooktime: 2.0,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &["catfood"],
        test: |p| p.tag("fish") > 0.0 && p.has("twigs") && p.tag("inedible") > 0.0 && p.tag("inedible") <= 1.0,
    },
    RecipeDef {
        name: "honeynuggets",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 20.0,
        sanity: 5.0,
        perishtime: Some(7200.0),
        cooktime: 2.0,
        priority: 2,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &["honeyed"],
        test: |p| p.has("honey") && p.tag("meat") > 0.0 && p.tag("meat") <= 1.5 && p.tag("inedible") == 0.0,
    },
    RecipeDef {
        name: "honeyham",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 75.0,
        health: 30.0,
        sanity: 5.0,
        perishtime: Some(7200.0),
        cooktime: 2.0,
        priority: 2,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &["honeyed"],
        test: |p| p.has("honey") && p.tag("meat") > 1.5 && p.tag("inedible") == 0.0,
    },
    RecipeDef {
        name: "dragonpie",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 75.0,
        health: 40.0,
        sanity: 5.0,
        perishtime: Some(7200.0),
        cooktime: 2.0,
        priority: 1,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &[],
        test: |p| (p.has("dragonfruit") || p.has("dragonfruit_cooked")) && p.tag("meat") == 0.0,
    },
    RecipeDef {
        name: "kabobs",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 3.0,
        sanity: 5.0,
        perishtime: Some(7200.0),
        cooktime: 2.0,
        priority: 5,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.tag("meat") > 0.0 && p.has("twigs") && p.tag("monster") <= 1.0 && p.tag("inedible") > 0.0 && p.tag("inedible") <= 1.0,
    },
    RecipeDef {
        name: "mandrakesoup",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 150.0,
        health: 100.0,
        sanity: 5.0,
        perishtime: Some(2880.0),
        cooktime: 3.0,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &[],
        test: |p| p.has("mandrake"),
    },
    RecipeDef {
        name: "baconeggs",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 75.0,
        health: 20.0,
        sanity: 5.0,
        perishtime: Some(9600.0),
        cooktime: 2.0,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.tag("egg") > 1.0 && p.tag("meat") > 1.0 && p.tag("veggie") == 0.0,
    },
    RecipeDef {
        name: "meatballs",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 62.5,
        health: 3.0,
        sanity: 5.0,
        perishtime: Some(4800.0),
        cooktime: 0.75,
        priority: -1,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.tag("meat") > 0.0 && p.tag("inedible") == 0.0,
    },
    RecipeDef {
        name: "bonestew",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 150.0,
        health: 12.0,
        sanity: 5.0,
        perishtime: Some(4800.0),
        cooktime: 0.75,
        priority: 0,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.tag("meat") >= 3.0 && p.tag("inedible") == 0.0,
    },
    RecipeDef {
        name: "perogies",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 40.0,
        sanity: 5.0,
        perishtime: Some(9600.0),
        cooktime: 1.0,
        priority: 5,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.tag("egg") > 0.0 && p.tag("meat") > 0.0 && p.tag("veggie") >= 0.5 && p.tag("inedible") == 0.0,
    },
    RecipeDef {
        name: "turkeydinner",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 75.0,
        health: 20.0,
        sanity: 5.0,
        perishtime: Some(2880.0),
        cooktime: 3.0,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.count("drumstick") > 1 && p.tag("meat") > 1.0 && (p.tag("veggie") >= 0.5 || p.tag("fruit") > 0.0),
    },
    RecipeDef {
        name: "ratatouille",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 25.0,
        health: 3.0,
        sanity: 5.0,
        perishtime: Some(7200.0),
        cooktime: 1.0,
        priority: 0,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &[],
        test: |p| p.tag("meat") == 0.0 && p.tag("veggie") >= 0.5 && p.tag("inedible") == 0.0,
    },
    RecipeDef {
        name: "jammypreserves",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 3.0,
        sanity: 5.0,
        perishtime: Some(7200.0),
        cooktime: 0.5,
        priority: 0,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &[],
        test: |p| p.tag("fruit") > 0.0 && p.tag("meat") == 0.0 && p.tag("veggie") == 0.0 && p.tag("inedible") == 0.0,
    },
    RecipeDef {
        name: "fruitmedley",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 25.0,
        health: 20.0,
        sanity: 5.0,
        perishtime: Some(2880.0),
        cooktime: 0.5,
        priority: 0,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &[],
        test: |p| p.tag("fruit") >= 3.0 && p.tag("meat") == 0.0 && p.tag("veggie") == 0.0,
    },
    RecipeDef {
        name: "fishtacos",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 20.0,
        sanity: 5.0,
        perishtime: Some(2880.0),
        cooktime: 0.5,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.tag("fish") > 0.0 && (p.has("corn") || p.has("corn_cooked") || p.has("oceanfish_small_5_inv") || p.has("oceanfish_medium_5_inv")),
    },
    RecipeDef {
        name: "waffles",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 60.0,
        sanity: 5.0,
        perishtime: Some(2880.0),
        cooktime: 0.5,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &[],
        test: |p| p.has("butter") && (p.has("berries") || p.has("berries_cooked") || p.has("berries_juicy") || p.has("berries_juicy_cooked")) && p.tag("egg") > 0.0,
    },
    RecipeDef {
        name: "monsterlasagna",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: -20.0,
        sanity: -20.0,
        perishtime: Some(2880.0),
        cooktime: 0.5,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &["monstermeat"],
        test: |p| p.tag("monster") >= 2.0 && p.tag("inedible") == 0.0,
    },
    RecipeDef {
        name: "powcake",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 0.0,
        health: -3.0,
        sanity: 0.0,
        perishtime: Some(9000000.0),
        cooktime: 0.5,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &["honeyed", "donotautopick"],
        test: |p| p.has("twigs") && p.has("honey") && (p.has("corn") || p.has("corn_cooked") || p.has("oceanfish_small_5_inv") || p.has("oceanfish_medium_5_inv")),
    },
    RecipeDef {
        name: "unagi",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 20.0,
        sanity: 5.0,
        perishtime: Some(4800.0),
        cooktime: 0.5,
        priority: 20,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| (p.has("cutlichen") || p.has("kelp") || p.has("kelp_cooked") || p.has("kelp_dried")) && (p.has("eel") || p.has("eel_cooked") || p.has("pondeel")),
    },
    RecipeDef {
        name: "wetgoop",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 0.0,
        health: 0.0,
        sanity: 0.0,
        perishtime: Some(2880.0),
        cooktime: 0.25,
        priority: -10,
        weight: 1.0,
        foodtype: DishFoodType::None,
        tags: &[],
        test: |_p| true,
    },
    RecipeDef {
        name: "flowersalad",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 12.5,
        health: 40.0,
        sanity: 5.0,
        perishtime: Some(2880.0),
        cooktime: 0.5,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &[],
        test: |p| p.has("cactus_flower") && p.tag("veggie") >= 2.0 && p.tag("meat") == 0.0 && p.tag("inedible") == 0.0 && p.tag("egg") == 0.0 && p.tag("sweetener") == 0.0 && p.tag("fruit") == 0.0,
    },
    RecipeDef {
        name: "icecream",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 25.0,
        health: 0.0,
        sanity: 50.0,
        perishtime: Some(1440.0),
        cooktime: 0.5,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Goodies,
        tags: &[],
        test: |p| p.tag("frozen") > 0.0 && p.tag("dairy") > 0.0 && p.tag("sweetener") > 0.0 && p.tag("meat") == 0.0 && p.tag("veggie") == 0.0 && p.tag("inedible") == 0.0 && p.tag("egg") == 0.0,
    },
    RecipeDef {
        name: "watermelonicle",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 12.5,
        health: 3.0,
        sanity: 20.0,
        perishtime: Some(1440.0),
        cooktime: 0.5,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &[],
        test: |p| p.has("watermelon") && p.tag("frozen") > 0.0 && p.has("twigs") && p.tag("meat") == 0.0 && p.tag("veggie") == 0.0 && p.tag("egg") == 0.0,
    },
    RecipeDef {
        name: "trailmix",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 12.5,
        health: 30.0,
        sanity: 5.0,
        perishtime: Some(7200.0),
        cooktime: 0.5,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &[],
        test: |p| (p.has("acorn") || p.has("acorn_cooked")) && p.tag("seed") >= 1.0 && (p.has("berries") || p.has("berries_cooked") || p.has("berries_juicy") || p.has("berries_juicy_cooked")) && p.tag("fruit") >= 1.0 && p.tag("meat") == 0.0 && p.tag("veggie") == 0.0 && p.tag("egg") == 0.0 && p.tag("dairy") == 0.0,
    },
    RecipeDef {
        name: "hotchili",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 20.0,
        sanity: 0.0,
        perishtime: Some(4800.0),
        cooktime: 0.5,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.tag("meat") >= 1.5 && p.tag("veggie") >= 1.5,
    },
    RecipeDef {
        name: "guacamole",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 20.0,
        sanity: 0.0,
        perishtime: Some(4800.0),
        cooktime: 0.5,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.has("mole") && (p.has("rock_avocado_fruit_ripe") || p.has("cactus_meat")) && p.tag("fruit") == 0.0,
    },
    RecipeDef {
        name: "jellybean",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 0.0,
        health: 2.0,
        sanity: 5.0,
        perishtime: None,
        cooktime: 2.5,
        priority: 12,
        weight: 1.0,
        foodtype: DishFoodType::Goodies,
        tags: &["honeyed"],
        test: |p| p.has("royal_jelly") && p.tag("inedible") == 0.0 && p.tag("monster") == 0.0,
    },
    RecipeDef {
        name: "potatotornado",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 3.0,
        sanity: 15.0,
        perishtime: Some(4800.0),
        cooktime: 0.75,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &[],
        test: |p| (p.has("potato") || p.has("potato_cooked")) && p.has("twigs") && p.tag("monster") <= 1.0 && p.tag("meat") == 0.0 && p.tag("inedible") > 0.0 && p.tag("inedible") <= 2.0,
    },
    RecipeDef {
        name: "mashedpotatoes",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 20.0,
        sanity: 33.0,
        perishtime: Some(7200.0),
        cooktime: 1.0,
        priority: 20,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &[],
        test: |p| (p.count("potato") > 1 || p.count("potato_cooked") > 1 || (p.has("potato") && p.has("potato_cooked"))) && (p.has("garlic") || p.has("garlic_cooked")) && p.tag("meat") == 0.0 && p.tag("inedible") == 0.0,
    },
    RecipeDef {
        name: "asparagussoup",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 18.75,
        health: 20.0,
        sanity: 5.0,
        perishtime: Some(7200.0),
        cooktime: 0.5,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &[],
        test: |p| (p.has("asparagus") || p.has("asparagus_cooked")) && p.tag("veggie") > 2.0 && p.tag("meat") == 0.0 && p.tag("inedible") == 0.0,
    },
    RecipeDef {
        name: "vegstinger",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 25.0,
        health: 3.0,
        sanity: 33.0,
        perishtime: Some(7200.0),
        cooktime: 0.5,
        priority: 15,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &["fooddrink"],
        test: |p| (p.has("asparagus") || p.has("asparagus_cooked") || p.has("tomato") || p.has("tomato_cooked")) && p.tag("veggie") > 2.0 && p.tag("frozen") > 0.0 && p.tag("meat") == 0.0 && p.tag("inedible") == 0.0 && p.tag("egg") == 0.0,
    },
    RecipeDef {
        name: "bananapop",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 12.5,
        health: 20.0,
        sanity: 33.0,
        perishtime: Some(1440.0),
        cooktime: 0.5,
        priority: 20,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &["monkeyqueenbribe"],
        test: |p| (p.has("cave_banana") || p.has("cave_banana_cooked")) && p.tag("frozen") > 0.0 && p.has("twigs") && p.tag("meat") == 0.0 && p.tag("fish") == 0.0,
    },
    RecipeDef {
        name: "frozenbananadaiquiri",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 18.75,
        health: 30.0,
        sanity: 15.0,
        perishtime: Some(7200.0),
        cooktime: 1.0,
        priority: 2,
        weight: 1.0,
        foodtype: DishFoodType::Goodies,
        tags: &["fooddrink", "monkeyqueenbribe"],
        test: |p| (p.has("cave_banana") || p.has("cave_banana_cooked")) && p.tag("frozen") >= 1.0 && p.tag("meat") == 0.0 && p.tag("fish") == 0.0,
    },
    RecipeDef {
        name: "bananajuice",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 25.0,
        health: 8.0,
        sanity: 33.0,
        perishtime: Some(7200.0),
        cooktime: 0.5,
        priority: 1,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &["fooddrink", "monkeyqueenbribe"],
        test: |p| p.count_any(&["cave_banana", "cave_banana_cooked"]) >= 2 && p.tag("meat") == 0.0 && p.tag("fish") == 0.0 && p.tag("monster") == 0.0,
    },
    RecipeDef {
        name: "ceviche",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 25.0,
        health: 20.0,
        sanity: 5.0,
        perishtime: Some(4800.0),
        cooktime: 0.5,
        priority: 20,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.tag("fish") >= 2.0 && p.tag("frozen") > 0.0 && p.tag("inedible") == 0.0 && p.tag("egg") == 0.0,
    },
    RecipeDef {
        name: "salsa",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 25.0,
        health: 3.0,
        sanity: 33.0,
        perishtime: Some(7200.0),
        cooktime: 0.5,
        priority: 20,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &[],
        test: |p| (p.has("tomato") || p.has("tomato_cooked")) && (p.has("onion") || p.has("onion_cooked")) && p.tag("meat") == 0.0 && p.tag("inedible") == 0.0 && p.tag("egg") == 0.0,
    },
    RecipeDef {
        name: "pepperpopper",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 25.0,
        health: 30.0,
        sanity: -5.0,
        perishtime: Some(7200.0),
        cooktime: 2.0,
        priority: 20,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| (p.has("pepper") || p.has("pepper_cooked")) && p.tag("meat") > 0.0 && p.tag("meat") <= 1.5 && p.tag("inedible") == 0.0,
    },
    RecipeDef {
        name: "californiaroll",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 20.0,
        sanity: 10.0,
        perishtime: Some(4800.0),
        cooktime: 0.5,
        priority: 20,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.count_any(&["kelp", "kelp_cooked", "kelp_dried"]) == 2 && p.tag("fish") >= 1.0,
    },
    RecipeDef {
        name: "seafoodgumbo",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 40.0,
        sanity: 20.0,
        perishtime: Some(4800.0),
        cooktime: 1.0,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.tag("fish") > 2.0,
    },
    RecipeDef {
        name: "surfnturf",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 60.0,
        sanity: 33.0,
        perishtime: Some(4800.0),
        cooktime: 1.0,
        priority: 30,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.tag("meat") >= 2.5 && p.tag("fish") >= 1.5 && p.tag("frozen") == 0.0,
    },
    RecipeDef {
        name: "lobsterbisque",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 25.0,
        health: 60.0,
        sanity: 10.0,
        perishtime: Some(4800.0),
        cooktime: 0.5,
        priority: 30,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.has("wobster_sheller_land") && p.tag("frozen") > 0.0,
    },
    RecipeDef {
        name: "lobsterdinner",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 60.0,
        sanity: 50.0,
        perishtime: Some(7200.0),
        cooktime: 1.0,
        priority: 25,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.has("wobster_sheller_land") && p.has("butter") && p.tag("meat") >= 1.0 && p.tag("fish") >= 1.0 && p.tag("frozen") == 0.0,
    },
    RecipeDef {
        name: "barnaclepita",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 20.0,
        sanity: 5.0,
        perishtime: Some(7200.0),
        cooktime: 2.0,
        priority: 25,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| (p.has("barnacle") || p.has("barnacle_cooked")) && p.tag("veggie") >= 0.5,
    },
    RecipeDef {
        name: "barnaclesushi",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 40.0,
        sanity: 15.0,
        perishtime: Some(4800.0),
        cooktime: 0.5,
        priority: 30,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| (p.has("barnacle") || p.has("barnacle_cooked")) && (p.has("kelp") || p.has("kelp_cooked")) && p.tag("egg") >= 1.0,
    },
    RecipeDef {
        name: "barnaclinguine",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 75.0,
        health: 30.0,
        sanity: 20.0,
        perishtime: Some(2880.0),
        cooktime: 2.0,
        priority: 30,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.count_any(&["barnacle", "barnacle_cooked"]) >= 2 && p.tag("veggie") >= 2.0,
    },
    RecipeDef {
        name: "barnaclestuffedfishhead",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 75.0,
        health: 20.0,
        sanity: 0.0,
        perishtime: Some(1440.0),
        cooktime: 2.0,
        priority: 26,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| (p.has("barnacle") || p.has("barnacle_cooked")) && p.tag("fish") >= 1.25,
    },
    RecipeDef {
        name: "leafloaf",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 8.0,
        sanity: 5.0,
        perishtime: Some(9600.0),
        cooktime: 2.0,
        priority: 25,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.count_any(&["plantmeat", "plantmeat_cooked"]) >= 2,
    },
    RecipeDef {
        name: "leafymeatburger",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 30.0,
        sanity: 33.0,
        perishtime: Some(2880.0),
        cooktime: 2.0,
        priority: 26,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| (p.has("plantmeat") || p.has("plantmeat_cooked")) && (p.has("onion") || p.has("onion_cooked")) && p.tag("veggie") >= 2.0,
    },
    RecipeDef {
        name: "leafymeatsouffle",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 0.0,
        sanity: 50.0,
        perishtime: Some(2880.0),
        cooktime: 2.0,
        priority: 50,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.count_any(&["plantmeat", "plantmeat_cooked"]) >= 2 && p.tag("sweetener") >= 2.0,
    },
    RecipeDef {
        name: "meatysalad",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 75.0,
        health: 40.0,
        sanity: 5.0,
        perishtime: Some(2880.0),
        cooktime: 2.0,
        priority: 25,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| (p.has("plantmeat") || p.has("plantmeat_cooked")) && p.tag("veggie") >= 3.0,
    },
    RecipeDef {
        name: "shroomcake",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 25.0,
        health: 0.0,
        sanity: 10.0,
        perishtime: Some(7200.0),
        cooktime: 1.0,
        priority: 30,
        weight: 1.0,
        foodtype: DishFoodType::Goodies,
        tags: &[],
        test: |p| p.has("moon_cap") && p.has("red_cap") && p.has("blue_cap") && p.has("green_cap"),
    },
    RecipeDef {
        name: "sweettea",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 0.0,
        health: 3.0,
        sanity: 15.0,
        perishtime: Some(1440.0),
        cooktime: 1.0,
        priority: 1,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &["honeyed", "fooddrink"],
        test: |p| (p.has("forgetmelots") || p.has("forgetmelots_dried")) && p.tag("sweetener") > 0.0 && p.tag("frozen") > 0.0 && p.tag("monster") == 0.0 && p.tag("veggie") == 0.0 && p.tag("meat") == 0.0 && p.tag("fish") == 0.0 && p.tag("egg") == 0.0 && p.tag("fat") == 0.0 && p.tag("dairy") == 0.0 && p.tag("inedible") == 0.0,
    },
    RecipeDef {
        name: "koalefig_trunk",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 150.0,
        health: 60.0,
        sanity: 15.0,
        perishtime: Some(7200.0),
        cooktime: 2.0,
        priority: 40,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| (p.has("trunk_summer") || p.has("trunk_cooked") || p.has("trunk_winter")) && (p.has("fig") || p.has("fig_cooked")),
    },
    RecipeDef {
        name: "figatoni",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 56.25,
        health: 30.0,
        sanity: 15.0,
        perishtime: Some(2880.0),
        cooktime: 2.0,
        priority: 30,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &[],
        test: |p| (p.has("fig") || p.has("fig_cooked")) && p.tag("veggie") >= 2.0 && p.tag("meat") == 0.0,
    },
    RecipeDef {
        name: "figkabab",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 20.0,
        sanity: 10.0,
        perishtime: Some(7200.0),
        cooktime: 1.0,
        priority: 30,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| (p.has("fig") || p.has("fig_cooked")) && p.has("twigs") && p.tag("meat") >= 1.0 && p.tag("monster") <= 1.0,
    },
    RecipeDef {
        name: "frognewton",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 25.0,
        health: 20.0,
        sanity: 5.0,
        perishtime: Some(7200.0),
        cooktime: 1.0,
        priority: 1,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| (p.has("fig") || p.has("fig_cooked")) && (p.has("froglegs") || p.has("froglegs_cooked")),
    },
    RecipeDef {
        name: "bunnystew",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 20.0,
        sanity: 5.0,
        perishtime: Some(4800.0),
        cooktime: 0.5,
        priority: 1,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.tag("meat") > 0.0 && p.tag("meat") < 1.0 && p.tag("frozen") >= 2.0 && p.tag("inedible") == 0.0,
    },
    RecipeDef {
        name: "justeggs",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 50.0,
        health: 3.0,
        sanity: 5.0,
        perishtime: Some(4800.0),
        cooktime: 0.5,
        priority: 0,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.tag("egg") >= 3.0,
    },
    RecipeDef {
        name: "veggieomlet",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 37.5,
        health: 20.0,
        sanity: 5.0,
        perishtime: Some(9600.0),
        cooktime: 1.0,
        priority: 1,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.tag("egg") >= 1.0 && p.tag("veggie") >= 1.0 && p.tag("meat") == 0.0 && p.tag("dairy") == 0.0,
    },
    RecipeDef {
        name: "talleggs",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 150.0,
        health: 60.0,
        sanity: 5.0,
        perishtime: Some(7200.0),
        cooktime: 2.0,
        priority: 10,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.has("tallbirdegg") && p.tag("veggie") >= 1.0,
    },
    RecipeDef {
        name: "beefalofeed",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 100.0,
        health: 15.0,
        sanity: 0.0,
        perishtime: Some(9600.0),
        cooktime: 0.5,
        priority: -5,
        weight: 1.0,
        foodtype: DishFoodType::Roughage,
        tags: &[],
        test: |p| p.tag("inedible") > 0.0 && p.tag("monster") == 0.0 && p.tag("meat") == 0.0 && p.tag("fish") == 0.0 && p.tag("egg") == 0.0 && p.tag("fat") == 0.0 && p.tag("dairy") == 0.0 && p.tag("magic") == 0.0,
    },
    RecipeDef {
        name: "beefalotreat",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 25.0,
        health: 75.0,
        sanity: 0.0,
        perishtime: Some(9600.0),
        cooktime: 2.0,
        priority: -4,
        weight: 1.0,
        foodtype: DishFoodType::Roughage,
        tags: &[],
        test: |p| p.tag("inedible") > 0.0 && p.tag("seed") > 0.0 && (p.has("forgetmelots") || p.has("forgetmelots_dried")) && p.tag("monster") == 0.0 && p.tag("meat") == 0.0 && p.tag("fish") == 0.0 && p.tag("egg") == 0.0 && p.tag("fat") == 0.0 && p.tag("dairy") == 0.0 && p.tag("magic") == 0.0,
    },
    RecipeDef {
        name: "shroombait",
        source: RecipeSource::Vanilla,
        warly_only: false,
        hunger: 18.75,
        health: -20.0,
        sanity: -15.0,
        perishtime: Some(7200.0),
        cooktime: 1.0,
        priority: 30,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &[],
        test: |p| p.count("moon_cap") >= 2 && p.has("monstermeat"),
    },
    RecipeDef {
        name: "nightmarepie",
        source: RecipeSource::WarlyPortable,
        warly_only: true,
        hunger: 25.0,
        health: 1.0,
        sanity: 5.0,
        perishtime: Some(4800.0),
        cooktime: 2.0,
        priority: 30,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &["masterfood", "unsafefood"],
        test: |p| p.count("nightmarefuel") == 2 && (p.has("potato") || p.has("potato_cooked")) && (p.has("onion") || p.has("onion_cooked")),
    },
    RecipeDef {
        name: "voltgoatjelly",
        source: RecipeSource::WarlyPortable,
        warly_only: true,
        hunger: 37.5,
        health: 3.0,
        sanity: 10.0,
        perishtime: Some(4800.0),
        cooktime: 2.0,
        priority: 30,
        weight: 1.0,
        foodtype: DishFoodType::Goodies,
        tags: &["masterfood"],
        test: |p| p.has("lightninggoathorn") && p.tag("sweetener") >= 2.0 && p.tag("meat") == 0.0,
    },
    RecipeDef {
        name: "glowberrymousse",
        source: RecipeSource::WarlyPortable,
        warly_only: true,
        hunger: 37.5,
        health: 3.0,
        sanity: 10.0,
        perishtime: Some(3840.0),
        cooktime: 1.0,
        priority: 30,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &["masterfood"],
        test: |p| (p.has("wormlight") || p.count("wormlight_lesser") >= 2) && p.tag("fruit") >= 2.0 && p.tag("meat") == 0.0 && p.tag("inedible") == 0.0,
    },
    RecipeDef {
        name: "frogfishbowl",
        source: RecipeSource::WarlyPortable,
        warly_only: true,
        hunger: 37.5,
        health: 20.0,
        sanity: -10.0,
        perishtime: Some(3840.0),
        cooktime: 2.0,
        priority: 30,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &["masterfood"],
        test: |p| (p.count("froglegs") >= 2 || p.count("froglegs_cooked") >= 2 || (p.has("froglegs") && p.has("froglegs_cooked"))) && p.tag("fish") >= 1.0 && p.tag("inedible") == 0.0,
    },
    RecipeDef {
        name: "dragonchilisalad",
        source: RecipeSource::WarlyPortable,
        warly_only: true,
        hunger: 25.0,
        health: -3.0,
        sanity: 10.0,
        perishtime: Some(7200.0),
        cooktime: 0.75,
        priority: 30,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &["masterfood"],
        test: |p| (p.has("dragonfruit") || p.has("dragonfruit_cooked")) && (p.has("pepper") || p.has("pepper_cooked")) && p.tag("meat") == 0.0 && p.tag("inedible") == 0.0 && p.tag("egg") == 0.0,
    },
    RecipeDef {
        name: "gazpacho",
        source: RecipeSource::WarlyPortable,
        warly_only: true,
        hunger: 25.0,
        health: 3.0,
        sanity: 10.0,
        perishtime: Some(7200.0),
        cooktime: 0.5,
        priority: 30,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &["masterfood", "fooddrink"],
        test: |p| (p.count("asparagus") >= 2 || p.count("asparagus_cooked") >= 2 || (p.has("asparagus") && p.has("asparagus_cooked"))) && p.tag("frozen") >= 2.0,
    },
    RecipeDef {
        name: "potatosouffle",
        source: RecipeSource::WarlyPortable,
        warly_only: true,
        hunger: 37.5,
        health: 20.0,
        sanity: 15.0,
        perishtime: Some(4800.0),
        cooktime: 2.0,
        priority: 30,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &["masterfood"],
        test: |p| (p.count("potato") >= 2 || p.count("potato_cooked") >= 2 || (p.has("potato") && p.has("potato_cooked"))) && p.tag("egg") > 0.0 && p.tag("meat") == 0.0 && p.tag("inedible") == 0.0,
    },
    RecipeDef {
        name: "monstertartare",
        source: RecipeSource::WarlyPortable,
        warly_only: true,
        hunger: 62.5,
        health: -20.0,
        sanity: -20.0,
        perishtime: Some(4800.0),
        cooktime: 0.5,
        priority: 30,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &["masterfood", "monstermeat"],
        test: |p| p.tag("monster") >= 2.0 && p.tag("inedible") == 0.0,
    },
    RecipeDef {
        name: "freshfruitcrepes",
        source: RecipeSource::WarlyPortable,
        warly_only: true,
        hunger: 150.0,
        health: 60.0,
        sanity: 15.0,
        perishtime: Some(4800.0),
        cooktime: 2.0,
        priority: 30,
        weight: 1.0,
        foodtype: DishFoodType::Veggie,
        tags: &["masterfood"],
        test: |p| p.tag("fruit") >= 1.5 && p.has("butter") && p.has("honey"),
    },
    RecipeDef {
        name: "bonesoup",
        source: RecipeSource::WarlyPortable,
        warly_only: true,
        hunger: 150.0,
        health: 32.0,
        sanity: 5.0,
        perishtime: Some(4800.0),
        cooktime: 2.0,
        priority: 30,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &["masterfood"],
        test: |p| p.count("boneshard") == 2 && (p.has("onion") || p.has("onion_cooked")) && p.tag("inedible") > 0.0 && p.tag("inedible") < 3.0,
    },
    RecipeDef {
        name: "moqueca",
        source: RecipeSource::WarlyPortable,
        warly_only: true,
        hunger: 112.5,
        health: 60.0,
        sanity: 33.0,
        perishtime: Some(3840.0),
        cooktime: 2.0,
        priority: 30,
        weight: 1.0,
        foodtype: DishFoodType::Meat,
        tags: &["masterfood"],
        test: |p| p.tag("fish") > 0.0 && (p.has("onion") || p.has("onion_cooked")) && (p.has("tomato") || p.has("tomato_cooked")) && p.tag("inedible") == 0.0,
    },
    RecipeDef {
        name: "batnosehat",
        source: RecipeSource::NonFood,
        warly_only: false,
        hunger: 3.9062,
        health: 0.0,
        sanity: 0.0,
        perishtime: Some(7200.0),
        cooktime: 2.0,
        priority: 55,
        weight: 1.0,
        foodtype: DishFoodType::None,
        tags: &[],
        test: |p| p.has("batnose") && p.has("kelp") && p.tag("dairy") >= 1.0,
    },
    RecipeDef {
        name: "dustmeringue",
        source: RecipeSource::NonFood,
        warly_only: false,
        hunger: 12.5,
        health: 0.0,
        sanity: 0.0,
        perishtime: None,
        cooktime: 2.0,
        priority: 100,
        weight: 1.0,
        foodtype: DishFoodType::Elemental,
        tags: &[],
        test: |p| p.has("refined_dust"),
    },
];

/// Look up a recipe definition by exact dish name.
pub fn recipe_by_name(name: &str) -> Option<&'static RecipeDef> {
    ALL_RECIPES
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case(name.trim()))
}

/// Deterministic outcome returned by [`evaluate_crockpot`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrockpotOutcome {
    pub dish: String,
    pub source: RecipeSource,
    pub warly_only: bool,
    pub hunger: f64,
    pub health: f64,
    pub sanity: f64,
    pub perishtime: Option<f64>,
    pub cooktime: f64,
    pub priority: i32,
    pub foodtype: DishFoodType,
    pub matched_candidates: Vec<String>,
    pub tie_broken: bool,
    pub seed_hash: u64,
}

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// Authentic DST crockpot resolver.
///
/// 1. Sums ingredient food tags and counts prefab names.
/// 2. Evaluates all eligible recipes (`!warly_only || is_portable_pot`).
/// 3. Keeps only candidates at the maximum priority.
/// 4. Applies deterministic weighted tie-breaking using `rng_seed`.
/// 5. Falls back to `wetgoop` if no recipe matches.
pub fn evaluate_crockpot(
    ingredients: [&str; 4],
    is_portable_pot: bool,
    rng_seed: u64,
) -> CrockpotOutcome {
    let pot = PotContents::from_ingredients(ingredients);

    let mut top_priority = i32::MIN;
    let mut top: Vec<&'static RecipeDef> = Vec::new();
    for recipe in &ALL_RECIPES {
        if recipe.warly_only && !is_portable_pot {
            continue;
        }
        if (recipe.test)(&pot) {
            if recipe.priority > top_priority {
                top_priority = recipe.priority;
                top.clear();
                top.push(recipe);
            } else if recipe.priority == top_priority {
                top.push(recipe);
            }
        }
    }

    if top.is_empty() {
        let wet = recipe_by_name("wetgoop").expect("wetgoop recipe always exists");
        top.push(wet);
    }

    let mut h = DigestHasher::new();
    h.write_u64(rng_seed);
    h.write_u8(u8::from(is_portable_pot));
    for slot in ingredients {
        h.write_str(slot.trim());
    }
    let seed_hash = splitmix64(h.finish().as_u64());

    let (chosen, tie_broken) = if top.len() == 1 {
        (top[0], false)
    } else {
        let total_weight: f64 = top.iter().map(|r| r.weight.max(0.0)).sum();
        if total_weight <= 0.0 {
            let idx = (seed_hash as usize) % top.len();
            (top[idx], true)
        } else {
            let unit = (seed_hash as f64) / ((u64::MAX as f64) + 1.0);
            let mut cursor = unit * total_weight;
            let mut pick = top[top.len() - 1];
            for cand in &top {
                let w = cand.weight.max(0.0);
                if cursor < w {
                    pick = cand;
                    break;
                }
                cursor -= w;
            }
            (pick, true)
        }
    };

    CrockpotOutcome {
        dish: chosen.name.to_string(),
        source: chosen.source,
        warly_only: chosen.warly_only,
        hunger: chosen.hunger,
        health: chosen.health,
        sanity: chosen.sanity,
        perishtime: chosen.perishtime,
        cooktime: chosen.cooktime,
        priority: chosen.priority,
        foodtype: chosen.foodtype,
        matched_candidates: top.iter().map(|r| r.name.to_string()).collect(),
        tie_broken,
        seed_hash,
    }
}

/// Deterministic 128-bit digest of the entire 81-recipe registry.
pub fn digest_cooking_table() -> WorldDigest {
    let mut h = DigestHasher::new();
    h.write_u32(ALL_RECIPES.len() as u32);
    for r in &ALL_RECIPES {
        h.write_str(r.name);
        h.write_u8(match r.source {
            RecipeSource::Vanilla => 0,
            RecipeSource::WarlyPortable => 1,
            RecipeSource::NonFood => 2,
        });
        h.write_u8(u8::from(r.warly_only));
        h.write_f64(r.hunger);
        h.write_f64(r.health);
        h.write_f64(r.sanity);
        match r.perishtime {
            Some(pt) => {
                h.write_u8(1);
                h.write_f64(pt);
            }
            None => h.write_u8(0),
        }
        h.write_f64(r.cooktime);
        h.write_u32(r.priority as u32);
        h.write_f64(r.weight);
        h.write_u8(r.foodtype as u8);
    }
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipe_counts_and_oracle_81_parity() {
        assert_eq!(ALL_RECIPES.len(), TOTAL_RECIPE_COUNT);
        assert_eq!(
            ALL_RECIPES
                .iter()
                .filter(|r| r.source == RecipeSource::Vanilla)
                .count(),
            VANILLA_RECIPE_COUNT
        );
        assert_eq!(
            ALL_RECIPES
                .iter()
                .filter(|r| r.source == RecipeSource::WarlyPortable)
                .count(),
            WARLY_RECIPE_COUNT
        );
        assert_eq!(
            ALL_RECIPES
                .iter()
                .filter(|r| r.source == RecipeSource::NonFood)
                .count(),
            NONFOOD_RECIPE_COUNT
        );
        assert!(ingredient_count() >= 80);

        // Full 81/81 verbatim snapshot verified against preparedfoods_full.json.
        let expected: [(
            &str,
            f64,
            f64,
            f64,
            Option<f64>,
            f64,
            i32,
            DishFoodType,
            bool,
        ); TOTAL_RECIPE_COUNT] = [
            ("butterflymuffin", 37.5, 20.0, 5.0, Some(7200.0), 2.0, 1, DishFoodType::Veggie, false),
            ("frogglebunwich", 37.5, 20.0, 5.0, Some(7200.0), 2.0, 1, DishFoodType::Meat, false),
            ("taffy", 25.0, -3.0, 15.0, Some(7200.0), 2.0, 10, DishFoodType::Goodies, false),
            ("pumpkincookie", 37.5, 0.0, 15.0, Some(4800.0), 2.0, 10, DishFoodType::Veggie, false),
            ("stuffedeggplant", 37.5, 3.0, 5.0, Some(7200.0), 2.0, 1, DishFoodType::Veggie, false),
            ("fishsticks", 37.5, 40.0, 5.0, Some(4800.0), 2.0, 10, DishFoodType::Meat, false),
            ("honeynuggets", 37.5, 20.0, 5.0, Some(7200.0), 2.0, 2, DishFoodType::Meat, false),
            ("honeyham", 75.0, 30.0, 5.0, Some(7200.0), 2.0, 2, DishFoodType::Meat, false),
            ("dragonpie", 75.0, 40.0, 5.0, Some(7200.0), 2.0, 1, DishFoodType::Veggie, false),
            ("kabobs", 37.5, 3.0, 5.0, Some(7200.0), 2.0, 5, DishFoodType::Meat, false),
            ("mandrakesoup", 150.0, 100.0, 5.0, Some(2880.0), 3.0, 10, DishFoodType::Veggie, false),
            ("baconeggs", 75.0, 20.0, 5.0, Some(9600.0), 2.0, 10, DishFoodType::Meat, false),
            ("meatballs", 62.5, 3.0, 5.0, Some(4800.0), 0.75, -1, DishFoodType::Meat, false),
            ("bonestew", 150.0, 12.0, 5.0, Some(4800.0), 0.75, 0, DishFoodType::Meat, false),
            ("perogies", 37.5, 40.0, 5.0, Some(9600.0), 1.0, 5, DishFoodType::Meat, false),
            ("turkeydinner", 75.0, 20.0, 5.0, Some(2880.0), 3.0, 10, DishFoodType::Meat, false),
            ("ratatouille", 25.0, 3.0, 5.0, Some(7200.0), 1.0, 0, DishFoodType::Veggie, false),
            ("jammypreserves", 37.5, 3.0, 5.0, Some(7200.0), 0.5, 0, DishFoodType::Veggie, false),
            ("fruitmedley", 25.0, 20.0, 5.0, Some(2880.0), 0.5, 0, DishFoodType::Veggie, false),
            ("fishtacos", 37.5, 20.0, 5.0, Some(2880.0), 0.5, 10, DishFoodType::Meat, false),
            ("waffles", 37.5, 60.0, 5.0, Some(2880.0), 0.5, 10, DishFoodType::Veggie, false),
            ("monsterlasagna", 37.5, -20.0, -20.0, Some(2880.0), 0.5, 10, DishFoodType::Meat, false),
            ("powcake", 0.0, -3.0, 0.0, Some(9000000.0), 0.5, 10, DishFoodType::Veggie, false),
            ("unagi", 37.5, 20.0, 5.0, Some(4800.0), 0.5, 20, DishFoodType::Meat, false),
            ("wetgoop", 0.0, 0.0, 0.0, Some(2880.0), 0.25, -10, DishFoodType::None, false),
            ("flowersalad", 12.5, 40.0, 5.0, Some(2880.0), 0.5, 10, DishFoodType::Veggie, false),
            ("icecream", 25.0, 0.0, 50.0, Some(1440.0), 0.5, 10, DishFoodType::Goodies, false),
            ("watermelonicle", 12.5, 3.0, 20.0, Some(1440.0), 0.5, 10, DishFoodType::Veggie, false),
            ("trailmix", 12.5, 30.0, 5.0, Some(7200.0), 0.5, 10, DishFoodType::Veggie, false),
            ("hotchili", 37.5, 20.0, 0.0, Some(4800.0), 0.5, 10, DishFoodType::Meat, false),
            ("guacamole", 37.5, 20.0, 0.0, Some(4800.0), 0.5, 10, DishFoodType::Meat, false),
            ("jellybean", 0.0, 2.0, 5.0, None, 2.5, 12, DishFoodType::Goodies, false),
            ("potatotornado", 37.5, 3.0, 15.0, Some(4800.0), 0.75, 10, DishFoodType::Veggie, false),
            ("mashedpotatoes", 37.5, 20.0, 33.0, Some(7200.0), 1.0, 20, DishFoodType::Veggie, false),
            ("asparagussoup", 18.75, 20.0, 5.0, Some(7200.0), 0.5, 10, DishFoodType::Veggie, false),
            ("vegstinger", 25.0, 3.0, 33.0, Some(7200.0), 0.5, 15, DishFoodType::Veggie, false),
            ("bananapop", 12.5, 20.0, 33.0, Some(1440.0), 0.5, 20, DishFoodType::Veggie, false),
            ("frozenbananadaiquiri", 18.75, 30.0, 15.0, Some(7200.0), 1.0, 2, DishFoodType::Goodies, false),
            ("bananajuice", 25.0, 8.0, 33.0, Some(7200.0), 0.5, 1, DishFoodType::Veggie, false),
            ("ceviche", 25.0, 20.0, 5.0, Some(4800.0), 0.5, 20, DishFoodType::Meat, false),
            ("salsa", 25.0, 3.0, 33.0, Some(7200.0), 0.5, 20, DishFoodType::Veggie, false),
            ("pepperpopper", 25.0, 30.0, -5.0, Some(7200.0), 2.0, 20, DishFoodType::Meat, false),
            ("californiaroll", 37.5, 20.0, 10.0, Some(4800.0), 0.5, 20, DishFoodType::Meat, false),
            ("seafoodgumbo", 37.5, 40.0, 20.0, Some(4800.0), 1.0, 10, DishFoodType::Meat, false),
            ("surfnturf", 37.5, 60.0, 33.0, Some(4800.0), 1.0, 30, DishFoodType::Meat, false),
            ("lobsterbisque", 25.0, 60.0, 10.0, Some(4800.0), 0.5, 30, DishFoodType::Meat, false),
            ("lobsterdinner", 37.5, 60.0, 50.0, Some(7200.0), 1.0, 25, DishFoodType::Meat, false),
            ("barnaclepita", 37.5, 20.0, 5.0, Some(7200.0), 2.0, 25, DishFoodType::Meat, false),
            ("barnaclesushi", 37.5, 40.0, 15.0, Some(4800.0), 0.5, 30, DishFoodType::Meat, false),
            ("barnaclinguine", 75.0, 30.0, 20.0, Some(2880.0), 2.0, 30, DishFoodType::Meat, false),
            ("barnaclestuffedfishhead", 75.0, 20.0, 0.0, Some(1440.0), 2.0, 26, DishFoodType::Meat, false),
            ("leafloaf", 37.5, 8.0, 5.0, Some(9600.0), 2.0, 25, DishFoodType::Meat, false),
            ("leafymeatburger", 37.5, 30.0, 33.0, Some(2880.0), 2.0, 26, DishFoodType::Meat, false),
            ("leafymeatsouffle", 37.5, 0.0, 50.0, Some(2880.0), 2.0, 50, DishFoodType::Meat, false),
            ("meatysalad", 75.0, 40.0, 5.0, Some(2880.0), 2.0, 25, DishFoodType::Meat, false),
            ("shroomcake", 25.0, 0.0, 10.0, Some(7200.0), 1.0, 30, DishFoodType::Goodies, false),
            ("sweettea", 0.0, 3.0, 15.0, Some(1440.0), 1.0, 1, DishFoodType::Veggie, false),
            ("koalefig_trunk", 150.0, 60.0, 15.0, Some(7200.0), 2.0, 40, DishFoodType::Meat, false),
            ("figatoni", 56.25, 30.0, 15.0, Some(2880.0), 2.0, 30, DishFoodType::Veggie, false),
            ("figkabab", 37.5, 20.0, 10.0, Some(7200.0), 1.0, 30, DishFoodType::Meat, false),
            ("frognewton", 25.0, 20.0, 5.0, Some(7200.0), 1.0, 1, DishFoodType::Meat, false),
            ("bunnystew", 37.5, 20.0, 5.0, Some(4800.0), 0.5, 1, DishFoodType::Meat, false),
            ("justeggs", 50.0, 3.0, 5.0, Some(4800.0), 0.5, 0, DishFoodType::Meat, false),
            ("veggieomlet", 37.5, 20.0, 5.0, Some(9600.0), 1.0, 1, DishFoodType::Meat, false),
            ("talleggs", 150.0, 60.0, 5.0, Some(7200.0), 2.0, 10, DishFoodType::Meat, false),
            ("beefalofeed", 100.0, 15.0, 0.0, Some(9600.0), 0.5, -5, DishFoodType::Roughage, false),
            ("beefalotreat", 25.0, 75.0, 0.0, Some(9600.0), 2.0, -4, DishFoodType::Roughage, false),
            ("shroombait", 18.75, -20.0, -15.0, Some(7200.0), 1.0, 30, DishFoodType::Meat, false),
            ("nightmarepie", 25.0, 1.0, 5.0, Some(4800.0), 2.0, 30, DishFoodType::Veggie, true),
            ("voltgoatjelly", 37.5, 3.0, 10.0, Some(4800.0), 2.0, 30, DishFoodType::Goodies, true),
            ("glowberrymousse", 37.5, 3.0, 10.0, Some(3840.0), 1.0, 30, DishFoodType::Veggie, true),
            ("frogfishbowl", 37.5, 20.0, -10.0, Some(3840.0), 2.0, 30, DishFoodType::Meat, true),
            ("dragonchilisalad", 25.0, -3.0, 10.0, Some(7200.0), 0.75, 30, DishFoodType::Veggie, true),
            ("gazpacho", 25.0, 3.0, 10.0, Some(7200.0), 0.5, 30, DishFoodType::Veggie, true),
            ("potatosouffle", 37.5, 20.0, 15.0, Some(4800.0), 2.0, 30, DishFoodType::Veggie, true),
            ("monstertartare", 62.5, -20.0, -20.0, Some(4800.0), 0.5, 30, DishFoodType::Meat, true),
            ("freshfruitcrepes", 150.0, 60.0, 15.0, Some(4800.0), 2.0, 30, DishFoodType::Veggie, true),
            ("bonesoup", 150.0, 32.0, 5.0, Some(4800.0), 2.0, 30, DishFoodType::Meat, true),
            ("moqueca", 112.5, 60.0, 33.0, Some(3840.0), 2.0, 30, DishFoodType::Meat, true),
            ("batnosehat", 3.9062, 0.0, 0.0, Some(7200.0), 2.0, 55, DishFoodType::None, false),
            ("dustmeringue", 12.5, 0.0, 0.0, None, 2.0, 100, DishFoodType::Elemental, false),
        ];

        for (name, hu, he, sa, pt, ct, pr, ft, warly) in expected {
            let r = recipe_by_name(name).unwrap_or_else(|| panic!("missing recipe {name}"));
            assert_eq!(r.hunger, hu, "{name} hunger");
            assert_eq!(r.health, he, "{name} health");
            assert_eq!(r.sanity, sa, "{name} sanity");
            assert_eq!(r.perishtime, pt, "{name} perishtime");
            assert_eq!(r.cooktime, ct, "{name} cooktime");
            assert_eq!(r.priority, pr, "{name} priority");
            assert_eq!(r.foodtype, ft, "{name} foodtype");
            assert_eq!(r.warly_only, warly, "{name} warly_only");
        }
    }

    #[test]
    fn crockpot_core_recipes_and_warly_gate() {
        let meatballs = evaluate_crockpot(["monstermeat", "ice", "ice", "ice"], false, 1);
        assert_eq!(meatballs.dish, "meatballs");
        assert_eq!(meatballs.hunger, 62.5);

        let pierogi = evaluate_crockpot(["meat", "bird_egg", "carrot", "ice"], false, 2);
        assert_eq!(pierogi.dish, "perogies");
        assert_eq!(pierogi.health, 40.0);

        let dragonpie = evaluate_crockpot(["dragonfruit", "twigs", "twigs", "twigs"], false, 3);
        assert_eq!(dragonpie.dish, "dragonpie");
        assert_eq!(dragonpie.hunger, 75.0);

        let baconeggs = evaluate_crockpot(["bird_egg", "bird_egg", "meat", "smallmeat"], false, 4);
        assert_eq!(baconeggs.dish, "baconeggs");

        let honeyham = evaluate_crockpot(["honey", "meat", "meat", "berries"], false, 5);
        assert_eq!(honeyham.dish, "honeyham");

        let taffy = evaluate_crockpot(["honey", "honey", "honey", "ice"], false, 6);
        assert_eq!(taffy.dish, "taffy");

        let wetgoop = evaluate_crockpot(["twigs", "twigs", "twigs", "twigs"], false, 7);
        assert_eq!(wetgoop.dish, "beefalofeed");
        let wetgoop_bad = evaluate_crockpot(["twigs", "nightmarefuel", "twigs", "twigs"], false, 7);
        assert_eq!(wetgoop_bad.dish, "wetgoop");

        // Warly-only dish blocked on regular crockpot, enabled on portable pot.
        let vanilla_pot = evaluate_crockpot(["monstermeat", "monstermeat", "ice", "ice"], false, 9);
        assert_eq!(vanilla_pot.dish, "monsterlasagna");
        let portable_pot = evaluate_crockpot(["monstermeat", "monstermeat", "ice", "ice"], true, 9);
        assert_eq!(portable_pot.dish, "monstertartare");
        assert!(portable_pot.warly_only);

        let volt_vanilla = evaluate_crockpot(["lightninggoathorn", "honey", "honey", "ice"], false, 11);
        assert_ne!(volt_vanilla.dish, "voltgoatjelly");
        let volt_portable = evaluate_crockpot(["lightninggoathorn", "honey", "honey", "ice"], true, 11);
        assert_eq!(volt_portable.dish, "voltgoatjelly");
    }

    #[test]
    fn crockpot_tie_breaking_and_digest_are_deterministic() {
        // Equal-priority dishes: ice + berries + meat? Use corn + twigs + honey + fish -> fishtacos(10), fishsticks(10), powcake(10)
        let a = evaluate_crockpot(["corn", "twigs", "honey", "fish"], false, 42);
        let b = evaluate_crockpot(["corn", "twigs", "honey", "fish"], false, 42);
        assert_eq!(a, b);
        assert!(a.tie_broken);
        assert!(a.matched_candidates.len() >= 2);
        assert_eq!(digest_cooking_table(), digest_cooking_table());
    }
}
