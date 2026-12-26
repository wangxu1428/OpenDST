use crate::atlas_icons::{IconAtlasCatalog, IconUvRect};
use crate::types::HudVertex;
use crate::input::DragPayload;
use crate::ui_state::{recipe_info, recipes_for_tab, ClientScreen, ContainerOverlay, CraftTab, InventoryItem, UiState};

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
    MenuHost, MenuCharacterSelect, MenuJoin, JoinAddress, MenuQuit,
    Character(u8), StartGame, BackToMenu,
    CraftTab(CraftTab), Recipe(u8), InventorySlot(u8), EquipSlot(u8), ContainerSlot(u8),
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
        self.text(text, rect.x + ((rect.w - text_w) * 0.5).max(8.0), rect.y + (rect.h - 7.0 * scale) * 0.5, scale, color);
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
        for segment in 0..36 {
            let a = std::f32::consts::TAU * segment as f32 / 36.0 - std::f32::consts::FRAC_PI_2;
            let b = std::f32::consts::TAU * (segment + 1) as f32 / 36.0 - std::f32::consts::FRAC_PI_2;
            let col = if (segment + 1) as f32 / 36.0 <= amount.clamp(0.0, 1.0) { color } else { [0.13, 0.15, 0.16, 0.94] };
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
    }
    builder.layout
}

fn main_menu(b: &mut Builder<'_>, state: &UiState) {
    let title = Rect::new(b.width * 0.5 - 260.0, b.height * 0.16, 520.0, 100.0);
    b.panel(title);
    b.text_center("OPEN DST", title, 6.0, [0.97, 0.80, 0.40, 1.0]);
    b.text_center("A WILDERNESS SURVIVAL GAME", Rect::new(title.x, title.y + 78.0, title.w, 20.0), 1.25, [0.79, 0.81, 0.79, 1.0]);
    let items = [("HOST & PLAY", UiHitTarget::MenuHost), ("SELECT CHARACTER", UiHitTarget::MenuCharacterSelect), ("JOIN SERVER", UiHitTarget::MenuJoin)];
    let width = 340.0f32.min(b.width - 48.0);
    let height = 54.0;
    let first_y = (b.height * 0.38).min(b.height - 5.0 * 62.0 - 26.0);
    for (index, (label, target)) in items.into_iter().enumerate() {
        b.button(Rect::new((b.width - width) * 0.5, first_y + index as f32 * 62.0, width, height), label, target, state.hovered_target == Some(target));
    }
    let field = Rect::new((b.width - width) * 0.5, first_y + 3.0 * 62.0, width, height);
    b.rect(field, if state.join_address_focused { [0.19, 0.18, 0.14, 0.98] } else { [0.075, 0.085, 0.09, 0.96] });
    let address = if state.join_address.is_empty() { "SERVER ADDRESS" } else { state.join_address.as_str() };
    let visible_address = address.chars().take(38).collect::<String>();
    b.text(&visible_address, field.x + 16.0, field.y + 21.0, 1.2, [0.90, 0.91, 0.87, 1.0]);
    b.hit(field, UiHitTarget::JoinAddress);
    let quit = Rect::new((b.width - width) * 0.5, first_y + 4.0 * 62.0, width, height);
    b.button(quit, "QUIT", UiHitTarget::MenuQuit, state.hovered_target == Some(UiHitTarget::MenuQuit));
    if let Some(msg) = state.status_message.as_deref() {
        let banner_w = (width + 180.0).min(b.width - 32.0);
        let banner = Rect::new((b.width - banner_w) * 0.5, (quit.y + height + 10.0).min(b.height - 34.0), banner_w, 28.0);
        b.rect(banner, [0.32, 0.08, 0.08, 0.94]);
        let truncated: String = msg.chars().take(58).collect();
        b.text_center(&truncated, banner, 1.0, [1.0, 0.84, 0.78, 1.0]);
    }
}

const CHARACTERS: [(&str, &str, [u16; 3]); 6] = [
    ("WILSON", "A well-rounded survivor.", [150, 150, 200]),
    ("WILLOW", "Immune to fire; carries a lighter.", [150, 150, 120]),
    ("WOLFGANG", "Grows mighty when well fed.", [200, 200, 200]),
    ("WENDY", "Haunted by her twin sister.", [150, 150, 200]),
    ("WX-78", "Improves with gears; fears rain.", [100, 100, 100]),
    ("WICKERBOTTOM", "Knows many books and recipes.", [150, 150, 250]),
];

fn draw_character_emblem(b: &mut Builder<'_>, rect: Rect, index: usize) {
    let (bg, border, coat, hair, accent) = match index {
        0 => ([0.14, 0.11, 0.10, 1.0], [0.76, 0.58, 0.34, 1.0], [0.18, 0.18, 0.20, 1.0], [0.12, 0.09, 0.08, 1.0], [0.80, 0.20, 0.18, 1.0]),
        1 => ([0.19, 0.10, 0.08, 1.0], [0.92, 0.45, 0.18, 1.0], [0.46, 0.14, 0.14, 1.0], [0.10, 0.09, 0.10, 1.0], [1.00, 0.68, 0.20, 1.0]),
        2 => ([0.15, 0.12, 0.11, 1.0], [0.82, 0.36, 0.28, 1.0], [0.72, 0.18, 0.16, 1.0], [0.18, 0.12, 0.09, 1.0], [0.94, 0.89, 0.78, 1.0]),
        3 => ([0.12, 0.12, 0.17, 1.0], [0.74, 0.38, 0.44, 1.0], [0.58, 0.18, 0.22, 1.0], [0.86, 0.74, 0.38, 1.0], [0.88, 0.22, 0.24, 1.0]),
        4 => ([0.10, 0.15, 0.16, 1.0], [0.36, 0.78, 0.84, 1.0], [0.30, 0.34, 0.36, 1.0], [0.44, 0.48, 0.50, 1.0], [0.32, 0.92, 0.96, 1.0]),
        _ => ([0.13, 0.11, 0.17, 1.0], [0.64, 0.52, 0.82, 1.0], [0.34, 0.20, 0.42, 1.0], [0.78, 0.78, 0.80, 1.0], [0.74, 0.20, 0.20, 1.0]),
    };
    b.rect(rect, bg);
    b.rect(Rect::new(rect.x, rect.y, rect.w, 2.0), border);
    b.rect(Rect::new(rect.x, rect.y + rect.h - 2.0, rect.w, 2.0), border);
    b.rect(Rect::new(rect.x, rect.y, 2.0, rect.h), border);
    b.rect(Rect::new(rect.x + rect.w - 2.0, rect.y, 2.0, rect.h), border);
    let (cx, _) = rect.center();
    let base_y = rect.y + rect.h;
    // Backdrop halo ring behind bust for clear silhouette contrast
    b.ring(cx, rect.y + 42.0, 29.0, 3.0, 1.0, [border[0], border[1], border[2], 0.42]);
    // Shoulders & coat
    let sw = if index == 2 { 54.0 } else { 42.0 };
    b.rect(Rect::new(cx - sw * 0.5, base_y - 24.0, sw, 22.0), coat);
    // Head / face base
    let skin = if index == 4 { [0.48, 0.53, 0.55, 1.0] } else { [0.95, 0.88, 0.76, 1.0] };
    b.rect(Rect::new(cx - 16.0, rect.y + 24.0, 32.0, 30.0), skin);
    // Hair / chassis & signature accessory per survivor
    match index {
        0 => {
            // Wilson: spiky gentleman hair + waistcoat collar + red tie
            b.rect(Rect::new(cx - 19.0, rect.y + 18.0, 38.0, 11.0), hair);
            b.rect(Rect::new(cx - 22.0, rect.y + 22.0, 7.0, 12.0), hair);
            b.rect(Rect::new(cx + 15.0, rect.y + 22.0, 7.0, 12.0), hair);
            b.quad([[cx - 9.0, rect.y + 20.0], [cx - 2.0, rect.y + 8.0], [cx + 4.0, rect.y + 20.0], [cx - 3.0, rect.y + 20.0]], hair);
            b.quad([[cx + 4.0, rect.y + 20.0], [cx + 13.0, rect.y + 10.0], [cx + 17.0, rect.y + 21.0], [cx + 8.0, rect.y + 21.0]], hair);
            b.rect(Rect::new(cx - 3.0, base_y - 24.0, 6.0, 16.0), accent);
        }
        1 => {
            // Willow: bob cut + red bow + bright flame spark
            b.rect(Rect::new(cx - 20.0, rect.y + 19.0, 40.0, 12.0), hair);
            b.rect(Rect::new(cx - 20.0, rect.y + 26.0, 6.0, 26.0), hair);
            b.rect(Rect::new(cx + 14.0, rect.y + 26.0, 6.0, 26.0), hair);
            b.rect(Rect::new(cx + 8.0, rect.y + 14.0, 12.0, 6.0), coat);
            b.quad([[cx + 28.0, rect.y + 42.0], [cx + 34.0, rect.y + 28.0], [cx + 40.0, rect.y + 42.0], [cx + 34.0, rect.y + 48.0]], accent);
        }
        2 => {
            // Wolfgang: strongman singlet stripe + handlebar mustache
            b.rect(Rect::new(cx - 12.0, base_y - 24.0, 8.0, 22.0), accent);
            b.rect(Rect::new(cx + 4.0, base_y - 24.0, 8.0, 22.0), accent);
            b.rect(Rect::new(cx - 14.0, rect.y + 19.0, 28.0, 7.0), hair);
            b.rect(Rect::new(cx - 15.0, rect.y + 43.0, 30.0, 5.0), hair);
            b.rect(Rect::new(cx - 18.0, rect.y + 40.0, 5.0, 6.0), hair);
            b.rect(Rect::new(cx + 13.0, rect.y + 40.0, 5.0, 6.0), hair);
        }
        3 => {
            // Wendy: twin-tail blonde hair + signature red flower
            b.rect(Rect::new(cx - 19.0, rect.y + 18.0, 38.0, 12.0), hair);
            b.rect(Rect::new(cx - 21.0, rect.y + 26.0, 7.0, 28.0), hair);
            b.rect(Rect::new(cx + 14.0, rect.y + 26.0, 7.0, 28.0), hair);
            b.rect(Rect::new(cx + 8.0, rect.y + 14.0, 10.0, 10.0), accent);
            b.rect(Rect::new(cx + 11.0, rect.y + 17.0, 4.0, 4.0), [0.98, 0.90, 0.62, 1.0]);
        }
        4 => {
            // WX-78: automaton antenna + glowing cyan eyes
            b.rect(Rect::new(cx - 2.0, rect.y + 8.0, 4.0, 16.0), border);
            b.rect(Rect::new(cx - 5.0, rect.y + 6.0, 10.0, 6.0), accent);
            b.rect(Rect::new(cx - 19.0, rect.y + 22.0, 38.0, 34.0), hair);
            b.rect(Rect::new(cx - 14.0, rect.y + 29.0, 28.0, 14.0), [0.06, 0.10, 0.11, 1.0]);
            b.rect(Rect::new(cx - 11.0, rect.y + 33.0, 8.0, 6.0), accent);
            b.rect(Rect::new(cx + 3.0, rect.y + 33.0, 8.0, 6.0), accent);
        }
        _ => {
            // Wickerbottom: silver bun + round spectacles + red tome
            b.rect(Rect::new(cx - 11.0, rect.y + 10.0, 22.0, 12.0), hair);
            b.rect(Rect::new(cx - 18.0, rect.y + 19.0, 36.0, 10.0), hair);
            b.rect(Rect::new(cx - 13.0, rect.y + 34.0, 10.0, 7.0), [0.16, 0.16, 0.18, 1.0]);
            b.rect(Rect::new(cx + 3.0, rect.y + 34.0, 10.0, 7.0), [0.16, 0.16, 0.18, 1.0]);
            b.rect(Rect::new(cx - 3.0, rect.y + 37.0, 6.0, 2.0), [0.16, 0.16, 0.18, 1.0]);
            b.rect(Rect::new(cx + 15.0, base_y - 21.0, 16.0, 19.0), accent);
            b.rect(Rect::new(cx + 17.0, base_y - 18.0, 12.0, 2.0), [0.95, 0.85, 0.45, 1.0]);
        }
    }
    // Eyes for organic characters
    if index != 4 {
        b.rect(Rect::new(cx - 9.0, rect.y + 35.0, 4.0, 4.0), [0.09, 0.09, 0.10, 1.0]);
        b.rect(Rect::new(cx + 5.0, rect.y + 35.0, 4.0, 4.0), [0.09, 0.09, 0.10, 1.0]);
    }
}

fn character_select(b: &mut Builder<'_>, state: &UiState) {
    let title_panel = Rect::new(b.width * 0.5 - 260.0, 36.0, 520.0, 56.0);
    b.panel(title_panel);
    b.text_center("CHOOSE YOUR SURVIVOR", title_panel, 3.0, [0.97, 0.83, 0.47, 1.0]);
    let gap = 12.0;
    let card_w = ((b.width - 72.0 - 5.0 * gap) / 6.0).min(184.0);
    let card_h = (b.height - 278.0).clamp(230.0, 302.0);
    let start_x = (b.width - (6.0 * card_w + 5.0 * gap)) * 0.5;
    for (index, (name, perk, stats)) in CHARACTERS.iter().enumerate() {
        let rect = Rect::new(start_x + index as f32 * (card_w + gap), 132.0, card_w, card_h);
        let selected = state.selected_character as usize == index;
        b.panel(rect);
        if selected { b.rect(Rect::new(rect.x, rect.y, rect.w, 3.0), [0.98, 0.78, 0.35, 1.0]); }
        let portrait = Rect::new(rect.x + 18.0, rect.y + 16.0, rect.w - 36.0, 86.0);
        let portrait_name = format!("{}.tex", name.to_ascii_lowercase().replace('-', ""));
        let icon = b.icons.and_then(|catalog| catalog.named_icon(&portrait_name));
        if icon.is_some() {
            b.icon(portrait, icon);
        } else {
            draw_character_emblem(b, portrait, index);
        }
        b.text_center(name, Rect::new(rect.x + 5.0, rect.y + 109.0, rect.w - 10.0, 20.0), 1.7, [0.98, 0.91, 0.68, 1.0]);
        b.text_wrapped(perk, rect.x + 10.0, rect.y + 141.0, rect.w - 20.0, 1.0, [0.84, 0.86, 0.84, 1.0]);
        for (row, (label, amount, color)) in [("HEALTH", stats[0], [0.82, 0.20, 0.16, 1.0]), ("HUNGER", stats[1], [0.92, 0.60, 0.16, 1.0]), ("SANITY", stats[2], [0.42, 0.54, 0.94, 1.0])].into_iter().enumerate() {
            let y = rect.y + 183.0 + row as f32 * 30.0;
            b.text(&format!("{label} {amount}"), rect.x + 10.0, y, 1.1, [0.91, 0.92, 0.88, 1.0]);
            b.rect(Rect::new(rect.x + 10.0, y + 13.0, rect.w - 20.0, 5.0), [0.15, 0.17, 0.17, 1.0]);
            b.rect(Rect::new(rect.x + 10.0, y + 13.0, (rect.w - 20.0) * amount as f32 / 250.0, 5.0), color);
        }
        b.hit(rect, UiHitTarget::Character(index as u8));
    }
    let y = b.height - 94.0;
    b.button(Rect::new(b.width * 0.5 - 182.0, y, 260.0, 52.0), "START GAME", UiHitTarget::StartGame, state.hovered_target == Some(UiHitTarget::StartGame));
    b.button(Rect::new(b.width * 0.5 + 94.0, y, 170.0, 52.0), "BACK", UiHitTarget::BackToMenu, state.hovered_target == Some(UiHitTarget::BackToMenu));
}

fn game_hud(b: &mut Builder<'_>, state: &UiState) {
    crafting_sidebar(b, state);
    inventory_bar(b, state);
    vitals_cluster(b, state);
    if state.open_container.is_some() { container_panel(b, state); }
    drag_ghost(b, state);
    if let Some(ghost) = &state.placement_ghost {
        let name = recipe_info(ghost.recipe_code).map_or("BUILDING", |recipe| recipe.name);
        let text = if ghost.valid { format!("PLACING {name} [LMB PLACE / RMB CANCEL]") } else { format!("INVALID {name} [LMB PLACE / RMB CANCEL]") };
        let rect = Rect::new(b.width * 0.5 - 230.0, 18.0, 460.0, 34.0);
        b.rect(rect, if ghost.valid { [0.12, 0.30, 0.17, 0.92] } else { [0.39, 0.12, 0.10, 0.94] });
        b.text_center(&text, rect, 1.15, [0.97, 0.96, 0.88, 1.0]);
    }
}

fn crafting_sidebar(b: &mut Builder<'_>, state: &UiState) {
    let width = 330.0f32.min(b.width * 0.42);
    b.rect(Rect::new(0.0, 36.0, width, b.height - 142.0), [0.035, 0.044, 0.05, 0.80]);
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
    let panel_w = 224.0;
    let panel_h = 168.0;
    let panel_x = b.width - panel_w - 12.0;
    let panel_y = 28.0;
    b.panel(Rect::new(panel_x, panel_y, panel_w, panel_h));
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
    b.button_scaled(map, if state.minimap_open { "[M] MAP ON" } else { "[M] MAP" }, UiHitTarget::ToggleMinimap, state.hovered_target == Some(UiHitTarget::ToggleMinimap), 1.15);
    b.button_scaled(sfx, if state.muted { "[V] SFX OFF" } else { "[V] SFX" }, UiHitTarget::ToggleMute, state.hovered_target == Some(UiHitTarget::ToggleMute), 1.15);
    b.button_scaled(Rect::new(panel_x + panel_w - 40.0, panel_y + 8.0, 32.0, 28.0), "II", UiHitTarget::Pause, state.hovered_target == Some(UiHitTarget::Pause), 1.5);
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
        '-'=>[0,0,0,31,0,0,0], '_'=>[0,0,0,0,0,0,31], ':'=>[0,6,6,0,6,6,0], '/'=>[1,2,2,4,8,8,16], '['=>[14,8,8,8,8,8,14], ']'=>[14,2,2,2,2,2,14], '!'=>[4,4,4,4,4,0,4], '+'=>[0,4,4,31,4,4,0], '*'=>[0,21,14,31,14,21,0], '%'=>[24,25,2,4,8,19,3], '.'=>[0,0,0,0,0,6,6], ' '=>[0;7], _=>[0;7],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_state::UiState;

    #[test]
    fn hit_rects_are_separate_at_1280_and_1920() {
        for (width, height) in [(1280, 720), (1920, 1080)] {
            for screen in [ClientScreen::MainMenu, ClientScreen::CharacterSelect, ClientScreen::InGame, ClientScreen::PauseMenu] {
                let mut state = UiState::default();
                state.screen = screen;
                if screen == ClientScreen::InGame { state.open_container = Some(ContainerOverlay::Chest); }
                let layout = build_ui_layout(&state, width, height, None);
                for (index, left) in layout.hit_rects.iter().enumerate() {
                    assert!(left.rect.w > 0.0 && left.rect.h > 0.0);
                    for right in layout.hit_rects.iter().skip(index + 1) {
                        assert!(!left.rect.intersects(right.rect), "overlap at {width}x{height}: {:?} {:?}", left.target, right.target);
                    }
                }
            }
        }
    }

    #[test]
    fn each_screen_produces_gpu_geometry_and_expected_targets() {
        for screen in [ClientScreen::MainMenu, ClientScreen::CharacterSelect, ClientScreen::InGame, ClientScreen::PauseMenu] {
            let mut state = UiState::default();
            state.screen = screen;
            let layout = build_ui_layout(&state, 1280, 720, None);
            assert!(!layout.vertices.is_empty());
            assert!(!layout.hit_rects.is_empty());
        }
    }

    #[test]
    fn glyph_asterisk_is_non_blank() {
        assert_ne!(glyph('*'), [0; 7]);
        assert_eq!(glyph(' '), [0; 7]);
    }
}
