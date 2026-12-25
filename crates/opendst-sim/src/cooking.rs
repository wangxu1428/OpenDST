//! OpenDST v0.2 真实饥荒 4 槽烹饪锅优先级求解器（支持 Mod `AddIngredientValues` 扩展）。

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FoodValues {
    pub tags: FxHashMap<String, f32>,
}

#[derive(Debug, Clone, Default)]
pub struct IngredientTotals {
    pub counts: FxHashMap<String, u32>,
    pub tags: FxHashMap<String, f32>,
}

impl IngredientTotals {
    pub fn tag(&self, name: &str) -> f32 {
        self.tags.get(name).copied().unwrap_or(0.0)
    }
    pub fn name_count(&self, name: &str) -> u32 {
        self.counts.get(name).copied().unwrap_or(0)
    }
}

pub type RecipeTestFn = Arc<dyn Fn(&IngredientTotals) -> bool + Send + Sync>;

#[derive(Clone)]
pub struct CookRecipe {
    pub name: String,
    pub priority: i32,
    pub cook_time_sec: f32,
    pub health: f32,
    pub hunger: f32,
    pub sanity: f32,
    pub perish_sec: f32,
    pub test: RecipeTestFn,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CookResult {
    pub name: String,
    pub priority: i32,
    pub cook_time_sec: f32,
    pub health: f32,
    pub hunger: f32,
    pub sanity: f32,
    pub is_fallback_wetgoop: bool,
}

pub struct CrockpotSolver {
    ingredients: FxHashMap<String, FoodValues>,
    recipes: Vec<CookRecipe>,
}

impl Default for CrockpotSolver {
    fn default() -> Self {
        Self::new_default()
    }
}

impl CrockpotSolver {
    pub fn new_default() -> Self {
        let mut solver = Self {
            ingredients: FxHashMap::default(),
            recipes: Vec::new(),
        };
        // 原版 DST 标准食材度
        solver.add_ingredient_values(&["meat", "cookedmeat"], &[("meat", 1.0)]);
        solver.add_ingredient_values(&["smallmeat", "morsel"], &[("meat", 0.5)]);
        solver.add_ingredient_values(&["monstermeat", "cookedmonstermeat"], &[("meat", 1.0), ("monster", 1.0)]);
        solver.add_ingredient_values(&["egg", "tallbirdegg"], &[("egg", 1.0)]);
        solver.add_ingredient_values(&["berries", "berries_juicy", "pomegranate"], &[("fruit", 0.5)]);
        solver.add_ingredient_values(&["dragonfruit"], &[("fruit", 1.0)]);
        solver.add_ingredient_values(&["carrot", "corn", "cactus_meat"], &[("veggie", 1.0)]);
        solver.add_ingredient_values(&["red_cap", "green_cap", "blue_cap"], &[("veggie", 0.5)]);
        solver.add_ingredient_values(&["twigs"], &[("inedible", 1.0)]);
        solver.add_ingredient_values(&["ice"], &[("frozen", 1.0)]);
        solver.add_ingredient_values(&["honey"], &[("sweetener", 1.0)]);
        solver.add_ingredient_values(&["butterflywings"], &[("decoration", 2.0)]);
        solver.add_ingredient_values(&["froglegs"], &[("meat", 0.5)]);
        solver.add_ingredient_values(&["fish"], &[("meat", 0.5), ("fish", 1.0)]);
        solver.add_ingredient_values(&["butter"], &[("dairy", 1.0), ("fat", 1.0)]);

        // 原版 DST 优先级食谱矩阵
        solver.register_recipe(CookRecipe {
            name: "monsterlasagna".into(),
            priority: 10,
            cook_time_sec: 10.0,
            health: -20.0,
            hunger: 37.5,
            sanity: -20.0,
            perish_sec: 6.0 * 480.0,
            test: Arc::new(|t| t.tag("monster") >= 2.0 && t.tag("inedible") == 0.0),
        });
        solver.register_recipe(CookRecipe {
            name: "pierogi".into(),
            priority: 5,
            cook_time_sec: 20.0,
            health: 40.0,
            hunger: 37.5,
            sanity: 5.0,
            perish_sec: 20.0 * 480.0,
            test: Arc::new(|t| {
                t.tag("egg") >= 1.0 && t.tag("meat") >= 0.5 && t.tag("veggie") >= 0.5 && t.tag("inedible") == 0.0
            }),
        });
        solver.register_recipe(CookRecipe {
            name: "dragonpie".into(),
            priority: 1,
            cook_time_sec: 40.0,
            health: 40.0,
            hunger: 75.0,
            sanity: 5.0,
            perish_sec: 15.0 * 480.0,
            test: Arc::new(|t| t.name_count("dragonfruit") >= 1 && t.tag("meat") == 0.0),
        });
        solver.register_recipe(CookRecipe {
            name: "frogglebunwich".into(),
            priority: 1,
            cook_time_sec: 40.0,
            health: 20.0,
            hunger: 37.5,
            sanity: 5.0,
            perish_sec: 15.0 * 480.0,
            test: Arc::new(|t| t.name_count("froglegs") >= 1 && t.tag("veggie") >= 0.5),
        });
        solver.register_recipe(CookRecipe {
            name: "butter_muffin".into(),
            priority: 1,
            cook_time_sec: 40.0,
            health: 20.0,
            hunger: 37.5,
            sanity: 5.0,
            perish_sec: 15.0 * 480.0,
            test: Arc::new(|t| t.name_count("butterflywings") >= 1 && t.tag("veggie") >= 0.5 && t.tag("meat") == 0.0),
        });
        solver.register_recipe(CookRecipe {
            name: "meaty_stew".into(),
            priority: 0,
            cook_time_sec: 15.0,
            health: 12.0,
            hunger: 150.0,
            sanity: 5.0,
            perish_sec: 10.0 * 480.0,
            test: Arc::new(|t| t.tag("meat") >= 3.0 && t.tag("inedible") == 0.0),
        });
        solver.register_recipe(CookRecipe {
            name: "ratatouille".into(),
            priority: 0,
            cook_time_sec: 20.0,
            health: 3.0,
            hunger: 25.0,
            sanity: 5.0,
            perish_sec: 15.0 * 480.0,
            test: Arc::new(|t| t.tag("veggie") >= 0.5 && t.tag("meat") == 0.0 && t.tag("inedible") == 0.0),
        });
        solver.register_recipe(CookRecipe {
            name: "meatballs".into(),
            priority: -1,
            cook_time_sec: 15.0,
            health: 3.0,
            hunger: 62.5,
            sanity: 5.0,
            perish_sec: 10.0 * 480.0,
            test: Arc::new(|t| t.tag("meat") > 0.0 && t.tag("inedible") == 0.0),
        });
        solver
    }

    pub fn add_ingredient_values(&mut self, names: &[&str], tags: &[(&str, f32)]) {
        for &name in names {
            let entry = self.ingredients.entry(name.trim().to_ascii_lowercase()).or_default();
            for &(tag, val) in tags {
                entry.tags.insert(tag.trim().to_ascii_lowercase(), val);
            }
        }
    }

    pub fn register_recipe(&mut self, recipe: CookRecipe) {
        self.recipes.push(recipe);
        self.recipes.sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.name.cmp(&b.name)));
    }

    pub fn solve(&self, slots: &[&str; 4]) -> CookResult {
        let mut totals = IngredientTotals::default();
        for &raw in slots {
            let key = raw.trim().to_ascii_lowercase();
            if key.is_empty() {
                continue;
            }
            *totals.counts.entry(key.clone()).or_insert(0) += 1;
            if let Some(fv) = self.ingredients.get(&key) {
                for (tag, val) in &fv.tags {
                    *totals.tags.entry(tag.clone()).or_insert(0.0) += *val;
                }
            }
        }
        for r in &self.recipes {
            if (r.test)(&totals) {
                return CookResult {
                    name: r.name.clone(),
                    priority: r.priority,
                    cook_time_sec: r.cook_time_sec,
                    health: r.health,
                    hunger: r.hunger,
                    sanity: r.sanity,
                    is_fallback_wetgoop: false,
                };
            }
        }
        CookResult {
            name: "wetgoop".into(),
            priority: -2,
            cook_time_sec: 5.0,
            health: 0.0,
            hunger: 0.0,
            sanity: 0.0,
            is_fallback_wetgoop: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crockpot_priority_matrix_verified() {
        let mut pot = CrockpotSolver::new_default();
        assert_eq!(pot.solve(&["monstermeat", "berries", "berries", "berries"]).name, "meatballs");
        assert_eq!(pot.solve(&["monstermeat", "monstermeat", "berries", "berries"]).name, "monsterlasagna");
        assert_eq!(pot.solve(&["egg", "meat", "carrot", "ice"]).name, "pierogi");
        assert_eq!(pot.solve(&["meat", "meat", "meat", "berries"]).name, "meaty_stew");
        let goop = pot.solve(&["twigs", "twigs", "twigs", "twigs"]);
        assert_eq!(goop.name, "wetgoop");
        assert!(goop.is_fallback_wetgoop);

        // Mod AddIngredientValues 扩展验证
        pot.add_ingredient_values(&["mod_super_carrot"], &[("veggie", 1.0)]);
        assert_eq!(pot.solve(&["egg", "meat", "mod_super_carrot", "ice"]).name, "pierogi");
    }
}
