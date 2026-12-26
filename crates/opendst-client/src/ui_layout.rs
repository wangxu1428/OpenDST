use crate::atlas_icons::{IconAtlasCatalog, IconUvRect};
use crate::input::DragPayload;
use crate::types::HudVertex;
use crate::ui_state::{
    boss_hp_ratio, recipe_info, recipes_for_tab, BossHudInfo, ClientScreen, ContainerOverlay,
    CraftTab, InventoryItem, MapMarkerKind, UiState, CHARACTER_COUNT, CHARACTER_PAGE_COUNT,
    CHARACTER_PAGE_SIZE,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self { Self { x, y, w, h } }
    pub fn contains(self, x: f32, y: f32) -> bool { x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h }
    pub fn center(self) -> (f32, f32) { (self.x + self.w * 0.5, self.y + self.h * 0.5) }
    pub fn intersects(self, other: Self) -> bool { self.x < other.x + other.w && self.x + self.w > other.x && self.y < other.y + other.h && self.y + self.h > other.y }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiHitTarget {
    MenuHost, MenuCharacterSelect, MenuServerBrowser, MenuJoin, JoinAddress, MenuQuit,
    Character(u8), CharacterPrevPage, CharacterNextPage, StartGame, BackToMenu,
    ServerBrowserRow(usize), ServerBrowserRefresh, ServerBrowserConnect, ServerBrowserBack,
    CraftTab(CraftTab), Recipe(u8), InventorySlot(u8), EquipSlot(u8), ContainerSlot(u8), ContainerClose,
    CrockpotSlot(usize), CrockpotCook, CrockpotClose,
    WorldMapZoomIn, WorldMapZoomOut, WorldMapReset, WorldMapClose,
    ToggleMinimap, ToggleMute, Pause, Resume, SaveWorld, MainMenu, QuitApp,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiHitRect { pub rect: Rect, pub target: UiHitTarget }

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TexturedUiQuad { pub rect: Rect, pub texture_id: u32, pub u0: f32, pub v0: f32, pub u1: f32, pub v1: f32 }

#[derive(Debug, Clone, Default)]
pub struct UiLayout { pub vertices: Vec<HudVertex>, pub textured_quads: Vec<TexturedUiQuad>, pub hit_rects: Vec<UiHitRect> }

impl UiLayout {
    pub fn hit_test(&self, x: f32, y: f32) -> Option<UiHitTarget> {
        self.hit_rects.iter().rev().find(|hit| hit.rect.contains(x, y)).map(|hit| hit.target)
    }
    pub fn find_target(&self, target: UiHitTarget) -> Option<UiHitRect> { self.hit_rects.iter().copied().find(|hit| hit.target == target) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurvivorCardInfo {
    pub id: u8,
    pub name: &'static str,
    pub tex_name: &'static str,
    pub perk: &'static str,
    /// Exact Steam Oracle `[health, hunger, sanity]` (`Wanda` health = `WANDA_OLDAGER = 60`).
    pub stats: [u16; 3],
}

pub const ALL_SURVIVORS: [SurvivorCardInfo; CHARACTER_COUNT] = [
    // Page 1 (0..=5)
    SurvivorCardInfo { id: 0, name: "WILSON", tex_name: "wilson.tex", perk: "A well-rounded survivor.", stats: [150, 150, 200] },
    SurvivorCardInfo { id: 1, name: "WILLOW", tex_name: "willow.tex", perk: "Immune to fire; carries a lighter.", stats: [150, 150, 120] },
    SurvivorCardInfo { id: 2, name: "WOLFGANG", tex_name: "wolfgang.tex", perk: "Grows mighty when well fed.", stats: [200, 200, 200] },
    SurvivorCardInfo { id: 3, name: "WENDY", tex_name: "wendy.tex", perk: "Haunted by her twin sister.", stats: [150, 150, 200] },
    SurvivorCardInfo { id: 4, name: "WX-78", tex_name: "wx78.tex", perk: "Improves with gears; fears rain.", stats: [100, 100, 100] },
    SurvivorCardInfo { id: 5, name: "WICKERBOTTOM", tex_name: "wickerbottom.tex", perk: "Knows many books and recipes.", stats: [125, 150, 250] },
    // Page 2 (6..=11)
    SurvivorCardInfo { id: 6, name: "WOODIE", tex_name: "woodie.tex", perk: "Wields Lucy; shifts into wereforms.", stats: [150, 150, 200] },
    SurvivorCardInfo { id: 7, name: "WES", tex_name: "wes.tex", perk: "Silent mime; crafts odd balloons.", stats: [75, 75, 75] },
    SurvivorCardInfo { id: 8, name: "MAXWELL", tex_name: "waxwell.tex", perk: "Dapper; summons shadow puppets.", stats: [75, 150, 200] },
    SurvivorCardInfo { id: 9, name: "WIGFRID", tex_name: "wathgrithr.tex", perk: "Bold warrior; sings battle songs.", stats: [200, 120, 120] },
    SurvivorCardInfo { id: 10, name: "WEBBER", tex_name: "webber.tex", perk: "Spider friend; grows silky beard.", stats: [175, 175, 100] },
    SurvivorCardInfo { id: 11, name: "WINONA", tex_name: "winona.tex", perk: "Fast crafter; builds catapults.", stats: [150, 150, 200] },
    // Page 3 (12..=17)
    SurvivorCardInfo { id: 12, name: "WARLY", tex_name: "warly.tex", perk: "Master chef; spices fine dishes.", stats: [150, 250, 200] },
    SurvivorCardInfo { id: 13, name: "WORTOX", tex_name: "wortox.tex", perk: "Soul-hopping imp; heals allies.", stats: [200, 175, 150] },
    SurvivorCardInfo { id: 14, name: "WORMWOOD", tex_name: "wormwood.tex", perk: "Loves plants; blooms in spring.", stats: [150, 150, 200] },
    SurvivorCardInfo { id: 15, name: "WURT", tex_name: "wurt.tex", perk: "Veggie merm; swift on marshes.", stats: [150, 200, 150] },
    SurvivorCardInfo { id: 16, name: "WALTER", tex_name: "walter.tex", perk: "Slingshot scout with trusty Woby.", stats: [130, 110, 200] },
    SurvivorCardInfo { id: 17, name: "WANDA", tex_name: "wanda.tex", perk: "Timekeeper wielding pocket watches.", stats: [60, 175, 200] },
];

pub fn survivor_card_info(id: u8) -> Option<&'static SurvivorCardInfo> {
    ALL_SURVIVORS.get(id as usize)
}

pub fn boss_hud_rect(viewport_w: f32, has_status_banner: bool, has_placement_banner: bool) -> Rect {
    let left_edge = 330.0f32.min(viewport_w * 0.42);
    let right_edge = (viewport_w - 236.0).max(left_edge + 220.0);
    let corridor_w = (right_edge - left_edge - 24.0).max(200.0);
    let bar_w = 440.0f32.min(corridor_w);
    let x = left_edge + (right_edge - left_edge - bar_w) * 0.5;
    let mut y = 16.0;
    if has_status_banner { y += 36.0; }
    if has_placement_banner { y += 44.0; }
    Rect::new(x, y, bar_w, 50.0)
}

pub fn crafting_sidebar_rect(viewport_w: f32, viewport_h: f32) -> Rect {
    let width = 330.0f32.min(viewport_w * 0.42);
    Rect::new(0.0, 36.0, width, (viewport_h - 142.0).max(60.0))
}

pub fn vitals_panel_rect(viewport_w: f32) -> Rect {
    let panel_w = 224.0;
    Rect::new(viewport_w - panel_w - 12.0, 28.0, panel_w, 168.0)
}

struct Builder<'a> { layout: UiLayout, width: f32, height: f32, icons: Option<&'a IconAtlasCatalog> }

impl Builder<'_> {
    fn rect(&mut self, rect: Rect, color: [f32; 4]) {
        let x0 = rect.x / self.width * 2.0 - 1.0;
        let x1 = (rect.x + rect.w) / self.width * 2.0 - 1.0;
        let y0 = 1.0 - rect.y / self.height * 2.0;
        let y1 = 1.0 - (rect.y + rect.h) / self.height * 2.0;
        let tl = HudVertex { pos: [x0, y0], color };
        let tr = HudVertex { pos: [x1, y0], color };
        let bl = HudVertex { pos: [x0, y1], color };
        let br = HudVertex { pos: [x1, y1], color };
        self.layout.vertices.extend_from_slice(&[tl, bl, br, tl, br, tr]);
    }

    fn panel(&mut self, rect: Rect) {
        self.rect(rect, [0.045, 0.055, 0.065, 0.94]);
        let edge = [0.60, 0.52, 0.36, 0.90];
        self.rect(Rect::new(rect.x, rect.y, rect.w, 1.5), edge);
        self.rect(Rect::new(rect.x, rect.y + rect.h - 1.5, rect.w, 1.5), edge);
        self.rect(Rect::new(rect.x, rect.y, 1.5, rect.h), edge);
        self.rect(Rect::new(rect.x + rect.w - 1.5, rect.y, 1.5, rect.h), edge);
    }

    fn button(&mut self, rect: Rect, text: &str, target: UiHitTarget, hovered: bool) {
        self.button_scaled(rect, text, target, hovered, 2.0);
    }

    fn button_scaled(&mut self, rect: Rect, text: &str, target: UiHitTarget, hovered: bool, scale: f32) {
        let bg = if hovered { [0.26, 0.20, 0.11, 0.98] } else { [0.10, 0.115, 0.12, 0.96] };
        self.rect(rect, bg);
        self.rect(Rect::new(rect.x, rect.y, rect.w, 2.0), if hovered { [0.98, 0.78, 0.36, 1.0] } else { [0.56, 0.50, 0.36, 0.86] });
        self.text_center(text, rect, scale, [0.97, 0.94, 0.84, 1.0]);
        self.hit(rect, target);
    }

    fn text(&mut self, text: &str, x: f32, y: f32, scale: f32, color: [f32; 4]) {
        let mut cursor = x;
        for ch in text.chars() {
            let rows = glyph(ch);
            for (row, bits) in rows.iter().enumerate() {
                for col in 0..5 {
                    if bits & (1 << (4 - col)) != 0 { self.rect(Rect::new(cursor + col as f32 * scale, y + row as f32 * scale, scale, scale), color); }
                }
            }
            cursor += 6.0 * scale;
        }
    }

    fn text_center(&mut self, text: &str, rect: Rect, scale: f32, color: [f32; 4]) {
        let text_w = text.chars().count() as f32 * 6.0 * scale;
        self.text(text, rect.x + ((rect.w - text_w) * 0.5).max(6.0), rect.y + (rect.h - 7.0 * scale) * 0.5, scale, color);
    }

    fn text_wrapped(&mut self, text: &str, x: f32, y: f32, max_width: f32, scale: f32, color: [f32; 4]) {
        let max_chars = (max_width / (6.0 * scale)).floor().max(1.0) as usize;
        let mut line = String::new();
        let mut row = 0usize;
        for word in text.split_whitespace() {
            let separator = if line.is_empty() { 0 } else { 1 };
            if !line.is_empty() && line.chars().count() + separator + word.chars().count() > max_chars {
                self.text(&line, x, y + row as f32 * 9.0 * scale, scale, color);
                line.clear();
                row += 1;
            }
            if !line.is_empty() { line.push(' '); }
            line.push_str(word);
        }
        if !line.is_empty() { self.text(&line, x, y + row as f32 * 9.0 * scale, scale, color); }
    }

    fn icon(&mut self, rect: Rect, icon: Option<IconUvRect>) {
        if let Some(icon) = icon {
            self.layout.textured_quads.push(TexturedUiQuad { rect, texture_id: icon.texture_id, u0: icon.u0, v0: icon.v0, u1: icon.u1, v1: icon.v1 });
        } else {
            self.rect(rect, [0.12, 0.13, 0.12, 0.96]);
            self.rect(Rect::new(rect.x + 5.0, rect.y + 5.0, (rect.w - 10.0).max(1.0), (rect.h - 10.0).max(1.0)), [0.43, 0.37, 0.25, 0.8]);
        }
    }

    fn ring(&mut self, cx: f32, cy: f32, radius: f32, thickness: f32, amount: f32, color: [f32; 4]) {
        let clamped = if amount.is_finite() { amount.clamp(0.0, 1.0) } else { 0.0 };
        for segment in 0..36 {
            let a = std::f32::consts::TAU * segment as f32 / 36.0 - std::f32::consts::FRAC_PI_2;
            let b = std::f32::consts::TAU * (segment + 1) as f32 / 36.0 - std::f32::consts::FRAC_PI_2;
            let col = if (segment + 1) as f32 / 36.0 <= clamped { color } else { [0.13, 0.15, 0.16, 0.94] };
            let r = radius - thickness;
            self.quad([[cx + a.cos() * r, cy + a.sin() * r], [cx + a.cos() * radius, cy + a.sin() * radius], [cx + b.cos() * radius, cy + b.sin() * radius], [cx + b.cos() * r, cy + b.sin() * r]], col);
        }
    }

    fn quad(&mut self, points: [[f32; 2]; 4], color: [f32; 4]) {
        let convert = |p: [f32; 2]| [p[0] / self.width * 2.0 - 1.0, 1.0 - p[1] / self.height * 2.0];
        let [a, b, c, d] = points.map(convert);
        let va = HudVertex { pos: a, color };
        let vb = HudVertex { pos: b, color };
        let vc = HudVertex { pos: c, color };
        let vd = HudVertex { pos: d, color };
        self.layout.vertices.extend_from_slice(&[va, vb, vc, va, vc, vd]);
    }

    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, thickness: f32, color: [f32; 4]) {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let length = dx.hypot(dy).max(0.001);
        let ox = -dy / length * thickness * 0.5;
        let oy = dx / length * thickness * 0.5;
        self.quad([[x0 + ox, y0 + oy], [x0 - ox, y0 - oy], [x1 - ox, y1 - oy], [x1 + ox, y1 + oy]], color);
    }

    fn hit(&mut self, rect: Rect, target: UiHitTarget) { self.layout.hit_rects.push(UiHitRect { rect, target }); }
}

pub fn build_ui_layout(state: &UiState, viewport_w: u32, viewport_h: u32, icons: Option<&IconAtlasCatalog>) -> UiLayout {
    let width = viewport_w.max(1) as f32;
    let height = viewport_h.max(1) as f32;
    let mut builder = Builder { layout: UiLayout::default(), width, height, icons };
    match state.screen {
        ClientScreen::MainMenu => main_menu(&mut builder, state),
        ClientScreen::CharacterSelect => character_select(&mut builder, state),
        ClientScreen::InGame => game_hud(&mut builder, state),
        ClientScreen::PauseMenu => pause_menu(&mut builder, state),
        ClientScreen::ServerBrowser => server_browser(&mut builder, state),
    }
    builder.layout
}

fn draw_status_banner(b: &mut Builder<'_>, msg: &str, center_x: f32, y: f32, max_w: f32) {
    let banner_w = max_w.min(b.width - 32.0).max(160.0);
    let clamped_y = y.clamp(4.0, (b.height - 30.0).max(4.0));
    let banner = Rect::new((center_x - banner_w * 0.5).clamp(8.0, (b.width - banner_w - 8.0).max(8.0)), clamped_y, banner_w, 26.0);
    b.rect(banner, [0.34, 0.08, 0.08, 0.95]);
    b.rect(Rect::new(banner.x, banner.y, banner.w, 1.5), [0.95, 0.42, 0.34, 0.90]);
    b.rect(Rect::new(banner.x, banner.y + banner.h - 1.5, banner.w, 1.5), [0.95, 0.42, 0.34, 0.90]);
    let max_chars = ((banner.w - 16.0) / 6.0).floor().max(1.0) as usize;
    let truncated: String = msg.chars().take(max_chars.min(64)).collect();
    b.text_center(&truncated, banner, 1.0, [1.0, 0.86, 0.80, 1.0]);
}

fn main_menu(b: &mut Builder<'_>, state: &UiState) {
    let title = Rect::new(b.width * 0.5 - 260.0, b.height * 0.16, 520.0, 100.0);
    b.panel(title);
    b.text_center("OPEN DST", title, 6.0, [0.97, 0.80, 0.40, 1.0]);
    b.text_center("A WILDERNESS SURVIVAL GAME", Rect::new(title.x, title.y + 78.0, title.w, 20.0), 1.25, [0.79, 0.81, 0.79, 1.0]);
    let width = 340.0f32.min(b.width - 48.0);
    let x = (b.width - width) * 0.5;
    let height = 54.0;
    let first_y = (b.height * 0.38).min(b.height - 5.0 * 62.0 - 26.0);
    b.button(Rect::new(x, first_y, width, height), "HOST & PLAY", UiHitTarget::MenuHost, state.hovered_target == Some(UiHitTarget::MenuHost));
    b.button(Rect::new(x, first_y + 62.0, width, height), "SELECT CHARACTER", UiHitTarget::MenuCharacterSelect, state.hovered_target == Some(UiHitTarget::MenuCharacterSelect));
    let lan_w = 114.0;
    let join_w = width - lan_w - 10.0;
    b.button_scaled(Rect::new(x, first_y + 124.0, join_w, height), "JOIN SERVER", UiHitTarget::MenuJoin, state.hovered_target == Some(UiHitTarget::MenuJoin), 1.6);
    b.button_scaled(Rect::new(x + join_w + 10.0, first_y + 124.0, lan_w, height), "LAN LIST", UiHitTarget::MenuServerBrowser, state.hovered_target == Some(UiHitTarget::MenuServerBrowser), 1.4);
    let field = Rect::new(x, first_y + 3.0 * 62.0, width, height);
    b.rect(field, if state.join_address_focused { [0.19, 0.18, 0.14, 0.98] } else { [0.075, 0.085, 0.09, 0.96] });
    let address = if state.join_address.is_empty() { "SERVER ADDRESS" } else { state.join_address.as_str() };
    let visible_address = address.chars().take(38).collect::<String>();
    b.text(&visible_address, field.x + 16.0, field.y + 21.0, 1.2, [0.90, 0.91, 0.87, 1.0]);
    b.hit(field, UiHitTarget::JoinAddress);
    let quit = Rect::new(x, first_y + 4.0 * 62.0, width, height);
    b.button(quit, "QUIT", UiHitTarget::MenuQuit, state.hovered_target == Some(UiHitTarget::MenuQuit));
    if let Some(msg) = state.status_message.as_deref() {
        draw_status_banner(b, msg, b.width * 0.5, (quit.y + height + 10.0).min(b.height - 34.0), width + 180.0);
    }
}

fn draw_character_emblem(b: &mut Builder<'_>, rect: Rect, index: usize) {
    let (bg, border, coat, hair, accent, skin) = match index {
        0 =>  ([0.14, 0.11, 0.10, 1.0], [0.76, 0.58, 0.34, 1.0], [0.18, 0.18, 0.20, 1.0], [0.12, 0.09, 0.08, 1.0], [0.80, 0.20, 0.18, 1.0], [0.95, 0.88, 0.76, 1.0]),
        1 =>  ([0.19, 0.10, 0.08, 1.0], [0.92, 0.45, 0.18, 1.0], [0.46, 0.14, 0.14, 1.0], [0.10, 0.09, 0.10, 1.0], [1.00, 0.68, 0.20, 1.0], [0.95, 0.88, 0.76, 1.0]),
        2 =>  ([0.15, 0.12, 0.11, 1.0], [0.82, 0.36, 0.28, 1.0], [0.72, 0.18, 0.16, 1.0], [0.18, 0.12, 0.09, 1.0], [0.94, 0.89, 0.78, 1.0], [0.95, 0.88, 0.76, 1.0]),
        3 =>  ([0.12, 0.12, 0.17, 1.0], [0.74, 0.38, 0.44, 1.0], [0.58, 0.18, 0.22, 1.0], [0.86, 0.74, 0.38, 1.0], [0.88, 0.22, 0.24, 1.0], [0.95, 0.88, 0.76, 1.0]),
        4 =>  ([0.10, 0.15, 0.16, 1.0], [0.36, 0.78, 0.84, 1.0], [0.30, 0.34, 0.36, 1.0], [0.44, 0.48, 0.50, 1.0], [0.32, 0.92, 0.96, 1.0], [0.48, 0.53, 0.55, 1.0]),
        5 =>  ([0.13, 0.11, 0.17, 1.0], [0.64, 0.52, 0.82, 1.0], [0.34, 0.20, 0.42, 1.0], [0.78, 0.78, 0.80, 1.0], [0.74, 0.20, 0.20, 1.0], [0.94, 0.86, 0.76, 1.0]),
        6 =>  ([0.16, 0.10, 0.09, 1.0], [0.80, 0.34, 0.26, 1.0], [0.62, 0.16, 0.14, 1.0], [0.36, 0.20, 0.10, 1.0], [0.78, 0.82, 0.86, 1.0], [0.93, 0.82, 0.69, 1.0]),
        7 =>  ([0.14, 0.14, 0.16, 1.0], [0.86, 0.86, 0.88, 1.0], [0.16, 0.16, 0.18, 1.0], [0.12, 0.12, 0.14, 1.0], [0.92, 0.28, 0.38, 1.0], [0.97, 0.97, 0.97, 1.0]),
        8 =>  ([0.09, 0.08, 0.13, 1.0], [0.58, 0.42, 0.78, 1.0], [0.10, 0.10, 0.12, 1.0], [0.12, 0.10, 0.14, 1.0], [0.86, 0.16, 0.22, 1.0], [0.90, 0.88, 0.82, 1.0]),
        9 =>  ([0.16, 0.12, 0.11, 1.0], [0.88, 0.66, 0.30, 1.0], [0.46, 0.30, 0.24, 1.0], [0.78, 0.30, 0.16, 1.0], [0.86, 0.86, 0.90, 1.0], [0.95, 0.86, 0.75, 1.0]),
        10 => ([0.11, 0.09, 0.12, 1.0], [0.64, 0.56, 0.68, 1.0], [0.14, 0.13, 0.16, 1.0], [0.10, 0.09, 0.12, 1.0], [0.94, 0.90, 0.96, 1.0], [0.22, 0.20, 0.26, 1.0]),
        11 => ([0.16, 0.14, 0.10, 1.0], [0.92, 0.74, 0.24, 1.0], [0.24, 0.34, 0.46, 1.0], [0.26, 0.16, 0.10, 1.0], [0.95, 0.80, 0.22, 1.0], [0.92, 0.82, 0.70, 1.0]),
        12 => ([0.16, 0.12, 0.09, 1.0], [0.90, 0.64, 0.28, 1.0], [0.92, 0.90, 0.84, 1.0], [0.16, 0.12, 0.10, 1.0], [0.82, 0.20, 0.16, 1.0], [0.62, 0.42, 0.28, 1.0]),
        13 => ([0.18, 0.09, 0.10, 1.0], [0.94, 0.38, 0.34, 1.0], [0.46, 0.12, 0.14, 1.0], [0.68, 0.16, 0.16, 1.0], [0.52, 0.95, 0.98, 1.0], [0.76, 0.24, 0.22, 1.0]),
        14 => ([0.10, 0.15, 0.10, 1.0], [0.46, 0.82, 0.40, 1.0], [0.34, 0.44, 0.22, 1.0], [0.32, 0.66, 0.26, 1.0], [0.62, 0.98, 0.42, 1.0], [0.48, 0.38, 0.24, 1.0]),
        15 => ([0.09, 0.15, 0.15, 1.0], [0.42, 0.80, 0.70, 1.0], [0.58, 0.34, 0.46, 1.0], [0.24, 0.56, 0.52, 1.0], [0.98, 0.82, 0.28, 1.0], [0.44, 0.72, 0.64, 1.0]),
        16 => ([0.14, 0.13, 0.09, 1.0], [0.76, 0.64, 0.30, 1.0], [0.34, 0.38, 0.22, 1.0], [0.36, 0.22, 0.12, 1.0], [0.96, 0.78, 0.22, 1.0], [0.80, 0.62, 0.44, 1.0]),
        _ =>  ([0.11, 0.13, 0.17, 1.0], [0.84, 0.72, 0.40, 1.0], [0.22, 0.28, 0.38, 1.0], [0.84, 0.82, 0.76, 1.0], [0.96, 0.78, 0.30, 1.0], [0.90, 0.80, 0.68, 1.0]),
    };
    b.rect(rect, bg);
    b.rect(Rect::new(rect.x, rect.y, rect.w, 2.0), border);
    b.rect(Rect::new(rect.x, rect.y + rect.h - 2.0, rect.w, 2.0), border);
    b.rect(Rect::new(rect.x, rect.y, 2.0, rect.h), border);
    b.rect(Rect::new(rect.x + rect.w - 2.0, rect.y, 2.0, rect.h), border);
    let (cx, _) = rect.center();
    let base_y = rect.y + rect.h;
    b.ring(cx, rect.y + 42.0, 29.0, 3.0, 1.0, [border[0], border[1], border[2], 0.42]);
    let sw = if index == 2 { 54.0 } else { 42.0 };
    b.rect(Rect::new(cx - sw * 0.5, base_y - 24.0, sw, 22.0), coat);
    b.rect(Rect::new(cx - 16.0, rect.y + 24.0, 32.0, 30.0), skin);
    match index {
        0 => {
            b.rect(Rect::new(cx - 19.0, rect.y + 18.0, 38.0, 11.0), hair);
            b.quad([[cx - 9.0, rect.y + 20.0], [cx - 2.0, rect.y + 8.0], [cx + 4.0, rect.y + 20.0], [cx - 3.0, rect.y + 20.0]], hair);
            b.quad([[cx + 4.0, rect.y + 20.0], [cx + 13.0, rect.y + 10.0], [cx + 17.0, rect.y + 21.0], [cx + 8.0, rect.y + 21.0]], hair);
            b.rect(Rect::new(cx - 3.0, base_y - 24.0, 6.0, 16.0), accent);
        }
        1 => {
            b.rect(Rect::new(cx - 20.0, rect.y + 19.0, 40.0, 12.0), hair);
            b.rect(Rect::new(cx - 20.0, rect.y + 26.0, 6.0, 26.0), hair);
            b.rect(Rect::new(cx + 14.0, rect.y + 26.0, 6.0, 26.0), hair);
            b.rect(Rect::new(cx + 8.0, rect.y + 14.0, 12.0, 6.0), coat);
            b.quad([[cx + 28.0, rect.y + 42.0], [cx + 34.0, rect.y + 28.0], [cx + 40.0, rect.y + 42.0], [cx + 34.0, rect.y + 48.0]], accent);
        }
        2 => {
            b.rect(Rect::new(cx - 12.0, base_y - 24.0, 8.0, 22.0), accent);
            b.rect(Rect::new(cx + 4.0, base_y - 24.0, 8.0, 22.0), accent);
            b.rect(Rect::new(cx - 14.0, rect.y + 19.0, 28.0, 7.0), hair);
            b.rect(Rect::new(cx - 15.0, rect.y + 43.0, 30.0, 5.0), hair);
        }
        3 => {
            b.rect(Rect::new(cx - 19.0, rect.y + 18.0, 38.0, 12.0), hair);
            b.rect(Rect::new(cx - 21.0, rect.y + 26.0, 7.0, 28.0), hair);
            b.rect(Rect::new(cx + 14.0, rect.y + 26.0, 7.0, 28.0), hair);
            b.rect(Rect::new(cx + 8.0, rect.y + 14.0, 10.0, 10.0), accent);
            b.rect(Rect::new(cx + 11.0, rect.y + 17.0, 4.0, 4.0), [0.98, 0.90, 0.62, 1.0]);
        }
        4 => {
            b.rect(Rect::new(cx - 2.0, rect.y + 8.0, 4.0, 16.0), border);
            b.rect(Rect::new(cx - 5.0, rect.y + 6.0, 10.0, 6.0), accent);
            b.rect(Rect::new(cx - 19.0, rect.y + 22.0, 38.0, 34.0), hair);
            b.rect(Rect::new(cx - 14.0, rect.y + 29.0, 28.0, 14.0), [0.06, 0.10, 0.11, 1.0]);
            b.rect(Rect::new(cx - 11.0, rect.y + 33.0, 8.0, 6.0), accent);
            b.rect(Rect::new(cx + 3.0, rect.y + 33.0, 8.0, 6.0), accent);
        }
        5 => {
            b.rect(Rect::new(cx - 11.0, rect.y + 10.0, 22.0, 12.0), hair);
            b.rect(Rect::new(cx - 18.0, rect.y + 19.0, 36.0, 10.0), hair);
            b.rect(Rect::new(cx - 13.0, rect.y + 34.0, 10.0, 7.0), [0.16, 0.16, 0.18, 1.0]);
            b.rect(Rect::new(cx + 3.0, rect.y + 34.0, 10.0, 7.0), [0.16, 0.16, 0.18, 1.0]);
            b.rect(Rect::new(cx + 15.0, base_y - 21.0, 16.0, 19.0), accent);
        }
        6 => {
            // Woodie: flannel grid, brown beard, Lucy axe head
            b.rect(Rect::new(cx - 18.0, rect.y + 16.0, 36.0, 12.0), hair);
            b.rect(Rect::new(cx - 16.0, rect.y + 42.0, 32.0, 14.0), hair);
            b.rect(Rect::new(cx - 21.0, base_y - 16.0, 42.0, 4.0), [0.10, 0.10, 0.10, 0.85]);
            b.rect(Rect::new(cx + 22.0, rect.y + 24.0, 4.0, 34.0), [0.68, 0.18, 0.14, 1.0]);
            b.rect(Rect::new(cx + 16.0, rect.y + 20.0, 14.0, 10.0), accent);
        }
        7 => {
            // Wes: mime beret, horizontal stripes, floating balloon
            b.rect(Rect::new(cx - 20.0, rect.y + 15.0, 40.0, 10.0), hair);
            b.rect(Rect::new(cx - 10.0, rect.y + 11.0, 16.0, 6.0), hair);
            for row in 0..3 { b.rect(Rect::new(cx - 21.0, base_y - 22.0 + row as f32 * 6.0, 42.0, 3.0), [0.95, 0.95, 0.95, 1.0]); }
            b.ring(cx + 31.0, rect.y + 24.0, 7.0, 7.0, 1.0, accent);
            b.line(cx + 31.0, rect.y + 31.0, cx + 26.0, base_y - 16.0, 1.0, [0.9, 0.9, 0.9, 0.8]);
        }
        8 => {
            // Maxwell: sharp tuxedo, widow's peak, shadow jewel
            b.quad([[cx - 18.0, rect.y + 22.0], [cx, rect.y + 10.0], [cx + 18.0, rect.y + 22.0], [cx, rect.y + 29.0]], hair);
            b.rect(Rect::new(cx - 6.0, base_y - 24.0, 12.0, 14.0), [0.92, 0.90, 0.84, 1.0]);
            b.rect(Rect::new(cx - 3.0, base_y - 18.0, 6.0, 6.0), accent);
            b.rect(Rect::new(cx - 26.0, rect.y + 16.0, 6.0, 42.0), hair);
        }
        9 => {
            // Wigfrid: horned Valkyrie helm + twin crimson braids
            b.rect(Rect::new(cx - 19.0, rect.y + 16.0, 38.0, 13.0), accent);
            b.quad([[cx - 19.0, rect.y + 20.0], [cx - 29.0, rect.y + 8.0], [cx - 15.0, rect.y + 16.0], [cx - 14.0, rect.y + 22.0]], [0.96, 0.92, 0.82, 1.0]);
            b.quad([[cx + 19.0, rect.y + 20.0], [cx + 29.0, rect.y + 8.0], [cx + 15.0, rect.y + 16.0], [cx + 14.0, rect.y + 22.0]], [0.96, 0.92, 0.82, 1.0]);
            b.rect(Rect::new(cx - 21.0, rect.y + 30.0, 6.0, 26.0), hair);
            b.rect(Rect::new(cx + 15.0, rect.y + 30.0, 6.0, 26.0), hair);
        }
        10 => {
            // Webber: spider head + 6 glossy eyes + fangs
            b.rect(Rect::new(cx - 20.0, rect.y + 20.0, 40.0, 34.0), skin);
            b.rect(Rect::new(cx - 14.0, rect.y + 30.0, 7.0, 7.0), accent);
            b.rect(Rect::new(cx + 7.0, rect.y + 30.0, 7.0, 7.0), accent);
            b.rect(Rect::new(cx - 6.0, rect.y + 28.0, 4.0, 4.0), accent);
            b.rect(Rect::new(cx + 2.0, rect.y + 28.0, 4.0, 4.0), accent);
            b.rect(Rect::new(cx - 12.0, rect.y + 40.0, 3.0, 3.0), accent);
            b.rect(Rect::new(cx + 9.0, rect.y + 40.0, 3.0, 3.0), accent);
            b.rect(Rect::new(cx - 7.0, rect.y + 46.0, 4.0, 5.0), accent);
            b.rect(Rect::new(cx + 3.0, rect.y + 46.0, 4.0, 5.0), accent);
        }
        11 => {
            // Winona: yellow goggles + ponytail + neckerchief
            b.rect(Rect::new(cx - 18.0, rect.y + 18.0, 36.0, 12.0), hair);
            b.rect(Rect::new(cx + 16.0, rect.y + 24.0, 8.0, 22.0), hair);
            b.rect(Rect::new(cx - 16.0, rect.y + 20.0, 13.0, 9.0), accent);
            b.rect(Rect::new(cx + 3.0, rect.y + 20.0, 13.0, 9.0), accent);
            b.rect(Rect::new(cx - 13.0, rect.y + 22.0, 7.0, 5.0), [0.32, 0.72, 0.88, 1.0]);
            b.rect(Rect::new(cx + 6.0, rect.y + 22.0, 7.0, 5.0), [0.32, 0.72, 0.88, 1.0]);
            b.rect(Rect::new(cx - 8.0, base_y - 24.0, 16.0, 7.0), [0.80, 0.24, 0.20, 1.0]);
        }
        12 => {
            // Warly: tall white chef toque + goatee + crimson kerchief
            b.rect(Rect::new(cx - 17.0, rect.y + 8.0, 34.0, 18.0), coat);
            b.rect(Rect::new(cx - 12.0, rect.y + 4.0, 24.0, 8.0), coat);
            b.rect(Rect::new(cx - 5.0, rect.y + 47.0, 10.0, 6.0), hair);
            b.rect(Rect::new(cx - 9.0, base_y - 24.0, 18.0, 8.0), accent);
        }
        13 => {
            // Wortox: curved imp horns + glowing soul orb
            b.quad([[cx - 12.0, rect.y + 22.0], [cx - 24.0, rect.y + 6.0], [cx - 14.0, rect.y + 12.0], [cx - 6.0, rect.y + 22.0]], hair);
            b.quad([[cx + 12.0, rect.y + 22.0], [cx + 24.0, rect.y + 6.0], [cx + 14.0, rect.y + 12.0], [cx + 6.0, rect.y + 22.0]], hair);
            b.ring(cx + 29.0, rect.y + 30.0, 6.0, 6.0, 1.0, accent);
            b.rect(Rect::new(cx - 22.0, rect.y + 31.0, 7.0, 8.0), skin);
            b.rect(Rect::new(cx + 15.0, rect.y + 31.0, 7.0, 8.0), skin);
        }
        14 => {
            // Wormwood: leaf crown + glowing chest gem
            b.quad([[cx - 12.0, rect.y + 24.0], [cx - 18.0, rect.y + 8.0], [cx - 4.0, rect.y + 16.0], [cx - 4.0, rect.y + 24.0]], hair);
            b.quad([[cx + 4.0, rect.y + 24.0], [cx + 18.0, rect.y + 8.0], [cx + 12.0, rect.y + 24.0], [cx + 2.0, rect.y + 16.0]], hair);
            b.rect(Rect::new(cx - 5.0, base_y - 19.0, 10.0, 10.0), accent);
        }
        15 => {
            // Wurt: turquoise fin crest + golden merm eyes
            b.quad([[cx - 6.0, rect.y + 24.0], [cx, rect.y + 6.0], [cx + 6.0, rect.y + 24.0], [cx, rect.y + 24.0]], hair);
            b.quad([[cx - 14.0, rect.y + 24.0], [cx - 18.0, rect.y + 12.0], [cx - 6.0, rect.y + 20.0], [cx - 6.0, rect.y + 24.0]], hair);
            b.quad([[cx + 6.0, rect.y + 24.0], [cx + 18.0, rect.y + 12.0], [cx + 14.0, rect.y + 24.0], [cx + 6.0, rect.y + 20.0]], hair);
            b.rect(Rect::new(cx - 11.0, rect.y + 33.0, 7.0, 6.0), accent);
            b.rect(Rect::new(cx + 4.0, rect.y + 33.0, 7.0, 6.0), accent);
        }
        16 => {
            // Walter: scout cap + yellow neckerchief + slingshot fork
            b.rect(Rect::new(cx - 19.0, rect.y + 15.0, 38.0, 12.0), coat);
            b.rect(Rect::new(cx - 21.0, rect.y + 23.0, 42.0, 4.0), [0.22, 0.26, 0.14, 1.0]);
            b.quad([[cx - 9.0, base_y - 24.0], [cx + 9.0, base_y - 24.0], [cx, base_y - 11.0], [cx - 2.0, base_y - 11.0]], accent);
            b.line(cx + 28.0, base_y - 12.0, cx + 28.0, rect.y + 38.0, 3.0, hair);
            b.line(cx + 28.0, rect.y + 38.0, cx + 23.0, rect.y + 28.0, 2.5, hair);
            b.line(cx + 28.0, rect.y + 38.0, cx + 33.0, rect.y + 28.0, 2.5, hair);
        }
        _ => {
            // Wanda: clockwork monocle + glowing pocket watch
            b.rect(Rect::new(cx - 19.0, rect.y + 16.0, 38.0, 14.0), hair);
            b.rect(Rect::new(cx - 21.0, rect.y + 24.0, 7.0, 24.0), hair);
            b.rect(Rect::new(cx + 14.0, rect.y + 24.0, 7.0, 24.0), hair);
            b.ring(cx + 7.0, rect.y + 36.0, 6.0, 2.0, 1.0, accent);
            b.ring(cx - 28.0, base_y - 22.0, 8.0, 2.5, 1.0, accent);
        }
    }
    // Eyes for organic characters except WX-78 (4), Webber (10), Wurt (15)
    if !matches!(index, 4 | 10 | 15) {
        b.rect(Rect::new(cx - 9.0, rect.y + 35.0, 4.0, 4.0), [0.09, 0.09, 0.10, 1.0]);
        b.rect(Rect::new(cx + 5.0, rect.y + 35.0, 4.0, 4.0), [0.09, 0.09, 0.10, 1.0]);
    }
}

fn character_select(b: &mut Builder<'_>, state: &UiState) {
    let title_panel = Rect::new(b.width * 0.5 - 260.0, 28.0, 520.0, 54.0);
    b.panel(title_panel);
    b.text_center("CHOOSE YOUR SURVIVOR", title_panel, 2.8, [0.97, 0.83, 0.47, 1.0]);
    let page = (state.character_page as usize).min(CHARACTER_PAGE_COUNT - 1);
    let page_start = page * CHARACTER_PAGE_SIZE;
    let gap = 12.0;
    let card_w = ((b.width - 72.0 - 5.0 * gap) / 6.0).min(184.0);
    let card_h = (b.height - 278.0).clamp(230.0, 302.0);
    let start_x = (b.width - (6.0 * card_w + 5.0 * gap)) * 0.5;
    for col in 0..CHARACTER_PAGE_SIZE {
        let Some(info) = ALL_SURVIVORS.get(page_start + col) else { break };
        let rect = Rect::new(start_x + col as f32 * (card_w + gap), 132.0, card_w, card_h);
        let selected = state.selected_character == info.id;
        b.panel(rect);
        if selected { b.rect(Rect::new(rect.x, rect.y, rect.w, 3.5), [0.98, 0.78, 0.35, 1.0]); }
        let portrait = Rect::new(rect.x + 18.0, rect.y + 16.0, rect.w - 36.0, 86.0);
        let icon = b.icons.and_then(|catalog| catalog.named_icon(info.tex_name));
        if icon.is_some() {
            b.icon(portrait, icon);
        } else {
            draw_character_emblem(b, portrait, info.id as usize);
        }
        let title_scale = if info.name.len() > 10 { 1.35 } else { 1.65 };
        b.text_center(info.name, Rect::new(rect.x + 5.0, rect.y + 109.0, rect.w - 10.0, 20.0), title_scale, [0.98, 0.91, 0.68, 1.0]);
        b.text_wrapped(info.perk, rect.x + 10.0, rect.y + 141.0, rect.w - 20.0, 1.0, [0.84, 0.86, 0.84, 1.0]);
        for (row, (label, amount, color)) in [
            (if info.id == 17 { "AGE" } else { "HEALTH" }, info.stats[0], [0.82, 0.20, 0.16, 1.0]),
            ("HUNGER", info.stats[1], [0.92, 0.60, 0.16, 1.0]),
            ("SANITY", info.stats[2], [0.42, 0.54, 0.94, 1.0]),
        ].into_iter().enumerate() {
            let y = rect.y + 183.0 + row as f32 * 30.0;
            b.text(&format!("{label} {amount}"), rect.x + 10.0, y, 1.1, [0.91, 0.92, 0.88, 1.0]);
            b.rect(Rect::new(rect.x + 10.0, y + 13.0, rect.w - 20.0, 5.0), [0.15, 0.17, 0.17, 1.0]);
            b.rect(Rect::new(rect.x + 10.0, y + 13.0, (rect.w - 20.0) * (amount as f32 / 250.0).clamp(0.0, 1.0), 5.0), color);
        }
        b.hit(rect, UiHitTarget::Character(info.id));
    }

    // Paging row (`< PREV` | `PAGE 1/3` | `NEXT >`) centered cleanly between cards and buttons.
    let page_y = 92.0;
    let prev_rect = Rect::new(b.width * 0.5 - 160.0, page_y, 96.0, 30.0);
    let label_rect = Rect::new(b.width * 0.5 - 56.0, page_y, 112.0, 30.0);
    let next_rect = Rect::new(b.width * 0.5 + 64.0, page_y, 96.0, 30.0);
    b.button_scaled(prev_rect, "< PREV", UiHitTarget::CharacterPrevPage, state.hovered_target == Some(UiHitTarget::CharacterPrevPage), 1.2);
    b.rect(label_rect, [0.07, 0.08, 0.09, 0.92]);
    b.text_center(&format!("PAGE {}/{CHARACTER_PAGE_COUNT}", page + 1), label_rect, 1.2, [0.97, 0.85, 0.52, 1.0]);
    b.button_scaled(next_rect, "NEXT >", UiHitTarget::CharacterNextPage, state.hovered_target == Some(UiHitTarget::CharacterNextPage), 1.2);

    let y = b.height - 96.0;
    b.button(Rect::new(b.width * 0.5 - 182.0, y, 260.0, 50.0), "START GAME", UiHitTarget::StartGame, state.hovered_target == Some(UiHitTarget::StartGame));
    b.button(Rect::new(b.width * 0.5 + 94.0, y, 170.0, 50.0), "BACK", UiHitTarget::BackToMenu, state.hovered_target == Some(UiHitTarget::BackToMenu));

    if let Some(msg) = state.status_message.as_deref() {
        draw_status_banner(b, msg, b.width * 0.5, b.height - 36.0, 560.0);
    }
}

fn server_browser(b: &mut Builder<'_>, state: &UiState) {
    b.rect(Rect::new(0.0, 0.0, b.width, b.height), [0.02, 0.03, 0.04, 0.72]);
    let w = 780.0f32.min(b.width - 48.0);
    let h = 500.0f32.min(b.height - 84.0);
    let x = (b.width - w) * 0.5;
    let y = (b.height - h) * 0.5 - 10.0;
    let panel = Rect::new(x, y, w, h);
    b.panel(panel);
    b.text_center("LAN SERVER BROWSER", Rect::new(x, y + 14.0, w, 34.0), 2.8, [0.97, 0.81, 0.43, 1.0]);

    let hdr = Rect::new(x + 20.0, y + 58.0, w - 40.0, 26.0);
    b.rect(hdr, [0.09, 0.11, 0.12, 0.96]);
    b.text("SERVER NAME", hdr.x + 12.0, hdr.y + 8.0, 1.05, [0.85, 0.78, 0.58, 1.0]);
    b.text("SCENARIO", hdr.x + hdr.w * 0.42, hdr.y + 8.0, 1.05, [0.85, 0.78, 0.58, 1.0]);
    b.text("PLAYERS", hdr.x + hdr.w * 0.64, hdr.y + 8.0, 1.05, [0.85, 0.78, 0.58, 1.0]);
    b.text("DAY", hdr.x + hdr.w * 0.78, hdr.y + 8.0, 1.05, [0.85, 0.78, 0.58, 1.0]);
    b.text("PING", hdr.x + hdr.w * 0.88, hdr.y + 8.0, 1.05, [0.85, 0.78, 0.58, 1.0]);

    let list_y = hdr.y + 32.0;
    if state.discovered_servers.is_empty() {
        b.text_center("NO LAN SERVERS FOUND. CLICK REFRESH.", Rect::new(hdr.x, list_y + 72.0, hdr.w, 36.0), 1.4, [0.76, 0.79, 0.78, 1.0]);
    } else {
        for (idx, srv) in state.discovered_servers.iter().take(7).enumerate() {
            let row = Rect::new(hdr.x, list_y + idx as f32 * 44.0, hdr.w, 38.0);
            let selected = state.selected_server == Some(idx);
            let hovered = state.hovered_target == Some(UiHitTarget::ServerBrowserRow(idx));
            b.rect(row, if selected { [0.24, 0.20, 0.11, 0.98] } else if hovered { [0.16, 0.16, 0.14, 0.96] } else { [0.08, 0.095, 0.105, 0.94] });
            if selected {
                b.rect(Rect::new(row.x, row.y, 4.0, row.h), [0.98, 0.78, 0.35, 1.0]);
            }
            let name_clip: String = srv.name.chars().take(24).collect();
            let scen_clip: String = srv.scenario.chars().take(12).collect();
            b.text(&name_clip, row.x + 12.0, row.y + 13.0, 1.1, [0.96, 0.94, 0.88, 1.0]);
            b.text(&scen_clip, row.x + row.w * 0.42, row.y + 13.0, 1.05, [0.80, 0.84, 0.84, 1.0]);
            b.text(&format!("{}/{}", srv.players, srv.max_players), row.x + row.w * 0.64, row.y + 13.0, 1.05, [0.72, 0.92, 0.72, 1.0]);
            b.text(&format!("D{}", srv.day), row.x + row.w * 0.78, row.y + 13.0, 1.05, [0.95, 0.85, 0.56, 1.0]);
            b.text(&format!("{}MS", srv.ping_ms), row.x + row.w * 0.88, row.y + 13.0, 1.05, [0.70, 0.86, 0.96, 1.0]);
            b.hit(row, UiHitTarget::ServerBrowserRow(idx));
        }
    }

    let btn_y = panel.y + panel.h - 62.0;
    let btn_w = 170.0;
    let gap = 20.0;
    let bx = x + (w - (btn_w * 3.0 + gap * 2.0)) * 0.5;
    b.button_scaled(Rect::new(bx, btn_y, btn_w, 44.0), "REFRESH", UiHitTarget::ServerBrowserRefresh, state.hovered_target == Some(UiHitTarget::ServerBrowserRefresh), 1.6);
    b.button_scaled(Rect::new(bx + btn_w + gap, btn_y, btn_w, 44.0), "CONNECT", UiHitTarget::ServerBrowserConnect, state.hovered_target == Some(UiHitTarget::ServerBrowserConnect), 1.6);
    b.button_scaled(Rect::new(bx + (btn_w + gap) * 2.0, btn_y, btn_w, 44.0), "BACK", UiHitTarget::ServerBrowserBack, state.hovered_target == Some(UiHitTarget::ServerBrowserBack), 1.6);

    if let Some(msg) = state.status_message.as_deref() {
        draw_status_banner(b, msg, b.width * 0.5, (panel.y + panel.h + 10.0).min(b.height - 34.0), w);
    }
}

fn game_hud(b: &mut Builder<'_>, state: &UiState) {
    if state.world_map.open {
        world_map_overlay(b, state);
        return;
    }
    crafting_sidebar(b, state);
    inventory_bar(b, state);
    vitals_cluster(b, state);

    let has_status = state.status_message.is_some();
    let has_placement = state.placement_ghost.is_some();
    if let Some(msg) = state.status_message.as_deref() {
        let left_edge = 330.0f32.min(b.width * 0.42);
        let right_edge = (b.width - 236.0).max(left_edge + 220.0);
        draw_status_banner(b, msg, (left_edge + right_edge) * 0.5, 14.0, (right_edge - left_edge - 24.0).min(460.0));
    }
    if let Some(ghost) = &state.placement_ghost {
        let name = recipe_info(ghost.recipe_code).map_or("BUILDING", |recipe| recipe.name);
        let text = if ghost.valid { format!("PLACING {name} [LMB PLACE / RMB CANCEL]") } else { format!("INVALID {name} [LMB PLACE / RMB CANCEL]") };
        let top = if has_status { 48.0 } else { 16.0 };
        let rect = Rect::new(b.width * 0.5 - 230.0, top, 460.0, 34.0);
        b.rect(rect, if ghost.valid { [0.12, 0.30, 0.17, 0.92] } else { [0.39, 0.12, 0.10, 0.94] });
        b.text_center(&text, rect, 1.15, [0.97, 0.96, 0.88, 1.0]);
    }
    if let Some(boss) = state.active_boss.as_ref() {
        boss_healthbar(b, boss, has_status, has_placement);
    }

    if state.crockpot.open {
        crockpot_panel(b, state);
    } else if state.container.open {
        structured_container_panel(b, state);
    } else if state.open_container.is_some() {
        container_panel(b, state);
    }
    drag_ghost(b, state);
}

fn boss_healthbar(b: &mut Builder<'_>, boss: &BossHudInfo, has_status: bool, has_placement: bool) {
    let rect = boss_hud_rect(b.width, has_status, has_placement);
    b.panel(rect);
    let accent = if boss.enraged { [0.98, 0.30, 0.18, 1.0] } else { [0.84, 0.20, 0.18, 1.0] };
    b.rect(Rect::new(rect.x, rect.y, rect.w, 2.5), accent);
    let mut header = format!("{} P{}", boss.name, boss.phase.max(1));
    if boss.enraged { header.push_str(" ENRAGED"); }
    if boss.minions_alive > 0 { header.push_str(&format!(" M:{}", boss.minions_alive)); }
    b.text(&header, rect.x + 12.0, rect.y + 8.0, 1.1, if boss.enraged { [1.0, 0.72, 0.42, 1.0] } else { [0.98, 0.90, 0.72, 1.0] });
    let ratio = boss_hp_ratio(boss);
    let bar = Rect::new(rect.x + 12.0, rect.y + 26.0, rect.w - 24.0, 14.0);
    b.rect(bar, [0.12, 0.08, 0.08, 0.98]);
    b.rect(Rect::new(bar.x, bar.y, bar.w * ratio, bar.h), accent);
    let hp_safe = if boss.hp.is_finite() { boss.hp.max(0.0).round() as u32 } else { 0 };
    let max_safe = if boss.max_hp.is_finite() { boss.max_hp.max(0.0).round() as u32 } else { 0 };
    b.text_center(&format!("{hp_safe} / {max_safe}"), bar, 0.95, [0.98, 0.96, 0.92, 1.0]);
}

fn crafting_sidebar(b: &mut Builder<'_>, state: &UiState) {
    let sidebar = crafting_sidebar_rect(b.width, b.height);
    let width = sidebar.w;
    b.rect(sidebar, [0.035, 0.044, 0.05, 0.80]);
    b.text("CRAFTING", 12.0, 14.0, 1.7, [0.97, 0.81, 0.43, 1.0]);
    let tab_w = 82.0f32.min(width * 0.30);
    for (index, tab) in CraftTab::ALL.into_iter().enumerate() {
        let rect = Rect::new(8.0, 52.0 + index as f32 * 39.0, tab_w, 34.0);
        let selected = tab == state.craft_tab;
        b.rect(rect, if selected { [0.30, 0.23, 0.12, 0.98] } else { [0.09, 0.10, 0.10, 0.96] });
        b.text_center(tab.label(), rect, 0.95, if selected { [1.0, 0.88, 0.60, 1.0] } else { [0.82, 0.84, 0.83, 1.0] });
        b.hit(rect, UiHitTarget::CraftTab(tab));
    }
    let recipe_x = 8.0 + tab_w + 6.0;
    let recipe_w = (width - recipe_x - 8.0).max(145.0);
    let max_cards = ((b.height - 150.0) / 58.0).floor().max(1.0) as usize;
    for (row, recipe) in recipes_for_tab(state.craft_tab).take(max_cards).enumerate() {
        let rect = Rect::new(recipe_x, 50.0 + row as f32 * 58.0, recipe_w, 52.0);
        let craftable = state.recipe_craftable(recipe.code);
        b.rect(rect, if craftable { [0.11, 0.16, 0.12, 0.95] } else { [0.15, 0.11, 0.10, 0.94] });
        let icon = b.icons.and_then(|catalog| catalog.recipe_icon(recipe.code));
        b.icon(Rect::new(rect.x + 5.0, rect.y + 5.0, 42.0, 42.0), icon);
        b.text(recipe.name, rect.x + 54.0, rect.y + 8.0, 1.1, [0.96, 0.95, 0.90, 1.0]);
        let counts = recipe.ingredients.iter().map(|item| format!("{}/{}", state.available_items[item.item_code as usize], item.count)).collect::<Vec<_>>().join(" ");
        b.text(&counts, rect.x + 54.0, rect.y + 28.0, 0.9, if craftable { [0.50, 0.91, 0.58, 1.0] } else { [0.95, 0.42, 0.34, 1.0] });
        if state.prototyped_recipes & (1u64 << (recipe.code - 1)) != 0 { b.text("*", rect.x + rect.w - 14.0, rect.y + 7.0, 1.8, [1.0, 0.82, 0.28, 1.0]); }
        b.hit(rect, UiHitTarget::Recipe(recipe.code));
    }
    if let Some(code) = state.hovered_recipe {
        if let Some(text) = state.recipe_tooltip(code) {
            let lines = text.lines().collect::<Vec<_>>();
            let tooltip_w = (lines.iter().map(|line| line.len()).max().unwrap_or(10) as f32 * 7.0 + 20.0).clamp(150.0, 260.0);
            let tooltip_h = lines.len() as f32 * 16.0 + 14.0;
            let rect = Rect::new((width + 10.0).min(b.width - tooltip_w - 8.0), 48.0, tooltip_w, tooltip_h);
            b.panel(rect);
            for (index, line) in lines.iter().enumerate() { b.text(line, rect.x + 10.0, rect.y + 8.0 + index as f32 * 16.0, 1.0, [0.94, 0.94, 0.87, 1.0]); }
        }
    }
}

fn inventory_bar(b: &mut Builder<'_>, state: &UiState) {
    let slot = ((b.width - 360.0) / 21.0).clamp(34.0, 54.0);
    let gap = (slot * 0.14).max(4.0);
    let total = 18.0 * slot + 17.0 * gap + 14.0;
    let start_x = (b.width - total) * 0.5;
    let y = b.height - slot - 24.0;
    b.panel(Rect::new(start_x - 8.0, y - 10.0, total + 16.0, slot + 20.0));
    for index in 0..15usize {
        let rect = Rect::new(start_x + index as f32 * (slot + gap), y, slot, slot);
        item_slot(b, rect, state.inventory[index], state.hovered_target == Some(UiHitTarget::InventorySlot(index as u8)));
        b.hit(rect, UiHitTarget::InventorySlot(index as u8));
    }
    let equip_x = start_x + 15.0 * (slot + gap) + 5.0;
    for index in 0..3usize {
        let rect = Rect::new(equip_x + index as f32 * (slot + gap), y, slot, slot);
        item_slot(b, rect, state.equipment[index], state.hovered_target == Some(UiHitTarget::EquipSlot(index as u8)));
        b.text(["H", "B", "H"][index], rect.x + 4.0, rect.y + rect.h - 11.0, 0.8, [0.95, 0.88, 0.65, 1.0]);
        b.hit(rect, UiHitTarget::EquipSlot(index as u8));
    }
    if let Some(slot_index) = state.hovered_inventory_slot {
        if let Some(text) = state.inventory_tooltip(slot_index) {
            let lines = text.lines().collect::<Vec<_>>();
            let width = (lines.iter().map(|line| line.len()).max().unwrap_or(8) as f32 * 7.0 + 18.0).max(110.0).min(b.width - 12.0);
            let rect = Rect::new(start_x, y - lines.len() as f32 * 15.0 - 18.0, width, lines.len() as f32 * 15.0 + 12.0);
            b.panel(rect);
            for (row, line) in lines.iter().enumerate() { b.text(line, rect.x + 9.0, rect.y + 7.0 + row as f32 * 15.0, 1.05, [0.95, 0.93, 0.84, 1.0]); }
        }
    }
}

fn item_slot(b: &mut Builder<'_>, rect: Rect, item: InventoryItem, hovered: bool) {
    b.rect(rect, if hovered { [0.25, 0.20, 0.12, 0.98] } else { [0.10, 0.11, 0.11, 0.98] });
    if item.item_code != 0 && item.stack != 0 {
        let icon = b.icons.and_then(|catalog| catalog.item_icon(item.item_code));
        b.icon(Rect::new(rect.x + 3.0, rect.y + 3.0, rect.w - 6.0, rect.h - 6.0), icon);
        b.text(&item.stack.to_string(), rect.x + rect.w - 16.0, rect.y + rect.h - 11.0, 0.85, [1.0, 1.0, 0.95, 1.0]);
        if let Some(value) = item.durability_pct { b.rect(Rect::new(rect.x + 3.0, rect.y + rect.h - 4.0, (rect.w - 6.0) * value.min(100) as f32 / 100.0, 2.0), [0.48, 0.88, 0.45, 1.0]); }
        if let Some(value) = item.freshness_pct { b.rect(Rect::new(rect.x + 3.0, rect.y + 1.0, (rect.w - 6.0) * value.min(100) as f32 / 100.0, 2.0), [0.82, 0.76, 0.35, 1.0]); }
    }
}

fn vitals_cluster(b: &mut Builder<'_>, state: &UiState) {
    let vp = vitals_panel_rect(b.width);
    let panel_x = vp.x;
    let panel_y = vp.y;
    let panel_w = vp.w;
    let panel_h = vp.h;
    b.panel(vp);
    let clock_x = panel_x + 48.0;
    let clock_y = panel_y + 42.0;
    b.ring(clock_x, clock_y, 30.0, 6.5, state.vitals.day_progress, [0.95, 0.80, 0.38, 1.0]);
    let angle = state.vitals.day_progress.clamp(0.0, 1.0) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
    b.line(clock_x, clock_y, clock_x + angle.cos() * 19.0, clock_y + angle.sin() * 19.0, 2.0, [0.98, 0.93, 0.72, 1.0]);
    b.text_center(state.vitals.phase.label(), Rect::new(clock_x - 22.0, clock_y - 9.0, 44.0, 18.0), 1.0, [0.96, 0.92, 0.76, 1.0]);
    let values = [
        ("HP", state.vitals.health, [0.89, 0.22, 0.18, 1.0]),
        ("HUN", state.vitals.hunger, [0.95, 0.62, 0.18, 1.0]),
        ("SAN", state.vitals.sanity, [0.40, 0.57, 0.96, 1.0]),
        ("TEMP", state.vitals.temperature, [0.44, 0.79, 0.96, 1.0]),
        ("WET", state.vitals.wetness, [0.42, 0.80, 0.96, 1.0]),
    ];
    for (index, (label, amount, color)) in values.into_iter().enumerate() {
        let cx = panel_x + 26.0 + index as f32 * 43.0;
        b.ring(cx, panel_y + 124.0, 17.0, 4.0, amount, color);
        b.text_center(label, Rect::new(cx - 20.0, panel_y + 145.0, 40.0, 12.0), 0.85, [0.87, 0.88, 0.84, 1.0]);
    }
    let btn_y = panel_y + panel_h + 10.0;
    let map = Rect::new(panel_x, btn_y, 108.0, 30.0);
    let sfx = Rect::new(panel_x + 116.0, btn_y, 108.0, 30.0);
    b.button_scaled(map, if state.world_map.open || state.minimap_open { "[M] MAP ON" } else { "[M] MAP" }, UiHitTarget::ToggleMinimap, state.hovered_target == Some(UiHitTarget::ToggleMinimap), 1.15);
    b.button_scaled(sfx, if state.muted { "[V] SFX OFF" } else { "[V] SFX" }, UiHitTarget::ToggleMute, state.hovered_target == Some(UiHitTarget::ToggleMute), 1.15);
    b.button_scaled(Rect::new(panel_x + panel_w - 40.0, panel_y + 8.0, 32.0, 28.0), "II", UiHitTarget::Pause, state.hovered_target == Some(UiHitTarget::Pause), 1.5);
}

fn crockpot_panel(b: &mut Builder<'_>, state: &UiState) {
    let w = 360.0;
    let h = 156.0;
    let panel = Rect::new((b.width - w) * 0.5, (b.height - 256.0).max(110.0), w, h);
    b.panel(panel);
    b.text("CROCK POT", panel.x + 14.0, panel.y + 12.0, 1.5, [0.98, 0.83, 0.48, 1.0]);
    b.button_scaled(Rect::new(panel.x + panel.w - 34.0, panel.y + 8.0, 26.0, 24.0), "X", UiHitTarget::CrockpotClose, state.hovered_target == Some(UiHitTarget::CrockpotClose), 1.3);

    let slot_sz = 46.0;
    let gap = 12.0;
    let slots_x = panel.x + (panel.w - (4.0 * slot_sz + 3.0 * gap)) * 0.5;
    let slots_y = panel.y + 42.0;
    for idx in 0..4usize {
        let rect = Rect::new(slots_x + idx as f32 * (slot_sz + gap), slots_y, slot_sz, slot_sz);
        let item = state.crockpot.slots[idx].map_or(InventoryItem::EMPTY, |code| InventoryItem {
            item_code: code,
            stack: 1,
            durability_pct: None,
            freshness_pct: None,
        });
        item_slot(b, rect, item, state.hovered_target == Some(UiHitTarget::CrockpotSlot(idx)));
        b.hit(rect, UiHitTarget::CrockpotSlot(idx));
    }

    if let Some(dish) = state.crockpot.predicted_dish.as_deref() {
        b.text_center(&format!("PREVIEW: {}", dish.replace('_', " ").to_ascii_uppercase()), Rect::new(panel.x + 12.0, panel.y + 96.0, panel.w - 128.0, 18.0), 1.0, [0.76, 0.94, 0.66, 1.0]);
    } else {
        b.text_center("ADD 4 INGREDIENTS", Rect::new(panel.x + 12.0, panel.y + 96.0, panel.w - 128.0, 18.0), 1.0, [0.74, 0.76, 0.74, 1.0]);
    }

    let progress = if state.crockpot.progress_01.is_finite() { state.crockpot.progress_01.clamp(0.0, 1.0) } else { 0.0 };
    let bar = Rect::new(panel.x + 16.0, panel.y + 122.0, panel.w - 134.0, 18.0);
    b.rect(bar, [0.10, 0.11, 0.12, 0.96]);
    if state.crockpot.cooking {
        b.rect(Rect::new(bar.x, bar.y, bar.w * progress, bar.h), [0.95, 0.66, 0.22, 1.0]);
        b.text_center(&format!("{}%", (progress * 100.0).round() as u32), bar, 0.95, [0.98, 0.98, 0.92, 1.0]);
    } else {
        b.text_center(&format!("{}/4 SLOTS", state.crockpot.filled_count()), bar, 0.95, [0.85, 0.86, 0.82, 1.0]);
    }

    let cook_btn = Rect::new(panel.x + panel.w - 104.0, panel.y + 108.0, 88.0, 36.0);
    let ready = state.crockpot.is_full() && !state.crockpot.cooking;
    b.button_scaled(cook_btn, if state.crockpot.cooking { "..." } else { "COOK" }, UiHitTarget::CrockpotCook, ready || state.hovered_target == Some(UiHitTarget::CrockpotCook), 1.4);
}

fn structured_container_panel(b: &mut Builder<'_>, state: &UiState) {
    let count = state.container.slots.len().clamp(1, 12);
    let cols = if count <= 9 { 3usize } else { 4usize };
    let rows = count.div_ceil(cols);
    let slot_sz = 44.0;
    let gap = 6.0;
    let grid_w = cols as f32 * slot_sz + (cols - 1) as f32 * gap;
    let grid_h = rows as f32 * slot_sz + (rows - 1) as f32 * gap;
    let w = (grid_w + 36.0).max(210.0);
    let h = grid_h + 60.0;
    let panel = Rect::new((b.width - w) * 0.5, (b.height - h - 106.0).max(110.0), w, h);
    b.panel(panel);
    b.text(&state.container.title, panel.x + 14.0, panel.y + 12.0, 1.35, [0.98, 0.83, 0.48, 1.0]);
    b.button_scaled(Rect::new(panel.x + panel.w - 34.0, panel.y + 8.0, 26.0, 24.0), "X", UiHitTarget::ContainerClose, state.hovered_target == Some(UiHitTarget::ContainerClose), 1.3);

    let ox = panel.x + (panel.w - grid_w) * 0.5;
    let oy = panel.y + 42.0;
    for (idx, entry) in state.container.slots.iter().enumerate() {
        let col = idx % cols;
        let row = idx / cols;
        let rect = Rect::new(ox + col as f32 * (slot_sz + gap), oy + row as f32 * (slot_sz + gap), slot_sz, slot_sz);
        let item = entry.map_or(InventoryItem::EMPTY, |(item_code, stack)| InventoryItem {
            item_code,
            stack,
            durability_pct: None,
            freshness_pct: None,
        });
        item_slot(b, rect, item, state.hovered_target == Some(UiHitTarget::ContainerSlot(idx as u8)));
        b.hit(rect, UiHitTarget::ContainerSlot(idx as u8));
    }
}

fn world_map_overlay(b: &mut Builder<'_>, state: &UiState) {
    let margin = 24.0;
    let frame = Rect::new(margin, margin, (b.width - margin * 2.0).max(240.0), (b.height - margin * 2.0).max(200.0));
    b.rect(Rect::new(0.0, 0.0, b.width, b.height), [0.02, 0.03, 0.04, 0.78]);
    b.rect(frame, [0.16, 0.14, 0.11, 0.94]);
    let edge = [0.68, 0.58, 0.38, 0.94];
    b.rect(Rect::new(frame.x, frame.y, frame.w, 2.0), edge);
    b.rect(Rect::new(frame.x, frame.y + frame.h - 2.0, frame.w, 2.0), edge);
    b.rect(Rect::new(frame.x, frame.y, 2.0, frame.h), edge);
    b.rect(Rect::new(frame.x + frame.w - 2.0, frame.y, 2.0, frame.h), edge);

    b.text("WORLD MAP", frame.x + 18.0, frame.y + 14.0, 2.0, [0.98, 0.85, 0.50, 1.0]);
    b.text(&format!("ZOOM {:.2}X", state.world_map.zoom), frame.x + 210.0, frame.y + 18.0, 1.25, [0.88, 0.86, 0.76, 1.0]);

    let by = frame.y + 10.0;
    b.button_scaled(Rect::new(frame.x + frame.w - 224.0, by, 38.0, 30.0), "-", UiHitTarget::WorldMapZoomOut, state.hovered_target == Some(UiHitTarget::WorldMapZoomOut), 1.6);
    b.button_scaled(Rect::new(frame.x + frame.w - 180.0, by, 38.0, 30.0), "+", UiHitTarget::WorldMapZoomIn, state.hovered_target == Some(UiHitTarget::WorldMapZoomIn), 1.6);
    b.button_scaled(Rect::new(frame.x + frame.w - 136.0, by, 84.0, 30.0), "RESET", UiHitTarget::WorldMapReset, state.hovered_target == Some(UiHitTarget::WorldMapReset), 1.2);
    b.button_scaled(Rect::new(frame.x + frame.w - 46.0, by, 34.0, 30.0), "X", UiHitTarget::WorldMapClose, state.hovered_target == Some(UiHitTarget::WorldMapClose), 1.4);

    let canvas = Rect::new(frame.x + 16.0, frame.y + 52.0, frame.w - 196.0, frame.h - 68.0);
    b.rect(canvas, [0.09, 0.13, 0.17, 0.98]);

    // Stylized biome patches projected with pan/zoom and clipped to canvas
    let biomes: [(&str, f32, f32, f32, f32, [f32; 4]); 5] = [
        ("GRASS", -24.0, -18.0, 44.0, 36.0, [0.28, 0.42, 0.22, 0.82]),
        ("FOREST", 18.0, -20.0, 38.0, 32.0, [0.16, 0.30, 0.18, 0.85]),
        ("SAVANNA", -30.0, 18.0, 42.0, 30.0, [0.58, 0.49, 0.24, 0.80]),
        ("MARSH", 16.0, 18.0, 34.0, 28.0, [0.26, 0.30, 0.34, 0.82]),
        ("DESERT", 42.0, 2.0, 30.0, 26.0, [0.64, 0.52, 0.34, 0.80]),
    ];
    for (_, bx, bz, bw, bh, col) in biomes {
        let (x0, y0) = state.world_map.world_to_canvas(bx - bw * 0.5, bz - bh * 0.5, canvas.w, canvas.h, 4.0);
        let (x1, y1) = state.world_map.world_to_canvas(bx + bw * 0.5, bz + bh * 0.5, canvas.w, canvas.h, 4.0);
        let cx0 = (canvas.x + x0).clamp(canvas.x, canvas.x + canvas.w);
        let cy0 = (canvas.y + y0).clamp(canvas.y, canvas.y + canvas.h);
        let cx1 = (canvas.x + x1).clamp(canvas.x, canvas.x + canvas.w);
        let cy1 = (canvas.y + y1).clamp(canvas.y, canvas.y + canvas.h);
        if cx1 > cx0 && cy1 > cy0 {
            b.rect(Rect::new(cx0, cy0, cx1 - cx0, cy1 - cy0), col);
        }
    }

    // Markers clipped inside map canvas
    for marker in &state.world_map.markers {
        let (mx, my) = state.world_map.world_to_canvas(marker.world_x, marker.world_z, canvas.w, canvas.h, 4.0);
        let sx = canvas.x + mx;
        let sy = canvas.y + my;
        if sx < canvas.x + 8.0 || sx > canvas.x + canvas.w - 8.0 || sy < canvas.y + 8.0 || sy > canvas.y + canvas.h - 8.0 {
            continue;
        }
        let col = match marker.kind {
            MapMarkerKind::Player => [0.98, 0.96, 0.42, 1.0],
            MapMarkerKind::Boss => [0.95, 0.22, 0.20, 1.0],
            MapMarkerKind::Portal => [0.76, 0.42, 0.98, 1.0],
            MapMarkerKind::Campfire => [1.0, 0.58, 0.18, 1.0],
            MapMarkerKind::Boat => [0.34, 0.86, 0.96, 1.0],
        };
        b.quad([[sx, sy - 7.0], [sx + 7.0, sy], [sx, sy + 7.0], [sx - 7.0, sy]], col);
        let tag = if marker.label.is_empty() { marker.kind.label() } else { marker.label.as_str() };
        if sx + 10.0 + tag.len() as f32 * 6.0 < canvas.x + canvas.w {
            b.text(tag, sx + 10.0, sy - 4.0, 0.95, [0.96, 0.94, 0.88, 1.0]);
        }
    }

    // Legend sidebar inside overlay frame
    let legend = Rect::new(canvas.x + canvas.w + 14.0, canvas.y, 152.0, canvas.h);
    b.panel(legend);
    b.text("BIOMES", legend.x + 12.0, legend.y + 12.0, 1.2, [0.98, 0.84, 0.48, 1.0]);
    for (idx, (label, _, _, _, _, col)) in biomes.into_iter().enumerate() {
        let ly = legend.y + 38.0 + idx as f32 * 26.0;
        b.rect(Rect::new(legend.x + 12.0, ly, 16.0, 14.0), col);
        b.text(label, legend.x + 36.0, ly + 3.0, 1.0, [0.90, 0.90, 0.86, 1.0]);
    }
    b.text("MARKERS", legend.x + 12.0, legend.y + 188.0, 1.2, [0.98, 0.84, 0.48, 1.0]);
    let marker_legend = [
        (MapMarkerKind::Player, [0.98, 0.96, 0.42, 1.0]),
        (MapMarkerKind::Boss, [0.95, 0.22, 0.20, 1.0]),
        (MapMarkerKind::Portal, [0.76, 0.42, 0.98, 1.0]),
        (MapMarkerKind::Campfire, [1.0, 0.58, 0.18, 1.0]),
        (MapMarkerKind::Boat, [0.34, 0.86, 0.96, 1.0]),
    ];
    for (idx, (kind, col)) in marker_legend.into_iter().enumerate() {
        let ly = legend.y + 214.0 + idx as f32 * 26.0;
        b.quad([[legend.x + 20.0, ly], [legend.x + 27.0, ly + 7.0], [legend.x + 20.0, ly + 14.0], [legend.x + 13.0, ly + 7.0]], col);
        b.text(kind.label(), legend.x + 36.0, ly + 3.0, 1.0, [0.90, 0.90, 0.86, 1.0]);
    }
}

fn drag_ghost(b: &mut Builder<'_>, state: &UiState) {
    let Some((x, y)) = state.pointer_position else { return };
    let Some(payload) = state.active_drag else { return };
    let item = match payload {
        DragPayload::InventorySlot(slot) => state.inventory.get(slot as usize).copied(),
        DragPayload::EquipSlot(slot) => state.equipment.get(slot as usize).copied(),
        DragPayload::ContainerSlot(slot) => state.container_items.get(slot as usize).copied(),
    };
    let Some(item) = item else { return };
    if item.item_code == 0 { return; }
    let icon = b.icons.and_then(|catalog| catalog.item_icon(item.item_code));
    b.icon(Rect::new(x - 24.0, y - 24.0, 48.0, 48.0), icon);
}

fn container_panel(b: &mut Builder<'_>, state: &UiState) {
    let title = match state.open_container.unwrap_or(ContainerOverlay::Chest) { ContainerOverlay::Chest => "CHEST", ContainerOverlay::IceBox => "ICE BOX", ContainerOverlay::CookPot => "CROCK POT" };
    let panel = Rect::new(b.width * 0.5 - 230.0, b.height - 214.0, 460.0, 96.0);
    b.panel(panel);
    b.text(title, panel.x + 14.0, panel.y + 10.0, 1.5, [0.98, 0.83, 0.48, 1.0]);
    let count = if state.open_container == Some(ContainerOverlay::CookPot) { 4 } else { 12 };
    let slot = 30.0;
    let gap = 5.0;
    for index in 0..count {
        let rect = Rect::new(panel.x + (panel.w - (count as f32 * slot + (count - 1) as f32 * gap)) * 0.5 + index as f32 * (slot + gap), panel.y + 48.0, slot, slot);
        item_slot(b, rect, state.container_items.get(index).copied().unwrap_or(InventoryItem::EMPTY), false);
        b.hit(rect, UiHitTarget::ContainerSlot(index as u8));
    }
}

fn pause_menu(b: &mut Builder<'_>, state: &UiState) {
    b.rect(Rect::new(0.0, 0.0, b.width, b.height), [0.0, 0.0, 0.0, 0.64]);
    let width = 420.0f32.min(b.width - 32.0);
    let x = (b.width - width) * 0.5;
    let panel = Rect::new(x, b.height * 0.5 - 230.0, width, 460.0);
    b.panel(panel);
    b.text_center("PAUSED", Rect::new(x, panel.y + 24.0, width, 52.0), 4.0, [0.98, 0.82, 0.44, 1.0]);
    let items = [("RESUME", UiHitTarget::Resume), ("SAVE WORLD", UiHitTarget::SaveWorld), (if state.muted { "UNMUTE AUDIO" } else { "MUTE AUDIO" }, UiHitTarget::ToggleMute), ("MAIN MENU", UiHitTarget::MainMenu), ("QUIT", UiHitTarget::QuitApp)];
    for (index, (label, target)) in items.into_iter().enumerate() {
        b.button(Rect::new(x + 38.0, panel.y + 104.0 + index as f32 * 62.0, width - 76.0, 48.0), label, target, state.hovered_target == Some(target));
    }
}

fn glyph(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A'=>[14,17,17,31,17,17,17], 'B'=>[30,17,17,30,17,17,30], 'C'=>[14,17,16,16,16,17,14], 'D'=>[30,17,17,17,17,17,30], 'E'=>[31,16,16,30,16,16,31], 'F'=>[31,16,16,30,16,16,16],
        'G'=>[14,17,16,23,17,17,15], 'H'=>[17,17,17,31,17,17,17], 'I'=>[14,4,4,4,4,4,14], 'J'=>[7,2,2,2,18,18,12], 'K'=>[17,18,20,24,20,18,17], 'L'=>[16,16,16,16,16,16,31],
        'M'=>[17,27,21,21,17,17,17], 'N'=>[17,25,21,19,17,17,17], 'O'=>[14,17,17,17,17,17,14], 'P'=>[30,17,17,30,16,16,16], 'Q'=>[14,17,17,17,21,18,13], 'R'=>[30,17,17,30,20,18,17],
        'S'=>[15,16,16,14,1,1,30], 'T'=>[31,4,4,4,4,4,4], 'U'=>[17,17,17,17,17,17,14], 'V'=>[17,17,17,17,17,10,4], 'W'=>[17,17,17,21,21,27,17], 'X'=>[17,17,10,4,10,17,17], 'Y'=>[17,17,10,4,4,4,4], 'Z'=>[31,1,2,4,8,16,31],
        '0'=>[14,17,19,21,25,17,14], '1'=>[4,12,4,4,4,4,14], '2'=>[14,17,1,6,8,16,31], '3'=>[30,1,1,14,1,1,30], '4'=>[2,6,10,18,31,2,2], '5'=>[31,16,30,1,1,17,14], '6'=>[6,8,16,30,17,17,14], '7'=>[31,1,2,4,8,8,8], '8'=>[14,17,17,14,17,17,14], '9'=>[14,17,17,15,1,2,12],
        '-'=>[0,0,0,31,0,0,0], '_'=>[0,0,0,0,0,0,31], ':'=>[0,6,6,0,6,6,0], '/'=>[1,2,2,4,8,8,16], '['=>[14,8,8,8,8,8,14], ']'=>[14,2,2,2,2,2,14], '!'=>[4,4,4,4,4,0,4], '+'=>[0,4,4,31,4,4,0], '*'=>[0,21,14,31,14,21,0], '%'=>[24,25,2,4,8,19,3], '.'=>[0,0,0,0,0,6,6],
        '<'=>[2,4,8,16,8,4,2], '>'=>[8,4,2,1,2,4,8], '&'=>[12,18,20,8,21,18,13], ','=>[0,0,0,0,4,4,8], ';'=>[0,4,0,0,4,4,8], '('=>[2,4,8,8,8,4,2], ')'=>[8,4,2,2,2,4,8], ' '=>[0;7], _=>[0;7],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_state::{DiscoveredServerEntry, MapMarkerUi, UiState};

    #[test]
    fn hit_rects_are_separate_at_1280_and_1920() {
        for (width, height) in [(1280, 720), (1920, 1080)] {
            for screen in [ClientScreen::MainMenu, ClientScreen::CharacterSelect, ClientScreen::InGame, ClientScreen::PauseMenu, ClientScreen::ServerBrowser] {
                let mut state = UiState::default();
                state.screen = screen;
                if screen == ClientScreen::InGame { state.open_container = Some(ContainerOverlay::Chest); }
                if screen == ClientScreen::ServerBrowser {
                    state.discovered_servers = vec![
                        DiscoveredServerEntry { name: "SRV1".into(), addr: "127.0.0.1:1".into(), scenario: "FULL".into(), players: 1, max_players: 6, day: 1, ping_ms: 5 },
                        DiscoveredServerEntry { name: "SRV2".into(), addr: "127.0.0.1:2".into(), scenario: "FULL".into(), players: 2, max_players: 6, day: 8, ping_ms: 9 },
                    ];
                }
                let layout = build_ui_layout(&state, width, height, None);
                for (index, left) in layout.hit_rects.iter().enumerate() {
                    assert!(left.rect.w > 0.0 && left.rect.h > 0.0);
                    for right in layout.hit_rects.iter().skip(index + 1) {
                        assert!(!left.rect.intersects(right.rect), "overlap at {width}x{height} ({screen:?}): {:?} {:?}", left.target, right.target);
                    }
                }
            }
        }
    }

    #[test]
    fn overlays_and_boss_hud_have_zero_overlap_at_1280_and_1920() {
        for (width, height) in [(1280, 720), (1920, 1080)] {
            // Crockpot + Boss HUD + status banner
            let mut state = UiState::default();
            state.screen = ClientScreen::InGame;
            state.status_message = Some("SAVING...".into());
            state.active_boss = Some(BossHudInfo { name: "DEERCLOPS".into(), hp: 2000.0, max_hp: 4000.0, phase: 2, enraged: true, minions_alive: 2 });
            state.open_crockpot();
            let ui = build_ui_layout(&state, width, height, None);
            let boss = boss_hud_rect(width as f32, true, false);
            assert!(!boss.intersects(crafting_sidebar_rect(width as f32, height as f32)));
            assert!(!boss.intersects(vitals_panel_rect(width as f32)));
            assert!(!boss.intersects(Rect::new(width as f32 * 0.5 - 230.0, 14.0, 460.0, 26.0)));
            let boss_both = boss_hud_rect(width as f32, true, true);
            assert!(boss_both.y >= 82.0, "boss bar must sit below status+placement banners");
            assert!(!boss_both.intersects(crafting_sidebar_rect(width as f32, height as f32)));
            assert!(!boss_both.intersects(vitals_panel_rect(width as f32)));
            for (i, l) in ui.hit_rects.iter().enumerate() {
                for r in ui.hit_rects.iter().skip(i + 1) {
                    assert!(!l.rect.intersects(r.rect), "crockpot overlap {width}x{height}: {:?} {:?}", l.target, r.target);
                }
            }

            // Structured 12-slot container panel
            state.close_crockpot();
            state.open_container_panel("ICE BOX", vec![Some((5, 3)); 12]);
            let ui = build_ui_layout(&state, width, height, None);
            for (i, l) in ui.hit_rects.iter().enumerate() {
                for r in ui.hit_rects.iter().skip(i + 1) {
                    assert!(!l.rect.intersects(r.rect), "container overlap {width}x{height}: {:?} {:?}", l.target, r.target);
                }
            }

            // Full-screen world map overlay
            state.world_map.open = true;
            state.world_map.markers = vec![MapMarkerUi { kind: MapMarkerKind::Boss, label: "BEARGER".into(), world_x: 10.0, world_z: -8.0 }];
            let ui = build_ui_layout(&state, width, height, None);
            assert_eq!(ui.hit_rects.len(), 4);
            for (i, l) in ui.hit_rects.iter().enumerate() {
                for r in ui.hit_rects.iter().skip(i + 1) {
                    assert!(!l.rect.intersects(r.rect), "map overlap {width}x{height}: {:?} {:?}", l.target, r.target);
                }
            }
        }
    }

    #[test]
    fn each_screen_produces_gpu_geometry_and_expected_targets() {
        for screen in [ClientScreen::MainMenu, ClientScreen::CharacterSelect, ClientScreen::InGame, ClientScreen::PauseMenu, ClientScreen::ServerBrowser] {
            let mut state = UiState::default();
            state.screen = screen;
            let layout = build_ui_layout(&state, 1280, 720, None);
            assert!(!layout.vertices.is_empty());
            assert!(!layout.hit_rects.is_empty());
        }
    }

    #[test]
    fn all_18_character_emblems_produce_distinct_geometry_and_oracle_stats() {
        let mut signatures = std::collections::HashSet::new();
        for id in 0..18u8 {
            let mut b = Builder { layout: UiLayout::default(), width: 1280.0, height: 720.0, icons: None };
            draw_character_emblem(&mut b, Rect::new(0.0, 0.0, 120.0, 86.0), id as usize);
            let verts = b.layout.vertices;
            assert!(!verts.is_empty());
            let sig = format!("{}:{:?}:{:?}", verts.len(), verts[0].color, verts[verts.len() / 2].pos);
            assert!(signatures.insert(sig), "duplicate emblem signature for survivor {id}");
        }
        assert_eq!(signatures.len(), 18);
    }

    #[test]
    fn glyph_asterisk_and_nav_glyphs_are_non_blank() {
        for ch in ['*', '<', '>', '&', ',', '(', ')'] {
            assert_ne!(glyph(ch), [0; 7], "blank glyph for {ch}");
        }
        assert_eq!(glyph(' '), [0; 7]);
    }
}
