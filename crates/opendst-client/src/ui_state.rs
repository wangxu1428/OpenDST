use crate::input::{DragPayload, PlacementGhost};
use crate::ui_layout::{UiHitTarget, UiLayout};

pub const CHARACTER_COUNT: usize = 18;
pub const CHARACTER_PAGE_SIZE: usize = 6;
pub const CHARACTER_PAGE_COUNT: usize = 3;
pub const WORLD_MAP_ZOOM_MIN: f32 = 0.5;
pub const WORLD_MAP_ZOOM_MAX: f32 = 4.0;
pub const WORLD_MAP_PAN_LIMIT: f32 = 512.0;
pub const MAX_CONTAINER_SLOTS: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientScreen {
    MainMenu,
    CharacterSelect,
    InGame,
    PauseMenu,
    ServerBrowser,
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

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CrockpotUiState {
    pub open: bool,
    pub slots: [Option<u8>; 4],
    pub cooking: bool,
    pub progress_01: f32,
    pub predicted_dish: Option<String>,
}

impl CrockpotUiState {
    pub fn filled_count(&self) -> usize {
        self.slots.iter().filter(|slot| slot.is_some()).count()
    }

    pub fn is_full(&self) -> bool {
        self.slots.iter().all(Option::is_some)
    }

    pub fn set_progress(&mut self, progress: f32) {
        self.progress_01 = if progress.is_finite() { progress.clamp(0.0, 1.0) } else { 0.0 };
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerUiState {
    pub open: bool,
    pub title: String,
    pub slots: Vec<Option<(u8, u16)>>,
}

impl Default for ContainerUiState {
    fn default() -> Self {
        Self { open: false, title: String::from("CHEST"), slots: Vec::new() }
    }
}

impl ContainerUiState {
    pub fn new(title: impl Into<String>, capacity: usize) -> Self {
        Self { open: true, title: title.into(), slots: vec![None; capacity.clamp(1, MAX_CONTAINER_SLOTS)] }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapMarkerKind {
    Player,
    Boss,
    Portal,
    Campfire,
    Boat,
}

impl MapMarkerKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Player => "YOU",
            Self::Boss => "BOSS",
            Self::Portal => "PORTAL",
            Self::Campfire => "FIRE",
            Self::Boat => "BOAT",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MapMarkerUi {
    pub kind: MapMarkerKind,
    pub label: String,
    pub world_x: f32,
    pub world_z: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorldMapUiState {
    pub open: bool,
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_z: f32,
    pub markers: Vec<MapMarkerUi>,
}

impl Default for WorldMapUiState {
    fn default() -> Self {
        Self { open: false, zoom: 1.0, pan_x: 0.0, pan_z: 0.0, markers: Vec::new() }
    }
}

impl WorldMapUiState {
    pub fn set_zoom(&mut self, zoom: f32) {
        if zoom.is_finite() {
            self.zoom = zoom.clamp(WORLD_MAP_ZOOM_MIN, WORLD_MAP_ZOOM_MAX);
        }
    }

    pub fn zoom_by_factor(&mut self, factor: f32) {
        if factor.is_finite() && factor > 0.0 {
            self.set_zoom(self.zoom * factor);
        }
    }

    pub fn handle_scroll(&mut self, delta_y: f32) {
        if !delta_y.is_finite() || delta_y == 0.0 {
            return;
        }
        if delta_y > 0.0 {
            self.zoom_by_factor(1.15);
        } else {
            self.zoom_by_factor(1.0 / 1.15);
        }
    }

    pub fn pan_by(&mut self, dx: f32, dz: f32) {
        if dx.is_finite() {
            self.pan_x = (self.pan_x + dx).clamp(-WORLD_MAP_PAN_LIMIT, WORLD_MAP_PAN_LIMIT);
        }
        if dz.is_finite() {
            self.pan_z = (self.pan_z + dz).clamp(-WORLD_MAP_PAN_LIMIT, WORLD_MAP_PAN_LIMIT);
        }
    }

    pub fn reset_view(&mut self) {
        self.zoom = 1.0;
        self.pan_x = 0.0;
        self.pan_z = 0.0;
    }

    pub fn world_to_canvas(&self, world_x: f32, world_z: f32, canvas_w: f32, canvas_h: f32, base_px_per_unit: f32) -> (f32, f32) {
        let zoom = if self.zoom.is_finite() { self.zoom.clamp(WORLD_MAP_ZOOM_MIN, WORLD_MAP_ZOOM_MAX) } else { 1.0 };
        let scale = base_px_per_unit * zoom;
        let wx = if world_x.is_finite() { world_x } else { 0.0 };
        let wz = if world_z.is_finite() { world_z } else { 0.0 };
        let px = canvas_w * 0.5 + (wx - self.pan_x) * scale;
        let py = canvas_h * 0.5 + (wz - self.pan_z) * scale;
        (px, py)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BossHudInfo {
    pub name: String,
    pub hp: f32,
    pub max_hp: f32,
    pub phase: u8,
    pub enraged: bool,
    pub minions_alive: u16,
}

impl BossHudInfo {
    pub fn hp_ratio(&self) -> f32 {
        boss_hp_ratio(self)
    }
}

pub fn boss_hp_ratio(info: &BossHudInfo) -> f32 {
    if !info.hp.is_finite() || !info.max_hp.is_finite() || info.max_hp <= 0.0 {
        return 0.0;
    }
    (info.hp / info.max_hp).clamp(0.0, 1.0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredServerEntry {
    pub name: String,
    pub addr: String,
    pub scenario: String,
    pub players: u8,
    pub max_players: u8,
    pub day: u32,
    pub ping_ms: u16,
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
    Left,
    Right,
    Character(char),
    M,
    V,
    F5,
}

/// Legacy action enum kept 100% backward-compatible with `main.rs` exhaustive match.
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

/// Stage 15A interactive actions drained via [`UiState::take_extended_actions`] in Wave 2 integration,
/// keeping [`UiAction`] backward-compatible with existing `main.rs` callers.
#[derive(Debug, Clone, PartialEq)]
pub enum ExtendedUiAction {
    SelectFullCharacter(u8),
    CookCrockpot([u8; 4]),
    TransferContainerSlot { slot: usize, from_container: bool },
    RefreshLanServers,
    ConnectServer(String),
}

#[derive(Debug, Clone, Copy)]
struct PointerPress {
    x: f32,
    y: f32,
    button: PointerButton,
    target: Option<UiHitTarget>,
    dragging: bool,
    last_x: f32,
    last_y: f32,
}

#[derive(Debug, Clone)]
pub struct UiState {
    pub screen: ClientScreen,
    pub selected_character: u8,
    pub character_page: u8,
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
    pub crockpot: CrockpotUiState,
    pub container: ContainerUiState,
    pub world_map: WorldMapUiState,
    pub active_boss: Option<BossHudInfo>,
    pub discovered_servers: Vec<DiscoveredServerEntry>,
    pub selected_server: Option<usize>,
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
    pending_extended_actions: Vec<ExtendedUiAction>,
    pointer_press: Option<PointerPress>,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            screen: ClientScreen::MainMenu,
            selected_character: 0,
            character_page: 0,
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
            crockpot: CrockpotUiState::default(),
            container: ContainerUiState::default(),
            world_map: WorldMapUiState::default(),
            active_boss: None,
            discovered_servers: Vec::new(),
            selected_server: None,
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
            pending_extended_actions: Vec::new(),
            pointer_press: None,
        }
    }
}

impl UiState {
    pub fn take_extended_actions(&mut self) -> Vec<ExtendedUiAction> {
        std::mem::take(&mut self.pending_extended_actions)
    }

    pub fn set_character_page(&mut self, page: u8) {
        self.character_page = page.min((CHARACTER_PAGE_COUNT - 1) as u8);
    }

    pub fn prev_character_page(&mut self) {
        self.character_page = self.character_page.saturating_sub(1);
    }

    pub fn next_character_page(&mut self) {
        self.character_page = (self.character_page + 1).min((CHARACTER_PAGE_COUNT - 1) as u8);
    }

    pub fn select_character_id(&mut self, id: u8) {
        let clamped = id.min((CHARACTER_COUNT - 1) as u8);
        self.selected_character = clamped;
        self.character_page = clamped / CHARACTER_PAGE_SIZE as u8;
    }

    pub fn set_master_volume(&mut self, volume: f32) -> bool {
        if !volume.is_finite() { return false; }
        self.master_volume = volume.clamp(0.0, 1.0);
        true
    }

    pub fn is_crockpot_ingredient(item_code: u8) -> bool {
        if item_code == 0 {
            return false;
        }
        let prefab = opendst_sim::survival::ItemKind::from_u8(item_code).prefab_name();
        !prefab.is_empty() && opendst_sim::cooking_full::ingredient_tags(prefab).is_some()
    }

    pub fn reset_crockpot_state(&mut self) {
        self.crockpot.slots = [None; 4];
        self.crockpot.predicted_dish = None;
        self.crockpot.progress_01 = 0.0;
        self.crockpot.cooking = false;
    }

    pub fn finish_crockpot_cook(&mut self) {
        self.reset_crockpot_state();
    }

    pub fn open_crockpot(&mut self) {
        self.container.open = false;
        self.open_container = None;
        self.world_map.open = false;
        self.minimap_open = false;
        self.reset_crockpot_state();
        self.crockpot.open = true;
    }

    pub fn close_crockpot(&mut self) {
        self.crockpot.open = false;
        self.reset_crockpot_state();
    }

    pub fn update_crockpot_prediction(&mut self) {
        if let [Some(a), Some(b), Some(c), Some(d)] = self.crockpot.slots {
            let names = [a, b, c, d].map(|code| opendst_sim::survival::ItemKind::from_u8(code).prefab_name());
            let portable = self.selected_character == 12; // Warly
            let outcome = opendst_sim::cooking_full::evaluate_crockpot(names, portable, 0);
            self.crockpot.predicted_dish = Some(outcome.dish);
        } else {
            self.crockpot.predicted_dish = None;
        }
    }

    pub fn crockpot_insert_from_inventory(&mut self, inv_slot: u8) -> bool {
        if !self.crockpot.open || self.crockpot.cooking {
            return false;
        }
        let Some(empty_pot_idx) = self.crockpot.slots.iter().position(Option::is_none) else {
            return false;
        };
        let Some(inv_item) = self.inventory.get_mut(inv_slot as usize) else {
            return false;
        };
        if inv_item.item_code == 0 || inv_item.stack == 0 || !Self::is_crockpot_ingredient(inv_item.item_code) {
            return false;
        }
        let code = inv_item.item_code;
        inv_item.stack -= 1;
        if inv_item.stack == 0 {
            *inv_item = InventoryItem::EMPTY;
        }
        self.crockpot.slots[empty_pot_idx] = Some(code);
        self.refresh_inventory_counts();
        self.update_crockpot_prediction();
        true
    }

    pub fn crockpot_remove_slot(&mut self, pot_slot: usize) -> bool {
        if !self.crockpot.open || self.crockpot.cooking || pot_slot >= 4 {
            return false;
        }
        let Some(code) = self.crockpot.slots[pot_slot].take() else {
            return false;
        };
        if let Some(existing) = self.inventory.iter_mut().find(|item| item.item_code == code && item.stack < 40) {
            existing.stack = existing.stack.saturating_add(1);
        } else if let Some(empty) = self.inventory.iter_mut().find(|item| item.item_code == 0 || item.stack == 0) {
            *empty = InventoryItem { item_code: code, stack: 1, durability_pct: None, freshness_pct: Some(100) };
        } else {
            // Inventory full: keep item safely inside the pot slot.
            self.crockpot.slots[pot_slot] = Some(code);
            return false;
        }
        self.refresh_inventory_counts();
        self.update_crockpot_prediction();
        true
    }

    pub fn crockpot_try_cook(&mut self) -> Option<[u8; 4]> {
        if !self.crockpot.open || self.crockpot.cooking {
            return None;
        }
        let [Some(s0), Some(s1), Some(s2), Some(s3)] = self.crockpot.slots else {
            return None;
        };
        self.update_crockpot_prediction();
        let recipe = [s0, s1, s2, s3];
        self.crockpot.cooking = true;
        self.crockpot.progress_01 = 0.0;
        self.pending_extended_actions.push(ExtendedUiAction::CookCrockpot(recipe));
        Some(recipe)
    }

    pub fn open_container_panel(&mut self, title: impl Into<String>, slots: Vec<Option<(u8, u16)>>) {
        self.crockpot.open = false;
        self.world_map.open = false;
        self.minimap_open = false;
        self.open_container = None;
        let capped = slots.into_iter().take(MAX_CONTAINER_SLOTS).collect::<Vec<_>>();
        self.container = ContainerUiState { open: true, title: title.into(), slots: capped };
    }

    pub fn request_container_transfer(&mut self, slot: usize, from_container: bool) -> bool {
        if !self.container.open {
            return false;
        }
        let valid = if from_container {
            self.container.slots.get(slot).is_some_and(Option::is_some)
        } else {
            self.inventory.get(slot).is_some_and(|item| item.item_code != 0 && item.stack > 0)
        };
        if valid {
            self.pending_extended_actions.push(ExtendedUiAction::TransferContainerSlot { slot, from_container });
        }
        valid
    }

    pub fn handle_scroll(&mut self, delta_y: f32) {
        if self.screen == ClientScreen::InGame && self.world_map.open {
            self.world_map.handle_scroll(delta_y);
        }
    }

    pub fn toggle_world_map(&mut self) {
        let open = !self.world_map.open;
        self.world_map.open = open;
        self.minimap_open = open;
        if open {
            self.active_drag = None;
        }
    }

    pub fn select_server_row(&mut self, index: usize) -> bool {
        if index < self.discovered_servers.len() {
            self.selected_server = Some(index);
            true
        } else {
            false
        }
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
            let step_dx = x - press.last_x;
            let step_dy = y - press.last_y;
            press.last_x = x;
            press.last_y = y;
            if self.screen == ClientScreen::InGame && self.world_map.open && press.button == PointerButton::Left && press.target.is_none() {
                let zoom = self.world_map.zoom.clamp(WORLD_MAP_ZOOM_MIN, WORLD_MAP_ZOOM_MAX);
                self.world_map.pan_by(-step_dx / (4.0 * zoom), -step_dy / (4.0 * zoom));
                press.dragging = true;
                return Vec::new();
            }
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
        self.pointer_press = Some(PointerPress { x, y, button, target, dragging: false, last_x: x, last_y: y });
        if button == PointerButton::Right && self.placement_ghost.take().is_some() {
            self.pointer_press = None;
            return Vec::new();
        }
        if button == PointerButton::Left && !self.world_map.open {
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
            if button == PointerButton::Left && !self.world_map.open {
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
            if self.world_map.open {
                return actions;
            }
            if let Some(UiHitTarget::InventorySlot(slot)) = target { actions.push(UiAction::UseInventorySlot(slot)); }
            else if target.is_none() && self.screen == ClientScreen::InGame { actions.push(UiAction::WorldClick { x, y, button }); }
            return actions;
        }
        if let Some(target) = target {
            match target {
                UiHitTarget::MenuHost if self.screen == ClientScreen::MainMenu => { actions.push(UiAction::StartHostPlay); }
                UiHitTarget::MenuCharacterSelect if self.screen == ClientScreen::MainMenu => self.screen = ClientScreen::CharacterSelect,
                UiHitTarget::MenuServerBrowser if self.screen == ClientScreen::MainMenu => {
                    self.screen = ClientScreen::ServerBrowser;
                    self.pending_extended_actions.push(ExtendedUiAction::RefreshLanServers);
                }
                UiHitTarget::MenuJoin if self.screen == ClientScreen::MainMenu => {
                    if self.join_address.trim().is_empty() { self.join_address_focused = true; }
                    else { actions.push(UiAction::ConnectServer(self.join_address.trim().to_string())); }
                }
                UiHitTarget::JoinAddress if self.screen == ClientScreen::MainMenu => self.join_address_focused = true,
                UiHitTarget::MenuQuit if self.screen == ClientScreen::MainMenu => actions.push(UiAction::QuitApp),
                UiHitTarget::ServerBrowserRow(idx) if self.screen == ClientScreen::ServerBrowser => {
                    self.select_server_row(idx);
                }
                UiHitTarget::ServerBrowserRefresh if self.screen == ClientScreen::ServerBrowser => {
                    self.pending_extended_actions.push(ExtendedUiAction::RefreshLanServers);
                }
                UiHitTarget::ServerBrowserConnect if self.screen == ClientScreen::ServerBrowser => {
                    if let Some(entry) = self.selected_server.and_then(|idx| self.discovered_servers.get(idx)) {
                        actions.push(UiAction::ConnectServer(entry.addr.clone()));
                    }
                }
                UiHitTarget::ServerBrowserBack if self.screen == ClientScreen::ServerBrowser => {
                    self.screen = ClientScreen::MainMenu;
                }
                UiHitTarget::Character(index) if self.screen == ClientScreen::CharacterSelect => {
                    self.select_character_id(index);
                }
                UiHitTarget::CharacterPrevPage if self.screen == ClientScreen::CharacterSelect => {
                    self.prev_character_page();
                }
                UiHitTarget::CharacterNextPage if self.screen == ClientScreen::CharacterSelect => {
                    self.next_character_page();
                }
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
                UiHitTarget::CrockpotSlot(idx) if self.screen == ClientScreen::InGame => {
                    self.crockpot_remove_slot(idx);
                }
                UiHitTarget::CrockpotCook if self.screen == ClientScreen::InGame => {
                    self.crockpot_try_cook();
                }
                UiHitTarget::CrockpotClose if self.screen == ClientScreen::InGame => {
                    self.close_crockpot();
                }
                UiHitTarget::ContainerClose if self.screen == ClientScreen::InGame => {
                    self.container.open = false;
                }
                UiHitTarget::ContainerSlot(slot) if self.screen == ClientScreen::InGame && self.container.open => {
                    self.request_container_transfer(slot as usize, true);
                }
                UiHitTarget::WorldMapZoomIn if self.screen == ClientScreen::InGame && self.world_map.open => {
                    self.world_map.zoom_by_factor(1.25);
                }
                UiHitTarget::WorldMapZoomOut if self.screen == ClientScreen::InGame && self.world_map.open => {
                    self.world_map.zoom_by_factor(0.8);
                }
                UiHitTarget::WorldMapReset if self.screen == ClientScreen::InGame && self.world_map.open => {
                    self.world_map.reset_view();
                }
                UiHitTarget::WorldMapClose if self.screen == ClientScreen::InGame && self.world_map.open => {
                    self.world_map.open = false;
                    self.minimap_open = false;
                }
                UiHitTarget::InventorySlot(slot) if self.screen == ClientScreen::InGame => {
                    if self.crockpot.open {
                        let _ = self.crockpot_insert_from_inventory(slot);
                    } else if self.container.open {
                        let _ = self.request_container_transfer(slot as usize, false);
                    } else {
                        actions.push(UiAction::UseInventorySlot(slot));
                    }
                }
                UiHitTarget::EquipSlot(slot) if self.screen == ClientScreen::InGame => actions.push(UiAction::UseInventorySlot(15 + slot)),
                UiHitTarget::ToggleMinimap if self.screen == ClientScreen::InGame => {
                    self.toggle_world_map();
                    actions.push(UiAction::ToggleMinimap);
                }
                UiHitTarget::ToggleMute if matches!(self.screen, ClientScreen::InGame | ClientScreen::PauseMenu) => { self.muted = !self.muted; actions.push(UiAction::ToggleMute); }
                UiHitTarget::Pause if self.screen == ClientScreen::InGame => self.screen = ClientScreen::PauseMenu,
                UiHitTarget::Resume if self.screen == ClientScreen::PauseMenu => self.screen = ClientScreen::InGame,
                UiHitTarget::SaveWorld if self.screen == ClientScreen::PauseMenu => actions.push(UiAction::TriggerSave),
                UiHitTarget::MainMenu if self.screen == ClientScreen::PauseMenu => { self.screen = ClientScreen::MainMenu; actions.push(UiAction::ReturnToMenu); }
                UiHitTarget::QuitApp if self.screen == ClientScreen::PauseMenu => actions.push(UiAction::QuitApp),
                _ => {}
            }
        } else if self.screen == ClientScreen::InGame && !self.world_map.open {
            actions.push(UiAction::WorldClick { x, y, button });
        }
        actions
    }

    pub fn handle_key_down(&mut self, key: UiKey) -> Vec<UiAction> {
        match key {
            UiKey::Escape if self.placement_ghost.take().is_some() => Vec::new(),
            UiKey::Escape if self.screen == ClientScreen::InGame && self.world_map.open => {
                self.world_map.open = false;
                self.minimap_open = false;
                Vec::new()
            }
            UiKey::Escape if self.screen == ClientScreen::InGame && self.crockpot.open => {
                self.close_crockpot();
                Vec::new()
            }
            UiKey::Escape if self.screen == ClientScreen::InGame && self.container.open => {
                self.container.open = false;
                Vec::new()
            }
            UiKey::Escape => match self.screen {
                ClientScreen::InGame => { self.screen = ClientScreen::PauseMenu; Vec::new() }
                ClientScreen::PauseMenu => { self.screen = ClientScreen::InGame; Vec::new() }
                ClientScreen::CharacterSelect | ClientScreen::ServerBrowser => { self.screen = ClientScreen::MainMenu; Vec::new() }
                ClientScreen::MainMenu => vec![UiAction::QuitApp],
            },
            UiKey::Left if self.screen == ClientScreen::CharacterSelect => {
                self.prev_character_page();
                Vec::new()
            }
            UiKey::Right if self.screen == ClientScreen::CharacterSelect => {
                self.next_character_page();
                Vec::new()
            }
            UiKey::Enter if self.join_address_focused && self.screen == ClientScreen::MainMenu => {
                self.join_address_focused = false;
                if self.join_address.trim().is_empty() { Vec::new() } else { vec![UiAction::ConnectServer(self.join_address.trim().to_string())] }
            }
            UiKey::Enter if self.screen == ClientScreen::CharacterSelect => { vec![UiAction::SelectCharacter(self.selected_character)] }
            UiKey::Enter if self.screen == ClientScreen::ServerBrowser => {
                if let Some(entry) = self.selected_server.and_then(|idx| self.discovered_servers.get(idx)) {
                    vec![UiAction::ConnectServer(entry.addr.clone())]
                } else {
                    Vec::new()
                }
            }
            UiKey::Backspace if self.join_address_focused => { self.join_address.pop(); Vec::new() }
            UiKey::Character(character) if self.join_address_focused && !character.is_control() && self.join_address.len() < 128 => { self.join_address.push(character); Vec::new() }
            UiKey::M if self.screen == ClientScreen::InGame => {
                self.toggle_world_map();
                vec![UiAction::ToggleMinimap]
            }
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
    use crate::ui_layout::{build_ui_layout, survivor_card_info, UiLayout};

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
        for ch in "127.0.0.1:4".chars() {
            state.handle_key_down(UiKey::Character(ch));
        }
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

    #[test]
    fn character_select_pages_all_18_survivors_with_oracle_stats_and_error_banner() {
        let mut state = UiState::default();
        state.screen = ClientScreen::CharacterSelect;
        let p0 = layout(&state);
        assert!(p0.find_target(UiHitTarget::Character(0)).is_some());
        assert!(p0.find_target(UiHitTarget::Character(5)).is_some());
        assert!(p0.find_target(UiHitTarget::Character(6)).is_none());

        // Button paging forward to Page 2/3
        let next = p0.find_target(UiHitTarget::CharacterNextPage).expect("next page").rect.center();
        state.handle_pointer_down(PointerButton::Left, next.0, next.1, &p0);
        state.handle_pointer_up(PointerButton::Left, next.0, next.1, &p0);
        assert_eq!(state.character_page, 1);
        let p1 = layout(&state);
        assert!(p1.find_target(UiHitTarget::Character(6)).is_some());
        assert!(p1.find_target(UiHitTarget::Character(11)).is_some());

        // Keyboard Right to Page 3/3 and clamp
        state.handle_key_down(UiKey::Right);
        assert_eq!(state.character_page, 2);
        state.handle_key_down(UiKey::Right);
        assert_eq!(state.character_page, 2);
        let p2 = layout(&state);
        let wanda = p2.find_target(UiHitTarget::Character(17)).expect("wanda card").rect.center();
        state.handle_pointer_down(PointerButton::Left, wanda.0, wanda.1, &p2);
        state.handle_pointer_up(PointerButton::Left, wanda.0, wanda.1, &p2);
        assert_eq!(state.selected_character, 17);
        let start = p2.find_target(UiHitTarget::StartGame).expect("start game").rect.center();
        state.handle_pointer_down(PointerButton::Left, start.0, start.1, &p2);
        assert_eq!(state.handle_pointer_up(PointerButton::Left, start.0, start.1, &p2), vec![UiAction::SelectCharacter(17)]);

        // Keyboard Left back to Page 2/3, then PREV button to Page 1/3 and clamp at 0
        state.handle_key_down(UiKey::Left);
        assert_eq!(state.character_page, 1);
        let prev = p1.find_target(UiHitTarget::CharacterPrevPage).expect("prev page").rect.center();
        state.handle_pointer_down(PointerButton::Left, prev.0, prev.1, &p1);
        state.handle_pointer_up(PointerButton::Left, prev.0, prev.1, &p1);
        assert_eq!(state.character_page, 0);
        state.handle_key_down(UiKey::Left);
        assert_eq!(state.character_page, 0);

        // Verify exact Steam Oracle stats for all 18 survivors
        assert_eq!(survivor_card_info(5).expect("wickerbottom").stats, [125, 150, 250]);
        assert_eq!(survivor_card_info(12).expect("warly").stats, [150, 250, 200]);
        assert_eq!(survivor_card_info(17).expect("wanda").stats, [60, 175, 200]);
        assert_eq!(survivor_card_info(8).expect("waxwell").tex_name, "waxwell.tex");
        assert_eq!(survivor_card_info(9).expect("wathgrithr").tex_name, "wathgrithr.tex");
        for id in 0..18u8 {
            assert!(survivor_card_info(id).is_some(), "missing survivor {id}");
        }
        assert!(survivor_card_info(18).is_none());

        // R2 P3 fix: status_message error banner renders on CharacterSelect
        let no_err = layout(&state);
        state.status_message = Some("SELECT FAILED: disconnected".into());
        let with_err = layout(&state);
        assert!(with_err.vertices.len() > no_err.vertices.len());
    }

    #[test]
    fn crockpot_fill_remove_predict_and_cook_dispatch() {
        let mut state = UiState::default();
        state.screen = ClientScreen::InGame;
        state.inventory[0] = InventoryItem { item_code: 18, stack: 2, durability_pct: None, freshness_pct: Some(100) }; // Meat
        state.inventory[1] = InventoryItem { item_code: 5, stack: 3, durability_pct: None, freshness_pct: Some(100) };  // Berries
        state.inventory[2] = InventoryItem { item_code: 3, stack: 5, durability_pct: None, freshness_pct: None };       // Flint (not ingredient)
        state.refresh_inventory_counts();
        state.open_crockpot();
        let ui = layout(&state);

        // Non-ingredient flint cannot enter crockpot
        let flint = ui.find_target(UiHitTarget::InventorySlot(2)).expect("flint slot").rect.center();
        state.handle_pointer_down(PointerButton::Left, flint.0, flint.1, &ui);
        assert!(state.handle_pointer_up(PointerButton::Left, flint.0, flint.1, &ui).is_empty());
        assert_eq!(state.crockpot.filled_count(), 0);

        // Clicking Meat + 3 Berries fills 4 slots without triggering UseInventorySlot
        let meat = ui.find_target(UiHitTarget::InventorySlot(0)).expect("meat slot").rect.center();
        let berry = ui.find_target(UiHitTarget::InventorySlot(1)).expect("berry slot").rect.center();
        state.handle_pointer_down(PointerButton::Left, meat.0, meat.1, &ui);
        assert!(state.handle_pointer_up(PointerButton::Left, meat.0, meat.1, &ui).is_empty());
        for _ in 0..2 {
            state.handle_pointer_down(PointerButton::Left, berry.0, berry.1, &ui);
            state.handle_pointer_up(PointerButton::Left, berry.0, berry.1, &ui);
        }
        // Incomplete pot cannot cook yet
        let cook_ui = layout(&state);
        let cook_btn = cook_ui.find_target(UiHitTarget::CrockpotCook).expect("cook button").rect.center();
        state.handle_pointer_down(PointerButton::Left, cook_btn.0, cook_btn.1, &cook_ui);
        state.handle_pointer_up(PointerButton::Left, cook_btn.0, cook_btn.1, &cook_ui);
        assert!(state.take_extended_actions().is_empty());

        // Remove slot 1 back to inventory, then refill to 4/4
        let slot1 = cook_ui.find_target(UiHitTarget::CrockpotSlot(1)).expect("pot slot 1").rect.center();
        state.handle_pointer_down(PointerButton::Left, slot1.0, slot1.1, &cook_ui);
        state.handle_pointer_up(PointerButton::Left, slot1.0, slot1.1, &cook_ui);
        assert_eq!(state.crockpot.slots[1], None);
        assert_eq!(state.inventory[1].stack, 2);

        state.handle_pointer_down(PointerButton::Left, berry.0, berry.1, &ui);
        state.handle_pointer_up(PointerButton::Left, berry.0, berry.1, &ui);
        state.handle_pointer_down(PointerButton::Left, berry.0, berry.1, &ui);
        state.handle_pointer_up(PointerButton::Left, berry.0, berry.1, &ui);
        assert!(state.crockpot.is_full());
        assert_eq!(state.crockpot.predicted_dish.as_deref(), Some("meatballs"));

        // Click COOK -> emits CookCrockpot([18, 5, 5, 5])
        let ready_ui = layout(&state);
        let cook_btn = ready_ui.find_target(UiHitTarget::CrockpotCook).expect("cook button").rect.center();
        state.handle_pointer_down(PointerButton::Left, cook_btn.0, cook_btn.1, &ready_ui);
        state.handle_pointer_up(PointerButton::Left, cook_btn.0, cook_btn.1, &ready_ui);
        assert!(state.crockpot.cooking);
        assert_eq!(state.take_extended_actions(), vec![ExtendedUiAction::CookCrockpot([18, 5, 5, 5])]);

        // NaN progress clamped safely
        state.crockpot.set_progress(f32::NAN);
        assert_eq!(state.crockpot.progress_01, 0.0);

        // Close button closes panel and cleanly resets crockpot state
        let close_btn = ready_ui.find_target(UiHitTarget::CrockpotClose).expect("close button").rect.center();
        state.handle_pointer_down(PointerButton::Left, close_btn.0, close_btn.1, &ready_ui);
        state.handle_pointer_up(PointerButton::Left, close_btn.0, close_btn.1, &ready_ui);
        assert!(!state.crockpot.open);
        assert!(!state.crockpot.cooking);
        assert_eq!(state.crockpot.slots, [None; 4]);
        assert_eq!(state.crockpot.predicted_dish, None);
    }

    #[test]
    fn crockpot_consecutive_cooks_and_error_recovery() {
        let mut state = UiState::default();
        state.screen = ClientScreen::InGame;
        state.inventory[0] = InventoryItem { item_code: 5, stack: 12, durability_pct: None, freshness_pct: Some(100) };
        state.refresh_inventory_counts();
        state.open_crockpot();

        // First cook succeeds and finish_crockpot_cook unlocks a second cook.
        for _ in 0..4 {
            assert!(state.crockpot_insert_from_inventory(0));
        }
        assert_eq!(state.crockpot_try_cook(), Some([5, 5, 5, 5]));
        assert!(state.crockpot.cooking);
        assert_eq!(state.take_extended_actions(), vec![ExtendedUiAction::CookCrockpot([5, 5, 5, 5])]);
        state.finish_crockpot_cook();
        assert!(!state.crockpot.cooking);
        assert_eq!(state.crockpot.slots, [None; 4]);
        assert_eq!(state.crockpot.predicted_dish, None);
        assert_eq!(state.crockpot.progress_01, 0.0);

        // Second cook in the same session works cleanly.
        for _ in 0..4 {
            assert!(state.crockpot_insert_from_inventory(0));
        }
        assert_eq!(state.crockpot_try_cook(), Some([5, 5, 5, 5]));
        assert!(state.crockpot.cooking);
        let _ = state.take_extended_actions();

        // Simulating a send/disconnect error resets cooking so retry is possible.
        state.crockpot.cooking = false;
        assert_eq!(state.crockpot_try_cook(), Some([5, 5, 5, 5]));
        let _ = state.take_extended_actions();

        // Closing/re-opening resets cooking, progress, slots, and prediction.
        state.crockpot.set_progress(0.7);
        state.close_crockpot();
        assert!(!state.crockpot.open && !state.crockpot.cooking);
        assert_eq!(state.crockpot.progress_01, 0.0);
        assert_eq!(state.crockpot.slots, [None; 4]);
        assert_eq!(state.crockpot.predicted_dish, None);
        state.crockpot.cooking = true;
        state.open_crockpot();
        assert!(state.crockpot.open && !state.crockpot.cooking);
    }

    #[test]
    fn container_panel_click_transfers_and_closes() {
        let mut state = UiState::default();
        state.screen = ClientScreen::InGame;
        state.inventory[0] = InventoryItem { item_code: 4, stack: 6, durability_pct: None, freshness_pct: None };
        let mut slots = vec![None; 9];
        slots[2] = Some((9, 4)); // Gold nugget x4
        state.open_container_panel("CHEST", slots);
        let ui = layout(&state);

        let c2 = ui.find_target(UiHitTarget::ContainerSlot(2)).expect("container slot 2").rect.center();
        state.handle_pointer_down(PointerButton::Left, c2.0, c2.1, &ui);
        state.handle_pointer_up(PointerButton::Left, c2.0, c2.1, &ui);
        assert_eq!(state.take_extended_actions(), vec![ExtendedUiAction::TransferContainerSlot { slot: 2, from_container: true }]);

        let i0 = ui.find_target(UiHitTarget::InventorySlot(0)).expect("inv slot 0").rect.center();
        state.handle_pointer_down(PointerButton::Left, i0.0, i0.1, &ui);
        state.handle_pointer_up(PointerButton::Left, i0.0, i0.1, &ui);
        assert_eq!(state.take_extended_actions(), vec![ExtendedUiAction::TransferContainerSlot { slot: 0, from_container: false }]);

        let close = ui.find_target(UiHitTarget::ContainerClose).expect("container close").rect.center();
        state.handle_pointer_down(PointerButton::Left, close.0, close.1, &ui);
        state.handle_pointer_up(PointerButton::Left, close.0, close.1, &ui);
        assert!(!state.container.open);
    }

    #[test]
    fn world_map_zoom_pan_scroll_and_escape_bounds() {
        let mut state = UiState::default();
        state.screen = ClientScreen::InGame;
        state.world_map.markers = vec![
            MapMarkerUi { kind: MapMarkerKind::Player, label: "YOU".into(), world_x: 0.0, world_z: 0.0 },
            MapMarkerUi { kind: MapMarkerKind::Boss, label: "DEERCLOPS".into(), world_x: 18.0, world_z: -12.0 },
            MapMarkerUi { kind: MapMarkerKind::Portal, label: "FLORID".into(), world_x: -10.0, world_z: 8.0 },
            MapMarkerUi { kind: MapMarkerKind::Campfire, label: "BASE".into(), world_x: 5.0, world_z: 5.0 },
            MapMarkerUi { kind: MapMarkerKind::Boat, label: "RAFT".into(), world_x: 32.0, world_z: 20.0 },
        ];
        assert_eq!(state.handle_key_down(UiKey::M), vec![UiAction::ToggleMinimap]);
        assert!(state.world_map.open);

        let ui = layout(&state);
        // Zoom clamp & NaN safety
        state.world_map.set_zoom(f32::NAN);
        assert_eq!(state.world_map.zoom, 1.0);
        state.handle_scroll(1.0);
        assert!(state.world_map.zoom > 1.0);
        state.world_map.set_zoom(99.0);
        assert_eq!(state.world_map.zoom, WORLD_MAP_ZOOM_MAX);
        state.world_map.set_zoom(0.01);
        assert_eq!(state.world_map.zoom, WORLD_MAP_ZOOM_MIN);

        // Drag pan and clamp
        state.handle_pointer_down(PointerButton::Left, 640.0, 360.0, &ui);
        state.handle_pointer_move(540.0, 310.0, &ui);
        state.handle_pointer_up(PointerButton::Left, 540.0, 310.0, &ui);
        assert!(state.world_map.pan_x > 0.0 && state.world_map.pan_z > 0.0);
        state.world_map.pan_by(10_000.0, -10_000.0);
        assert_eq!(state.world_map.pan_x, WORLD_MAP_PAN_LIMIT);
        assert_eq!(state.world_map.pan_z, -WORLD_MAP_PAN_LIMIT);
        state.world_map.pan_by(f32::NAN, f32::INFINITY);
        assert_eq!(state.world_map.pan_x, WORLD_MAP_PAN_LIMIT);

        // Reset button
        let reset = ui.find_target(UiHitTarget::WorldMapReset).expect("map reset").rect.center();
        state.handle_pointer_down(PointerButton::Left, reset.0, reset.1, &ui);
        state.handle_pointer_up(PointerButton::Left, reset.0, reset.1, &ui);
        assert_eq!((state.world_map.zoom, state.world_map.pan_x, state.world_map.pan_z), (1.0, 0.0, 0.0));

        // Escape closes map without pausing
        state.handle_key_down(UiKey::Escape);
        assert!(!state.world_map.open);
        assert_eq!(state.screen, ClientScreen::InGame);
    }

    #[test]
    fn boss_hud_nan_safety_and_server_browser_flow() {
        let nan_boss = BossHudInfo { name: "FUELWEAVER".into(), hp: f32::NAN, max_hp: 16000.0, phase: 2, enraged: true, minions_alive: 3 };
        assert_eq!(boss_hp_ratio(&nan_boss), 0.0);
        let zero_max = BossHudInfo { name: "TEST".into(), hp: 10.0, max_hp: 0.0, phase: 1, enraged: false, minions_alive: 0 };
        assert_eq!(boss_hp_ratio(&zero_max), 0.0);
        let over_hp = BossHudInfo { name: "TEST".into(), hp: 500.0, max_hp: 200.0, phase: 1, enraged: false, minions_alive: 0 };
        assert_eq!(boss_hp_ratio(&over_hp), 1.0);

        // Server browser flow from MainMenu
        let mut state = UiState::default();
        let menu = layout(&state);
        let lan = menu.find_target(UiHitTarget::MenuServerBrowser).expect("server browser button").rect.center();
        state.handle_pointer_down(PointerButton::Left, lan.0, lan.1, &menu);
        state.handle_pointer_up(PointerButton::Left, lan.0, lan.1, &menu);
        assert_eq!(state.screen, ClientScreen::ServerBrowser);
        assert_eq!(state.take_extended_actions(), vec![ExtendedUiAction::RefreshLanServers]);

        state.discovered_servers = vec![
            DiscoveredServerEntry { name: "ALPHA CAMP".into(), addr: "192.168.1.10:10999".into(), scenario: "FULL DST".into(), players: 2, max_players: 6, day: 14, ping_ms: 12 },
            DiscoveredServerEntry { name: "CAVE RAID".into(), addr: "192.168.1.15:10999".into(), scenario: "SURVIVAL".into(), players: 4, max_players: 6, day: 42, ping_ms: 28 },
        ];
        let browser = layout(&state);
        let row1 = browser.find_target(UiHitTarget::ServerBrowserRow(1)).expect("row 1").rect.center();
        state.handle_pointer_down(PointerButton::Left, row1.0, row1.1, &browser);
        state.handle_pointer_up(PointerButton::Left, row1.0, row1.1, &browser);
        assert_eq!(state.selected_server, Some(1));

        let connect = browser.find_target(UiHitTarget::ServerBrowserConnect).expect("connect button").rect.center();
        state.handle_pointer_down(PointerButton::Left, connect.0, connect.1, &browser);
        assert_eq!(state.handle_pointer_up(PointerButton::Left, connect.0, connect.1, &browser), vec![UiAction::ConnectServer("192.168.1.15:10999".into())]);

        let refresh = browser.find_target(UiHitTarget::ServerBrowserRefresh).expect("refresh button").rect.center();
        state.handle_pointer_down(PointerButton::Left, refresh.0, refresh.1, &browser);
        state.handle_pointer_up(PointerButton::Left, refresh.0, refresh.1, &browser);
        assert_eq!(state.take_extended_actions(), vec![ExtendedUiAction::RefreshLanServers]);

        let back = browser.find_target(UiHitTarget::ServerBrowserBack).expect("back button").rect.center();
        state.handle_pointer_down(PointerButton::Left, back.0, back.1, &browser);
        state.handle_pointer_up(PointerButton::Left, back.0, back.1, &browser);
        assert_eq!(state.screen, ClientScreen::MainMenu);
    }
}
