use crate::input::{DragPayload, PlacementGhost};
use crate::ui_layout::{UiHitTarget, UiLayout};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientScreen {
    MainMenu,
    CharacterSelect,
    InGame,
    PauseMenu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CraftTab {
    Tools,
    Light,
    Survival,
    Food,
    Science,
    Fight,
    Structures,
    Refine,
    Magic,
}

impl CraftTab {
    pub const ALL: [Self; 9] = [
        Self::Tools,
        Self::Light,
        Self::Survival,
        Self::Food,
        Self::Science,
        Self::Fight,
        Self::Structures,
        Self::Refine,
        Self::Magic,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Tools => "TOOLS",
            Self::Light => "LIGHT",
            Self::Survival => "SURVIVAL",
            Self::Food => "FOOD",
            Self::Science => "SCIENCE",
            Self::Fight => "FIGHT",
            Self::Structures => "STRUCTURES",
            Self::Refine => "REFINE",
            Self::Magic => "MAGIC",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TechTierRequirement {
    None,
    ScienceOne,
    ScienceTwo,
    MagicOne,
}

impl TechTierRequirement {
    pub const fn level(self) -> u8 {
        match self {
            Self::None => 0,
            Self::ScienceOne => 1,
            Self::ScienceTwo => 2,
            Self::MagicOne => 3,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "NO PROTOTYPER",
            Self::ScienceOne => "SCIENCE I",
            Self::ScienceTwo => "SCIENCE II",
            Self::MagicOne => "MAGIC I",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ingredient {
    pub item_code: u8,
    pub count: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecipeInfo {
    pub code: u8,
    pub name: &'static str,
    pub tab: CraftTab,
    pub ingredients: &'static [Ingredient],
    pub tech_tier: TechTierRequirement,
    pub is_deployable: bool,
}

const fn ingredient(item_code: u8, count: u16) -> Ingredient {
    Ingredient { item_code, count }
}

pub const CRAFT_RECIPES: [RecipeInfo; 36] = [
    RecipeInfo { code: 1, name: "Axe", tab: CraftTab::Tools, ingredients: &[ingredient(1, 1), ingredient(3, 1)], tech_tier: TechTierRequirement::None, is_deployable: false },
    RecipeInfo { code: 2, name: "Campfire", tab: CraftTab::Structures, ingredients: &[ingredient(2, 3), ingredient(4, 2)], tech_tier: TechTierRequirement::None, is_deployable: true },
    RecipeInfo { code: 3, name: "Pickaxe", tab: CraftTab::Tools, ingredients: &[ingredient(1, 2), ingredient(3, 2)], tech_tier: TechTierRequirement::None, is_deployable: false },
    RecipeInfo { code: 4, name: "Torch", tab: CraftTab::Light, ingredients: &[ingredient(2, 2), ingredient(1, 2)], tech_tier: TechTierRequirement::None, is_deployable: false },
    RecipeInfo { code: 5, name: "Grass Suit", tab: CraftTab::Fight, ingredients: &[ingredient(2, 10), ingredient(1, 2)], tech_tier: TechTierRequirement::None, is_deployable: false },
    RecipeInfo { code: 6, name: "Science Machine", tab: CraftTab::Science, ingredients: &[ingredient(9, 1), ingredient(4, 4), ingredient(8, 4)], tech_tier: TechTierRequirement::None, is_deployable: true },
    RecipeInfo { code: 7, name: "Fire Pit", tab: CraftTab::Structures, ingredients: &[ingredient(4, 2), ingredient(8, 12)], tech_tier: TechTierRequirement::None, is_deployable: true },
    RecipeInfo { code: 8, name: "Rope", tab: CraftTab::Refine, ingredients: &[ingredient(2, 3)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: false },
    RecipeInfo { code: 9, name: "Boards", tab: CraftTab::Refine, ingredients: &[ingredient(4, 4)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: false },
    RecipeInfo { code: 10, name: "Cut Stone", tab: CraftTab::Refine, ingredients: &[ingredient(8, 3)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: false },
    RecipeInfo { code: 11, name: "Spear", tab: CraftTab::Fight, ingredients: &[ingredient(1, 2), ingredient(12, 1), ingredient(3, 1)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: false },
    RecipeInfo { code: 12, name: "Wood Armor", tab: CraftTab::Fight, ingredients: &[ingredient(4, 8), ingredient(12, 2)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: false },
    RecipeInfo { code: 13, name: "Crock Pot", tab: CraftTab::Food, ingredients: &[ingredient(14, 3), ingredient(25, 6), ingredient(1, 6)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: true },
    RecipeInfo { code: 14, name: "Backpack", tab: CraftTab::Survival, ingredients: &[ingredient(2, 4), ingredient(1, 4)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: false },
    RecipeInfo { code: 15, name: "Winter Hat", tab: CraftTab::Survival, ingredients: &[ingredient(46, 4), ingredient(23, 4)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: false },
    RecipeInfo { code: 16, name: "Beefalo Hat", tab: CraftTab::Survival, ingredients: &[ingredient(46, 6), ingredient(23, 2)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: false },
    RecipeInfo { code: 17, name: "Umbrella", tab: CraftTab::Survival, ingredients: &[ingredient(1, 6), ingredient(47, 1), ingredient(23, 2)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: false },
    RecipeInfo { code: 18, name: "Thermal Stone", tab: CraftTab::Survival, ingredients: &[ingredient(8, 6), ingredient(3, 3)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: false },
    RecipeInfo { code: 19, name: "Chest", tab: CraftTab::Structures, ingredients: &[ingredient(13, 3)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: true },
    RecipeInfo { code: 20, name: "Ice Box", tab: CraftTab::Structures, ingredients: &[ingredient(9, 2), ingredient(14, 2), ingredient(13, 1)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: true },
    RecipeInfo { code: 21, name: "Farm Plot", tab: CraftTab::Structures, ingredients: &[ingredient(2, 8), ingredient(43, 4), ingredient(4, 4)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: true },
    RecipeInfo { code: 22, name: "Telltale Heart", tab: CraftTab::Survival, ingredients: &[ingredient(24, 1), ingredient(2, 3)], tech_tier: TechTierRequirement::None, is_deployable: false },
    RecipeInfo { code: 23, name: "Lantern", tab: CraftTab::Light, ingredients: &[ingredient(54, 2), ingredient(1, 3), ingredient(12, 2)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: false },
    RecipeInfo { code: 24, name: "Miner Hat", tab: CraftTab::Light, ingredients: &[ingredient(36, 1), ingredient(9, 1), ingredient(54, 1)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: false },
    RecipeInfo { code: 25, name: "Electrical Doodad", tab: CraftTab::Science, ingredients: &[ingredient(9, 2), ingredient(14, 1)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: false },
    RecipeInfo { code: 26, name: "Alchemy Engine", tab: CraftTab::Science, ingredients: &[ingredient(13, 4), ingredient(14, 2), ingredient(66, 2)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: true },
    RecipeInfo { code: 27, name: "Shadow Manipulator", tab: CraftTab::Science, ingredients: &[ingredient(79, 4), ingredient(13, 4), ingredient(67, 1)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: true },
    RecipeInfo { code: 28, name: "Top Hat", tab: CraftTab::Magic, ingredients: &[ingredient(23, 6)], tech_tier: TechTierRequirement::ScienceTwo, is_deployable: false },
    RecipeInfo { code: 29, name: "Football Helmet", tab: CraftTab::Fight, ingredients: &[ingredient(47, 1), ingredient(12, 1)], tech_tier: TechTierRequirement::ScienceTwo, is_deployable: false },
    RecipeInfo { code: 30, name: "Ham Bat", tab: CraftTab::Fight, ingredients: &[ingredient(47, 1), ingredient(1, 2), ingredient(18, 2)], tech_tier: TechTierRequirement::ScienceTwo, is_deployable: false },
    RecipeInfo { code: 31, name: "Marble Suit", tab: CraftTab::Fight, ingredients: &[ingredient(61, 12), ingredient(12, 4)], tech_tier: TechTierRequirement::ScienceTwo, is_deployable: false },
    RecipeInfo { code: 32, name: "Tent", tab: CraftTab::Survival, ingredients: &[ingredient(23, 6), ingredient(1, 4), ingredient(12, 3)], tech_tier: TechTierRequirement::ScienceTwo, is_deployable: true },
    RecipeInfo { code: 33, name: "Dark Sword", tab: CraftTab::Magic, ingredients: &[ingredient(74, 1), ingredient(75, 5)], tech_tier: TechTierRequirement::MagicOne, is_deployable: false },
    RecipeInfo { code: 34, name: "Shadow Armor", tab: CraftTab::Magic, ingredients: &[ingredient(75, 5), ingredient(76, 3)], tech_tier: TechTierRequirement::MagicOne, is_deployable: false },
    RecipeInfo { code: 35, name: "Pan Flute", tab: CraftTab::Magic, ingredients: &[ingredient(77, 5), ingredient(78, 1), ingredient(12, 1)], tech_tier: TechTierRequirement::MagicOne, is_deployable: false },
    RecipeInfo { code: 36, name: "The End Is Nigh", tab: CraftTab::Magic, ingredients: &[ingredient(76, 2), ingredient(42, 1), ingredient(43, 1)], tech_tier: TechTierRequirement::ScienceOne, is_deployable: false },
];

pub fn recipe_info(code: u8) -> Option<&'static RecipeInfo> {
    CRAFT_RECIPES.get(code.checked_sub(1)? as usize).filter(|recipe| recipe.code == code)
}

pub fn recipes_for_tab(tab: CraftTab) -> impl Iterator<Item = &'static RecipeInfo> {
    CRAFT_RECIPES.iter().filter(move |recipe| recipe.tab == tab)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InventoryItem {
    pub item_code: u8,
    pub stack: u16,
    pub durability_pct: Option<u8>,
    pub freshness_pct: Option<u8>,
}

impl InventoryItem {
    pub const EMPTY: Self = Self { item_code: 0, stack: 0, durability_pct: None, freshness_pct: None };
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ClockPhase {
    Day,
    Dusk,
    Night,
}

impl ClockPhase {
    pub const fn label(self) -> &'static str {
        match self { Self::Day => "DAY", Self::Dusk => "DUSK", Self::Night => "NIGHT" }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VitalsReadout {
    pub health: f32,
    pub hunger: f32,
    pub sanity: f32,
    pub temperature: f32,
    pub wetness: f32,
    pub day_progress: f32,
    pub phase: ClockPhase,
}

impl Default for VitalsReadout {
    fn default() -> Self {
        Self { health: 0.82, hunger: 0.67, sanity: 0.74, temperature: 0.60, wetness: 0.12, day_progress: 0.38, phase: ClockPhase::Day }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerOverlay {
    Chest,
    IceBox,
    CookPot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerButton {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiKey {
    Escape,
    Enter,
    Backspace,
    Character(char),
    M,
    V,
    F5,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UiAction {
    StartHostPlay,
    ConnectServer(String),
    SelectCharacter(u8),
    CraftRecipe(u8),
    StartPlacement(u8),
    DeployAt { recipe_code: u8, x: f32, z: f32 },
    UseInventorySlot(u8),
    EquipOrSwapSlots { from: u8, to: u8 },
    TransferContainerSlot { from_inv: u8, slot: u8 },
    TakeContainerSlot { slot: u8, to_inv: u8 },
    TriggerSave,
    ToggleMute,
    ToggleMinimap,
    ReturnToMenu,
    QuitApp,
    WorldClick { x: f32, y: f32, button: PointerButton },
}

#[derive(Debug, Clone, Copy)]
struct PointerPress {
    x: f32,
    y: f32,
    button: PointerButton,
    target: Option<UiHitTarget>,
    dragging: bool,
}

#[derive(Debug, Clone)]
pub struct UiState {
    pub screen: ClientScreen,
    pub selected_character: u8,
    pub join_address: String,
    pub join_address_focused: bool,
    pub craft_tab: CraftTab,
    pub hovered_recipe: Option<u8>,
    pub hovered_inventory_slot: Option<u8>,
    pub hovered_target: Option<UiHitTarget>,
    pub pointer_position: Option<(f32, f32)>,
    pub active_drag: Option<DragPayload>,
    pub placement_ghost: Option<PlacementGhost>,
    pub open_container: Option<ContainerOverlay>,
    pub muted: bool,
    pub master_volume: f32,
    pub vitals: VitalsReadout,
    pub minimap_open: bool,
    pub inventory: [InventoryItem; 15],
    pub equipment: [InventoryItem; 3],
    pub container_items: Vec<InventoryItem>,
    pub available_items: [u16; 80],
    pub highest_tech_tier: u8,
    pub prototyped_recipes: u64,
    pub status_message: Option<String>,
    pointer_press: Option<PointerPress>,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            screen: ClientScreen::MainMenu,
            selected_character: 0,
            join_address: String::new(),
            join_address_focused: false,
            craft_tab: CraftTab::Tools,
            hovered_recipe: None,
            hovered_inventory_slot: None,
            hovered_target: None,
            pointer_position: None,
            active_drag: None,
            placement_ghost: None,
            open_container: None,
            muted: false,
            master_volume: 1.0,
            vitals: VitalsReadout::default(),
            minimap_open: false,
            inventory: [InventoryItem::EMPTY; 15],
            equipment: [InventoryItem::EMPTY; 3],
            container_items: Vec::new(),
            available_items: [0; 80],
            highest_tech_tier: 0,
            prototyped_recipes: 0,
            status_message: None,
            pointer_press: None,
        }
    }
}

impl UiState {
    pub fn set_master_volume(&mut self, volume: f32) -> bool {
        if !volume.is_finite() { return false; }
        self.master_volume = volume.clamp(0.0, 1.0);
        true
    }

    pub fn recipe_craftable(&self, code: u8) -> bool {
        let Some(recipe) = recipe_info(code) else { return false };
        recipe.tech_tier.level() <= self.highest_tech_tier
            && recipe.ingredients.iter().all(|item| {
                self.available_items.get(item.item_code as usize).copied().unwrap_or(0) >= item.count
            })
    }

    pub fn refresh_inventory_counts(&mut self) {
        self.available_items = [0; 80];
        for item in self.inventory.iter().chain(self.equipment.iter()) {
            if let Some(count) = self.available_items.get_mut(item.item_code as usize) {
                *count = count.saturating_add(item.stack);
            }
        }
    }

    pub fn recipe_tooltip(&self, code: u8) -> Option<String> {
        let recipe = recipe_info(code)?;
        let mut lines = vec![recipe.name.to_string()];
        if recipe.ingredients.is_empty() {
            lines.push("No ingredients".to_string());
        } else {
            for ingredient in recipe.ingredients {
                let have = self.available_items.get(ingredient.item_code as usize).copied().unwrap_or(0);
                lines.push(format!("{}: {have}/{}", item_display_name(ingredient.item_code), ingredient.count));
            }
        }
        lines.push(recipe.tech_tier.label().to_string());
        if recipe.is_deployable { lines.push("Place in world".to_string()); }
        Some(lines.join("\n"))
    }

    pub fn inventory_tooltip(&self, slot: u8) -> Option<String> {
        let item = *self.inventory.get(slot as usize)?;
        if item.item_code == 0 || item.stack == 0 { return None; }
        let mut text = format!("{}\nStack: {}", item_display_name(item.item_code), item.stack);
        if let Some(durability) = item.durability_pct { text.push_str(&format!("\nDurability: {}%", durability.min(100))); }
        if let Some(freshness) = item.freshness_pct { text.push_str(&format!("\nFreshness: {}%", freshness.min(100))); }
        Some(text)
    }

    pub fn handle_pointer_move(&mut self, x: f32, y: f32, layout: &UiLayout) -> Vec<UiAction> {
        if !x.is_finite() || !y.is_finite() { return Vec::new(); }
        self.pointer_position = Some((x, y));
        self.hovered_target = layout.hit_test(x, y);
        self.hovered_recipe = self.hovered_target.and_then(|target| match target { UiHitTarget::Recipe(code) => Some(code), _ => None });
        self.hovered_inventory_slot = self.hovered_target.and_then(|target| match target { UiHitTarget::InventorySlot(slot) => Some(slot), _ => None });
        if let Some(press) = &mut self.pointer_press {
            let dx = x - press.x;
            let dy = y - press.y;
            if dx.mul_add(dx, dy * dy) >= 25.0 {
                if let Some(payload) = payload_for_target(press.target) {
                    press.dragging = true;
                    self.active_drag = Some(payload);
                }
            }
        }
        Vec::new()
    }

    pub fn set_placement_position(&mut self, world_x: f32, world_z: f32, valid: bool, reason: Option<String>) {
        if let Some(ghost) = &mut self.placement_ghost {
            if !world_x.is_finite() || !world_z.is_finite() {
                ghost.valid = false;
                ghost.reason = Some("Invalid placement coordinates".to_string());
                return;
            }
            ghost.world_x = world_x;
            ghost.world_z = world_z;
            ghost.valid = valid;
            ghost.reason = reason;
        }
    }

    pub fn handle_pointer_down(&mut self, button: PointerButton, x: f32, y: f32, layout: &UiLayout) -> Vec<UiAction> {
        if !x.is_finite() || !y.is_finite() { return Vec::new(); }
        let target = layout.hit_rects.iter().rev().find(|hit| hit.rect.contains(x, y)).map(|hit| hit.target);
        self.pointer_press = Some(PointerPress { x, y, button, target, dragging: false });
        if button == PointerButton::Right && self.placement_ghost.take().is_some() {
            self.pointer_press = None;
            return Vec::new();
        }
        if button == PointerButton::Left {
            if let Some(ghost) = self.placement_ghost.as_ref() {
                if ghost.valid {
                    if !ghost.world_x.is_finite() || !ghost.world_z.is_finite() {
                        self.placement_ghost = None;
                        self.pointer_press = None;
                        return Vec::new();
                    }
                    let action = UiAction::DeployAt { recipe_code: ghost.recipe_code, x: ghost.world_x, z: ghost.world_z };
                    self.placement_ghost = None;
                    self.pointer_press = None;
                    return vec![action];
                }
                self.pointer_press = None;
                return Vec::new();
            }
        }
        Vec::new()
    }

    pub fn handle_pointer_up(&mut self, button: PointerButton, x: f32, y: f32, layout: &UiLayout) -> Vec<UiAction> {
        let Some(press) = self.pointer_press.take() else { return Vec::new() };
        if !x.is_finite() || !y.is_finite() { self.active_drag = None; return Vec::new(); }
        if press.button != button { self.pointer_press = Some(press); return Vec::new(); }
        let target = layout.hit_rects.iter().rev().find(|hit| hit.rect.contains(x, y)).map(|hit| hit.target);
        let mut actions = Vec::new();
        if press.dragging {
            if button == PointerButton::Left {
                if let (Some(from), Some(to)) = (payload_for_target(press.target), payload_for_target(target)) {
                    match (from, to) {
                        (DragPayload::InventorySlot(from), DragPayload::InventorySlot(to)) => actions.push(UiAction::EquipOrSwapSlots { from, to }),
                        (DragPayload::InventorySlot(from), DragPayload::EquipSlot(to)) => actions.push(UiAction::EquipOrSwapSlots { from, to: 15 + to }),
                        (DragPayload::EquipSlot(from), DragPayload::InventorySlot(to)) => actions.push(UiAction::EquipOrSwapSlots { from: 15 + from, to }),
                        (DragPayload::EquipSlot(from), DragPayload::EquipSlot(to)) => actions.push(UiAction::EquipOrSwapSlots { from: 15 + from, to: 15 + to }),
                        (DragPayload::InventorySlot(from_inv), DragPayload::ContainerSlot(slot)) => actions.push(UiAction::TransferContainerSlot { from_inv, slot }),
                        (DragPayload::ContainerSlot(slot), DragPayload::InventorySlot(to_inv)) => actions.push(UiAction::TakeContainerSlot { slot, to_inv }),
                        _ => {}
                    }
                }
            }
            self.active_drag = None;
            return actions;
        }
        if button == PointerButton::Right {
            if let Some(UiHitTarget::InventorySlot(slot)) = target { actions.push(UiAction::UseInventorySlot(slot)); }
            else if target.is_none() && self.screen == ClientScreen::InGame { actions.push(UiAction::WorldClick { x, y, button }); }
            return actions;
        }
        if let Some(target) = target {
            match target {
                UiHitTarget::MenuHost if self.screen == ClientScreen::MainMenu => { actions.push(UiAction::StartHostPlay); }
                UiHitTarget::MenuCharacterSelect if self.screen == ClientScreen::MainMenu => self.screen = ClientScreen::CharacterSelect,
                UiHitTarget::MenuJoin if self.screen == ClientScreen::MainMenu => {
                    if self.join_address.trim().is_empty() { self.join_address_focused = true; }
                    else { actions.push(UiAction::ConnectServer(self.join_address.trim().to_string())); }
                }
                UiHitTarget::JoinAddress if self.screen == ClientScreen::MainMenu => self.join_address_focused = true,
                UiHitTarget::MenuQuit if self.screen == ClientScreen::MainMenu => actions.push(UiAction::QuitApp),
                UiHitTarget::Character(index) if self.screen == ClientScreen::CharacterSelect => self.selected_character = index.min(5),
                UiHitTarget::StartGame if self.screen == ClientScreen::CharacterSelect => {
                    actions.push(UiAction::SelectCharacter(self.selected_character));
                }
                UiHitTarget::BackToMenu if self.screen == ClientScreen::CharacterSelect => self.screen = ClientScreen::MainMenu,
                UiHitTarget::CraftTab(tab) if self.screen == ClientScreen::InGame => self.craft_tab = tab,
                UiHitTarget::Recipe(code) if self.screen == ClientScreen::InGame => {
                    if let Some(recipe) = recipe_info(code) {
                        if self.recipe_craftable(code) {
                            if recipe.is_deployable { actions.push(UiAction::StartPlacement(code)); }
                            else { actions.push(UiAction::CraftRecipe(code)); }
                        }
                    }
                }
                UiHitTarget::InventorySlot(slot) if self.screen == ClientScreen::InGame => actions.push(UiAction::UseInventorySlot(slot)),
                UiHitTarget::EquipSlot(slot) if self.screen == ClientScreen::InGame => actions.push(UiAction::UseInventorySlot(15 + slot)),
                UiHitTarget::ToggleMinimap if self.screen == ClientScreen::InGame => { self.minimap_open = !self.minimap_open; actions.push(UiAction::ToggleMinimap); }
                UiHitTarget::ToggleMute if matches!(self.screen, ClientScreen::InGame | ClientScreen::PauseMenu) => { self.muted = !self.muted; actions.push(UiAction::ToggleMute); }
                UiHitTarget::Pause if self.screen == ClientScreen::InGame => self.screen = ClientScreen::PauseMenu,
                UiHitTarget::Resume if self.screen == ClientScreen::PauseMenu => self.screen = ClientScreen::InGame,
                UiHitTarget::SaveWorld if self.screen == ClientScreen::PauseMenu => actions.push(UiAction::TriggerSave),
                UiHitTarget::MainMenu if self.screen == ClientScreen::PauseMenu => { self.screen = ClientScreen::MainMenu; actions.push(UiAction::ReturnToMenu); }
                UiHitTarget::QuitApp if self.screen == ClientScreen::PauseMenu => actions.push(UiAction::QuitApp),
                _ => {}
            }
        } else if self.screen == ClientScreen::InGame {
            actions.push(UiAction::WorldClick { x, y, button });
        }
        actions
    }

    pub fn handle_key_down(&mut self, key: UiKey) -> Vec<UiAction> {
        match key {
            UiKey::Escape if self.placement_ghost.take().is_some() => Vec::new(),
            UiKey::Escape => match self.screen {
                ClientScreen::InGame => { self.screen = ClientScreen::PauseMenu; Vec::new() }
                ClientScreen::PauseMenu => { self.screen = ClientScreen::InGame; Vec::new() }
                ClientScreen::CharacterSelect => { self.screen = ClientScreen::MainMenu; Vec::new() }
                ClientScreen::MainMenu => vec![UiAction::QuitApp],
            },
            UiKey::Enter if self.join_address_focused && self.screen == ClientScreen::MainMenu => {
                self.join_address_focused = false;
                if self.join_address.trim().is_empty() { Vec::new() } else { vec![UiAction::ConnectServer(self.join_address.trim().to_string())] }
            }
            UiKey::Enter if self.screen == ClientScreen::CharacterSelect => { vec![UiAction::SelectCharacter(self.selected_character)] }
            UiKey::Backspace if self.join_address_focused => { self.join_address.pop(); Vec::new() }
            UiKey::Character(character) if self.join_address_focused && !character.is_control() && self.join_address.len() < 128 => { self.join_address.push(character); Vec::new() }
            UiKey::M if self.screen == ClientScreen::InGame => { self.minimap_open = !self.minimap_open; vec![UiAction::ToggleMinimap] }
            UiKey::V if self.screen == ClientScreen::InGame => { self.muted = !self.muted; vec![UiAction::ToggleMute] }
            UiKey::F5 if self.screen == ClientScreen::InGame => vec![UiAction::TriggerSave],
            _ => Vec::new(),
        }
    }
}

fn payload_for_target(target: Option<UiHitTarget>) -> Option<DragPayload> {
    match target? {
        UiHitTarget::InventorySlot(slot) => Some(DragPayload::InventorySlot(slot)),
        UiHitTarget::EquipSlot(slot) => Some(DragPayload::EquipSlot(slot)),
        UiHitTarget::ContainerSlot(slot) => Some(DragPayload::ContainerSlot(slot)),
        _ => None,
    }
}

fn item_display_name(code: u8) -> String {
    let name = opendst_sim::survival::ItemKind::from_u8(code).prefab_name().replace('_', " ");
    name.split_whitespace().map(|word| {
        let mut chars = word.chars();
        chars.next().map_or_else(String::new, |first| first.to_ascii_uppercase().to_string() + chars.as_str())
    }).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_layout::{build_ui_layout, UiLayout};

    fn layout(state: &UiState) -> UiLayout { build_ui_layout(state, 1280, 720, None) }

    #[test]
    fn menu_character_game_pause_resume_transitions() {
        let mut state = UiState::default();
        let menu = layout(&state);
        let select = menu.find_target(UiHitTarget::MenuCharacterSelect).expect("character select button").rect.center();
        state.handle_pointer_down(PointerButton::Left, select.0, select.1, &menu);
        assert!(state.handle_pointer_up(PointerButton::Left, select.0, select.1, &menu).is_empty());
        assert_eq!(state.screen, ClientScreen::CharacterSelect);
        let cards = layout(&state);
        state.handle_pointer_down(PointerButton::Left, 480.0, 250.0, &cards);
        state.handle_pointer_up(PointerButton::Left, 480.0, 250.0, &cards);
        assert_eq!(state.selected_character, 2);
        let start = cards.find_target(UiHitTarget::StartGame).expect("start button").rect.center();
        state.handle_pointer_down(PointerButton::Left, start.0, start.1, &cards);
        let actions = state.handle_pointer_up(PointerButton::Left, start.0, start.1, &cards);
        assert_eq!(actions, vec![UiAction::SelectCharacter(2)]);
        // Screen stays on CharacterSelect until host spawn + network connect succeeds.
        assert_eq!(state.screen, ClientScreen::CharacterSelect);
        state.screen = ClientScreen::InGame;
        let pause = layout(&state);
        state.handle_key_down(UiKey::Escape);
        assert_eq!(state.screen, ClientScreen::PauseMenu);
        let pause_layout = layout(&state);
        let resume = pause_layout.find_target(UiHitTarget::Resume).expect("resume button").rect.center();
        state.handle_pointer_down(PointerButton::Left, resume.0, resume.1, &pause_layout);
        state.handle_pointer_up(PointerButton::Left, resume.0, resume.1, &pause_layout);
        assert_eq!(state.screen, ClientScreen::InGame);
        assert!(!pause.hit_rects.is_empty());
    }

    #[test]
    fn recipe_click_selects_craft_or_placement_and_has_exact_requirements() {
        let mut state = UiState::default();
        state.screen = ClientScreen::InGame;
        state.craft_tab = CraftTab::Structures;
        state.highest_tech_tier = 2;
        state.available_items[2] = 3;
        state.available_items[4] = 2;
        let ui = layout(&state);
        let campfire = ui.find_target(UiHitTarget::Recipe(2)).expect("campfire card").rect.center();
        state.handle_pointer_down(PointerButton::Left, campfire.0, campfire.1, &ui);
        assert_eq!(state.handle_pointer_up(PointerButton::Left, campfire.0, campfire.1, &ui), vec![UiAction::StartPlacement(2)]);
        assert_eq!(recipe_info(2).expect("recipe").ingredients, &[ingredient(2, 3), ingredient(4, 2)]);
        let tabs = CraftTab::ALL.into_iter().flat_map(recipes_for_tab).map(|recipe| recipe.code).collect::<Vec<_>>();
        assert_eq!(tabs.len(), 36);
        assert_eq!(tabs.iter().copied().collect::<std::collections::HashSet<_>>().len(), 36);
    }

    #[test]
    fn inventory_drag_swap_requires_threshold_and_tooltip_is_rich() {
        let mut state = UiState::default();
        state.screen = ClientScreen::InGame;
        state.inventory[0] = InventoryItem { item_code: 7, stack: 1, durability_pct: Some(73), freshness_pct: None };
        state.refresh_inventory_counts();
        assert_eq!(state.inventory_tooltip(0).as_deref(), Some("Axe\nStack: 1\nDurability: 73%"));
        let ui = layout(&state);
        let a = ui.find_target(UiHitTarget::InventorySlot(0)).expect("slot 0").rect.center();
        let b = ui.find_target(UiHitTarget::InventorySlot(1)).expect("slot 1").rect.center();
        state.handle_pointer_down(PointerButton::Left, a.0, a.1, &ui);
        state.handle_pointer_move(a.0 + 4.0, a.1, &ui);
        assert!(state.handle_pointer_up(PointerButton::Left, a.0 + 4.0, a.1, &ui).contains(&UiAction::UseInventorySlot(0)));
        state.handle_pointer_down(PointerButton::Left, a.0, a.1, &ui);
        state.handle_pointer_move(a.0 + 5.0, a.1, &ui);
        assert_eq!(state.active_drag, Some(DragPayload::InventorySlot(0)));
        assert_eq!(state.handle_pointer_up(PointerButton::Left, b.0, b.1, &ui), vec![UiAction::EquipOrSwapSlots { from: 0, to: 1 }]);
    }

    #[test]
    fn crafting_availability_counts_items_and_tech() {
        let mut state = UiState::default();
        state.available_items[1] = 1;
        assert!(!state.recipe_craftable(1));
        state.available_items[3] = 1;
        assert!(state.recipe_craftable(1));
        state.available_items[2] = 3;
        assert!(!state.recipe_craftable(8));
        state.highest_tech_tier = 1;
        assert!(state.recipe_craftable(8));
    }

    #[test]
    fn join_address_and_tooltip_formatting_are_stable() {
        let mut state = UiState::default();
        let ui = layout(&state);
        let join = ui.find_target(UiHitTarget::MenuJoin).expect("join button").rect.center();
        state.handle_pointer_down(PointerButton::Left, join.0, join.1, &ui);
        state.handle_pointer_up(PointerButton::Left, join.0, join.1, &ui);
        assert!(state.join_address_focused);
        state.handle_key_down(UiKey::Character('1'));
        state.handle_key_down(UiKey::Character('2'));
        state.handle_key_down(UiKey::Character('7'));
        state.handle_key_down(UiKey::Character('.'));
        state.handle_key_down(UiKey::Character('0'));
        state.handle_key_down(UiKey::Character('.'));
        state.handle_key_down(UiKey::Character('0'));
        state.handle_key_down(UiKey::Character('.'));
        state.handle_key_down(UiKey::Character('1'));
        state.handle_key_down(UiKey::Character(':'));
        state.handle_key_down(UiKey::Character('4'));
        assert_eq!(state.handle_key_down(UiKey::Enter), vec![UiAction::ConnectServer("127.0.0.1:4".into())]);
        state.inventory[0] = InventoryItem { item_code: 1, stack: 2, durability_pct: None, freshness_pct: None };
        assert_eq!(state.inventory_tooltip(0).as_deref(), Some("Twigs\nStack: 2"));
        assert_eq!(state.recipe_tooltip(1).as_deref(), Some("Axe\nTwigs: 0/1\nFlint: 0/1\nNO PROTOTYPER"));
    }

    #[test]
    fn placement_ghost_commits_only_valid_world_position() {
        let mut state = UiState::default();
        state.screen = ClientScreen::InGame;
        state.placement_ghost = Some(PlacementGhost { recipe_code: 7, world_x: 12.0, world_z: -4.0, valid: false, reason: Some("water".into()) });
        let ui = layout(&state);
        assert!(state.handle_pointer_down(PointerButton::Left, 700.0, 340.0, &ui).is_empty());
        assert!(state.placement_ghost.is_some());
        state.set_placement_position(13.0, -5.0, true, None);
        assert_eq!(state.handle_pointer_down(PointerButton::Left, 700.0, 340.0, &ui), vec![UiAction::DeployAt { recipe_code: 7, x: 13.0, z: -5.0 }]);
        assert!(state.placement_ghost.is_none());
        state.placement_ghost = Some(PlacementGhost { recipe_code: 7, world_x: 0.0, world_z: 0.0, valid: false, reason: None });
        state.handle_key_down(UiKey::Escape);
        assert!(state.placement_ghost.is_none());
    }

    #[test]
    fn container_drag_transfers_in_both_directions() {
        let mut state = UiState::default();
        state.screen = ClientScreen::InGame;
        state.open_container = Some(ContainerOverlay::Chest);
        let ui = layout(&state);
        let container = ui.find_target(UiHitTarget::ContainerSlot(0)).expect("container slot").rect.center();
        let inventory = ui.find_target(UiHitTarget::InventorySlot(0)).expect("inventory slot").rect.center();
        state.handle_pointer_down(PointerButton::Left, container.0, container.1, &ui);
        state.handle_pointer_move(container.0 + 5.0, container.1, &ui);
        assert_eq!(state.handle_pointer_up(PointerButton::Left, inventory.0, inventory.1, &ui), vec![UiAction::TakeContainerSlot { slot: 0, to_inv: 0 }]);
        state.handle_pointer_down(PointerButton::Left, inventory.0, inventory.1, &ui);
        state.handle_pointer_move(inventory.0 + 5.0, inventory.1, &ui);
        assert_eq!(state.handle_pointer_up(PointerButton::Left, container.0, container.1, &ui), vec![UiAction::TransferContainerSlot { from_inv: 0, slot: 0 }]);
    }

    #[test]
    fn menu_host_char_start_and_return_to_menu_transitions() {
        let mut state = UiState::default();
        let menu = layout(&state);
        let host = menu.find_target(UiHitTarget::MenuHost).expect("host button").rect.center();
        state.handle_pointer_down(PointerButton::Left, host.0, host.1, &menu);
        assert_eq!(state.handle_pointer_up(PointerButton::Left, host.0, host.1, &menu), vec![UiAction::StartHostPlay]);
        assert_eq!(state.screen, ClientScreen::MainMenu);
        state.status_message = Some("HOST CONNECT FAILED: timeout".into());
        let with_err = layout(&state);
        assert!(with_err.vertices.len() > menu.vertices.len());

        let cs = menu.find_target(UiHitTarget::MenuCharacterSelect).expect("cs button").rect.center();
        state.handle_pointer_down(PointerButton::Left, cs.0, cs.1, &menu);
        state.handle_pointer_up(PointerButton::Left, cs.0, cs.1, &menu);
        assert_eq!(state.screen, ClientScreen::CharacterSelect);
        assert_eq!(state.handle_key_down(UiKey::Enter), vec![UiAction::SelectCharacter(0)]);
        assert_eq!(state.screen, ClientScreen::CharacterSelect);

        state.screen = ClientScreen::PauseMenu;
        let pause = layout(&state);
        let main_btn = pause.find_target(UiHitTarget::MainMenu).expect("main menu button").rect.center();
        state.handle_pointer_down(PointerButton::Left, main_btn.0, main_btn.1, &pause);
        assert_eq!(state.handle_pointer_up(PointerButton::Left, main_btn.0, main_btn.1, &pause), vec![UiAction::ReturnToMenu]);
        assert_eq!(state.screen, ClientScreen::MainMenu);
    }
}
