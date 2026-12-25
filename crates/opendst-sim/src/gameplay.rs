//! Shared player-facing survival commands for local and networked games.

use crate::ecs::{
    EcsWorld, SgState, WorkAction, COMP_FUELED, COMP_HEALTH, COMP_INVENTORY_ITEM,
    COMP_PICKABLE, COMP_WORKABLE, HOOK_ON_ATTACK, HOOK_ON_BUILT, HOOK_ON_DEATH,
    HOOK_ON_EAT, HOOK_ON_PICKED, HOOK_ON_WORKED, TAG_ANIMAL, TAG_BOULDER,
    TAG_DEAD, TAG_HOSTILE, TAG_PICKABLE, TAG_SCIENCE, TAG_TREE,
};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ItemStack {
    pub prefab: String,
    pub count: u16,
    pub max_stack: u16,
    pub perish_pct: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EquipSlot {
    Hand,
    Body,
    Head,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Inventory {
    pub slots: [Option<ItemStack>; 15],
    pub hand: Option<ItemStack>,
    pub body: Option<ItemStack>,
    pub head: Option<ItemStack>,
}

impl Inventory {
    pub fn new() -> Self {
        Self {
            slots: std::array::from_fn(|_| None),
            hand: None,
            body: None,
            head: None,
        }
    }

    /// Adds as much as possible and returns the amount that did not fit.
    pub fn add_item(&mut self, prefab: &str, count: u16) -> u16 {
        if count == 0 || prefab.is_empty() {
            return count;
        }
        let max_stack = item_max_stack(prefab);
        let mut remaining = count;
        for stack in self.slots.iter_mut().flatten() {
            if stack.prefab == prefab && stack.count < stack.max_stack {
                let added = remaining.min(stack.max_stack - stack.count);
                stack.count += added;
                remaining -= added;
                if remaining == 0 {
                    return 0;
                }
            }
        }
        for slot in &mut self.slots {
            if slot.is_none() {
                let added = remaining.min(max_stack);
                *slot = Some(ItemStack {
                    prefab: prefab.to_owned(),
                    count: added,
                    max_stack,
                    perish_pct: 100,
                });
                remaining -= added;
                if remaining == 0 {
                    break;
                }
            }
        }
        remaining
    }

    pub fn count_item(&self, prefab: &str) -> u16 {
        self.slots
            .iter()
            .flatten()
            .filter(|stack| stack.prefab == prefab)
            .fold(0u16, |sum, stack| sum.saturating_add(stack.count))
    }

    pub fn consume_item(&mut self, prefab: &str, count: u16) -> bool {
        if self.count_item(prefab) < count {
            return false;
        }
        let mut remaining = count;
        for slot in &mut self.slots {
            if let Some(stack) = slot {
                if stack.prefab == prefab {
                    let taken = remaining.min(stack.count);
                    stack.count -= taken;
                    remaining -= taken;
                    if stack.count == 0 {
                        *slot = None;
                    }
                    if remaining == 0 {
                        break;
                    }
                }
            }
        }
        true
    }

    pub fn hotbar_summary(&self) -> Vec<(String, u16)> {
        self.slots
            .iter()
            .map(|slot| match slot {
                Some(stack) => (stack.prefab.clone(), stack.count),
                None => (String::new(), 0),
            })
            .collect()
    }

    pub fn has_science_tier(&self, world: &EcsWorld, px: f32, pz: f32, tier: u8) -> bool {
        if tier == 0 {
            return true;
        }
        let required_prefab = if tier >= 2 { "researchlab2" } else { "researchlab" };
        nearest_entity(world, px, pz, 6.0, TAG_SCIENCE, 0, |_, prefab| {
            tier == 1 || prefab == required_prefab
        })
        .is_some()
    }
}

impl Default for Inventory {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RecipeDef {
    pub name: String,
    pub ingredients: Vec<(String, u16)>,
    pub tech_tier: u8,
    pub is_structure: bool,
    pub output_count: u16,
}

#[derive(Debug, Clone, Default)]
pub struct RecipeRegistry {
    recipes: BTreeMap<String, RecipeDef>,
}

impl RecipeRegistry {
    pub fn new_default() -> Self {
        let mut registry = Self::default();
        let defaults = [
            ("axe", vec![("twigs", 1), ("flint", 1)], 0, false, 1),
            ("pickaxe", vec![("twigs", 2), ("flint", 2)], 0, false, 1),
            ("torch", vec![("cutgrass", 2), ("twigs", 2)], 0, false, 1),
            ("campfire", vec![("cutgrass", 3), ("log", 2)], 0, true, 1),
            ("firepit", vec![("log", 2), ("rocks", 12)], 0, true, 1),
            ("spear", vec![("twigs", 2), ("rope", 1), ("flint", 1)], 1, false, 1),
            ("logsuit", vec![("log", 8), ("rope", 2)], 1, false, 1),
            ("footballhat", vec![("pigskin", 1), ("rope", 1)], 1, false, 1),
            ("rope", vec![("cutgrass", 3)], 0, false, 1),
            ("boards", vec![("log", 4)], 0, false, 1),
            ("cutstone", vec![("rocks", 3)], 0, false, 1),
            ("researchlab", vec![("log", 4), ("rocks", 4), ("goldnugget", 4)], 0, true, 1),
            ("cookpot", vec![("charcoal", 6), ("twigs", 6), ("cutstone", 3)], 1, true, 1),
        ];
        for (name, ingredients, tech_tier, is_structure, output_count) in defaults {
            registry.register(RecipeDef {
                name: name.to_owned(),
                ingredients: ingredients
                    .into_iter()
                    .map(|(prefab, count)| (prefab.to_owned(), count))
                    .collect(),
                tech_tier,
                is_structure,
                output_count,
            });
        }
        registry
    }

    /// Registers or replaces a recipe; suitable for Mod AddRecipe/AddRecipe2 injection.
    pub fn register(&mut self, recipe: RecipeDef) {
        self.recipes.insert(recipe.name.clone(), recipe);
    }

    pub fn get(&self, name: &str) -> Option<&RecipeDef> {
        self.recipes.get(name)
    }

    pub fn can_craft(
        &self,
        name: &str,
        inv: &Inventory,
        world: &EcsWorld,
        px: f32,
        pz: f32,
    ) -> bool {
        self.get(name).is_some_and(|recipe| {
            recipe
                .ingredients
                .iter()
                .all(|(prefab, count)| inv.count_item(prefab) >= *count)
                && inv.has_science_tier(world, px, pz, recipe.tech_tier)
                && (recipe.is_structure || inventory_can_add(inv, &recipe.name, recipe.output_count))
        })
    }

    pub fn list_names(&self) -> Vec<&str> {
        self.recipes.keys().map(String::as_str).collect()
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PlayerController {
    pub entity_id: u32,
    pub inventory: Inventory,
    pub name: String,
    pub score_chops: u32,
    pub score_mines: u32,
    pub score_kills: u32,
    pub score_crafts: u32,
    pub last_action_msg: String,
}

impl PlayerController {
    pub fn new(entity_id: u32, name: impl Into<String>) -> Self {
        Self {
            entity_id,
            inventory: Inventory::new(),
            name: name.into(),
            score_chops: 0,
            score_mines: 0,
            score_kills: 0,
            score_crafts: 0,
            last_action_msg: String::new(),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum ActionOutcome {
    None,
    PickedUp { prefab: String, count: u16 },
    Picked { prefab: String },
    Chopped { target_id: u32, felled: bool },
    Mined { target_id: u32, broken: bool },
    Attacked { target_id: u32, damage: f32, killed: bool },
    Equipped { prefab: String, slot: EquipSlot },
    Ate { prefab: String, hp: f32, hunger: f32, sanity: f32 },
    Refueled { target_id: u32, fuel_added: f32 },
    Crafted { recipe: String, placed_id: Option<u32> },
}

pub fn cmd_move_intent(
    world: &mut EcsWorld,
    player: &PlayerController,
    dir_x: f32,
    dir_z: f32,
    on_road: bool,
) {
    let Some(slot) = world.slot_of(player.entity_id) else {
        return;
    };
    let dx = if dir_x.is_finite() { dir_x } else { 0.0 };
    let dz = if dir_z.is_finite() { dir_z } else { 0.0 };
    let magnitude = dx.hypot(dz);
    if magnitude <= f32::EPSILON {
        world.vel_x[slot] = 0.0;
        world.vel_z[slot] = 0.0;
        world.sg_state[slot] = SgState::Idle;
        return;
    }
    let speed = world.run_speed[slot].max(0.0) * if on_road { 1.3 } else { 1.0 };
    world.vel_x[slot] = dx / magnitude * speed;
    world.vel_z[slot] = dz / magnitude * speed;
    world.facing_rad[slot] = dz.atan2(dx);
    world.sg_state[slot] = SgState::Run;
}

pub fn cmd_smart_action(world: &mut EcsWorld, player: &mut PlayerController) -> ActionOutcome {
    let Some(player_slot) = world.slot_of(player.entity_id) else {
        return ActionOutcome::None;
    };
    let (px, pz) = (world.pos_x[player_slot], world.pos_z[player_slot]);

    if let Some(target) = nearest_entity(world, px, pz, 4.5, 0, 0, |slot, _| {
        world.comp_mask[slot] & COMP_INVENTORY_ITEM != 0
    }) {
        let slot = target;
        let prefab = world.prefab_name(slot).to_owned();
        let count = world.stack_count[slot].max(1);
        let remaining = player.inventory.add_item(&prefab, count);
        let added = count - remaining;
        if added > 0 {
            if remaining == 0 {
                world.despawn_slot(slot);
            } else {
                world.stack_count[slot] = remaining;
            }
            player.last_action_msg = format!("捡起 {prefab} x{added}");
            return ActionOutcome::PickedUp { prefab, count: added };
        }
    }

    if let Some(slot) = nearest_entity(world, px, pz, 4.5, TAG_PICKABLE, 0, |slot, _| {
        world.comp_mask[slot] & COMP_PICKABLE != 0
    }) {
        let prefab = world.prefab_name(slot).to_owned();
        world.sg_state[player_slot] = SgState::Pick;
        world.tag_masks[slot] &= !TAG_PICKABLE;
        world.comp_mask[slot] &= !COMP_PICKABLE;
        world.grid.mark_static_dirty();
        world.emit_hook(slot, HOOK_ON_PICKED, player.entity_id, 1.0);
        collect_loot(world, player, &prefab, world.pos_x[slot], world.pos_z[slot]);
        player.last_action_msg = format!("采集 {prefab}");
        return ActionOutcome::Picked { prefab };
    }

    if player.inventory.hand.as_ref().map_or(true, |item| item.prefab != "axe")
        && player.inventory.count_item("axe") > 0
    {
        equip_from_inventory(player, EquipSlot::Hand, "axe");
    }
    if player.inventory.hand.as_ref().is_some_and(|item| item.prefab == "axe") {
        if let Some(slot) = nearest_entity(world, px, pz, 4.5, TAG_TREE, 0, |slot, _| {
            world.comp_mask[slot] & COMP_WORKABLE != 0
                && world.work_action[slot] == WorkAction::Chop
                && world.work_left[slot] > 0.0
        }) {
            return work_target(world, player, player_slot, slot, true);
        }
    }

    if player.inventory.hand.as_ref().map_or(true, |item| item.prefab != "pickaxe")
        && player.inventory.count_item("pickaxe") > 0
    {
        equip_from_inventory(player, EquipSlot::Hand, "pickaxe");
    }
    if player.inventory.hand.as_ref().is_some_and(|item| item.prefab == "pickaxe") {
        if let Some(slot) = nearest_entity(world, px, pz, 4.5, TAG_BOULDER, 0, |slot, _| {
            world.comp_mask[slot] & COMP_WORKABLE != 0
                && world.work_action[slot] == WorkAction::Mine
                && world.work_left[slot] > 0.0
        }) {
            return work_target(world, player, player_slot, slot, false);
        }
    }
    ActionOutcome::None
}

pub fn cmd_force_attack(world: &mut EcsWorld, player: &mut PlayerController) -> ActionOutcome {
    let Some(player_slot) = world.slot_of(player.entity_id) else {
        return ActionOutcome::None;
    };
    let (px, pz) = (world.pos_x[player_slot], world.pos_z[player_slot]);
    let target = nearest_entity(world, px, pz, 4.0, 0, TAG_DEAD, |slot, _| {
        world.tag_masks[slot] & (TAG_HOSTILE | TAG_ANIMAL) != 0
            && world.comp_mask[slot] & COMP_HEALTH != 0
            && world.hp[slot] > 0.0
            && slot != player_slot
    });
    let Some(target_slot) = target else {
        return ActionOutcome::None;
    };
    let weapon = player.inventory.hand.as_ref().map(|item| item.prefab.as_str());
    let damage = match weapon {
        Some("spear") => 34.0,
        Some("axe" | "pickaxe") => 27.2,
        Some("torch") => 17.0,
        _ => 10.0,
    };
    let target_id = world.ids[target_slot];
    let old_prefab = world.prefab_name(target_slot).to_owned();
    world.sg_state[player_slot] = SgState::Attack;
    world.sg_state[target_slot] = SgState::Hit;
    world.hp[target_slot] = (world.hp[target_slot] - damage).max(0.0);
    world.emit_hook(player_slot, HOOK_ON_ATTACK, target_id, damage);
    world.emit_hook(target_slot, crate::ecs::HOOK_ON_HIT, player.entity_id, damage);
    let killed = world.hp[target_slot] <= 0.0;
    if killed {
        let (x, z) = (world.pos_x[target_slot], world.pos_z[target_slot]);
        world.emit_hook(target_slot, HOOK_ON_DEATH, player.entity_id, 0.0);
        world.despawn_slot(target_slot);
        drop_loot(world, &old_prefab, x, z);
        player.score_kills = player.score_kills.saturating_add(1);
    }
    player.last_action_msg = if killed {
        format!("击杀 {old_prefab}")
    } else {
        format!("攻击 {old_prefab}，造成 {damage:.1} 伤害")
    };
    ActionOutcome::Attacked {
        target_id,
        damage,
        killed,
    }
}

pub fn cmd_use_slot(
    world: &mut EcsWorld,
    player: &mut PlayerController,
    hotbar_idx: usize,
) -> ActionOutcome {
    let Some(slot) = player.inventory.slots.get(hotbar_idx).and_then(Option::as_ref) else {
        return ActionOutcome::None;
    };
    let prefab = slot.prefab.clone();
    let Some(player_slot) = world.slot_of(player.entity_id) else {
        return ActionOutcome::None;
    };
    let (px, pz) = (world.pos_x[player_slot], world.pos_z[player_slot]);

    if let Some(equip_slot) = equipment_slot(&prefab) {
        equip_from_inventory(player, equip_slot, &prefab);
        world.armor_absorb[player_slot] = player
            .inventory
            .body
            .as_ref()
            .map(|item| armor_absorb(&item.prefab))
            .unwrap_or(0.0);
        let absorb = world.armor_absorb[player_slot];
        world.emit_hook(player_slot, crate::ecs::HOOK_ON_EQUIP, 0, absorb);
        player.last_action_msg = format!("装备 {prefab}");
        return ActionOutcome::Equipped {
            prefab,
            slot: equip_slot,
        };
    }

    if let Some((hp, hunger, sanity)) = food_values(&prefab) {
        player.inventory.consume_item(&prefab, 1);
        let new_hp;
        let new_hunger;
        let new_sanity;
        if let Some(index) = world.slot_of(player.entity_id) {
            world.hp[index] = (world.hp[index] + hp).clamp(0.0, world.max_hp[index]);
            world.hunger[index] = (world.hunger[index] + hunger).clamp(0.0, world.max_hunger[index]);
            world.sanity[index] = (world.sanity[index] + sanity).clamp(0.0, world.max_sanity[index]);
            new_hp = world.hp[index];
            new_hunger = world.hunger[index];
            new_sanity = world.sanity[index];
            world.emit_hook(index, HOOK_ON_EAT, 0, hunger);
        } else {
            return ActionOutcome::None;
        }
        player.last_action_msg = format!("吃下 {prefab}");
        return ActionOutcome::Ate {
            prefab,
            hp: new_hp,
            hunger: new_hunger,
            sanity: new_sanity,
        };
    }

    if matches!(prefab.as_str(), "log" | "twigs" | "cutgrass" | "charcoal") {
        if let Some(fire) = nearest_entity(world, px, pz, 4.5, 0, 0, |slot, fire_prefab| {
            matches!(fire_prefab, "campfire" | "firepit") && world.comp_mask[slot] & COMP_FUELED != 0
        }) {
            let amount: f32 = match prefab.as_str() {
                "log" => 80.0,
                "charcoal" => 45.0,
                "twigs" | "cutgrass" => 15.0,
                _ => 0.0,
            };
            if player.inventory.consume_item(&prefab, 1) {
                let fuel_added = amount.min((world.fuel_max[fire] - world.fuel_rem[fire]).max(0.0));
                world.fuel_rem[fire] += fuel_added;
                world.burn_timer[fire] = world.burn_timer[fire].max(world.fuel_rem[fire]);
                world.light_radius[fire] = if world.fuel_rem[fire] > 0.0 {
                    if world.prefab_name(fire) == "firepit" { 12.0 } else { 9.0 }
                } else {
                    0.0
                };
                player.last_action_msg = format!("为火堆添柴 {prefab}");
                return ActionOutcome::Refueled {
                    target_id: world.ids[fire],
                    fuel_added,
                };
            }
        }
    }
    ActionOutcome::None
}

pub fn cmd_craft(
    world: &mut EcsWorld,
    player: &mut PlayerController,
    recipes: &RecipeRegistry,
    recipe_name: &str,
) -> ActionOutcome {
    let Some(player_slot) = world.slot_of(player.entity_id) else {
        return ActionOutcome::None;
    };
    let (px, pz) = (world.pos_x[player_slot], world.pos_z[player_slot]);
    let Some(recipe) = recipes.get(recipe_name).cloned() else {
        return ActionOutcome::None;
    };
    if !recipes.can_craft(recipe_name, &player.inventory, world, px, pz) {
        return ActionOutcome::None;
    }
    for (prefab, count) in &recipe.ingredients {
        if !player.inventory.consume_item(prefab, *count) {
            return ActionOutcome::None;
        }
    }
    let placed_id = if recipe.is_structure {
        let facing = world.facing_rad[player_slot];
        let x = px + facing.cos() * 2.0;
        let z = pz + facing.sin() * 2.0;
        let id = world.spawn_prefab(&recipe.name, x, z);
        if let Some(slot) = world.slot_of(id) {
            world.emit_hook(slot, HOOK_ON_BUILT, player.entity_id, 1.0);
        }
        world.rebuild_grid();
        Some(id)
    } else {
        let _remaining = player.inventory.add_item(&recipe.name, recipe.output_count);
        None
    };
    player.score_crafts = player.score_crafts.saturating_add(1);
    player.last_action_msg = format!("制作 {}", recipe.name);
    ActionOutcome::Crafted {
        recipe: recipe.name,
        placed_id,
    }
}

fn work_target(
    world: &mut EcsWorld,
    player: &mut PlayerController,
    player_slot: usize,
    target_slot: usize,
    chop: bool,
) -> ActionOutcome {
    let target_id = world.ids[target_slot];
    let prefab = world.prefab_name(target_slot).to_owned();
    world.sg_state[player_slot] = if chop { SgState::Chop } else { SgState::Mine };
    world.work_left[target_slot] = (world.work_left[target_slot] - 1.0).max(0.0);
    world.emit_hook(target_slot, HOOK_ON_WORKED, player.entity_id, 1.0);
    let broken = world.work_left[target_slot] <= 0.0;
    if broken {
        let (x, z) = (world.pos_x[target_slot], world.pos_z[target_slot]);
        world.despawn_slot(target_slot);
        drop_loot(world, &prefab, x, z);
        if chop {
            player.score_chops = player.score_chops.saturating_add(1);
        } else {
            player.score_mines = player.score_mines.saturating_add(1);
        }
    }
    player.last_action_msg = if chop {
        format!("砍伐 {prefab}")
    } else {
        format!("开采 {prefab}")
    };
    if chop {
        ActionOutcome::Chopped {
            target_id,
            felled: broken,
        }
    } else {
        ActionOutcome::Mined {
            target_id,
            broken,
        }
    }
}

fn nearest_entity<F>(
    world: &EcsWorld,
    x: f32,
    z: f32,
    radius: f32,
    must_tag: u64,
    cant_tag: u64,
    mut predicate: F,
) -> Option<usize>
where
    F: FnMut(usize, &str) -> bool,
{
    if !x.is_finite() || !z.is_finite() || !radius.is_finite() || radius < 0.0 {
        return None;
    }
    let radius_squared = radius * radius;
    let mut nearest: Option<(usize, f32, u32)> = None;
    for slot in 0..world.ids.len() {
        if world.alive.get(slot).copied() != Some(1)
            || world.tag_masks[slot] & must_tag != must_tag
            || world.tag_masks[slot] & cant_tag != 0
        {
            continue;
        }
        let dx = world.pos_x[slot] - x;
        let dz = world.pos_z[slot] - z;
        let distance_squared = dx * dx + dz * dz;
        if distance_squared > radius_squared || !predicate(slot, world.prefab_name(slot)) {
            continue;
        }
        let candidate = (slot, distance_squared, world.ids[slot]);
        if nearest
            .as_ref()
            .map_or(true, |best| candidate.1.total_cmp(&best.1).then(candidate.2.cmp(&best.2)).is_lt())
        {
            nearest = Some(candidate);
        }
    }
    nearest.map(|(slot, _, _)| slot)
}

fn drop_loot(world: &mut EcsWorld, prefab: &str, x: f32, z: f32) {
    for &(item, count) in EcsWorld::loot_table_for(prefab) {
        let id = world.spawn_prefab(item, x, z);
        if let Some(slot) = world.slot_of(id) {
            world.stack_count[slot] = count.max(1);
        }
    }
}

fn collect_loot(world: &mut EcsWorld, player: &mut PlayerController, prefab: &str, x: f32, z: f32) {
    for &(item, count) in EcsWorld::loot_table_for(prefab) {
        let remaining = player.inventory.add_item(item, count);
        if remaining > 0 {
            let id = world.spawn_prefab(item, x, z);
            if let Some(slot) = world.slot_of(id) {
                world.stack_count[slot] = remaining;
            }
        }
    }
}

fn item_max_stack(prefab: &str) -> u16 {
    if equipment_slot(prefab).is_some() || matches!(prefab, "axe" | "pickaxe" | "spear" | "torch") {
        1
    } else {
        40
    }
}

fn equipment_slot(prefab: &str) -> Option<EquipSlot> {
    match prefab {
        "axe" | "pickaxe" | "spear" | "torch" => Some(EquipSlot::Hand),
        "logsuit" => Some(EquipSlot::Body),
        "footballhat" => Some(EquipSlot::Head),
        _ => None,
    }
}

fn equip_from_inventory(player: &mut PlayerController, equip_slot: EquipSlot, prefab: &str) {
    let index = player
        .inventory
        .slots
        .iter()
        .position(|slot| slot.as_ref().is_some_and(|item| item.prefab == prefab));
    let Some(index) = index else {
        return;
    };
    let Some(new_item) = player.inventory.slots[index].take() else {
        return;
    };
    let old_item = match equip_slot {
        EquipSlot::Hand => player.inventory.hand.replace(new_item),
        EquipSlot::Body => player.inventory.body.replace(new_item),
        EquipSlot::Head => player.inventory.head.replace(new_item),
    };
    if let Some(old_item) = old_item {
        // The source slot was just vacated, so swapping cannot lose equipment.
        player.inventory.slots[index] = Some(old_item);
    }
}

fn armor_absorb(prefab: &str) -> f32 {
    match prefab {
        "logsuit" | "footballhat" => 0.8,
        _ => 0.0,
    }
}

fn food_values(prefab: &str) -> Option<(f32, f32, f32)> {
    match prefab {
        "berries" => Some((0.0, 9.375, 0.0)),
        "meat" => Some((-3.0, 25.0, -10.0)),
        "cookedmeat" => Some((1.0, 25.0, 0.0)),
        "meatballs" => Some((3.0, 62.5, 5.0)),
        "pierogi" => Some((40.0, 37.5, 5.0)),
        "meaty_stew" => Some((12.0, 150.0, 5.0)),
        "monsterlasagna" => Some((-20.0, 37.5, -20.0)),
        "wetgoop" => Some((0.0, 0.0, 0.0)),
        _ => None,
    }
}

fn inventory_can_add(inv: &Inventory, prefab: &str, count: u16) -> bool {
    if count == 0 {
        return true;
    }
    let max_stack = item_max_stack(prefab);
    let existing_room: u32 = inv
        .slots
        .iter()
        .flatten()
        .filter(|stack| stack.prefab == prefab)
        .map(|stack| stack.max_stack.saturating_sub(stack.count) as u32)
        .sum();
    let empty_slots = inv.slots.iter().filter(|slot| slot.is_none()).count() as u32;
    existing_room + empty_slots * max_stack as u32 >= count as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tuning::OfficialTuning;

    #[test]
    fn headless_600_tick_survival_loop() {
        let mut world = EcsWorld::with_capacity(OfficialTuning::default_cleanroom(), 32);
        let player_id = world.spawn_prefab("wilson", 0.0, 0.0);
        let mut player = PlayerController::new(player_id, "Wilson");
        let recipes = RecipeRegistry::new_default();

        // Collect actual plant drops plus flint, then craft an axe.
        for x in [-1.5, 0.0, 1.5] {
            world.spawn_prefab("grass", x, 0.0);
        }
        world.spawn_prefab("sapling", 0.0, 1.5);
        let flint_id = world.spawn_prefab("flint", 0.0, -1.0);
        if let Some(slot) = world.slot_of(flint_id) {
            world.stack_count[slot] = 2;
        }
        world.rebuild_grid();
        for _ in 0..8 {
            let _ = cmd_smart_action(&mut world, &mut player);
        }
        assert!(player.inventory.count_item("cutgrass") >= 3);
        assert!(player.inventory.count_item("twigs") >= 1);
        assert!(player.inventory.count_item("flint") >= 1);
        assert!(matches!(
            cmd_craft(&mut world, &mut player, &recipes, "axe"),
            ActionOutcome::Crafted { .. }
        ));

        let tree_id = world.spawn_prefab("evergreen", 2.0, 0.0);
        world.rebuild_grid();
        for _ in 0..8 {
            let outcome = cmd_smart_action(&mut world, &mut player);
            assert!(matches!(outcome, ActionOutcome::Chopped { .. }));
        }
        assert!(world.slot_of(tree_id).is_none());
        // Pick up the felled tree's log and a supplemental log for the fire.
        let extra_log = world.spawn_prefab("log", 0.0, 0.0);
        if let Some(slot) = world.slot_of(extra_log) {
            world.stack_count[slot] = 2;
        }
        world.rebuild_grid();
        for _ in 0..4 {
            let _ = cmd_smart_action(&mut world, &mut player);
        }
        assert!(player.inventory.count_item("log") >= 2);
        assert!(matches!(
            cmd_craft(&mut world, &mut player, &recipes, "campfire"),
            ActionOutcome::Crafted {
                placed_id: Some(_),
                ..
            }
        ));

        // Night is deliberately simulated for enough time to reach Charlie's
        // darkness timer; the lit campfire must keep Wilson safe.
        world.is_night = true;
        world.rebuild_grid();
        let player_slot = world.slot_of(player_id).unwrap();
        let hp_before_night = world.hp[player_slot];
        for tick in 0..300 {
            if tick == 10 {
                let spider = world.spawn_prefab("spider", 3.0, 0.0);
                world.rebuild_grid();
                let before = world.hp[world.slot_of(player_id).unwrap()];
                // Axes are equipped automatically by the Space-style command.
                let mut saw_damage = false;
                for _ in 0..4 {
                    if let ActionOutcome::Attacked { damage, killed, .. } =
                        cmd_force_attack(&mut world, &mut player)
                    {
                        saw_damage |= damage > 0.0;
                        if killed {
                            break;
                        }
                    }
                }
                assert!(saw_damage);
                assert!(world.slot_of(spider).is_none());
                assert!(world.hp[world.slot_of(player_id).unwrap()] <= before);
                world.rebuild_grid();
                for _ in 0..4 {
                    let _ = cmd_smart_action(&mut world, &mut player);
                }
                assert!(player.inventory.count_item("monstermeat") > 0);
            }
            let _ = world.step_parallel(1.0 / 30.0);
        }
        let player_slot = world.slot_of(player_id).unwrap();
        assert!(world.hp[player_slot] > 0.0);
        assert!(world.hp[player_slot] >= hp_before_night - 1.0);
        assert!(player.score_chops >= 1);
        assert!(player.score_kills >= 1);
        assert!(world.sanity[player_slot] < world.max_sanity[player_slot]);
        assert!(world.hunger[player_slot] < world.max_hunger[player_slot]);
    }
}
