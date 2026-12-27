// Copyright (c) OpenDST Contributors
// SPDX-License-Identifier: LicenseRef-Freeware-Non-Commercial

//! Per-world retained `TheFrontEnd` UI widget scene graph, `FontManager`, and
//! `TheInputProxy` / `TheInput` event bridge for OpenDST (Stage M4.3).
//!
//! Mirrors official DST `scripts/widgets/` and `scripts/screens/` concepts with
//! zero process-global statics. Each [`UiWidgetGraph`] owns its node hierarchy,
//! [`FontRegistry`], active screen stack, and focus state.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use mlua::{Function, Lua, MultiValue, Table, Value};
use serde::{Deserialize, Serialize};

use crate::entity_store::{extract_guid, install_class_table, EntityStore};

/// Logical virtual UI width in official DST screen coordinates.
pub const DST_UI_WIDTH: f32 = 1280.0;
/// Logical virtual UI height in official DST screen coordinates.
pub const DST_UI_HEIGHT: f32 = 720.0;

/// Common key code for Backspace (ASCII BS / DST `KEY_BACKSPACE`).
pub const KEY_BACKSPACE: i32 = 8;
/// Common key code for Enter / Return (ASCII CR / DST `KEY_ENTER`).
pub const KEY_ENTER: i32 = 13;
/// Common key code for Escape (ASCII ESC / DST `KEY_ESCAPE`).
pub const KEY_ESCAPE: i32 = 27;

const DEFAULT_WHITE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
const DEFAULT_UNIT_SCALE: [f32; 3] = [1.0, 1.0, 1.0];

/// Horizontal anchor constants matching DST `ANCHOR_MIDDLE` / `ANCHOR_LEFT` / `ANCHOR_RIGHT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(i32)]
pub enum HAnchor {
    #[default]
    Middle = 0,
    Left = 1,
    Right = 2,
}

impl HAnchor {
    pub fn from_i32(v: i32) -> Self {
        match v {
            1 => Self::Left,
            2 => Self::Right,
            _ => Self::Middle,
        }
    }

    pub fn as_i32(self) -> i32 {
        self as i32
    }
}

/// Vertical anchor constants matching DST `ANCHOR_MIDDLE` / `ANCHOR_TOP` / `ANCHOR_BOTTOM`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(i32)]
pub enum VAnchor {
    #[default]
    Middle = 0,
    Top = 1,
    Bottom = 2,
}

impl VAnchor {
    pub fn from_i32(v: i32) -> Self {
        match v {
            1 => Self::Top,
            2 => Self::Bottom,
            _ => Self::Middle,
        }
    }

    pub fn as_i32(self) -> i32 {
        self as i32
    }
}

/// Scale modes matching official DST `scripts/constants.lua` `SCALEMODE_*` constants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(i32)]
pub enum ScaleMode {
    /// `SCALEMODE_NONE = 0`
    #[default]
    None = 0,
    /// `SCALEMODE_FILLSCREEN = 1`
    FillScreen = 1,
    /// `SCALEMODE_PROPORTIONAL = 2`
    Proportional = 2,
    /// `SCALEMODE_FIXEDPROPORTIONAL = 3`
    FixedProportional = 3,
    /// `SCALEMODE_FIXEDSCREEN_NONDYNAMIC = 4`
    FixedScreen = 4,
}

impl ScaleMode {
    pub fn from_i32(v: i32) -> Self {
        match v {
            1 => Self::FillScreen,
            2 => Self::Proportional,
            3 => Self::FixedProportional,
            4 => Self::FixedScreen,
            _ => Self::None,
        }
    }

    pub fn as_i32(self) -> i32 {
        self as i32
    }

    /// Computes `(scale_x, scale_y)` relative to the virtual `1280x720` DST UI frame.
    pub fn resolve_factor(self, vp_w: f32, vp_h: f32, max_prop_upscale: Option<f32>) -> [f32; 2] {
        let sx = vp_w / DST_UI_WIDTH;
        let sy = vp_h / DST_UI_HEIGHT;
        match self {
            Self::None => [1.0, 1.0],
            Self::FillScreen => [sx, sy],
            Self::Proportional => {
                let mut u = sx.min(sy);
                if let Some(cap) = max_prop_upscale.filter(|v| v.is_finite() && *v > 0.0) {
                    u = u.min(cap);
                }
                [u, u]
            }
            Self::FixedProportional | Self::FixedScreen => {
                let u = sx.min(sy);
                [u, u]
            }
        }
    }
}

/// Axis-aligned clipping rectangle `[x, y, w, h]` in logical `1280x720` DST UI coords
/// (top-left origin, `+X` right, `+Y` down).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ScissorRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl ScissorRect {
    /// Creates a sanitized scissor rectangle; negative width/height clamp to `0.0`.
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite()) {
            return Self {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            };
        }
        Self {
            x,
            y,
            w: w.max(0.0),
            h: h.max(0.0),
        }
    }

    pub fn from_array(r: [f32; 4]) -> Self {
        Self::new(r[0], r[1], r[2], r[3])
    }

    pub fn to_array(self) -> [f32; 4] {
        [self.x, self.y, self.w, self.h]
    }

    /// Returns `true` when the clipped area is zero or non-finite.
    pub fn is_empty(self) -> bool {
        let x1 = self.x + self.w;
        let y1 = self.y + self.h;
        !(self.x.is_finite()
            && self.y.is_finite()
            && self.w.is_finite()
            && self.h.is_finite()
            && x1.is_finite()
            && y1.is_finite()
            && self.w > 0.0
            && self.h > 0.0
            && x1 > self.x
            && y1 > self.y)
    }

    /// Intersects `self` with `other`; disjoint rectangles produce an empty rect (`w == 0`).
    pub fn intersect(self, other: Self) -> Self {
        if self.is_empty() || other.is_empty() {
            return Self {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            };
        }
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = (self.x + self.w).min(other.x + other.w);
        let y1 = (self.y + self.h).min(other.y + other.h);
        Self {
            x: x0,
            y: y0,
            w: (x1 - x0).max(0.0),
            h: (y1 - y0).max(0.0),
        }
    }

    /// Converts logical `1280x720` scissor coords into screen-space pixels.
    pub fn to_screen(self, vp_w: f32, vp_h: f32) -> [f32; 4] {
        let sx = vp_w / DST_UI_WIDTH;
        let sy = vp_h / DST_UI_HEIGHT;
        [self.x * sx, self.y * sy, self.w * sx, self.h * sy]
    }
}

/// Retained `UITransform` node mirroring DST's UI hierarchy transform.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiTransformNode {
    pub position: [f32; 3],
    pub scale: [f32; 3],
    pub rotation_deg: f32,
    /// `0 = Middle, 1 = Left, 2 = Right` (matching `scripts/constants.lua`).
    pub h_anchor: i32,
    /// `0 = Middle, 1 = Top, 2 = Bottom` (matching `scripts/constants.lua`).
    pub v_anchor: i32,
    #[serde(default)]
    pub has_h_anchor: bool,
    #[serde(default)]
    pub has_v_anchor: bool,
    /// `0 = None, 1 = FillScreen, 2 = Proportional, 3 = FixedProportional, 4 = FixedScreen`.
    pub scale_mode: i32,
    pub max_prop_upscale: Option<f32>,
    pub visible: bool,
    /// Viewport-logical scissor `[x, y, w, h]` (top-left origin, `+Y` down).
    pub scissor: Option<ScissorRect>,
    /// Widget-local scissor `[x, y, w, h]` from `UITransform:SetScissor` (DST Y-up).
    #[serde(default)]
    pub local_scissor: Option<ScissorRect>,
    pub z_index: i32,
    pub parent: Option<u32>,
    pub children: Vec<u32>,
}

impl Default for UiTransformNode {
    fn default() -> Self {
        Self {
            position: [0.0, 0.0, 0.0],
            scale: DEFAULT_UNIT_SCALE,
            rotation_deg: 0.0,
            h_anchor: HAnchor::Middle.as_i32(),
            v_anchor: VAnchor::Middle.as_i32(),
            has_h_anchor: false,
            has_v_anchor: false,
            scale_mode: ScaleMode::None.as_i32(),
            max_prop_upscale: None,
            visible: true,
            scissor: None,
            local_scissor: None,
            z_index: 0,
            parent: None,
            children: Vec::new(),
        }
    }
}

/// Retained `ImageWidget` component state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageWidgetNode {
    pub atlas: String,
    pub texture: String,
    pub tint: [f32; 4],
    pub size: [f32; 2],
    #[serde(default)]
    pub explicit_size: bool,
    pub uv_scale: [f32; 2],
    pub clickable: bool,
    /// Matches Klei `ANCHOR_MIDDLE = 0, ANCHOR_LEFT = 1, ANCHOR_RIGHT = 2`.
    pub h_align: i32,
    /// Matches Klei `ANCHOR_MIDDLE = 0, ANCHOR_TOP = 1, ANCHOR_BOTTOM = 2`.
    pub v_align: i32,
    pub effect: String,
    pub blend_mode: i32,
}

impl Default for ImageWidgetNode {
    fn default() -> Self {
        Self {
            atlas: String::new(),
            texture: String::new(),
            tint: DEFAULT_WHITE,
            size: [0.0, 0.0],
            explicit_size: false,
            uv_scale: [1.0, 1.0],
            clickable: false,
            h_align: HAnchor::Middle.as_i32(),
            v_align: VAnchor::Middle.as_i32(),
            effect: String::new(),
            blend_mode: 0,
        }
    }
}

/// Retained `TextWidget` component state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextWidgetNode {
    pub font: String,
    pub size_pt: f32,
    pub text: String,
    pub colour: [f32; 4],
    pub h_align: i32,
    pub v_align: i32,
    pub region_size: Option<[f32; 2]>,
    pub enable_word_wrap: bool,
    pub max_width: Option<f32>,
}

impl Default for TextWidgetNode {
    fn default() -> Self {
        Self {
            font: String::new(),
            size_pt: 24.0,
            text: String::new(),
            colour: DEFAULT_WHITE,
            h_align: HAnchor::Middle.as_i32(),
            v_align: VAnchor::Middle.as_i32(),
            region_size: None,
            enable_word_wrap: false,
            max_width: None,
        }
    }
}

/// Retained `TextEditWidget` state with strict UTF-8 char boundary safety.
///
/// `cursor_pos` is a UTF-8 byte offset guaranteed to sit on a valid char boundary
/// in `0..=text.len()`. `max_length == 0` means unlimited character count.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextEditWidgetNode {
    pub text: String,
    pub editing: bool,
    pub cursor_pos: usize,
    pub max_length: usize,
    pub allow_newline: bool,
    pub password_mask: bool,
    pub pass_filter: Option<String>,
    #[serde(default)]
    pub force_edit: bool,
    #[serde(default)]
    pub force_upper_case: bool,
}

impl Default for TextEditWidgetNode {
    fn default() -> Self {
        Self {
            text: String::new(),
            editing: false,
            cursor_pos: 0,
            max_length: 0,
            allow_newline: false,
            password_mask: false,
            pass_filter: None,
            force_edit: false,
            force_upper_case: false,
        }
    }
}

impl TextEditWidgetNode {
    /// Clamps and snaps `cursor_pos` backward onto a valid UTF-8 char boundary.
    pub fn snap_cursor(&mut self) {
        let mut pos = self.cursor_pos.min(self.text.len());
        while pos > 0 && !self.text.is_char_boundary(pos) {
            pos -= 1;
        }
        self.cursor_pos = pos;
    }

    /// Sets `cursor_pos` safely, snapping onto a valid UTF-8 char boundary.
    pub fn set_cursor_pos(&mut self, byte_offset: usize) {
        self.cursor_pos = byte_offset;
        self.snap_cursor();
    }

    /// Returns the Unicode scalar value count of `text`.
    pub fn char_len(&self) -> usize {
        self.text.chars().count()
    }

    /// Replaces the text respecting `allow_newline`, `pass_filter`, and `max_length`,
    /// moving the cursor to the end.
    pub fn set_text(&mut self, input: &str) {
        let mut out = String::new();
        let mut count = 0usize;
        for ch in input.chars() {
            if !self.accepts_char(ch) {
                continue;
            }
            if self.max_length > 0 && count >= self.max_length {
                break;
            }
            out.push(ch);
            count += 1;
        }
        self.cursor_pos = out.len();
        self.text = out;
    }

    /// Returns the rendered display text (masked when `password_mask` is enabled).
    pub fn display_text(&self) -> String {
        if self.password_mask {
            std::iter::repeat_n('*', self.text.chars().count()).collect()
        } else {
            self.text.clone()
        }
    }

    fn accepts_char(&self, ch: char) -> bool {
        if ch == '\0' || ch == '\r' {
            return false;
        }
        if ch == '\n' {
            return self.allow_newline;
        }
        if ch.is_control() {
            return false;
        }
        if let Some(ref filter) = self.pass_filter {
            return filter.chars().any(|allowed| allowed == ch);
        }
        true
    }

    /// Inserts a character at the current cursor position if allowed by filters and limits.
    pub fn handle_char(&mut self, ch: char) -> bool {
        let ch = if self.force_upper_case {
            ch.to_ascii_uppercase()
        } else {
            ch
        };
        if !self.accepts_char(ch) {
            return false;
        }
        if self.max_length > 0 && self.text.chars().count() >= self.max_length {
            return false;
        }
        self.snap_cursor();
        self.text.insert(self.cursor_pos, ch);
        self.cursor_pos += ch.len_utf8();
        true
    }

    /// Deletes the single Unicode character immediately preceding `cursor_pos`.
    pub fn handle_backspace(&mut self) -> bool {
        self.snap_cursor();
        if self.cursor_pos == 0 {
            return false;
        }
        let Some((prev_idx, _)) = self.text[..self.cursor_pos].char_indices().next_back() else {
            self.cursor_pos = 0;
            return false;
        };
        self.text.drain(prev_idx..self.cursor_pos);
        self.cursor_pos = prev_idx;
        true
    }

    /// Handles Enter: inserts `'\n'` when `allow_newline` is true, else commits and ends editing.
    pub fn handle_enter(&mut self) -> bool {
        if self.allow_newline {
            self.handle_char('\n')
        } else {
            self.editing = false;
            true
        }
    }
}

/// Retained `UIAnim` component state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiAnimNode {
    pub bank: String,
    pub build: String,
    pub anim: String,
    pub time_sec: f32,
    pub looping: bool,
    pub mult_colour: [f32; 4],
    pub override_symbols: Vec<(String, String, String)>,
    pub scissor: Option<[f32; 4]>,
    pub size: [f32; 2],
    pub clickable: bool,
    #[serde(default)]
    pub queue: Vec<(String, bool)>,
    #[serde(default = "default_one_f32")]
    pub delta_time_mult: f32,
    #[serde(default)]
    pub add_colour: [f32; 4],
    #[serde(default)]
    pub facing: i32,
    #[serde(default = "default_unit_scale")]
    pub scale: [f32; 3],
    #[serde(default)]
    pub done: bool,
    /// Normalized seek fraction (`0.0..=1.0`) retained when `SetPercent` is called
    /// before clip duration is resolved on the renderer side.
    #[serde(default)]
    pub percent: Option<f32>,
    /// True when mirrored from `EntityStore::anim`, meaning `EntityStore::advance_anims`
    /// is the single authoritative playback owner for this node.
    #[serde(default)]
    pub entity_backed_anim: bool,
    #[serde(default)]
    pub hidden_symbols: Vec<String>,
    #[serde(default)]
    pub hidden_layers: Vec<String>,
}

fn default_one_f32() -> f32 {
    1.0
}

fn default_unit_scale() -> [f32; 3] {
    DEFAULT_UNIT_SCALE
}

impl Default for UiAnimNode {
    fn default() -> Self {
        Self {
            bank: String::new(),
            build: String::new(),
            anim: String::new(),
            time_sec: 0.0,
            looping: false,
            mult_colour: DEFAULT_WHITE,
            override_symbols: Vec::new(),
            scissor: None,
            size: [0.0, 0.0],
            clickable: false,
            queue: Vec::new(),
            delta_time_mult: 1.0,
            add_colour: [0.0, 0.0, 0.0, 0.0],
            facing: 0,
            scale: DEFAULT_UNIT_SCALE,
            done: false,
            percent: None,
            entity_backed_anim: false,
            hidden_symbols: Vec::new(),
            hidden_layers: Vec::new(),
        }
    }
}

impl UiAnimNode {
    /// Replaces or appends a symbol override `(symbol, override_build, override_symbol)`.
    pub fn override_symbol(&mut self, symbol: String, build: String, override_symbol: String) {
        if let Some(entry) = self.override_symbols.iter_mut().find(|(s, _, _)| *s == symbol) {
            entry.1 = build;
            entry.2 = override_symbol;
        } else {
            self.override_symbols.push((symbol, build, override_symbol));
        }
    }

    /// Removes a symbol override by symbol name.
    pub fn clear_override_symbol(&mut self, symbol: &str) {
        self.override_symbols.retain(|(s, _, _)| s != symbol);
    }
}

/// Single retained node stored inside [`UiWidgetGraph`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiNodeRecord {
    pub guid: u32,
    pub name: String,
    pub transform: UiTransformNode,
    pub image: Option<ImageWidgetNode>,
    pub text: Option<TextWidgetNode>,
    pub text_edit: Option<TextEditWidgetNode>,
    pub ui_anim: Option<UiAnimNode>,
    pub tint_mul: [f32; 4],
    pub clickable: bool,
}

impl UiNodeRecord {
    pub fn new(guid: u32, name: impl Into<String>) -> Self {
        Self {
            guid,
            name: name.into(),
            transform: UiTransformNode::default(),
            image: None,
            text: None,
            text_edit: None,
            ui_anim: None,
            tint_mul: DEFAULT_WHITE,
            clickable: false,
        }
    }

    pub fn is_clickable(&self) -> bool {
        self.clickable
            || self.image.as_ref().is_some_and(|i| i.clickable)
            || self.ui_anim.as_ref().is_some_and(|a| a.clickable)
    }
}

/// Maps official DST logical font aliases to `.zip`/`.fnt` asset paths.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FontRegistry {
    aliases: HashMap<String, String>,
}

impl FontRegistry {
    /// Creates an empty font registry.
    pub fn new() -> Self {
        Self {
            aliases: HashMap::new(),
        }
    }

    /// Creates a registry pre-seeded with canonical official DST font aliases.
    pub fn with_dst_defaults() -> Self {
        let mut reg = Self::new();
        for (alias, path) in [
            ("buttonfont", "fonts/buttonfont.zip"),
            ("bodytextfont", "fonts/opensans50.zip"),
            ("stint-ucr", "fonts/stint-ucr50.zip"),
            ("stint-small", "fonts/stint-ucr20.zip"),
            ("opensans", "fonts/opensans50.zip"),
            ("talkingfont", "fonts/talkingfont.zip"),
            ("talkingfont_wormwood", "fonts/talkingfont_wormwood.zip"),
            ("belisaplumilla50", "fonts/belisaplumilla50.zip"),
            ("belisaplumilla100", "fonts/belisaplumilla100.zip"),
            ("hammerhead", "fonts/hammerhead50.zip"),
            ("spirequal", "fonts/spirequal.zip"),
            ("spirequal_small", "fonts/spirequal_small.zip"),
            ("spirequal_outline", "fonts/spirequal_outline.zip"),
            ("spirequal_outline_small", "fonts/spirequal_outline_small.zip"),
            ("numberfont", "fonts/stint-ucr50.zip"),
            ("newfont", "fonts/spirequal.zip"),
            ("newfont_small", "fonts/spirequal_small.zip"),
            ("newfont_out", "fonts/spirequal_outline.zip"),
            ("newfont_out_small", "fonts/spirequal_outline_small.zip"),
        ] {
            reg.register(alias, path);
        }
        reg
    }

    /// Registers or replaces a font alias mapping (case-insensitive ASCII key).
    pub fn register(&mut self, alias: &str, path: &str) {
        let key = alias.trim().to_ascii_lowercase();
        let val = path.trim().to_owned();
        if !key.is_empty() && !val.is_empty() {
            self.aliases.insert(key, val);
        }
    }

    /// Resolves a logical font alias to its registered `.zip`/`.fnt` asset path.
    pub fn resolve(&self, alias: &str) -> Option<&str> {
        let key = alias.trim().to_ascii_lowercase();
        self.aliases.get(&key).map(String::as_str)
    }

    /// Removes a font alias case-insensitively, returning true if it existed.
    pub fn unregister(&mut self, alias: &str) -> bool {
        let key = alias.trim().to_ascii_lowercase();
        self.aliases.remove(&key).is_some()
    }

    pub fn contains(&self, alias: &str) -> bool {
        self.resolve(alias).is_some()
    }

    pub fn len(&self) -> usize {
        self.aliases.len()
    }

    pub fn is_empty(&self) -> bool {
        self.aliases.is_empty()
    }
}

/// Flattened, painter-order-sorted UI draw list emitted by [`UiWidgetGraph::build_draw_list`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiDrawList {
    pub viewport: [f32; 2],
    pub commands: Vec<UiDrawCmd>,
}

/// Individual screen-space UI draw command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum UiDrawCmd {
    ImageQuad {
        guid: u32,
        position: [f32; 2],
        size: [f32; 2],
        rotation_deg: f32,
        atlas: String,
        texture: String,
        uv_scale: [f32; 2],
        tint: [f32; 4],
        h_align: i32,
        v_align: i32,
        effect: String,
        blend_mode: i32,
        /// Screen-space scissor `[x, y, w, h]`, if any.
        scissor: Option<[f32; 4]>,
        z_order: i32,
        world_z: f32,
    },
    TextRun {
        guid: u32,
        position: [f32; 2],
        rotation_deg: f32,
        font: String,
        font_path: Option<String>,
        size_pt: f32,
        text: String,
        colour: [f32; 4],
        h_align: i32,
        v_align: i32,
        region_size: Option<[f32; 2]>,
        enable_word_wrap: bool,
        max_width: Option<f32>,
        /// Screen-space scissor `[x, y, w, h]`, if any.
        scissor: Option<[f32; 4]>,
        z_order: i32,
        world_z: f32,
    },
    UiAnimQuad {
        guid: u32,
        position: [f32; 2],
        size: [f32; 2],
        rotation_deg: f32,
        bank: String,
        build: String,
        anim: String,
        time_sec: f32,
        #[serde(default)]
        percent: Option<f32>,
        #[serde(default)]
        facing: i32,
        #[serde(default = "default_unit_scale")]
        scale: [f32; 3],
        looping: bool,
        mult_colour: [f32; 4],
        override_symbols: Vec<(String, String, String)>,
        #[serde(default)]
        hidden_symbols: Vec<String>,
        #[serde(default)]
        hidden_layers: Vec<String>,
        /// Screen-space scissor `[x, y, w, h]`, if any.
        scissor: Option<[f32; 4]>,
        z_order: i32,
        world_z: f32,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct ResolvedNode {
    pub guid: u32,
    pub pos_px: [f32; 2],
    pub world_z: f32,
    pub world_scale: [f32; 3],
    pub world_rot_deg: f32,
    pub tint: [f32; 4],
    pub scissor_px: Option<ScissorRect>,
    pub z_order: i32,
    pub dfs_order: usize,
}

const MAX_ATLAS_XML_BYTES: usize = 4 * 1024 * 1024;
const MAX_ATLAS_TEX_DIM: u32 = 16_384;

/// Per-world retained UI widget scene graph.
#[derive(Debug, Clone)]
pub struct UiWidgetGraph {
    nodes: HashMap<u32, UiNodeRecord>,
    roots: Vec<u32>,
    next_guid: u32,
    pub fonts: FontRegistry,
    pub screen_stack: Vec<String>,
    pub focused_text_edit: Option<u32>,
    pub mouse_pos: [f32; 2],
    pub viewport: [f32; 2],
    atlas_dims_cache: HashMap<String, Option<HashMap<String, [f32; 2]>>>,
    pub keys_down: HashSet<i32>,
    pub mouse_buttons_down: HashSet<i32>,
    pub controls_down: HashMap<i32, f32>,
    pub world_mouse_pos: [f32; 3],
    pub world_hover_guid: Option<u32>,
}

impl Default for UiWidgetGraph {
    fn default() -> Self {
        Self::new()
    }
}

impl UiWidgetGraph {
    /// Creates an empty per-world UI widget scene graph.
    pub fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            roots: Vec::new(),
            next_guid: 1,
            fonts: FontRegistry::new(),
            screen_stack: Vec::new(),
            focused_text_edit: None,
            mouse_pos: [0.0, 0.0],
            viewport: [DST_UI_WIDTH, DST_UI_HEIGHT],
            atlas_dims_cache: HashMap::new(),
            keys_down: HashSet::new(),
            mouse_buttons_down: HashSet::new(),
            controls_down: HashMap::new(),
            world_mouse_pos: [0.0, 0.0, 0.0],
            world_hover_guid: None,
        }
    }

    /// Resolves and caches intrinsic element pixel dimensions from a DST atlas XML + KTEX header.
    pub fn resolve_atlas_element_size(
        &mut self,
        provider: &dyn crate::ScriptProvider,
        atlas: &str,
        texture: &str,
    ) -> Option<[f32; 2]> {
        let norm_atlas = atlas.trim().replace('\\', "/").to_ascii_lowercase();
        let norm_tex = texture.trim().replace('\\', "/").to_ascii_lowercase();
        if norm_atlas.is_empty() || norm_tex.is_empty() {
            return None;
        }
        if !self.atlas_dims_cache.contains_key(&norm_atlas) {
            let parsed = parse_atlas_dims_from_provider(provider, &norm_atlas);
            self.atlas_dims_cache.insert(norm_atlas.clone(), parsed);
        }
        self.atlas_dims_cache
            .get(&norm_atlas)
            .and_then(|opt| opt.as_ref())
            .and_then(|m| m.get(&norm_tex))
            .copied()
    }

    /// Creates an empty per-world UI widget scene graph preloaded with DST default font aliases.
    pub fn with_dst_defaults() -> Self {
        let mut g = Self::new();
        g.fonts = FontRegistry::with_dst_defaults();
        g
    }

    /// Returns true if `guid` is currently tracked in the UI widget scene graph.
    pub fn contains(&self, guid: u32) -> bool {
        self.nodes.contains_key(&guid)
    }

    /// Mirrors an entity's live `AnimStateData` onto its retained `UiAnimNode`
    /// (preserving any explicit `size`/`scissor`/`clickable` set via `UIAnim`).
    #[allow(clippy::too_many_arguments)]
    pub fn sync_entity_anim(
        &mut self,
        guid: u32,
        bank: String,
        build: String,
        anim: String,
        time_sec: f32,
        percent: Option<f32>,
        looping: bool,
        mult_colour: [f32; 4],
        add_colour: [f32; 4],
        facing: i32,
        scale: [f32; 3],
        delta_time_mult: f32,
        done: bool,
        override_symbols: Vec<(String, String, String)>,
        hidden_symbols: Vec<String>,
        hidden_layers: Vec<String>,
    ) {
        let Some(node) = self.nodes.get_mut(&guid) else {
            return;
        };
        let target = node.ui_anim.get_or_insert_with(UiAnimNode::default);
        target.bank = bank;
        target.build = build;
        target.anim = anim;
        target.time_sec = finite_or(time_sec, 0.0).max(0.0);
        target.percent = percent.map(|p| finite_or(p, 0.0).clamp(0.0, 1.0));
        target.looping = looping;
        target.mult_colour = mult_colour;
        target.add_colour = add_colour;
        target.facing = facing;
        target.scale = scale;
        target.delta_time_mult = finite_or(delta_time_mult, 1.0);
        target.done = done;
        target.override_symbols = override_symbols;
        target.hidden_symbols = hidden_symbols;
        target.hidden_layers = hidden_layers;
        target.entity_backed_anim = true;
    }

    /// Allocates and inserts a new root node with an auto-incremented GUID.
    pub fn create_node(&mut self, name: impl Into<String>) -> u32 {
        while self.next_guid == 0 || self.nodes.contains_key(&self.next_guid) {
            self.next_guid = self.next_guid.wrapping_add(1).max(1);
        }
        let guid = self.next_guid;
        self.next_guid = self.next_guid.wrapping_add(1).max(1);
        self.insert_node(UiNodeRecord::new(guid, name));
        guid
    }

    /// Inserts or replaces a node with an explicit GUID (e.g. synced from `EntityStore`),
    /// strictly reconciling bidirectional parent/child edges to avoid stale or cyclic links.
    pub fn insert_node(&mut self, mut record: UiNodeRecord) {
        let guid = record.guid;
        let replacement_children = std::mem::take(&mut record.transform.children);
        if let Some(prev) = self.nodes.remove(&guid) {
            if let Some(old_p) = prev.transform.parent {
                if let Some(p) = self.nodes.get_mut(&old_p) {
                    p.transform.children.retain(|&c| c != guid);
                }
            } else {
                self.roots.retain(|&r| r != guid);
            }
            for old_child in prev.transform.children {
                if let Some(cn) = self.nodes.get_mut(&old_child) {
                    cn.transform.parent = None;
                    if !self.roots.contains(&old_child) {
                        self.roots.push(old_child);
                    }
                }
            }
        }
        if let Some(p) = record.transform.parent {
            if !self.nodes.contains_key(&p) || p == guid {
                record.transform.parent = None;
            }
        }
        let parent = record.transform.parent;
        self.nodes.insert(guid, record);
        if let Some(p) = parent {
            if let Some(pn) = self.nodes.get_mut(&p) {
                if !pn.transform.children.contains(&guid) {
                    pn.transform.children.push(guid);
                }
            }
        } else if !self.roots.contains(&guid) {
            self.roots.push(guid);
        }
        // Attach any valid, non-cyclic children explicitly supplied by `record`.
        for child_id in replacement_children {
            if child_id != guid && self.nodes.contains_key(&child_id) {
                self.reparent(child_id, Some(guid));
            }
        }
    }

    /// Resolves a single node's composed screen-space transform using the exact same
    /// ancestor composition as `build_draw_list` and `hit_test` (with cycle safety and
    /// no fixed depth cap).
    pub fn resolve_node_world_transform(
        &self,
        guid: u32,
        vp_w: f32,
        vp_h: f32,
    ) -> Option<ResolvedNode> {
        if !(vp_w.is_finite() && vp_h.is_finite() && vp_w > 0.0 && vp_h > 0.0) {
            return None;
        }
        let mut chain = Vec::new();
        let mut seen = HashSet::new();
        let mut cur = Some(guid);
        while let Some(id) = cur {
            if !seen.insert(id) {
                return None;
            }
            let node = self.nodes.get(&id)?;
            chain.push(id);
            cur = node.transform.parent;
        }
        let mut parent_state: Option<ResolvedNode> = None;
        for id in chain.into_iter().rev() {
            let node = self.nodes.get(&id)?;
            let resolved = resolve_node_transform(node, parent_state, vp_w, vp_h, 0)?;
            parent_state = Some(resolved);
        }
        parent_state
    }

    /// Ensures a node record exists for `guid`, creating a default root node if absent.
    pub fn ensure_node(&mut self, guid: u32) -> &mut UiNodeRecord {
        if !self.nodes.contains_key(&guid) {
            self.insert_node(UiNodeRecord::new(guid, format!("ui_{guid}")));
        }
        self.nodes.get_mut(&guid).expect("node inserted above")
    }

    pub fn get(&self, guid: u32) -> Option<&UiNodeRecord> {
        self.nodes.get(&guid)
    }

    pub fn get_mut(&mut self, guid: u32) -> Option<&mut UiNodeRecord> {
        self.nodes.get_mut(&guid)
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn roots(&self) -> &[u32] {
        &self.roots
    }

    /// Safely reparents `child_guid` under `new_parent`, rejecting cycles and missing nodes.
    pub fn reparent(&mut self, child_guid: u32, new_parent: Option<u32>) -> bool {
        if !self.nodes.contains_key(&child_guid) {
            return false;
        }
        if let Some(target_parent) = new_parent {
            if target_parent == child_guid || !self.nodes.contains_key(&target_parent) {
                return false;
            }
            if self.would_create_cycle(child_guid, target_parent) {
                return false;
            }
        }

        let old_parent = self.nodes.get(&child_guid).and_then(|n| n.transform.parent);
        if old_parent == new_parent {
            return true;
        }

        if let Some(op) = old_parent {
            if let Some(parent_node) = self.nodes.get_mut(&op) {
                parent_node.transform.children.retain(|&c| c != child_guid);
            }
        } else {
            self.roots.retain(|&r| r != child_guid);
        }

        if let Some(child_node) = self.nodes.get_mut(&child_guid) {
            child_node.transform.parent = new_parent;
        }

        if let Some(np) = new_parent {
            if let Some(parent_node) = self.nodes.get_mut(&np) {
                if !parent_node.transform.children.contains(&child_guid) {
                    parent_node.transform.children.push(child_guid);
                }
            }
        } else if !self.roots.contains(&child_guid) {
            self.roots.push(child_guid);
        }
        true
    }

    fn would_create_cycle(&self, child_guid: u32, target_parent: u32) -> bool {
        let mut cursor = Some(target_parent);
        let mut seen = HashSet::new();
        while let Some(id) = cursor {
            if id == child_guid {
                return true;
            }
            if !seen.insert(id) {
                return true;
            }
            cursor = self.nodes.get(&id).and_then(|n| n.transform.parent);
        }
        false
    }

    /// Removes `guid` and safely promotes its direct children to roots (zero dangling refs).
    pub fn remove_node(&mut self, guid: u32) -> bool {
        let Some(removed) = self.nodes.remove(&guid) else {
            return false;
        };
        if self.focused_text_edit == Some(guid) {
            self.focused_text_edit = None;
        }
        if let Some(p) = removed.transform.parent {
            if let Some(parent_node) = self.nodes.get_mut(&p) {
                parent_node.transform.children.retain(|&c| c != guid);
            }
        } else {
            self.roots.retain(|&r| r != guid);
        }
        for child_id in removed.transform.children {
            if let Some(child_node) = self.nodes.get_mut(&child_id) {
                child_node.transform.parent = None;
                if !self.roots.contains(&child_id) {
                    self.roots.push(child_id);
                }
            }
        }
        true
    }

    /// Removes `guid` and all descendants iteratively without risking stack overflow.
    pub fn remove_subtree(&mut self, guid: u32) -> usize {
        if !self.nodes.contains_key(&guid) {
            return 0;
        }
        if let Some(parent_id) = self.nodes.get(&guid).and_then(|n| n.transform.parent) {
            if let Some(parent_node) = self.nodes.get_mut(&parent_id) {
                parent_node.transform.children.retain(|&c| c != guid);
            }
        } else {
            self.roots.retain(|&r| r != guid);
        }

        let mut stack = vec![guid];
        let mut visited = HashSet::new();
        let mut count = 0usize;
        while let Some(id) = stack.pop() {
            if !visited.insert(id) {
                continue;
            }
            if let Some(node) = self.nodes.remove(&id) {
                count += 1;
                if self.focused_text_edit == Some(id) {
                    self.focused_text_edit = None;
                }
                stack.extend(node.transform.children);
            }
        }
        count
    }

    /// Moves `guid` to the front (end of sibling list, painted last / topmost).
    pub fn move_to_front(&mut self, guid: u32) -> bool {
        let Some(parent) = self.nodes.get(&guid).map(|n| n.transform.parent) else {
            return false;
        };
        let list = match parent {
            Some(p) => match self.nodes.get_mut(&p) {
                Some(pn) => &mut pn.transform.children,
                None => return false,
            },
            None => &mut self.roots,
        };
        list.retain(|&id| id != guid);
        list.push(guid);
        true
    }

    /// Moves `guid` to the back (start of sibling list, painted first / bottommost).
    pub fn move_to_back(&mut self, guid: u32) -> bool {
        let Some(parent) = self.nodes.get(&guid).map(|n| n.transform.parent) else {
            return false;
        };
        let list = match parent {
            Some(p) => match self.nodes.get_mut(&p) {
                Some(pn) => &mut pn.transform.children,
                None => return false,
            },
            None => &mut self.roots,
        };
        list.retain(|&id| id != guid);
        list.insert(0, guid);
        true
    }

    /// Resolves visible nodes in painter order for viewport `(vp_w, vp_h)`.
    fn resolve_visible(&self, vp_w: f32, vp_h: f32) -> Vec<ResolvedNode> {
        if !(vp_w.is_finite() && vp_h.is_finite() && vp_w > 0.0 && vp_h > 0.0) {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut visited = HashSet::new();
        let mut dfs_order = 0usize;

        // Iterative DFS maintaining parent state; children pushed in reverse so index 0 runs first.
        let mut stack: Vec<(u32, Option<ResolvedNode>)> = Vec::new();
        for &root_id in self.roots.iter().rev() {
            stack.push((root_id, None));
        }

        while let Some((guid, parent_state)) = stack.pop() {
            if !visited.insert(guid) {
                continue;
            }
            let Some(node) = self.nodes.get(&guid) else {
                continue;
            };
            if !node.transform.visible {
                continue;
            }

            let Some(resolved) = resolve_node_transform(node, parent_state, vp_w, vp_h, dfs_order)
            else {
                continue;
            };
            dfs_order += 1;

            // Prune descendants when inherited scissor has collapsed to zero area.
            let scissor_culled = resolved.scissor_px.is_some_and(ScissorRect::is_empty);
            if scissor_culled {
                continue;
            }

            out.push(resolved);
            for &child_id in node.transform.children.iter().rev() {
                stack.push((child_id, Some(resolved)));
            }
        }

        out.sort_by(|a, b| {
            a.z_order
                .cmp(&b.z_order)
                .then_with(|| a.world_z.total_cmp(&b.world_z))
                .then_with(|| a.dfs_order.cmp(&b.dfs_order))
        });
        out
    }

    /// Builds a flattened, painter-order-sorted [`UiDrawList`] for viewport `(vp_w, vp_h)`.
    pub fn build_draw_list(&self, vp_w: f32, vp_h: f32) -> UiDrawList {
        let safe_vp = if vp_w.is_finite() && vp_h.is_finite() && vp_w > 0.0 && vp_h > 0.0 {
            [vp_w, vp_h]
        } else {
            return UiDrawList {
                viewport: [0.0, 0.0],
                commands: Vec::new(),
            };
        };

        let resolved = self.resolve_visible(vp_w, vp_h);
        let mut commands = Vec::with_capacity(resolved.len());

        for r in resolved {
            let Some(node) = self.nodes.get(&r.guid) else {
                continue;
            };
            let screen_scissor = r.scissor_px.map(ScissorRect::to_array);

            if let Some(ref img) = node.image {
                let size = [
                    finite_or(img.size[0], 0.0).max(0.0) * r.world_scale[0].abs(),
                    finite_or(img.size[1], 0.0).max(0.0) * r.world_scale[1].abs(),
                ];
                let uv_scale = [
                    finite_or(img.uv_scale[0], 1.0) * if r.world_scale[0] < 0.0 { -1.0 } else { 1.0 },
                    finite_or(img.uv_scale[1], 1.0) * if r.world_scale[1] < 0.0 { -1.0 } else { 1.0 },
                ];
                if size[0].is_finite() && size[1].is_finite() && uv_scale[0].is_finite() && uv_scale[1].is_finite() {
                    commands.push(UiDrawCmd::ImageQuad {
                        guid: node.guid,
                        position: r.pos_px,
                        size,
                        rotation_deg: r.world_rot_deg,
                        atlas: img.atlas.clone(),
                        texture: img.texture.clone(),
                        uv_scale,
                        tint: mul_color(r.tint, img.tint),
                        h_align: img.h_align,
                        v_align: img.v_align,
                        effect: img.effect.clone(),
                        blend_mode: img.blend_mode,
                        scissor: screen_scissor,
                        z_order: r.z_order,
                        world_z: r.world_z,
                    });
                }
            }

            if let Some(ref anim) = node.ui_anim {
                let anim_sc_px = anim
                    .scissor
                    .map(|arr| ScissorRect::from_array(arr).to_screen(vp_w, vp_h))
                    .map(ScissorRect::from_array);
                let anim_scissor = match (r.scissor_px, anim_sc_px) {
                    (Some(a), Some(b)) => Some(a.intersect(b)),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                };
                if !anim_scissor.is_some_and(ScissorRect::is_empty) {
                    let size = [
                        finite_or(anim.size[0], 0.0).max(0.0) * r.world_scale[0].abs(),
                        finite_or(anim.size[1], 0.0).max(0.0) * r.world_scale[1].abs(),
                    ];
                    if size[0].is_finite() && size[1].is_finite() {
                        commands.push(UiDrawCmd::UiAnimQuad {
                            guid: node.guid,
                            position: r.pos_px,
                            size,
                            rotation_deg: r.world_rot_deg,
                            bank: anim.bank.clone(),
                            build: anim.build.clone(),
                            anim: anim.anim.clone(),
                            time_sec: finite_or(anim.time_sec, 0.0).max(0.0),
                            percent: anim.percent,
                            facing: anim.facing,
                            scale: [
                                anim.scale[0] * r.world_scale[0],
                                anim.scale[1] * r.world_scale[1],
                                anim.scale[2] * r.world_scale[2],
                            ],
                            looping: anim.looping,
                            mult_colour: mul_color(r.tint, anim.mult_colour),
                            override_symbols: anim.override_symbols.clone(),
                            hidden_symbols: anim.hidden_symbols.clone(),
                            hidden_layers: anim.hidden_layers.clone(),
                            scissor: anim_scissor.map(ScissorRect::to_array),
                            z_order: r.z_order,
                            world_z: r.world_z,
                        });
                    }
                }
            }

            if node.text.is_some() || node.text_edit.is_some() {
                let defaults = TextWidgetNode::default();
                let t = node.text.as_ref().unwrap_or(&defaults);
                let display = if let Some(ref te) = node.text_edit {
                    te.display_text()
                } else {
                    t.text.clone()
                };
                let scale_avg = ((r.world_scale[0].abs() + r.world_scale[1].abs()) * 0.5).max(0.0);
                let region_size = t.region_size.map(|rs| {
                    [
                        finite_or(rs[0], 0.0).max(0.0) * r.world_scale[0].abs(),
                        finite_or(rs[1], 0.0).max(0.0) * r.world_scale[1].abs(),
                    ]
                });
                let max_width = t
                    .max_width
                    .filter(|w| w.is_finite() && *w > 0.0)
                    .map(|w| w * r.world_scale[0].abs());
                let font_path = self.fonts.resolve(&t.font).map(str::to_owned);
                commands.push(UiDrawCmd::TextRun {
                    guid: node.guid,
                    position: r.pos_px,
                    rotation_deg: r.world_rot_deg,
                    font: t.font.clone(),
                    font_path,
                    size_pt: finite_or(t.size_pt, 24.0).max(0.0) * scale_avg,
                    text: display,
                    colour: mul_color(r.tint, t.colour),
                    h_align: t.h_align,
                    v_align: t.v_align,
                    region_size,
                    enable_word_wrap: t.enable_word_wrap,
                    max_width,
                    scissor: screen_scissor,
                    z_order: r.z_order,
                    world_z: r.world_z,
                });
            }
        }

        UiDrawList {
            viewport: safe_vp,
            commands,
        }
    }

    /// Returns the topmost visible clickable widget GUID under screen-space `(px, py)`.
    ///
    /// Respects inherited scissor clipping, node alignment, world scale, inverse rotation,
    /// painter z-order, and non-finite guards.
    pub fn hit_test(&self, vp_w: f32, vp_h: f32, px: f32, py: f32) -> Option<u32> {
        if !(vp_w.is_finite()
            && vp_h.is_finite()
            && px.is_finite()
            && py.is_finite()
            && vp_w > 0.0
            && vp_h > 0.0)
        {
            return None;
        }
        let resolved = self.resolve_visible(vp_w, vp_h);
        for r in resolved.into_iter().rev() {
            let Some(node) = self.nodes.get(&r.guid) else {
                continue;
            };
            if !node.is_clickable() {
                continue;
            }
            let effective_scissor = if let Some(ref anim) = node.ui_anim {
                let anim_sc_px = anim
                    .scissor
                    .map(|arr| ScissorRect::from_array(arr).to_screen(vp_w, vp_h))
                    .map(ScissorRect::from_array);
                match (r.scissor_px, anim_sc_px) {
                    (Some(a), Some(b)) => Some(a.intersect(b)),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                }
            } else {
                r.scissor_px
            };
            if let Some(sc) = effective_scissor {
                if sc.is_empty() {
                    continue;
                }
                let [sx, sy, sw, sh] = sc.to_array();
                // Half-open [sx, sx+sw) x [sy, sy+sh) hit bounds.
                if px < sx || px >= sx + sw || py < sy || py >= sy + sh {
                    continue;
                }
            }

            let (raw_size, h_align, v_align) = hit_bounds(node);
            let w = raw_size[0] * r.world_scale[0].abs();
            let h = raw_size[1] * r.world_scale[1].abs();
            if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
                continue;
            }

            // Exact inverse of resolve_node_transform + DST Y-up CCW rotation mapped to screen Y-down:
            // Forward: rx = lx*cos - ly*sin, ry = lx*sin + ly*cos, screen = (pos_x + rx, pos_y - ry).
            // Inverse: rx = dx, ry = -dy => lx = rx*cos + ry*sin = dx*cos - dy*sin,
            //                               ly = -rx*sin + ry*cos = -dx*sin - dy*cos.
            let dx = px - r.pos_px[0];
            let dy = py - r.pos_px[1];
            let rad = r.world_rot_deg.to_radians();
            let (sin_r, cos_r) = rad.sin_cos();
            let local_x = dx * cos_r - dy * sin_r;
            let local_y = -dx * sin_r - dy * cos_r;
            if !(local_x.is_finite() && local_y.is_finite()) {
                continue;
            }

            let (x_min, x_max) = match HAnchor::from_i32(h_align) {
                HAnchor::Middle => (-w * 0.5, w * 0.5),
                HAnchor::Left => (0.0, w),
                HAnchor::Right => (-w, 0.0),
            };
            // In DST Y-up local coords, VAnchor::Top extends downward [-h, 0] and Bottom upward [0, h].
            let (y_min, y_max) = match VAnchor::from_i32(v_align) {
                VAnchor::Middle => (-h * 0.5, h * 0.5),
                VAnchor::Top => (-h, 0.0),
                VAnchor::Bottom => (0.0, h),
            };

            // Half-open in top-left screen coordinates: include top edge (y_max), exclude bottom (y_min).
            if local_x >= x_min && local_x < x_max && local_y > y_min && local_y <= y_max {
                return Some(node.guid);
            }
        }
        None
    }

    /// Advances all retained `UIAnim` nodes by `dt_sec`, transitioning queued
    /// animations when non-looping playback reaches its clip end.
    pub fn advance_ui_anims(&mut self, dt_sec: f32, clip_duration_sec: &dyn Fn(&str, &str, &str) -> Option<f32>) {
        if !dt_sec.is_finite() || dt_sec <= 0.0 {
            return;
        }
        for node in self.nodes.values_mut() {
            if let Some(ref mut anim) = node.ui_anim {
                // Single playback owner per widget: entity-backed nodes are ticked by EntityStore::advance_anims.
                if anim.entity_backed_anim || anim.percent.is_some() || anim.done {
                    continue;
                }
                let scaled_dt = dt_sec * anim.delta_time_mult.max(0.0);
                anim.time_sec = (anim.time_sec + scaled_dt).max(0.0);
                if let Some(dur) = clip_duration_sec(&anim.bank, &anim.build, &anim.anim) {
                    if dur.is_finite() && dur > 0.0 && anim.time_sec >= dur {
                        if anim.looping {
                            anim.time_sec %= dur;
                        } else if !anim.queue.is_empty() {
                            let (next_anim, next_loop) = anim.queue.remove(0);
                            anim.anim = next_anim;
                            anim.looping = next_loop;
                            anim.time_sec = 0.0;
                            anim.done = false;
                        } else {
                            anim.time_sec = dur;
                            anim.done = true;
                        }
                    }
                }
            }
        }
    }

    /// Sets the focused `TextEditWidgetNode` GUID (clearing previous editing flag).
    pub fn focus_text_edit(&mut self, guid: Option<u32>) {
        if let Some(prev) = self.focused_text_edit.take() {
            if let Some(node) = self.nodes.get_mut(&prev) {
                if let Some(ref mut te) = node.text_edit {
                    te.editing = false;
                }
            }
        }
        if let Some(id) = guid {
            if let Some(node) = self.nodes.get_mut(&id) {
                if let Some(ref mut te) = node.text_edit {
                    te.editing = true;
                    self.focused_text_edit = Some(id);
                }
            }
        }
    }

    fn active_text_edit_mut(&mut self) -> Option<(u32, &mut TextEditWidgetNode)> {
        if let Some(id) = self.focused_text_edit {
            if let Some(node) = self.nodes.get_mut(&id) {
                if let Some(ref mut te) = node.text_edit {
                    if te.editing {
                        return Some((id, te));
                    }
                }
            }
            self.focused_text_edit = None;
        }
        None
    }

    /// Pushes a screen identifier onto the `TheFrontEnd` screen stack.
    pub fn push_screen(&mut self, name: impl Into<String>) {
        self.screen_stack.push(name.into());
    }

    /// Pops the topmost screen identifier from `TheFrontEnd`.
    pub fn pop_screen(&mut self) -> Option<String> {
        self.screen_stack.pop()
    }

    /// Returns the currently active (topmost) screen identifier.
    pub fn active_screen(&self) -> Option<&str> {
        self.screen_stack.last().map(String::as_str)
    }
}

fn transform_local_scissor_to_px(
    ls: ScissorRect,
    pos_px: [f32; 2],
    world_scale: [f32; 3],
    world_rot_deg: f32,
) -> ScissorRect {
    if ls.is_empty() {
        return ScissorRect::new(0.0, 0.0, 0.0, 0.0);
    }
    let rad = world_rot_deg.to_radians();
    let (sin_r, cos_r) = rad.sin_cos();
    let corners = [
        [ls.x, ls.y],
        [ls.x + ls.w, ls.y],
        [ls.x, ls.y + ls.h],
        [ls.x + ls.w, ls.y + ls.h],
    ];
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for [cx, cy] in corners {
        let sx = cx * world_scale[0];
        let sy = cy * world_scale[1];
        let rx = sx * cos_r - sy * sin_r;
        let ry = sx * sin_r + sy * cos_r;
        let px = pos_px[0] + rx;
        let py = pos_px[1] - ry;
        if !(px.is_finite() && py.is_finite()) {
            return ScissorRect::new(0.0, 0.0, 0.0, 0.0);
        }
        min_x = min_x.min(px);
        max_x = max_x.max(px);
        min_y = min_y.min(py);
        max_y = max_y.max(py);
    }
    ScissorRect::new(min_x, min_y, max_x - min_x, max_y - min_y)
}

fn resolve_node_transform(
    node: &UiNodeRecord,
    parent: Option<ResolvedNode>,
    vp_w: f32,
    vp_h: f32,
    dfs_order: usize,
) -> Option<ResolvedNode> {
    let px = finite_or(node.transform.position[0], 0.0);
    let py = finite_or(node.transform.position[1], 0.0);
    let pz = finite_or(node.transform.position[2], 0.0);
    let lsx = finite_or(node.transform.scale[0], 1.0);
    let lsy = finite_or(node.transform.scale[1], 1.0);
    let lsz = finite_or(node.transform.scale[2], 1.0);
    let lrot = finite_or(node.transform.rotation_deg, 0.0);
    let mode = ScaleMode::from_i32(node.transform.scale_mode);

    let (pos_px, world_z, world_scale, world_rot_deg, tint, z_order) = if let Some(p) = parent {
        // Children inherit parent's world scale; only apply an extra scale_mode factor if explicit.
        let mode_factor = if mode == ScaleMode::None {
            [1.0, 1.0]
        } else {
            mode.resolve_factor(vp_w, vp_h, node.transform.max_prop_upscale)
        };
        let eff_sx = p.world_scale[0] * mode_factor[0];
        let eff_sy = p.world_scale[1] * mode_factor[1];
        let lx = px * eff_sx;
        let ly = py * eff_sy;
        let rad = p.world_rot_deg.to_radians();
        let (sin_r, cos_r) = rad.sin_cos();
        // DST Y-up CCW rotation mapped onto screen Y-down coordinates.
        let rx = lx * cos_r - ly * sin_r;
        let ry = lx * sin_r + ly * cos_r;
        // Official controls.lua anchors child containers (top_root, bottomright_root, etc.)
        // directly to viewport edges whenever SetHAnchor / SetVAnchor was explicitly called.
        let pos_x = if node.transform.has_h_anchor {
            let ax = match HAnchor::from_i32(node.transform.h_anchor) {
                HAnchor::Middle => vp_w * 0.5,
                HAnchor::Left => 0.0,
                HAnchor::Right => vp_w,
            };
            ax + lx
        } else {
            p.pos_px[0] + rx
        };
        let pos_y = if node.transform.has_v_anchor {
            let ay = match VAnchor::from_i32(node.transform.v_anchor) {
                VAnchor::Middle => vp_h * 0.5,
                VAnchor::Top => 0.0,
                VAnchor::Bottom => vp_h,
            };
            ay - ly
        } else {
            p.pos_px[1] - ry
        };
        let world_scale = [eff_sx * lsx, eff_sy * lsy, p.world_scale[2] * lsz];
        (
            [pos_x, pos_y],
            p.world_z + pz,
            world_scale,
            p.world_rot_deg + lrot,
            mul_color(p.tint, node.tint_mul),
            p.z_order.saturating_add(node.transform.z_index),
        )
    } else {
        let [sm_x, sm_y] = mode.resolve_factor(vp_w, vp_h, node.transform.max_prop_upscale);
        let ax = match HAnchor::from_i32(node.transform.h_anchor) {
            HAnchor::Middle => vp_w * 0.5,
            HAnchor::Left => 0.0,
            HAnchor::Right => vp_w,
        };
        let ay = match VAnchor::from_i32(node.transform.v_anchor) {
            VAnchor::Middle => vp_h * 0.5,
            VAnchor::Top => 0.0,
            VAnchor::Bottom => vp_h,
        };
        // DST local +Y goes up, while screen-space +Y goes down.
        let pos_px = [ax + px * sm_x, ay - py * sm_y];
        let sm_z = sm_x.min(sm_y);
        (
            pos_px,
            pz,
            [sm_x * lsx, sm_y * lsy, sm_z * lsz],
            lrot,
            mul_color(DEFAULT_WHITE, node.tint_mul),
            node.transform.z_index,
        )
    };

    if !(pos_px[0].is_finite()
        && pos_px[1].is_finite()
        && world_z.is_finite()
        && world_scale[0].is_finite()
        && world_scale[1].is_finite()
        && world_scale[2].is_finite()
        && world_rot_deg.is_finite())
    {
        return None;
    }

    let own_logical_px = node
        .transform
        .scissor
        .map(|s| ScissorRect::from_array(s.to_screen(vp_w, vp_h)));
    let own_local_px = node
        .transform
        .local_scissor
        .map(|ls| transform_local_scissor_to_px(ls, pos_px, world_scale, world_rot_deg));
    let mut scissor_px = parent.and_then(|p| p.scissor_px);
    for rect in [own_logical_px, own_local_px].into_iter().flatten() {
        scissor_px = Some(match scissor_px {
            Some(prev) => prev.intersect(rect),
            None => rect,
        });
    }

    Some(ResolvedNode {
        guid: node.guid,
        pos_px,
        world_z,
        world_scale,
        world_rot_deg,
        tint,
        scissor_px,
        z_order,
        dfs_order,
    })
}

fn parse_atlas_dims_from_provider(
    provider: &dyn crate::ScriptProvider,
    atlas: &str,
) -> Option<HashMap<String, [f32; 2]>> {
    let xml_bytes = provider.read_asset_bytes(atlas).ok()?;
    if xml_bytes.len() > MAX_ATLAS_XML_BYTES {
        return None;
    }
    let xml = std::str::from_utf8(&xml_bytes).ok()?;
    let tex_filename = extract_xml_attr(xml, "Texture", "filename")?;
    let tex_path = match atlas.rfind('/') {
        Some(idx) => format!("{}/{}", &atlas[..idx], tex_filename.replace('\\', "/")),
        None => tex_filename.replace('\\', "/"),
    };
    let tex_bytes = provider.read_asset_bytes(&tex_path).ok()?;
    if tex_bytes.len() < 12 || &tex_bytes[0..4] != b"KTEX" {
        return None;
    }
    let tex_w = u16::from_le_bytes([tex_bytes[8], tex_bytes[9]]) as u32;
    let tex_h = u16::from_le_bytes([tex_bytes[10], tex_bytes[11]]) as u32;
    if tex_w == 0 || tex_h == 0 || tex_w > MAX_ATLAS_TEX_DIM || tex_h > MAX_ATLAS_TEX_DIM {
        return None;
    }
    let tw = tex_w as f32;
    let th = tex_h as f32;
    let mut out = HashMap::new();
    let mut rest = xml;
    while let Some(pos) = rest.find("<Element ") {
        rest = &rest[pos + 9..];
        let end = rest.find("/>").or_else(|| rest.find('>'))?;
        let tag = &rest[..end];
        if let (Some(name), Some(u1), Some(u2), Some(v1), Some(v2)) = (
            extract_attr_in_tag(tag, "name"),
            extract_attr_in_tag(tag, "u1").and_then(|s| s.parse::<f32>().ok()),
            extract_attr_in_tag(tag, "u2").and_then(|s| s.parse::<f32>().ok()),
            extract_attr_in_tag(tag, "v1").and_then(|s| s.parse::<f32>().ok()),
            extract_attr_in_tag(tag, "v2").and_then(|s| s.parse::<f32>().ok()),
        ) {
            let w = (u2 - u1).abs() * tw;
            let h = (v2 - v1).abs() * th;
            if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 {
                out.insert(name.replace('\\', "/").to_ascii_lowercase(), [w, h]);
            }
        }
        rest = &rest[end..];
    }
    Some(out)
}

fn extract_xml_attr<'a>(xml: &'a str, tag_name: &str, attr: &str) -> Option<&'a str> {
    let needle = format!("<{tag_name} ");
    let pos = xml.find(&needle)?;
    let slice = &xml[pos + needle.len()..];
    let end = slice.find("/>").or_else(|| slice.find('>'))?;
    extract_attr_in_tag(&slice[..end], attr)
}

fn extract_attr_in_tag<'a>(tag: &'a str, attr: &str) -> Option<&'a str> {
    let needle = format!("{attr}=\"");
    let pos = tag.find(&needle)?;
    let val_start = &tag[pos + needle.len()..];
    let val_end = val_start.find('"')?;
    Some(&val_start[..val_end])
}

fn hit_bounds(node: &UiNodeRecord) -> ([f32; 2], i32, i32) {
    if let Some(ref img) = node.image {
        let w = finite_or(img.size[0], 0.0).max(0.0);
        let h = finite_or(img.size[1], 0.0).max(0.0);
        if w > 0.0 && h > 0.0 {
            return ([w, h], img.h_align, img.v_align);
        }
    }
    if let Some(ref anim) = node.ui_anim {
        let w = finite_or(anim.size[0], 0.0).max(0.0) * anim.scale[0].abs();
        let h = finite_or(anim.size[1], 0.0).max(0.0) * anim.scale[1].abs();
        if w > 0.0 && h > 0.0 {
            return ([w, h], HAnchor::Middle.as_i32(), VAnchor::Middle.as_i32());
        }
    }
    if let Some(ref t) = node.text {
        if let Some(rs) = t.region_size {
            let w = finite_or(rs[0], 0.0).max(0.0);
            let h = finite_or(rs[1], 0.0).max(0.0);
            if w > 0.0 && h > 0.0 {
                return ([w, h], t.h_align, t.v_align);
            }
        }
    }
    ([0.0, 0.0], 0, 0)
}

#[inline]
fn finite_or(v: f32, fallback: f32) -> f32 {
    if v.is_finite() { v } else { fallback }
}

#[inline]
fn finite_f32_opt(v: f64) -> Option<f32> {
    if v.is_finite() {
        let f = v as f32;
        if f.is_finite() { Some(f) } else { None }
    } else {
        None
    }
}

#[inline]
fn mul_color(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        finite_or(a[0], 1.0) * finite_or(b[0], 1.0),
        finite_or(a[1], 1.0) * finite_or(b[1], 1.0),
        finite_or(a[2], 1.0) * finite_or(b[2], 1.0),
        finite_or(a[3], 1.0) * finite_or(b[3], 1.0),
    ]
}

/// Input events routed through [`UiInputQueue`] to [`UiWidgetGraph`] and Lua `TheInput`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum UiInputEvent {
    MouseMove {
        x: f32,
        y: f32,
    },
    MouseButton {
        button: i32,
        down: bool,
        x: f32,
        y: f32,
    },
    Key {
        key: i32,
        down: bool,
    },
    TextInput(String),
    Control {
        control: i32,
        down: bool,
    },
    Scroll {
        delta_y: f32,
    },
}

/// Per-world FIFO queue of pending UI input events.
#[derive(Debug, Clone, Default)]
pub struct UiInputQueue {
    events: VecDeque<UiInputEvent>,
}

impl UiInputQueue {
    pub fn new() -> Self {
        Self {
            events: VecDeque::new(),
        }
    }

    pub fn push(&mut self, event: UiInputEvent) {
        self.events.push_back(event);
    }

    pub fn pop(&mut self) -> Option<UiInputEvent> {
        self.events.pop_front()
    }

    pub fn drain_all(&mut self) -> Vec<UiInputEvent> {
        self.events.drain(..).collect()
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn clear(&mut self) {
        self.events.clear();
    }

    /// Drains all queued events using per-world mutex handles, releasing EVERY lock
    /// before invoking Lua callbacks (prevents deadlocks and re-entrancy hazards).
    pub fn dispatch_to_lua_handles(
        queue: &Arc<Mutex<UiInputQueue>>,
        graph: &Arc<Mutex<UiWidgetGraph>>,
        lua: &Lua,
        vp_w: f32,
        vp_h: f32,
    ) -> mlua::Result<usize> {
        let events = lock_queue(queue)?.drain_all();
        let mut dispatched = 0usize;
        for ev in events {
            let defer_to_lua = event_deferred_to_lua(lua, &ev);
            let hit = {
                let mut guard = lock_graph(graph)?;
                apply_event_to_graph(&mut guard, &ev, vp_w, vp_h, !defer_to_lua)
            };
            invoke_lua_input_callback(lua, &ev, hit)?;
            dispatched += 1;
        }
        Ok(dispatched)
    }
}

fn has_global_method(lua: &Lua, global_name: &str, method: &str) -> bool {
    lua.globals()
        .get::<Table>(global_name)
        .ok()
        .and_then(|t| t.get::<Function>(method).ok())
        .is_some()
}

fn event_deferred_to_lua(lua: &Lua, ev: &UiInputEvent) -> bool {
    match ev {
        UiInputEvent::TextInput(_) => {
            has_global_method(lua, "TheInput", "OnText")
                || has_global_method(lua, "TheFrontEnd", "OnTextInput")
        }
        UiInputEvent::Key { .. } => {
            has_global_method(lua, "TheInput", "OnRawKey")
                || has_global_method(lua, "TheFrontEnd", "OnRawKey")
        }
        _ => false,
    }
}

fn apply_event_to_graph(
    graph: &mut UiWidgetGraph,
    ev: &UiInputEvent,
    vp_w: f32,
    vp_h: f32,
    apply_direct_text_fallback: bool,
) -> Option<u32> {
    match ev {
        UiInputEvent::MouseMove { x, y } => {
            if x.is_finite() && y.is_finite() {
                graph.mouse_pos = [*x, *y];
                graph.hit_test(vp_w, vp_h, *x, *y)
            } else {
                None
            }
        }
        UiInputEvent::MouseButton { x, y, .. } => {
            if x.is_finite() && y.is_finite() {
                graph.mouse_pos = [*x, *y];
                graph.hit_test(vp_w, vp_h, *x, *y)
            } else {
                None
            }
        }
        UiInputEvent::Key { key, down } if *down && apply_direct_text_fallback => {
            if *key == KEY_BACKSPACE {
                if let Some((_, te)) = graph.active_text_edit_mut() {
                    te.handle_backspace();
                }
                if let Some(id) = graph.focused_text_edit {
                    sync_text_edit_to_text_node(graph, id);
                }
            } else if *key == KEY_ENTER {
                let mut clear_focus = false;
                let active_id = graph.focused_text_edit;
                if let Some((_, te)) = graph.active_text_edit_mut() {
                    te.handle_enter();
                    if !te.editing {
                        clear_focus = true;
                    }
                }
                if let Some(id) = active_id {
                    sync_text_edit_to_text_node(graph, id);
                }
                if clear_focus {
                    graph.focused_text_edit = None;
                }
            } else if *key == KEY_ESCAPE {
                graph.focus_text_edit(None);
            }
            None
        }
        UiInputEvent::TextInput(text) if apply_direct_text_fallback => {
            let active_id = graph.focused_text_edit;
            if let Some((_, te)) = graph.active_text_edit_mut() {
                for ch in text.chars() {
                    te.handle_char(ch);
                }
            }
            if let Some(id) = active_id {
                sync_text_edit_to_text_node(graph, id);
            }
            None
        }
        _ => None,
    }
}

fn sync_text_edit_to_text_node(graph: &mut UiWidgetGraph, guid: u32) {
    if let Some(node) = graph.get_mut(guid) {
        if let (Some(te), Some(t)) = (node.text_edit.as_ref(), node.text.as_mut()) {
            t.text = te.text.clone();
        }
    }
}

/// Dispatches input events using official DST `scripts/input.lua` instance-method
/// signatures (`TheInput:OnMouseMove(x, y)`, `OnMouseButton(btn, down, x, y)`,
/// `OnRawKey(key, down)`, `OnText(text)`, `OnControl(ctrl, down, analog)`).
///
/// Only falls back to `TheFrontEnd:*` directly when the matching `TheInput:*` method
/// is absent, preventing double-dispatch because `TheInput` forwards to `TheFrontEnd`.
fn invoke_lua_input_callback(lua: &Lua, ev: &UiInputEvent, _hit: Option<u32>) -> mlua::Result<bool> {
    let globals = lua.globals();
    let the_input = globals.get::<Table>("TheInput").ok();
    let fe = globals.get::<Table>("TheFrontEnd").ok();
    let mut consumed = false;
    match ev {
        UiInputEvent::MouseMove { x, y } => {
            if let Some(ti) = the_input {
                if let Ok(cb) = ti.get::<Function>("OnMouseMove") {
                    let ret: Value = cb.call((ti.clone(), *x as f64, *y as f64))?;
                    return Ok(matches!(ret, Value::Boolean(true)));
                }
            }
            if let Some(fe) = fe {
                if let Ok(cb) = fe.get::<Function>("OnMouseMove") {
                    let ret: Value = cb.call((fe.clone(), *x as f64, *y as f64))?;
                    consumed = matches!(ret, Value::Boolean(true));
                }
            }
        }
        UiInputEvent::MouseButton { button, down, x, y } => {
            if let Some(ti) = the_input {
                if let Ok(cb) = ti.get::<Function>("OnMouseButton") {
                    let ret: Value = cb.call((ti.clone(), *button, *down, *x as f64, *y as f64))?;
                    return Ok(matches!(ret, Value::Boolean(true)));
                }
            }
            if let Some(fe) = fe {
                if let Ok(cb) = fe.get::<Function>("OnMouseButton") {
                    let ret: Value = cb.call((fe.clone(), *button, *down, *x as f64, *y as f64))?;
                    consumed = matches!(ret, Value::Boolean(true));
                }
            }
        }
        UiInputEvent::Key { key, down } => {
            if let Some(ti) = the_input {
                if let Ok(cb) = ti.get::<Function>("OnRawKey") {
                    let ret: Value = cb.call((ti.clone(), *key, *down))?;
                    return Ok(matches!(ret, Value::Boolean(true)));
                }
            }
            if let Some(fe) = fe {
                if let Ok(cb) = fe.get::<Function>("OnRawKey") {
                    let ret: Value = cb.call((fe.clone(), *key, *down))?;
                    consumed = matches!(ret, Value::Boolean(true));
                }
            }
        }
        UiInputEvent::TextInput(text) => {
            if let Some(ti) = the_input {
                if let Ok(cb) = ti.get::<Function>("OnText") {
                    let ret: Value = cb.call((ti.clone(), text.as_str()))?;
                    return Ok(matches!(ret, Value::Boolean(true)));
                }
            }
            if let Some(fe) = fe {
                if let Ok(cb) = fe.get::<Function>("OnTextInput") {
                    let ret: Value = cb.call((fe.clone(), text.as_str()))?;
                    consumed = matches!(ret, Value::Boolean(true));
                }
            }
        }
        UiInputEvent::Control { control, down } => {
            let _ = globals.raw_set("_opendst_last_fe_ctrl_consumed", false);
            if let Some(ti) = the_input {
                if let Ok(cb) = ti.get::<Function>("OnControl") {
                    let ret: Value = cb.call((ti.clone(), *control, *down, 0.0_f64))?;
                    let fe_flag = globals
                        .raw_get::<bool>("_opendst_last_fe_ctrl_consumed")
                        .unwrap_or(false);
                    return Ok(matches!(ret, Value::Boolean(true)) || fe_flag);
                }
            }
            if let Some(fe) = fe {
                if let Ok(cb) = fe.get::<Function>("OnControl") {
                    let ret: Value = cb.call((fe.clone(), *control, *down))?;
                    let fe_flag = globals
                        .raw_get::<bool>("_opendst_last_fe_ctrl_consumed")
                        .unwrap_or(false);
                    consumed = matches!(ret, Value::Boolean(true)) || fe_flag;
                }
            }
        }
        UiInputEvent::Scroll { delta_y } => {
            if !delta_y.is_finite() || delta_y.abs() <= f32::EPSILON {
                return Ok(false);
            }
            if let Some(ti) = the_input {
                if let Ok(cb) = ti.get::<Function>("OnScroll") {
                    let ret: Value = cb.call((ti.clone(), *delta_y as f64))?;
                    return Ok(matches!(ret, Value::Boolean(true)));
                }
                // Official DST scripts/constants.lua scroll controls (CONTROL_SCROLLBACK=31, CONTROL_SCROLLFWD=32).
                // scripts/input.lua:163-170 does not return TheFrontEnd:OnControl's boolean, so read the
                // wrapped frontend consumption flag captured during this single dispatch (P2-1).
                let ctrl = if *delta_y > 0.0 { 31_i32 } else { 32_i32 };
                if let Ok(cb) = ti.get::<Function>("OnControl") {
                    let _ = globals.raw_set("_opendst_last_fe_ctrl_consumed", false);
                    let r1: Value = cb.call((ti.clone(), ctrl, true, delta_y.abs() as f64))?;
                    let c1 = globals
                        .raw_get::<bool>("_opendst_last_fe_ctrl_consumed")
                        .unwrap_or(false);
                    let _ = globals.raw_set("_opendst_last_fe_ctrl_consumed", false);
                    let r2: Value = cb.call((ti.clone(), ctrl, false, 0.0_f64))?;
                    let c2 = globals
                        .raw_get::<bool>("_opendst_last_fe_ctrl_consumed")
                        .unwrap_or(false);
                    return Ok(
                        matches!(r1, Value::Boolean(true))
                            || matches!(r2, Value::Boolean(true))
                            || c1
                            || c2,
                    );
                }
            }
            if let Some(fe) = fe {
                let ctrl = if *delta_y > 0.0 { 31_i32 } else { 32_i32 };
                if let Ok(cb) = fe.get::<Function>("OnControl") {
                    let _ = globals.raw_set("_opendst_last_fe_ctrl_consumed", false);
                    let r1: Value = cb.call((fe.clone(), ctrl, true))?;
                    let c1 = globals
                        .raw_get::<bool>("_opendst_last_fe_ctrl_consumed")
                        .unwrap_or(false);
                    let _ = globals.raw_set("_opendst_last_fe_ctrl_consumed", false);
                    let r2: Value = cb.call((fe.clone(), ctrl, false))?;
                    let c2 = globals
                        .raw_get::<bool>("_opendst_last_fe_ctrl_consumed")
                        .unwrap_or(false);
                    consumed = matches!(r1, Value::Boolean(true))
                        || matches!(r2, Value::Boolean(true))
                        || c1
                        || c2;
                }
            }
        }
    }
    Ok(consumed)
}

/// Per-Lua-state handles connecting `entity_bridge`, `ui_widgets`, and host rendering/input.
#[derive(Clone)]
pub struct UiBridgeHandles {
    pub graph: Arc<Mutex<UiWidgetGraph>>,
    pub queue: Arc<Mutex<UiInputQueue>>,
    pub entities: Arc<Mutex<EntityStore>>,
}

/// Estimates per-character advance width (matching `entity_bridge` text layout metrics).
fn text_char_advance(ch: char, size_pt: f32) -> f32 {
    let sz = size_pt.max(8.0);
    if ch.is_ascii() { sz * 0.55 } else { sz }
}

fn wrap_text_lines(text: &str, size_pt: f32, region_size: Option<[f32; 2]>, word_wrap: bool) -> Vec<String> {
    let mut lines = Vec::new();
    let max_w = if word_wrap {
        region_size.map(|r| r[0]).filter(|w| w.is_finite() && *w > 0.0)
    } else {
        None
    };
    for para in text.replace("\r\n", "\n").split('\n') {
        if let Some(mw) = max_w {
            let mut cur = String::new();
            let mut cur_w = 0.0_f32;
            for ch in para.chars() {
                let adv = text_char_advance(ch, size_pt);
                if !cur.is_empty() && cur_w + adv > mw {
                    lines.push(std::mem::take(&mut cur));
                    cur_w = 0.0;
                }
                cur.push(ch);
                cur_w += adv;
            }
            lines.push(cur);
        } else {
            lines.push(para.to_string());
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn line_metrics_y_up(
    lines: &[String],
    size_pt: f32,
    h_align: i32,
    v_align: i32,
) -> (f32, f32, Vec<f32>) {
    let sz = size_pt.max(8.0);
    let line_h = sz * 1.15;
    let total_h = lines.len() as f32 * line_h;
    // DST local Y-up: top line center sits at top_y and subsequent lines step downward (-line_h).
    let top_y = match VAnchor::from_i32(v_align) {
        VAnchor::Top => -line_h * 0.5,
        VAnchor::Bottom => total_h - line_h * 0.5,
        VAnchor::Middle => (total_h - line_h) * 0.5,
    };
    let mut x_starts = Vec::with_capacity(lines.len());
    for line in lines {
        let lw: f32 = line.chars().map(|ch| text_char_advance(ch, sz)).sum();
        let x0 = match HAnchor::from_i32(h_align) {
            HAnchor::Left => 0.0,
            HAnchor::Right => -lw,
            HAnchor::Middle => -lw * 0.5,
        };
        x_starts.push(x0);
    }
    (line_h, top_y, x_starts)
}

/// Computes local `(x, y)` cursor coordinates in DST Y-up space for `cursor_byte`
/// inside `text`, matching official `widgets/textedit.lua:339-364`.
pub fn compute_text_cursor_local_xy(
    text: &str,
    cursor_byte: usize,
    size_pt: f32,
    region_size: Option<[f32; 2]>,
    h_align: i32,
    v_align: i32,
    word_wrap: bool,
) -> (f32, f32) {
    let sz = size_pt.max(8.0);
    let clamped = text[..cursor_byte.min(text.len())].chars().count();
    let lines = wrap_text_lines(text, sz, region_size, word_wrap);
    let (line_h, top_y, x_starts) = line_metrics_y_up(&lines, sz, h_align, v_align);
    let mut remaining = clamped;
    for (idx, line) in lines.iter().enumerate() {
        let lc = line.chars().count();
        if remaining <= lc || idx + 1 == lines.len() {
            let take = remaining.min(lc);
            let x_off: f32 = line.chars().take(take).map(|ch| text_char_advance(ch, sz)).sum();
            return (x_starts[idx] + x_off, top_y - idx as f32 * line_h);
        }
        remaining = remaining.saturating_sub(lc + 1);
    }
    (0.0, 0.0)
}

/// Maps local `(lx, ly)` coordinates in DST Y-up space to the nearest UTF-8 character
/// index in `text`, matching official `widgets/textedit.lua:340-363`.
#[allow(clippy::too_many_arguments)]
pub fn compute_text_cursor_at_local_point(
    text: &str,
    size_pt: f32,
    region_size: Option<[f32; 2]>,
    h_align: i32,
    v_align: i32,
    word_wrap: bool,
    lx: f32,
    ly: f32,
) -> usize {
    let sz = size_pt.max(8.0);
    let lines = wrap_text_lines(text, sz, region_size, word_wrap);
    let (line_h, top_y, x_starts) = line_metrics_y_up(&lines, sz, h_align, v_align);
    let line_idx = if lines.len() <= 1 || !ly.is_finite() {
        0usize
    } else {
        ((top_y - ly) / line_h).round().clamp(0.0, (lines.len() - 1) as f32) as usize
    };
    let mut char_base = 0usize;
    for line in &lines[..line_idx] {
        char_base += line.chars().count() + 1;
    }
    let line = &lines[line_idx];
    let mut cursor_x = x_starts[line_idx];
    let target_x = if lx.is_finite() { lx } else { cursor_x };
    if target_x <= cursor_x {
        return char_base.min(text.chars().count());
    }
    let mut col = 0usize;
    for ch in line.chars() {
        let adv = text_char_advance(ch, sz);
        if target_x < cursor_x + adv * 0.5 {
            break;
        }
        cursor_x += adv;
        col += 1;
    }
    (char_base + col).min(text.chars().count())
}

/// Authoritative capture state published by the client UI runtime (P1-02).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiCaptureState {
    pub captures_keyboard: bool,
    pub captures_pointer: bool,
    pub captures_scroll: bool,
}

/// Result of dispatching a single ordered UI input event (P1-03).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UiDispatchOutcome {
    pub hit: Option<u32>,
    pub consumed: bool,
    pub capture_before: UiCaptureState,
    pub capture_after: UiCaptureState,
}

fn lua_has_editing_text_widget(lua: &Lua) -> bool {
    lua.load(
        r#"
        local fe = rawget(_G, "TheFrontEnd")
        if fe ~= nil then
            if fe.forceProcessText and fe.textProcessorWidget ~= nil then
                return true
            end
            local tp = fe.textProcessorWidget
            if type(tp) == "table" and tp.editing == true then
                return true
            end
            local fw = fe.focus_widget
            if type(fw) == "table" and fw.editing == true and fw.inst ~= nil and fw.inst.TextEditWidget ~= nil then
                return true
            end
            local function has_editing_in_subtree(root, depth)
                if type(root) ~= "table" or depth > 16 then return false end
                if root.editing == true and root.inst ~= nil and root.inst.TextEditWidget ~= nil then
                    return true
                end
                if type(root.focus_widget) == "table" and has_editing_in_subtree(root.focus_widget, depth + 1) then
                    return true
                end
                if type(root.children) == "table" then
                    for _, child in pairs(root.children) do
                        if type(child) == "table" and child.focus == true and has_editing_in_subtree(child, depth + 1) then
                            return true
                        end
                    end
                end
                return false
            end
            if type(fe.GetActiveScreen) == "function" then
                local ok, scr = pcall(fe.GetActiveScreen, fe)
                if ok and type(scr) == "table" and has_editing_in_subtree(scr, 0) then
                    return true
                end
            end
            if type(fe.screenstack) == "table" and #fe.screenstack > 0 then
                local top = fe.screenstack[#fe.screenstack]
                if type(top) == "table" and has_editing_in_subtree(top, 0) then
                    return true
                end
            end
        end
        local active = rawget(_G, "_opendst_active_text_edit")
        if type(active) == "table" and active.editing == true then
            return true
        end
        return false
        "#,
    )
    .eval::<bool>()
    .unwrap_or(false)
}

/// Computes authoritative UI capture flags from the live retained `UiWidgetGraph`
/// AND active Lua editing widgets (covering BOTH `force_edit == false` and `force_edit == true`).
pub fn query_ui_capture_state(lua: &Lua) -> UiCaptureState {
    let Some(handles) = get_ui_bridge_handles(lua) else {
        return UiCaptureState::default();
    };
    let (graph_te, pointer_over_ui) = match handles.graph.try_lock() {
        Ok(g) => {
            let [vp_w, vp_h] = g.viewport;
            let [mx, my] = g.mouse_pos;
            (
                g.focused_text_edit.is_some(),
                g.hit_test(vp_w, vp_h, mx, my).is_some(),
            )
        }
        Err(_) => (false, false),
    };
    let lua_te = lua_has_editing_text_widget(lua);
    UiCaptureState {
        captures_keyboard: graph_te || lua_te,
        captures_pointer: pointer_over_ui,
        captures_scroll: pointer_over_ui,
    }
}

/// Installs the shared production client globals required by unmodified official
/// DST `scripts/widgets/*` and `scripts/screens/*` (moved out of verifiers/tests).
pub fn install_production_client_globals(lua: &Lua) -> mlua::Result<()> {
    lua.load(
        r#"
        local function ensure_global(name, val)
            if rawget(_G, name) == nil then
                rawset(_G, name, val)
            end
        end
        local function ensure_method(tbl, name, fn)
            if tbl[name] == nil then
                tbl[name] = fn
            end
        end

        -- Ensure client entity lifecycle helpers expected by official widgets/screens.
        local original_create = rawget(_G, "CreateEntity")
        if type(original_create) == "function" and not rawget(_G, "_opendst_client_entity_wrapped") then
            rawset(_G, "_opendst_client_entity_wrapped", true)
            rawset(_G, "CreateEntity", function(name)
                local inst = original_create(name)
                inst.DoStaticTaskInTime = inst.DoStaticTaskInTime or function(_self, _t, _fn) return { Cancel = function() end } end
                inst.DoStaticPeriodicTask = inst.DoStaticPeriodicTask or function(_self, _t, _fn) return { Cancel = function() end } end
                inst.StartUpdatingComponent = inst.StartUpdatingComponent or function() end
                inst.StopUpdatingComponent = inst.StopUpdatingComponent or function() end
                inst.StartWallUpdatingComponent = inst.StartWallUpdatingComponent or function() end
                inst.StopWallUpdatingComponent = inst.StopWallUpdatingComponent or function() end
                inst.UpdateWhilePaused = inst.UpdateWhilePaused or function() end
                inst.RemoveAllEventCallbacks = inst.RemoveAllEventCallbacks or function() end
                inst.StopAllTimers = inst.StopAllTimers or function() end
                inst.StopUpdating = inst.StopUpdating or function() end
                inst.CancelAllPendingTasks = inst.CancelAllPendingTasks or function() end
                return inst
            end)
        end

        local ti = rawget(_G, "TheInput") or {}
        rawset(_G, "TheInput", ti)
        ensure_method(ti, "IsControlPressed", function(_self, c)
            return TheSim ~= nil and TheSim.GetDigitalControl ~= nil and TheSim:GetDigitalControl(c) == true
        end)
        ensure_method(ti, "ResolveVirtualControls", function(_self, c) return c end)
        ensure_method(ti, "IsKeyDown", function(_self, k)
            return TheSim ~= nil and TheSim.IsKeyDown ~= nil and TheSim:IsKeyDown(k) == true
        end)
        ensure_method(ti, "IsMouseDown", function(_self, btn)
            return TheSim ~= nil and TheSim.GetMouseButtonState ~= nil and TheSim:GetMouseButtonState(btn) == true
        end)
        ensure_method(ti, "IsCTRLDown", function(self)
            return self:IsKeyDown(306) or self:IsKeyDown(305)
        end)
        ensure_method(ti, "IsPasteKey", function() return false end)
        ensure_method(ti, "ControllerAttached", function() return false end)
        ensure_method(ti, "GetLocalizedControl", function() return "" end)
        ensure_method(ti, "GetHUDEntityUnderMouse", function(self)
            return self.mouse_enabled and self.hoverinst ~= nil and self.hoverinst.Transform == nil and self.hoverinst or nil
        end)
        ensure_method(ti, "GetWorldEntityUnderMouse", function(self)
            return self.mouse_enabled and self.hoverinst ~= nil and self.hoverinst.Transform ~= nil and self.hoverinst or nil
        end)
        ensure_method(ti, "GetWorldPosition", function()
            if TheSim ~= nil and TheSim.ProjectScreenPos ~= nil and TheSim.GetPosition ~= nil then
                local x, y, z = TheSim:ProjectScreenPos(TheSim:GetPosition())
                if x ~= nil and y ~= nil and z ~= nil then
                    return Vector3(x, y, z)
                end
            end
            return nil
        end)
        ensure_method(ti, "AddTextInputHandler", function() return { Remove = function() end } end)
        ensure_method(ti, "AddKeyHandler", function() return { Remove = function() end } end)
        ensure_method(ti, "AddControlHandler", function() return { Remove = function() end } end)
        ensure_method(ti, "AddGeneralControlHandler", function() return { Remove = function() end } end)
        ensure_method(ti, "AddMouseButtonHandler", function() return { Remove = function() end } end)
        ensure_method(ti, "AddMoveHandler", function() return { Remove = function() end } end)
        ensure_method(ti, "EnableDebugToggle", function() end)
        ensure_method(ti, "EnableMouse", function(self, enable) self.mouse_enabled = enable ~= false end)
        ensure_method(ti, "GetActiveControlScheme", function() return 1 end)
        ensure_method(ti, "GetControllerID", function() return 0 end)
        ensure_method(ti, "PlatformIsLinux", function() return false end)
        ensure_method(ti, "PlatformUsesVirtualKeyboard", function() return false end)
        ensure_method(ti, "GetAnalogControlValue", function(_self, c)
            return (TheSim ~= nil and TheSim.GetAnalogControl ~= nil and TheSim:GetAnalogControl(c)) or 0
        end)
        ensure_method(ti, "GetLocalizedVirtualDirectionalControl", function() return "" end)
        ensure_method(ti, "CacheController", function() end)
        ensure_method(ti, "ClearCachedController", function() end)

        local fe = rawget(_G, "TheFrontEnd") or {}
        rawset(_G, "TheFrontEnd", fe)
        ensure_method(fe, "PlaySound", function() end)
        ensure_method(fe, "DoHoverSound", function() end)
        ensure_method(fe, "GetSound", function()
            return { PlaySound = function() end, KillSound = function() end }
        end)
        ensure_method(fe, "StartUpdatingWidget", function() end)
        ensure_method(fe, "StopUpdatingWidget", function() end)
        ensure_method(fe, "LockFocus", function() end)
        ensure_method(fe, "ClearFocus", function() end)
        ensure_method(fe, "IsControlsDisabled", function() return false end)
        ensure_method(fe, "GetFadeLevel", function() return 0 end)
        ensure_method(fe, "GetProportionalHUDScale", function() return 1 end)
        ensure_method(fe, "GetHUDScale", function() return 1 end)
        ensure_method(fe, "GetCraftingMenuScale", function() return 1 end)
        ensure_method(fe, "GetOpenScreenOfType", function() return nil end)
        ensure_method(fe, "GetTwitchOptions", function() return nil end)
        ensure_method(fe, "InsertScreenUnderTop", function(self, screen) self:PushScreen(screen) end)
        ensure_method(fe, "StopTrackingMouse", function(self) self.tracking_mouse = false end)
        ensure_method(fe, "UpdateRepeatDelays", function() end)
        ensure_method(fe, "FadeBack", function() end)
        ensure_method(fe, "GetIsOfflineMode", function() return false end)
        ensure_method(fe, "HideTopFade", function() end)
        ensure_method(fe, "PushShowHelpTextForEverything", function() end)
        ensure_method(fe, "PopShowHelpTextForEverything", function() end)
        ensure_method(fe, "ShowScreen", function(self, screen) self:PushScreen(screen) end)
        ensure_method(fe, "OnRawKey", function(self, key, down)
            if self.forceProcessText and self.textProcessorWidget ~= nil and self.textProcessorWidget.OnRawKey then
                return self.textProcessorWidget:OnRawKey(key, down)
            end
            return false
        end)
        ensure_method(fe, "OnTextInput", function(self, text)
            if self.forceProcessText and self.textProcessorWidget ~= nil and self.textProcessorWidget.OnTextInput then
                return self.textProcessorWidget:OnTextInput(text)
            end
            return false
        end)
        ensure_method(fe, "OnControl", function(self, control, down)
            local cp = rawget(_G, "CONTROL_PRIMARY") or 0
            local ca = rawget(_G, "CONTROL_ACCEPT") or 29
            -- Mirror frontend.lua:427-429: left-click release outside an unfocused forced editor dismisses it.
            if self.textProcessorWidget ~= nil and not self.textProcessorWidget.focus and not down and control == cp then
                if type(self.SetForceProcessTextInput) == "function" then
                    self:SetForceProcessTextInput(false, self.textProcessorWidget)
                end
            end
            self.isprimary = (control == cp)
            local mapped = (control == cp) and ca or control
            local handled = false
            if self.textProcessorWidget ~= nil and self.textProcessorWidget.OnControl then
                handled = self.textProcessorWidget:OnControl(mapped, down) == true
            end
            if not handled and type(self.screenstack) == "table" and #self.screenstack > 0 then
                local top = self.screenstack[#self.screenstack]
                if type(top) == "table" and type(top.OnControl) == "function" then
                    handled = top:OnControl(mapped, down) == true
                end
            end
            self.isprimary = false
            return handled
        end)
        if fe.tracking_mouse == nil then fe.tracking_mouse = true end

        local sim = rawget(_G, "TheSim")
        if sim ~= nil then
            ensure_method(sim, "SetUIRoot", function() end)
            ensure_method(sim, "GetScreenSize", function() return fe:GetScreenSize() end)
        end

        ensure_global("ClickMouseoverSoundReduction", function() return 1 end)
        local ip = rawget(_G, "TheInputProxy") or {}
        ensure_method(ip, "FlushInput", function() end)
        ensure_method(ip, "GetOSCursorPos", function() return TheSim:GetPosition() end)
        ensure_method(ip, "EnableInput", function() end)
        rawset(_G, "TheInputProxy", ip)
        ensure_global("LanguageTranslator", { defaultlang = "en" })
        ensure_global("CONSOLE_ENABLED", false)
        ensure_global("DEBUG_MENU_ENABLED", false)
        ensure_global("SHOWLOG_ENABLED", false)
        ensure_global("DEBUGRENDER_ENABLED", false)
        ensure_global("CHEATS_ENABLED", false)
        ensure_global("NORMAL_TEXT_COLOUR", { 1, 1, 1, 1 })
        ensure_global("HIGHLIGHT_COLOUR", { 1, 0.9, 0.4, 1 })
        ensure_global("UICOLOURS", {
            GOLD = { 0.85, 0.72, 0.45, 1 },
            GOLD_SELECTED = { 1, 0.9, 0.5, 1 },
            GOLD_CLICKABLE = { 0.9, 0.8, 0.5, 1 },
            GOLD_FOCUS = { 1, 0.95, 0.7, 1 },
            WHITE = { 1, 1, 1, 1 },
            BLACK = { 0, 0, 0, 1 },
            GREY = { 0.5, 0.5, 0.5, 1 },
        })
        ensure_global("Profile", {
            GetUseThreadedRenderer = function() return false end,
            GetMovementPredictionEnabled = function() return false end,
            GetIntegratedBackpack = function() return false end,
            GetHUDSize = function() return 5 end,
            GetCraftingHintAllRecipesEnabled = function() return false end,
            GetRenderQuality = function() return 1 end,
            GetControlIsMouseWheelInverted = function() return false end,
            GetCommandWheelAllowsGameplay = function() return false end,
            GetControlScheme = function() return 1 end,
            GetHidePauseUnderlay = function() return false end,
            GetInvertCameraRotation = function() return false end,
            IsBoatCameraEnabled = function() return false end,
            GetScreenShakeEnabled = function() return true end,
            GetValue = function() return nil end,
        })
        local cam = rawget(_G, "TheCamera")
        if cam ~= nil then
            ensure_method(cam, "GetDownVec", function() return Vector3(0, 0, -1) end)
            ensure_method(cam, "GetHeadingTarget", function() return 45 end)
            ensure_method(cam, "PopScreenHOffset", function() end)
        end

        -- Sandbox-safe MetaClass iteration (uses standard getmetatable so Rust UserData
        -- stays shielded under debug.getmetatable while newproxy(true) MetaClass works).
        rawset(_G, "metaipairs", function(t, ...)
            local m = getmetatable(t)
            local i = (type(m) == "table" and m.__ipairs) or ipairs
            return i(t, ...)
        end)
        rawset(_G, "metapairs", function(t, ...)
            local m = getmetatable(t)
            local p = (type(m) == "table" and m.__pairs) or pairs
            return p(t, ...)
        end)
        rawset(_G, "metanext", function(t, k, ...)
            local m = getmetatable(t)
            local n = (type(m) == "table" and m.__next) or next
            return n(t, k, ...)
        end)

        if rawget(_G, "FONTS") == nil then
            pcall(require, "fonts")
        end
        local fm = rawget(_G, "FontManager")
        local fonts_tbl = rawget(_G, "FONTS")
        if fm ~= nil and type(fonts_tbl) == "table" then
            for _, f in ipairs(fonts_tbl) do
                if f.alias and f.filename then
                    fm:LoadFont(f.alias, f.filename)
                end
            end
        end

        if string.utf8len == nil or string.utf8sub == nil then
            local function utf8_chars(s)
                local chars = {}
                local i = 1
                local n = #s
                while i <= n do
                    local c = string.byte(s, i)
                    local len = 1
                    if c >= 240 then len = 4
                    elseif c >= 224 then len = 3
                    elseif c >= 192 then len = 2 end
                    table.insert(chars, string.sub(s, i, i + len - 1))
                    i = i + len
                end
                return chars
            end
            string.utf8len = function(self) return #utf8_chars(self) end
            string.utf8sub = function(self, i, j)
                local ch = utf8_chars(self)
                local n = #ch
                i = i or 1
                if i < 0 then i = n + i + 1 end
                j = j or n
                if j < 0 then j = n + j + 1 end
                if i < 1 then i = 1 end
                if j > n then j = n end
                if i > j then return "" end
                return table.concat(ch, "", i, j)
            end
            string.utf8upper = string.utf8upper or function(self) return string.upper(self) end
            string.utf8lower = string.utf8lower or function(self) return string.lower(self) end
        end
        "#,
    )
    .exec()?;
    Ok(())
}

/// Installs the single shared production client frontend & input router used
/// identically by `--hybrid-live`, `--verify-ui-e2e`, and integration tests (P1-01/P1-02).
///
/// Strictly **preserves** official `scripts/input.lua` handlers (`onkey`, `ontextinput`,
/// `onmousebutton`, `oncontrol`) and official `TheFrontEnd` screen dispatch.
pub fn install_shared_client_ui_router(lua: &Lua) -> mlua::Result<()> {
    let Some(handles) = get_ui_bridge_handles(lua) else {
        return Ok(());
    };
    crate::server_env::set_client_frontend_mode(lua, false)?;
    install_production_client_globals(lua)?;
    ensure_the_input_hit_test(lua, &handles.graph)?;
    let globals = lua.globals();
    // Chain onto official scripts/input.lua methods rather than replacing them.
    let router_chunk = r#"
        local ti = rawget(_G, "TheInput")
        local fe = rawget(_G, "TheFrontEnd")
        if ti == nil then return end

        local function top_widget_at_dst_pt(dx, dy)
            local hits = TheSim:GetEntitiesAtScreenPoint(dx, dy)
            if hits and hits[1] and hits[1].widget then
                local w = hits[1].widget
                if w.parent and (w.parent.OnControl or w.parent.OnMouseButton) then
                    return w.parent
                end
                return w
            end
            return nil
        end
        if rawget(_G, "_opendst_hover_widget") == nil then
            rawset(_G, "_opendst_hover_widget", false)
        end

        if not rawget(_G, "_opendst_input_chained") then
            rawset(_G, "_opendst_input_chained", true)
            local orig_mm = ti.OnMouseMove
            local orig_mb = ti.OnMouseButton
            local orig_rk = ti.OnRawKey
            local orig_tx = ti.OnText
            local orig_ct = ti.OnControl

            ti.OnMouseMove = function(self, x, y)
                if type(orig_mm) == "function" then
                    orig_mm(self, x, y)
                elseif fe ~= nil and type(fe.OnMouseMove) == "function" then
                    fe:OnMouseMove(x, y)
                end
                local _, vh = TheSim:GetScreenSize()
                local target = top_widget_at_dst_pt(x, vh - y)
                local prev = rawget(_G, "_opendst_hover_widget")
                if prev == false then prev = nil end
                if target ~= prev then
                    if prev ~= nil then
                        if prev.ClearFocus then
                            prev:ClearFocus()
                        elseif prev.OnLoseFocus then
                            prev:OnLoseFocus()
                        end
                    end
                    rawset(_G, "_opendst_hover_widget", target or false)
                    if target ~= nil then
                        if target.SetFocus then
                            target:SetFocus()
                        elseif target.OnGainFocus then
                            target:OnGainFocus()
                        end
                    end
                end
            end

            ti.OnMouseButton = function(self, button, down, x, y)
                local consumed = false
                if type(orig_mb) == "function" then
                    local ok, ret = pcall(orig_mb, self, button, down, x, y)
                    if ok and ret then consumed = true end
                elseif fe ~= nil and type(fe.OnMouseButton) == "function" then
                    if fe:OnMouseButton(button, down, x, y) then consumed = true end
                end
                -- P1-1 / R5 P2: Dispatch left/right clicks strictly through official TheFrontEnd:OnControl
                -- regardless of target ~= nil (frontend.lua:427-429 dismisses an unfocused forced editor
                -- when CONTROL_PRIMARY is released on empty space). Keep target ~= nil only for widget focus
                -- and raw middle-button (1002) dispatch.
                if not consumed then
                    local _, vh = TheSim:GetScreenSize()
                    local target = top_widget_at_dst_pt(x, vh - y)
                    if button == 1000 then
                        if target ~= nil and target.SetFocus and not target.focus then
                            target:SetFocus()
                        end
                        local cp = rawget(_G, "CONTROL_PRIMARY") or 0
                        if type(self.OnControl) == "function" then
                            rawset(_G, "_opendst_last_fe_ctrl_consumed", false)
                            local r = self:OnControl(cp, down, down and 1 or 0)
                            if r == true or rawget(_G, "_opendst_last_fe_ctrl_consumed") == true then
                                consumed = true
                            end
                        elseif fe ~= nil and type(fe.OnControl) == "function" then
                            if fe:OnControl(cp, down) then
                                consumed = true
                            end
                        elseif target ~= nil and target.OnControl then
                            if target:OnControl(rawget(_G, "CONTROL_ACCEPT") or 29, down) then
                                consumed = true
                            end
                        end
                    elseif button == 1001 then
                        local cs = rawget(_G, "CONTROL_SECONDARY") or 1
                        if type(self.OnControl) == "function" then
                            rawset(_G, "_opendst_last_fe_ctrl_consumed", false)
                            local r = self:OnControl(cs, down, down and 1 or 0)
                            if r == true or rawget(_G, "_opendst_last_fe_ctrl_consumed") == true then
                                consumed = true
                            end
                        elseif fe ~= nil and type(fe.OnControl) == "function" then
                            if fe:OnControl(cs, down) then
                                consumed = true
                            end
                        elseif target ~= nil and target.OnControl then
                            if target:OnControl(cs, down) then
                                consumed = true
                            end
                        end
                    elseif target ~= nil and target.OnMouseButton then
                        if target:OnMouseButton(button, down, x, y) then
                            consumed = true
                        end
                    end
                end
                return consumed
            end

            -- Preserve official EventProcessor handler chains (frontend.lua:221-222).
            if type(orig_rk) ~= "function" then
                ti.OnRawKey = function(_self, key, down)
                    if fe ~= nil and type(fe.OnRawKey) == "function" then
                        return fe:OnRawKey(key, down)
                    end
                    return false
                end
            else
                ti.OnRawKey = function(self, key, down)
                    return orig_rk(self, key, down)
                end
            end

            if type(orig_tx) ~= "function" then
                ti.OnText = function(_self, text)
                    if fe ~= nil and type(fe.OnTextInput) == "function" then
                        return fe:OnTextInput(text)
                    end
                    return false
                end
            else
                ti.OnText = function(self, text)
                    return orig_tx(self, text)
                end
            end

            if type(orig_ct) ~= "function" then
                ti.OnControl = function(_self, control, down, _analog)
                    if fe ~= nil and type(fe.OnControl) == "function" then
                        return fe:OnControl(control, down)
                    end
                    return false
                end
            else
                ti.OnControl = function(self, control, down, analog)
                    return orig_ct(self, control, down, analog)
                end
            end

            -- Register TheFrontEnd listeners onto official EventProcessor ONLY when empty
            -- (covers dedicated-mode boots where FrontEnd() didn't register on TheInput yet,
            -- without double-registering when FrontEnd() already did).
            local function has_handlers(proc, ev)
                return proc ~= nil
                    and type(proc.events) == "table"
                    and type(proc.events[ev]) == "table"
                    and next(proc.events[ev]) ~= nil
            end
            if fe ~= nil and not has_handlers(ti.onkey, "onkey") and type(ti.AddKeyHandler) == "function" then
                ti:AddKeyHandler(function(key, down)
                    if type(fe.OnRawKey) == "function" then fe:OnRawKey(key, down) end
                end)
            end
            if fe ~= nil and not has_handlers(ti.ontextinput, "text") and type(ti.AddTextInputHandler) == "function" then
                ti:AddTextInputHandler(function(text)
                    if type(fe.OnTextInput) == "function" then fe:OnTextInput(text) end
                end)
            end
        end

        -- P2-1: Spy TheFrontEnd:OnControl return value outside the one-time TheInput chain guard
        -- so re-running after FrontEnd replacement captures real scroll/control consumption.
        if fe ~= nil and type(fe.OnControl) == "function" and not fe._opendst_oc_wrapped then
            fe._opendst_oc_wrapped = true
            local orig_fe_oc = fe.OnControl
            fe.OnControl = function(self, control, down)
                local ret = orig_fe_oc(self, control, down)
                if ret then
                    rawset(_G, "_opendst_last_fe_ctrl_consumed", true)
                end
                return ret
            end
        end
    "#;
    lua.load(router_chunk).exec()?;

    // Re-bind TheFrontEnd:SetForceProcessTextInput after scripts/main.lua replaces
    // TheFrontEnd with Klei's Lua FrontEnd() instance (main.lua:327), chaining onto
    // any existing Lua method and reading EFFECTIVE textProcessorWidget AFTER orig returns (P2-03).
    if let Ok(fe) = globals.get::<Table>("TheFrontEnd") {
        let already_wrapped = fe.get::<bool>("_opendst_sfpti_wrapped").unwrap_or(false);
        if !already_wrapped {
            let orig_sfpti: Option<Function> = fe
                .get::<Value>("SetForceProcessTextInput")
                .ok()
                .and_then(|v| match v {
                    Value::Function(f) => Some(f),
                    _ => None,
                });
            let g_fe = Arc::clone(&handles.graph);
            fe.set("_opendst_sfpti_wrapped", true)?;
            fe.set(
                "SetForceProcessTextInput",
                lua.create_function(
                    move |lua, (fe_self, take_focus, widget): (Value, bool, Value)| {
                        if let Some(ref orig) = orig_sfpti {
                            orig.call::<()>((fe_self.clone(), take_focus, widget.clone()))?;
                        } else if let Value::Table(ref ft) = fe_self {
                            // Minimal fallback when Klei FrontEnd() wasn't instantiated yet.
                            let cur = ft.get::<Value>("textProcessorWidget").unwrap_or(Value::Nil);
                            if take_focus {
                                ft.set("textProcessorWidget", widget.clone())?;
                                ft.set("forceProcessText", true)?;
                            } else {
                                let same = matches!(widget, Value::Nil)
                                    || match (&widget, &cur) {
                                        (Value::Table(a), Value::Table(b)) => a == b,
                                        _ => false,
                                    };
                                if same {
                                    ft.set("textProcessorWidget", Value::Nil)?;
                                    ft.set("forceProcessText", false)?;
                                }
                            }
                        }
                        // Sync native focus strictly from EFFECTIVE textProcessorWidget after orig returns.
                        let (eff_guid, eff_widget) = match fe_self {
                            Value::Table(ref ft) => {
                                let forced = ft.get::<bool>("forceProcessText").unwrap_or(false);
                                let tp = ft.get::<Value>("textProcessorWidget").unwrap_or(Value::Nil);
                                if forced && !matches!(tp, Value::Nil) {
                                    let g_opt = if let Value::Table(ref wt) = tp {
                                        if let Ok(Value::Table(inst)) = wt.get::<Value>("inst") {
                                            extract_ui_guid(&Value::Table(inst)).ok()
                                        } else {
                                            extract_ui_guid(&Value::Table(wt.clone())).ok()
                                        }
                                    } else {
                                        None
                                    };
                                    (g_opt, tp)
                                } else {
                                    (None, Value::Nil)
                                }
                            }
                            _ => (None, Value::Nil),
                        };
                        lock_graph(&g_fe)?.focus_text_edit(eff_guid);
                        let _ = lua
                            .globals()
                            .raw_set("_opendst_active_text_edit", eff_widget);
                        Ok(())
                    },
                )?,
            )?;
        }
    }
    Ok(())
}

/// Binds `ThePlayer = Ents[player_guid]` and activates the official `PlayerHud` screen
/// bound to the spawned local character (matching `scripts/prefabs/player_common.lua:740-751`).
pub fn activate_local_player_hud(lua: &Lua, player_guid: u32) -> mlua::Result<()> {
    install_shared_client_ui_router(lua)?;
    lua.load(
        r#"
        local guid = ...
        local player = Ents[guid]
        assert(player ~= nil, "activate_local_player_hud: missing Ents[" .. tostring(guid) .. "]")
        rawset(_G, "ThePlayer", player)

        -- Instantiate real vanilla FollowCamera targeting the local player (matching scripts/main.lua + player_common.lua).
        local ok_cam, FollowCamera = pcall(require, "cameras/followcamera")
        if ok_cam and type(FollowCamera) == "table" then
            local cam = FollowCamera()
            cam:SetDefault()
            cam:SetTarget(player)
            cam:Snap()
            cam:Apply()
            rawset(_G, "TheCamera", cam)
        end

        -- Ensure TheFrontEnd ticks StartUpdatingWidget widgets (Controls, InventoryBar, Badges) during WallUpdate.
        local fe = rawget(_G, "TheFrontEnd")
        if fe ~= nil and fe.updating_widgets == nil then
            fe.updating_widgets = {}
            local orig_start = fe.StartUpdatingWidget
            local orig_stop = fe.StopUpdatingWidget
            local orig_upd = fe.Update
            fe.StartUpdatingWidget = function(self, w)
                if w ~= nil then self.updating_widgets[w] = true end
                if type(orig_start) == "function" then orig_start(self, w) end
            end
            fe.StopUpdatingWidget = function(self, w)
                if w ~= nil then self.updating_widgets[w] = nil end
                if type(orig_stop) == "function" then orig_stop(self, w) end
            end
            fe.Update = function(self, dt)
                if type(orig_upd) == "function" then orig_upd(self, dt) end
                local snap = {}
                for w in pairs(self.updating_widgets) do snap[#snap + 1] = w end
                for _, w in ipairs(snap) do
                    if self.updating_widgets[w] and w.OnUpdate ~= nil then
                        if w.inst == nil or w.inst:IsValid() then
                            pcall(w.OnUpdate, w, dt)
                        else
                            self.updating_widgets[w] = nil
                        end
                    end
                end
            end
        end

        local hud = player.HUD
        if hud == nil then
            local PlayerHud = require("screens/playerhud")
            hud = PlayerHud()
            TheFrontEnd:PushScreen(hud)
            if TheFrontEnd:GetFocusWidget() == nil and hud.SetFocus then
                hud:SetFocus()
            end
            local cam = rawget(_G, "TheCamera")
            if cam ~= nil and type(cam.SetOnUpdateFn) == "function" then
                cam:SetOnUpdateFn(function(camera)
                    if hud.UpdateClouds then pcall(hud.UpdateClouds, hud, camera) end
                    if hud.UpdateDrops then pcall(hud.UpdateDrops, hud, camera) end
                end)
            end
            hud:SetMainCharacter(player)
        end

        -- Reveal & rebuild bottom InventoryBar + CraftingMenu (Inventory:Open ran before HUD existed).
        if hud ~= nil and hud.controls ~= nil then
            if hud.controls.ShowCraftingAndInventory ~= nil then
                hud.controls:ShowCraftingAndInventory()
            end
            if hud.controls.inv ~= nil then
                hud.controls.inv.rebuild_snapping = true
                if hud.controls.inv.Rebuild ~= nil then
                    pcall(hud.controls.inv.Rebuild, hud.controls.inv)
                end
                if hud.controls.inv.Refresh ~= nil then
                    pcall(hud.controls.inv.Refresh, hud.controls.inv)
                end
                hud.controls.inv:Show()
            end
            -- Refresh Health/Hunger/Sanity badges immediately from live player components.
            if hud.controls.status ~= nil then
                local st = hud.controls.status
                if st.SetHealthPercent ~= nil and player.components ~= nil and player.components.health ~= nil then
                    pcall(st.SetHealthPercent, st, player.components.health:GetPercent())
                end
                if st.SetHungerPercent ~= nil and player.components ~= nil and player.components.hunger ~= nil then
                    pcall(st.SetHungerPercent, st, player.components.hunger:GetPercent())
                end
                if st.SetSanityPercent ~= nil and player.components ~= nil and player.components.sanity ~= nil then
                    pcall(st.SetSanityPercent, st, player.components.sanity:GetPercent())
                end
            end
        end

        -- Attach vanilla active-player & controller components (OnSetOwner ran in dedicated mode during worldgen).
        if player.components ~= nil then
            if player.components.playeractionpicker == nil then
                player:AddComponent("playeractionpicker")
            end
            if player.components.playercontroller == nil then
                player:AddComponent("playercontroller")
            end
            if player.components.strafer == nil then
                pcall(function() player:AddComponent("strafer") end)
            end
        end
        if player.player_classified ~= nil and player.player_classified.iscontrollerenabled ~= nil then
            pcall(function() player.player_classified.iscontrollerenabled:set(true) end)
        end
        if player.components ~= nil and player.components.playercontroller ~= nil then
            local pc = player.components.playercontroller
            if pc.classified == nil and player.player_classified ~= nil and pc.AttachClassified ~= nil then
                pcall(pc.AttachClassified, pc, player.player_classified)
            end
            if pc.Activate ~= nil then
                pcall(pc.Activate, pc)
            end
            if player.StartUpdatingComponent ~= nil then
                pcall(player.StartUpdatingComponent, player, pc)
            end
            if player.StartWallUpdatingComponent ~= nil then
                pcall(player.StartWallUpdatingComponent, player, pc)
            end
        end
        pcall(function() player:PushEvent("playeractivated") end)
        local w = rawget(_G, "TheWorld")
        if w ~= nil then
            pcall(function() w:PushEvent("playeractivated", player) end)
        end

        if fe ~= nil then
            -- Ensure initial fade-in completes in live hybrid client mode so IsControlsDisabled() is false.
            if type(fe.alpha) == "number" and fe.alpha > 0 then
                fe.alpha = 0
            end
            if fe.fadedir ~= nil and fe.fadedir == rawget(_G, "FADE_OUT") then
                fe.fadedir = nil
            end
        end
        return player.HUD ~= nil
        "#,
    )
    .call::<bool>(player_guid as i64)?;
    Ok(())
}

/// Updates the world-space pointer ray hit `(wx, 0, wz)` and hovered world entity GUID
/// used by `TheSim:ProjectScreenPos` and `TheSim:GetEntitiesAtScreenPoint` for vanilla
/// `TheInput:GetWorldPosition()` / `GetWorldEntityUnderMouse()`.
pub fn set_world_pointer_hit(
    lua: &Lua,
    world_x: f32,
    world_z: f32,
    hover_guid: Option<u32>,
) -> mlua::Result<()> {
    let Some(handles) = get_ui_bridge_handles(lua) else {
        return Ok(());
    };
    let mut g = lock_graph(&handles.graph)?;
    if world_x.is_finite() && world_z.is_finite() {
        g.world_mouse_pos = [world_x, 0.0, world_z];
    }
    g.world_hover_guid = hover_guid;
    Ok(())
}

/// Reads live `FollowCamera` state `(currentpos [x,y,z], heading_deg, distance)` from Lua `TheCamera`.
pub fn query_lua_camera_state(lua: &Lua) -> Option<([f32; 3], f32, f32)> {
    let cam = lua.globals().get::<Table>("TheCamera").ok()?;
    let pos_tbl = cam.get::<Table>("currentpos").ok()?;
    let x = pos_tbl.get::<f64>("x").ok()? as f32;
    let y = pos_tbl.get::<f64>("y").unwrap_or(0.0) as f32;
    let z = pos_tbl.get::<f64>("z").ok()? as f32;
    let heading = cam
        .get::<f64>("heading")
        .or_else(|_| cam.get::<f64>("headingtarget"))
        .unwrap_or(45.0) as f32;
    let distance = cam
        .get::<f64>("distance")
        .or_else(|_| cam.get::<f64>("distancetarget"))
        .unwrap_or(30.0) as f32;
    if x.is_finite() && z.is_finite() && heading.is_finite() && distance.is_finite() {
        Some(([x, y, z], heading, distance))
    } else {
        None
    }
}

/// Installs an authoritative animation clip metadata resolver `(duration_sec, num_frames)`
/// on the per-Lua-state `EntityStore` backing `AnimState`.
pub fn set_anim_clip_meta_resolver(
    lua: &Lua,
    resolver: crate::entity_store::AnimClipMetaResolver,
) -> mlua::Result<()> {
    if let Some(handles) = get_ui_bridge_handles(lua) {
        let mut store = crate::entity_store::lock_entities(&handles.entities)?;
        store.set_anim_clip_meta_resolver(resolver);
    }
    Ok(())
}

/// Ensures per-Lua-state [`UiBridgeHandles`] exist in `lua.app_data` and returns a clone.
pub fn ensure_ui_bridge_handles(
    lua: &Lua,
    entities: Arc<Mutex<EntityStore>>,
) -> UiBridgeHandles {
    if let Some(existing) = lua.app_data_ref::<UiBridgeHandles>() {
        return existing.clone();
    }
    let handles = UiBridgeHandles {
        graph: Arc::new(Mutex::new(UiWidgetGraph::with_dst_defaults())),
        queue: Arc::new(Mutex::new(UiInputQueue::new())),
        entities,
    };
    lua.set_app_data(handles.clone());
    handles
}

/// Retrieves per-Lua-state [`UiBridgeHandles`] if the UI bridge has been installed.
pub fn get_ui_bridge_handles(lua: &Lua) -> Option<UiBridgeHandles> {
    lua.app_data_ref::<UiBridgeHandles>().map(|h| h.clone())
}

/// Mirrors live `EntityStore::anim` data onto retained `UiWidgetGraph` nodes (so
/// unmodified official `scripts/widgets/uianim.lua` widgets emit `UiAnimQuad` commands).
/// Locks are acquired strictly sequentially with zero nesting.
fn sync_entity_anims(handles: &UiBridgeHandles) -> mlua::Result<()> {
    let guids: Vec<u32> = {
        let g = lock_graph(&handles.graph)?;
        g.nodes.keys().copied().collect()
    };
    if guids.is_empty() {
        return Ok(());
    }
    let snapshots = {
        let store = crate::entity_store::lock_entities(&handles.entities)?;
        let mut out = Vec::new();
        for guid in guids {
            if let Some(anim) = store.get(guid).and_then(|r| r.anim.as_ref()) {
                let overrides = anim
                    .override_symbols
                    .iter()
                    .map(|(sym, (bld, ov))| (sym.clone(), bld.clone(), ov.clone()))
                    .collect();
                let hidden_symbols: Vec<String> = anim.hidden_symbols.iter().cloned().collect();
                let hidden_layers: Vec<String> = anim.hidden_layers.iter().cloned().collect();
                out.push((
                    guid,
                    anim.bank.clone(),
                    anim.build.clone(),
                    anim.current_anim.clone(),
                    anim.time_sec,
                    anim.percent,
                    anim.looping,
                    anim.mult_colour,
                    anim.add_colour,
                    anim.facing,
                    anim.scale,
                    anim.delta_time_mult,
                    anim.done,
                    overrides,
                    hidden_symbols,
                    hidden_layers,
                ));
            }
        }
        out
    };
    if snapshots.is_empty() {
        return Ok(());
    }
    let mut g = lock_graph(&handles.graph)?;
    for (
        guid,
        bank,
        build,
        anim,
        time_sec,
        percent,
        looping,
        mult_colour,
        add_colour,
        facing,
        scale,
        delta_time_mult,
        done,
        overrides,
        hidden_symbols,
        hidden_layers,
    ) in snapshots
    {
        g.sync_entity_anim(
            guid,
            bank,
            build,
            anim,
            time_sec,
            percent,
            looping,
            mult_colour,
            add_colour,
            facing,
            scale,
            delta_time_mult,
            done,
            overrides,
            hidden_symbols,
            hidden_layers,
        );
    }
    Ok(())
}

/// Exports the retained UI draw list for viewport `(vp_w, vp_h)`, syncing live
/// `EntityStore::anim` state for official `UIAnim` widgets first.
pub fn export_ui_draw_list(lua: &Lua, vp_w: f32, vp_h: f32) -> mlua::Result<UiDrawList> {
    let Some(handles) = get_ui_bridge_handles(lua) else {
        return Ok(UiDrawList {
            viewport: [vp_w, vp_h],
            commands: Vec::new(),
        });
    };
    sync_entity_anims(&handles)?;
    let mut g = lock_graph(&handles.graph)?;
    if vp_w.is_finite() && vp_h.is_finite() && vp_w > 0.0 && vp_h > 0.0 {
        g.viewport = [vp_w, vp_h];
    }
    Ok(g.build_draw_list(vp_w, vp_h))
}

/// Performs screen-space pointer hit-testing against the live `UiWidgetGraph`.
pub fn hit_test_ui(lua: &Lua, vp_w: f32, vp_h: f32, px: f32, py: f32) -> mlua::Result<Option<u32>> {
    let Some(handles) = get_ui_bridge_handles(lua) else {
        return Ok(None);
    };
    let g = lock_graph(&handles.graph)?;
    Ok(g.hit_test(vp_w, vp_h, px, py))
}

/// Applies `event` to the live `UiWidgetGraph` using its active viewport (default `1280x720`),
/// releases all mutex locks, and dispatches Lua `TheInput` / `TheFrontEnd` callbacks.
pub fn dispatch_ui_input(lua: &Lua, event: UiInputEvent) -> mlua::Result<Option<u32>> {
    let Some(handles) = get_ui_bridge_handles(lua) else {
        return Ok(None);
    };
    let defer_to_lua = event_deferred_to_lua(lua, &event);
    ensure_the_input_hit_test(lua, &handles.graph)?;
    let hit = {
        let mut g = lock_graph(&handles.graph)?;
        let [vp_w, vp_h] = g.viewport;
        apply_event_to_graph(&mut g, &event, vp_w, vp_h, !defer_to_lua)
    };
    invoke_lua_input_callback(lua, &event, hit)?;
    Ok(hit)
}

/// Applies `event` to the live `UiWidgetGraph` for explicit viewport `(vp_w, vp_h)`,
/// releases all mutex locks, and dispatches Lua `TheInput` / `TheFrontEnd` callbacks.
pub fn dispatch_ui_input_with_viewport(
    lua: &Lua,
    vp_w: f32,
    vp_h: f32,
    event: UiInputEvent,
) -> mlua::Result<Option<u32>> {
    Ok(dispatch_ui_input_with_outcome(lua, vp_w, vp_h, event)?.hit)
}

/// Dispatches `event` returning hit target, Lua consumption flag, and before/after capture state (P1-03).
pub fn dispatch_ui_input_with_outcome(
    lua: &Lua,
    vp_w: f32,
    vp_h: f32,
    event: UiInputEvent,
) -> mlua::Result<UiDispatchOutcome> {
    let Some(handles) = get_ui_bridge_handles(lua) else {
        return Ok(UiDispatchOutcome::default());
    };
    let defer_to_lua = event_deferred_to_lua(lua, &event);
    ensure_the_input_hit_test(lua, &handles.graph)?;
    let hit = {
        let mut g = lock_graph(&handles.graph)?;
        if vp_w.is_finite() && vp_h.is_finite() && vp_w > 0.0 && vp_h > 0.0 {
            g.viewport = [vp_w, vp_h];
        }
        apply_event_to_graph(&mut g, &event, vp_w, vp_h, !defer_to_lua)
    };
    let capture_before = query_ui_capture_state(lua);
    let te_focused_before = capture_before.captures_keyboard;
    // Track live digital/analog key, mouse button, and CONTROL_* state for TheSim:GetDigitalControl /
    // GetAnalogControl / IsKeyDown / GetMouseButtonState (used directly by vanilla PlayerController).
    let mapped_controls: &'static [i32] = match &event {
        UiInputEvent::Key { key, .. } => key_to_dst_controls(*key),
        _ => &[],
    };
    {
        let mut g = lock_graph(&handles.graph)?;
        match &event {
            UiInputEvent::Key { key, down } => {
                if *down {
                    g.keys_down.insert(*key);
                } else {
                    g.keys_down.remove(key);
                }
                if te_focused_before {
                    clear_gameplay_controls(&mut g.controls_down);
                } else {
                    for &c in mapped_controls {
                        if *down {
                            g.controls_down.insert(c, 1.0);
                        } else {
                            g.controls_down.remove(&c);
                        }
                    }
                }
            }
            UiInputEvent::MouseButton { button, down, .. } => {
                if *down {
                    g.mouse_buttons_down.insert(*button);
                } else {
                    g.mouse_buttons_down.remove(button);
                }
                let ctrl = match *button {
                    1000 => Some(0_i32), // CONTROL_PRIMARY
                    1001 => Some(1_i32), // CONTROL_SECONDARY
                    _ => None,
                };
                if let Some(c) = ctrl {
                    if *down {
                        g.controls_down.insert(c, 1.0);
                    } else {
                        g.controls_down.remove(&c);
                    }
                }
            }
            _ => {}
        }
    }
    let consumed = invoke_lua_input_callback(lua, &event, hit)?;
    // Shared production Enter -> CONTROL_ACCEPT (29) and Escape -> CONTROL_CANCEL (30)
    // translation used identically by BOTH --hybrid-live window input AND --verify-ui-e2e
    // when a TextEdit is active (P2-2).
    let mut ctrl_consumed = false;
    if let UiInputEvent::Key { key, down } = &event {
        if te_focused_before && *key == KEY_ENTER {
            let ctrl_accept: i32 = lua
                .globals()
                .get::<i32>("CONTROL_ACCEPT")
                .unwrap_or(29);
            ctrl_consumed = invoke_lua_input_callback(
                lua,
                &UiInputEvent::Control {
                    control: ctrl_accept,
                    down: *down,
                },
                hit,
            )?;
        } else if te_focused_before && *key == KEY_ESCAPE {
            let ctrl_cancel: i32 = lua
                .globals()
                .get::<i32>("CONTROL_CANCEL")
                .unwrap_or(30);
            ctrl_consumed = invoke_lua_input_callback(
                lua,
                &UiInputEvent::Control {
                    control: ctrl_cancel,
                    down: *down,
                },
                hit,
            )?;
            // Synchronize native focus strictly from resulting Lua editing state.
            if !*down && !lua_has_editing_text_widget(lua) {
                lock_graph(&handles.graph)?.focus_text_edit(None);
                let _ = lua.globals().raw_set("_opendst_active_text_edit", Value::Nil);
            }
        } else if !te_focused_before && !consumed && !mapped_controls.is_empty() {
            for &c in mapped_controls {
                if invoke_lua_input_callback(
                    lua,
                    &UiInputEvent::Control {
                        control: c,
                        down: *down,
                    },
                    hit,
                )? {
                    ctrl_consumed = true;
                }
            }
        }
    } else if let UiInputEvent::Scroll { delta_y } = &event {
        if !consumed && delta_y.is_finite() && delta_y.abs() > f32::EPSILON {
            // Unconsumed world wheel scroll maps to CONTROL_ZOOM_IN (9) / CONTROL_ZOOM_OUT (10)
            // and nudges FollowCamera directly since wheel events are single-frame impulses.
            let zoom_in = *delta_y > 0.0;
            let zoom_ctrl = if zoom_in { 9_i32 } else { 10_i32 };
            let _ = invoke_lua_input_callback(
                lua,
                &UiInputEvent::Control {
                    control: zoom_ctrl,
                    down: true,
                },
                hit,
            )?;
            let _ = invoke_lua_input_callback(
                lua,
                &UiInputEvent::Control {
                    control: zoom_ctrl,
                    down: false,
                },
                hit,
            )?;
            let _ = lua.load(
                r#"
                local zin = ...
                local cam = rawget(_G, "TheCamera")
                if cam ~= nil and type(cam.CanControl) == "function" and cam:CanControl() then
                    if zin and type(cam.ZoomIn) == "function" then
                        cam:ZoomIn()
                    elseif (not zin) and type(cam.ZoomOut) == "function" then
                        cam:ZoomOut()
                    end
                end
                "#,
            ).call::<()>(zoom_in);
        }
    }
    let capture_after = query_ui_capture_state(lua);
    if capture_after.captures_keyboard {
        if let Ok(mut g) = lock_graph(&handles.graph) {
            clear_gameplay_controls(&mut g.controls_down);
        }
    }
    Ok(UiDispatchOutcome {
        hit,
        consumed: consumed || ctrl_consumed,
        capture_before,
        capture_after,
    })
}

fn key_to_dst_controls(key: i32) -> &'static [i32] {
    match key {
        119 | 273 => &[5],      // W / Up -> CONTROL_MOVE_UP
        115 | 274 => &[6],      // S / Down -> CONTROL_MOVE_DOWN
        97 | 276 => &[7],       // A / Left -> CONTROL_MOVE_LEFT
        100 | 275 => &[8],      // D / Right -> CONTROL_MOVE_RIGHT
        32 => &[4],             // Space -> CONTROL_ACTION
        102 => &[2],            // F -> CONTROL_ATTACK
        113 => &[11],           // Q -> CONTROL_ROTATE_LEFT
        101 => &[12],           // E -> CONTROL_ROTATE_RIGHT
        9 => &[14],             // Tab -> CONTROL_MAP
        308 | 307 => &[38],     // Alt -> CONTROL_FORCE_INSPECT
        306 | 305 => &[39],     // Ctrl -> CONTROL_FORCE_ATTACK
        304 | 303 => &[40, 41], // Shift -> CONTROL_FORCE_TRADE / CONTROL_FORCE_STACK
        49 => &[15],            // 1..0 -> CONTROL_INV_1..10
        50 => &[16],
        51 => &[17],
        52 => &[18],
        53 => &[19],
        54 => &[20],
        55 => &[21],
        56 => &[22],
        57 => &[23],
        48 => &[24],
        _ => &[],
    }
}

fn clear_gameplay_controls(controls: &mut HashMap<i32, f32>) {
    for c in [2, 4, 5, 6, 7, 8, 11, 12] {
        controls.remove(&c);
    }
}

fn ensure_the_input_hit_test(lua: &Lua, graph: &Arc<Mutex<UiWidgetGraph>>) -> mlua::Result<()> {
    let Ok(input) = lua.globals().get::<Table>("TheInput") else {
        return Ok(());
    };
    if !matches!(input.get::<Value>("HitTest")?, Value::Function(_)) {
        let g = Arc::clone(graph);
        input.set(
            "HitTest",
            lua.create_function(move |_, (_self, vp_w, vp_h, x, y): (Value, f64, f64, f64, f64)| {
                let (Some(w), Some(h), Some(x), Some(y)) = (
                    finite_f32_opt(vp_w),
                    finite_f32_opt(vp_h),
                    finite_f32_opt(x),
                    finite_f32_opt(y),
                ) else {
                    return Ok(None::<u32>);
                };
                Ok(lock_graph(&g)?.hit_test(w, h, x, y))
            })?,
        )?;
    }
    if !matches!(input.get::<Value>("GetMousePos")?, Value::Function(_)) {
        let g = Arc::clone(graph);
        input.set(
            "GetMousePos",
            lua.create_function(move |_, _self: Value| {
                let [x, y] = lock_graph(&g)?.mouse_pos;
                Ok((x as f64, y as f64))
            })?,
        )?;
    }
    Ok(())
}

fn lock_graph(g: &Arc<Mutex<UiWidgetGraph>>) -> mlua::Result<MutexGuard<'_, UiWidgetGraph>> {
    g.lock()
        .map_err(|_| mlua::Error::runtime("UiWidgetGraph mutex poisoned"))
}

fn lock_queue(q: &Arc<Mutex<UiInputQueue>>) -> mlua::Result<MutexGuard<'_, UiInputQueue>> {
    q.lock()
        .map_err(|_| mlua::Error::runtime("UiInputQueue mutex poisoned"))
}

fn extract_ui_guid(val: &Value) -> mlua::Result<u32> {
    if let Ok(g) = extract_guid(val) {
        return Ok(g);
    }
    if let Value::Table(t) = val {
        if let Ok(g) = t.raw_get::<i64>("guid") {
            if g > 0 && g <= u32::MAX as i64 {
                return Ok(g as u32);
            }
        }
    }
    Err(mlua::Error::runtime(
        "expected UI widget table with positive numeric _guid/GUID/guid",
    ))
}

fn get_or_create_global_table(lua: &Lua, name: &str) -> mlua::Result<Table> {
    let globals = lua.globals();
    match globals.get::<Value>(name)? {
        Value::Table(t) => Ok(t),
        _ => {
            let t = lua.create_table()?;
            globals.set(name, t.clone())?;
            Ok(t)
        }
    }
}

/// Installs the retained UI bridge (`TextEditWidget`, `UIAnim`, `FontManager`,
/// `TheFrontEnd`, and `TheInput`) bound to a per-world `graph` with an internal
/// [`UiInputQueue`].
pub fn install_ui_widget_bridge(
    lua: &Lua,
    graph: Arc<Mutex<UiWidgetGraph>>,
) -> mlua::Result<Arc<Mutex<UiInputQueue>>> {
    let queue = Arc::new(Mutex::new(UiInputQueue::new()));
    install_ui_widget_bridge_with_queue(lua, graph, Arc::clone(&queue))?;
    Ok(queue)
}

/// Installs the retained UI bridge bound to explicit per-world `graph` and `queue` handles.
///
/// Mutex locks are never held across Lua callback invocations to prevent deadlocks.
pub fn install_ui_widget_bridge_with_queue(
    lua: &Lua,
    graph: Arc<Mutex<UiWidgetGraph>>,
    queue: Arc<Mutex<UiInputQueue>>,
) -> mlua::Result<()> {
    install_text_edit_bridge(lua, &graph)?;
    install_ui_anim_bridge(lua, &graph)?;
    install_font_manager_bridge(lua, &graph)?;
    install_frontend_bridge(lua, &graph)?;
    install_input_bridge(lua, &graph, &queue)?;
    Ok(())
}

fn install_text_edit_bridge(lua: &Lua, graph: &Arc<Mutex<UiWidgetGraph>>) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "TextEditWidget")?;

    {
        let g = Arc::clone(graph);
        proto.set(
            "SetString",
            lua.create_function(move |_, (self_val, s): (Value, Option<String>)| {
                let guid = extract_ui_guid(&self_val)?;
                let text = s.unwrap_or_default();
                let mut guard = lock_graph(&g)?;
                let Some(node) = guard.get_mut(guid) else {
                    return Ok(());
                };
                node.text_edit
                    .get_or_insert_with(TextEditWidgetNode::default)
                    .set_text(&text);
                if let Some(t) = node.text.as_mut() {
                    t.text = text;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "GetString",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_ui_guid(&self_val)?;
                let guard = lock_graph(&g)?;
                Ok(guard
                    .get(guid)
                    .and_then(|n| n.text_edit.as_ref())
                    .map(|te| te.text.clone())
                    .unwrap_or_default())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "GetLineEditString",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_ui_guid(&self_val)?;
                let guard = lock_graph(&g)?;
                Ok(guard
                    .get(guid)
                    .and_then(|n| n.text_edit.as_ref())
                    .map(|te| te.text.clone())
                    .unwrap_or_default())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "IsEditing",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_ui_guid(&self_val)?;
                let guard = lock_graph(&g)?;
                Ok(guard
                    .get(guid)
                    .and_then(|n| n.text_edit.as_ref())
                    .is_some_and(|te| te.editing))
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetEditing",
            lua.create_function(move |_, (self_val, editing): (Value, bool)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                    .text_edit
                    .get_or_insert_with(TextEditWidgetNode::default);
                if editing {
                    guard.focus_text_edit(Some(guid));
                } else if guard.focused_text_edit == Some(guid) {
                    guard.focus_text_edit(None);
                } else if let Some(te) = guard.get_mut(guid).and_then(|n| n.text_edit.as_mut()) {
                    te.editing = false;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetTextLengthLimit",
            lua.create_function(move |_, (self_val, limit): (Value, i64)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                let te = __node
                    .text_edit
                    .get_or_insert_with(TextEditWidgetNode::default);
                te.max_length = limit.max(0) as usize;
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetAllowNewLine",
            lua.create_function(move |_, (self_val, allow): (Value, bool)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                    .text_edit
                    .get_or_insert_with(TextEditWidgetNode::default)
                    .allow_newline = allow;
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetAllowNewline",
            lua.create_function(move |_, (self_val, allow): (Value, bool)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                    .text_edit
                    .get_or_insert_with(TextEditWidgetNode::default)
                    .allow_newline = allow;
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetForceEdit",
            lua.create_function(move |_, (self_val, force): (Value, bool)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                    .text_edit
                    .get_or_insert_with(TextEditWidgetNode::default)
                    .force_edit = force;
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetForceUpperCase",
            lua.create_function(move |_, (self_val, force): (Value, bool)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                    .text_edit
                    .get_or_insert_with(TextEditWidgetNode::default)
                    .force_upper_case = force;
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetPassword",
            lua.create_function(move |_, (self_val, masked): (Value, bool)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                    .text_edit
                    .get_or_insert_with(TextEditWidgetNode::default)
                    .password_mask = masked;
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetTextPassFilter",
            lua.create_function(move |_, (self_val, filter): (Value, Option<String>)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                    .text_edit
                    .get_or_insert_with(TextEditWidgetNode::default)
                    .pass_filter = filter;
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetPassFilter",
            lua.create_function(move |_, (self_val, filter): (Value, Option<String>)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                    .text_edit
                    .get_or_insert_with(TextEditWidgetNode::default)
                    .pass_filter = filter;
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "OnTextInput",
            lua.create_function(move |_, (self_val, text): (Value, String)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(false); };
                let mut accepted = false;
                {
                    let te = __node
                        .text_edit
                        .get_or_insert_with(TextEditWidgetNode::default);
                    for ch in text.chars() {
                        accepted |= te.handle_char(ch);
                    }
                }
                sync_text_edit_to_text_node(&mut guard, guid);
                Ok(accepted)
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "OnKeyDown",
            lua.create_function(move |lua, (self_val, key): (Value, i32)| {
                let guid = extract_ui_guid(&self_val)?;
                let lua_handles_enter = lua
                    .globals()
                    .get::<Table>("TheInput")
                    .ok()
                    .and_then(|ti| ti.get::<Value>("OnControl").ok())
                    .is_some_and(|v| matches!(v, Value::Function(_)));
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(false); };
                let mut handled = false;
                let mut clear_focus = false;
                {
                    let te = __node
                        .text_edit
                        .get_or_insert_with(TextEditWidgetNode::default);
                    if key == KEY_BACKSPACE {
                        handled = te.handle_backspace();
                    } else if key == KEY_ENTER {
                        // When the shared production input router dispatches CONTROL_ACCEPT to Lua,
                        // let Lua's TextEdit:OnControl(CONTROL_ACCEPT, false) commit via OnProcess().
                        if lua_handles_enter && !te.allow_newline {
                            handled = true;
                        } else {
                            handled = te.handle_enter();
                            if !te.editing {
                                clear_focus = true;
                            }
                        }
                    } else if key == KEY_ESCAPE {
                        // P2-2: Defer Escape to official CONTROL_CANCEL when the shared router handles it
                        // so Lua TextEdit:SetEditing(false) runs cleanly before native focus clears.
                        if lua_handles_enter {
                            handled = true;
                        } else {
                            te.editing = false;
                            clear_focus = true;
                            handled = true;
                        }
                    }
                }
                sync_text_edit_to_text_node(&mut guard, guid);
                if clear_focus && guard.focused_text_edit == Some(guid) {
                    guard.focused_text_edit = None;
                }
                Ok(handled)
            })?,
        )?;
    }
    proto.set(
        "OnKeyUp",
        lua.create_function(|_, (_self, _key): (Value, i32)| Ok(false))?,
    )?;
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetEditCursorPos",
            lua.create_function(move |_, (self_val, pos): (Value, i64)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                let te = __node
                    .text_edit
                    .get_or_insert_with(TextEditWidgetNode::default);
                let byte_idx = te
                    .text
                    .char_indices()
                    .nth(pos.max(0) as usize)
                    .map(|(i, _)| i)
                    .unwrap_or(te.text.len());
                te.set_cursor_pos(byte_idx);
                Ok(())
            })?,
        )?;
    }
    proto.set(
        "EnableScrollEditWindow",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;
    proto.set(
        "ShowEditCursor",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;
    proto.set(
        "SetEditCursorColour",
        lua.create_function(|_, _args: MultiValue| Ok(()))?,
    )?;
    proto.set(
        "HasOverflow",
        lua.create_function(|_, _self: Value| Ok(false))?,
    )?;
    {
        let g = Arc::clone(graph);
        proto.set(
            "GetCursorPos",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_ui_guid(&self_val)?;
                let guard = lock_graph(&g)?;
                Ok(guard
                    .get(guid)
                    .and_then(|n| n.text_edit.as_ref())
                    .map(|te| {
                        te.text[..te.cursor_pos.min(te.text.len())]
                            .chars()
                            .count() as i64
                    })
                    .unwrap_or(0))
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "GetEditCursorPos",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_ui_guid(&self_val)?;
                let guard = lock_graph(&g)?;
                Ok(guard
                    .get(guid)
                    .and_then(|n| n.text_edit.as_ref())
                    .map(|te| {
                        te.text[..te.cursor_pos.min(te.text.len())]
                            .chars()
                            .count() as i64
                    })
                    .unwrap_or(0))
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "GetCursorPoint",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_ui_guid(&self_val)?;
                let guard = lock_graph(&g)?;
                let Some(n) = guard.get(guid) else {
                    return Ok((0.0_f64, 0.0_f64));
                };
                let (text, cursor_byte) = if let Some(te) = n.text_edit.as_ref() {
                    (te.display_text(), te.cursor_pos)
                } else if let Some(t) = n.text.as_ref() {
                    (t.text.clone(), t.text.len())
                } else {
                    return Ok((0.0_f64, 0.0_f64));
                };
                let t = n.text.as_ref();
                let (cx, cy) = compute_text_cursor_local_xy(
                    &text,
                    cursor_byte,
                    t.map(|t| t.size_pt).unwrap_or(24.0),
                    t.and_then(|t| t.region_size),
                    t.map(|t| t.h_align).unwrap_or(0),
                    t.map(|t| t.v_align).unwrap_or(0),
                    t.is_some_and(|t| t.enable_word_wrap),
                );
                Ok((cx as f64, cy as f64))
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "GetCursorAtLocalPoint",
            lua.create_function(move |_, (self_val, lx, ly): (Value, Option<f64>, Option<f64>)| {
                let guid = extract_ui_guid(&self_val)?;
                let guard = lock_graph(&g)?;
                let Some(n) = guard.get(guid) else {
                    return Ok(0_i64);
                };
                let text = n
                    .text_edit
                    .as_ref()
                    .map(|te| te.display_text())
                    .or_else(|| n.text.as_ref().map(|t| t.text.clone()))
                    .unwrap_or_default();
                let t = n.text.as_ref();
                let idx = compute_text_cursor_at_local_point(
                    &text,
                    t.map(|t| t.size_pt).unwrap_or(24.0),
                    t.and_then(|t| t.region_size),
                    t.map(|t| t.h_align).unwrap_or(0),
                    t.map(|t| t.v_align).unwrap_or(0),
                    t.is_some_and(|t| t.enable_word_wrap),
                    lx.unwrap_or(0.0) as f32,
                    ly.unwrap_or(0.0) as f32,
                );
                Ok(idx as i64)
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "HandleBackspace",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(false); };
                Ok(__node
                    .text_edit
                    .get_or_insert_with(TextEditWidgetNode::default)
                    .handle_backspace())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "HandleEnter",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(false); };
                let handled = __node
                    .text_edit
                    .get_or_insert_with(TextEditWidgetNode::default)
                    .handle_enter();
                if guard
                    .get(guid)
                    .and_then(|n| n.text_edit.as_ref())
                    .is_some_and(|te| !te.editing)
                    && guard.focused_text_edit == Some(guid)
                {
                    guard.focused_text_edit = None;
                }
                Ok(handled)
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "GetCursorPos",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_ui_guid(&self_val)?;
                let guard = lock_graph(&g)?;
                Ok(guard
                    .get(guid)
                    .and_then(|n| n.text_edit.as_ref())
                    .map(|te| {
                        te.text[..te.cursor_pos.min(te.text.len())]
                            .chars()
                            .count() as i64
                    })
                    .unwrap_or(0))
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "GetEditCursorPos",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_ui_guid(&self_val)?;
                let guard = lock_graph(&g)?;
                Ok(guard
                    .get(guid)
                    .and_then(|n| n.text_edit.as_ref())
                    .map(|te| {
                        te.text[..te.cursor_pos.min(te.text.len())]
                            .chars()
                            .count() as i64
                    })
                    .unwrap_or(0))
            })?,
        )?;
    }

    Ok(())
}

fn install_ui_anim_bridge(lua: &Lua, graph: &Arc<Mutex<UiWidgetGraph>>) -> mlua::Result<()> {
    let (proto, _) = install_class_table(lua, "UIAnim")?;

    {
        let g = Arc::clone(graph);
        proto.set(
            "SetBank",
            lua.create_function(move |_, (self_val, bank): (Value, String)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                    .ui_anim
                    .get_or_insert_with(UiAnimNode::default)
                    .bank = bank;
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetBuild",
            lua.create_function(move |_, (self_val, build): (Value, String)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                    .ui_anim
                    .get_or_insert_with(UiAnimNode::default)
                    .build = build;
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "PlayAnimation",
            lua.create_function(
                move |_, (self_val, anim, looping): (Value, String, Option<bool>)| {
                    let guid = extract_ui_guid(&self_val)?;
                    let mut guard = lock_graph(&g)?;
                    let Some(rec) = guard.get_mut(guid) else {
                        return Ok(());
                    };
                    let node = rec.ui_anim.get_or_insert_with(UiAnimNode::default);
                    node.anim = anim;
                    node.looping = looping.unwrap_or(false);
                    node.time_sec = 0.0;
                    node.percent = None;
                    node.done = false;
                    node.queue.clear();
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetTime",
            lua.create_function(move |_, (self_val, time_sec): (Value, f64)| {
                let guid = extract_ui_guid(&self_val)?;
                let Some(t) = finite_f32_opt(time_sec) else {
                    return Ok(());
                };
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                let anim = __node.ui_anim.get_or_insert_with(UiAnimNode::default);
                anim.time_sec = t.max(0.0);
                anim.percent = None;
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetMultColour",
            lua.create_function(
                move |_, (self_val, r, gr, b, a): (Value, f64, f64, f64, Option<f64>)| {
                    let guid = extract_ui_guid(&self_val)?;
                    let (Some(r), Some(gr), Some(b), Some(a)) = (
                        finite_f32_opt(r),
                        finite_f32_opt(gr),
                        finite_f32_opt(b),
                        finite_f32_opt(a.unwrap_or(1.0)),
                    ) else {
                        return Ok(());
                    };
                    let mut guard = lock_graph(&g)?;
                    let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                        .ui_anim
                        .get_or_insert_with(UiAnimNode::default)
                        .mult_colour = [r, gr, b, a];
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "OverrideSymbol",
            lua.create_function(
                move |_, (self_val, symbol, build, override_sym): (Value, String, String, String)| {
                    let guid = extract_ui_guid(&self_val)?;
                    let mut guard = lock_graph(&g)?;
                    let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                        .ui_anim
                        .get_or_insert_with(UiAnimNode::default)
                        .override_symbol(symbol, build, override_sym);
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "ClearOverrideSymbol",
            lua.create_function(move |_, (self_val, symbol): (Value, String)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                    .ui_anim
                    .get_or_insert_with(UiAnimNode::default)
                    .clear_override_symbol(&symbol);
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetScissor",
            lua.create_function(move |_, (self_val, x, y, w, h): (Value, f64, f64, f64, f64)| {
                let guid = extract_ui_guid(&self_val)?;
                let (Some(x), Some(y), Some(w), Some(h)) = (
                    finite_f32_opt(x),
                    finite_f32_opt(y),
                    finite_f32_opt(w),
                    finite_f32_opt(h),
                ) else {
                    return Ok(());
                };
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                    .ui_anim
                    .get_or_insert_with(UiAnimNode::default)
                    .scissor = Some(ScissorRect::new(x, y, w, h).to_array());
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetSize",
            lua.create_function(move |_, (self_val, w, h): (Value, f64, f64)| {
                let guid = extract_ui_guid(&self_val)?;
                let (Some(w), Some(h)) = (finite_f32_opt(w), finite_f32_opt(h)) else {
                    return Ok(());
                };
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                    .ui_anim
                    .get_or_insert_with(UiAnimNode::default)
                    .size = [w.max(0.0), h.max(0.0)];
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetClickable",
            lua.create_function(move |_, (self_val, clickable): (Value, bool)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                    .ui_anim
                    .get_or_insert_with(UiAnimNode::default)
                    .clickable = clickable;
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "PushAnimation",
            lua.create_function(
                move |_, (self_val, anim, looping): (Value, String, Option<bool>)| {
                    let guid = extract_ui_guid(&self_val)?;
                    let mut guard = lock_graph(&g)?;
                    let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                        .ui_anim
                        .get_or_insert_with(UiAnimNode::default)
                        .queue
                        .push((anim, looping.unwrap_or(false)));
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetPercent",
            lua.create_function(move |_, (self_val, anim, pct): (Value, String, f64)| {
                let guid = extract_ui_guid(&self_val)?;
                let Some(p) = finite_f32_opt(pct) else {
                    return Ok(());
                };
                let mut guard = lock_graph(&g)?;
                let Some(rec) = guard.get_mut(guid) else {
                    return Ok(());
                };
                let node = rec.ui_anim.get_or_insert_with(UiAnimNode::default);
                node.anim = anim;
                let clamped = p.clamp(0.0, 1.0);
                node.percent = Some(clamped);
                node.time_sec = clamped;
                node.looping = false;
                node.done = clamped >= 1.0;
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetDeltaTimeMultiplier",
            lua.create_function(move |_, (self_val, mult): (Value, f64)| {
                let guid = extract_ui_guid(&self_val)?;
                let Some(m) = finite_f32_opt(mult) else {
                    return Ok(());
                };
                let mut guard = lock_graph(&g)?;
                let Some(rec) = guard.get_mut(guid) else {
                    return Ok(());
                };
                rec.ui_anim
                    .get_or_insert_with(UiAnimNode::default)
                    .delta_time_mult = m.max(0.0);
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetAddColour",
            lua.create_function(
                move |_, (self_val, r, gr, b, a): (Value, f64, f64, f64, Option<f64>)| {
                    let guid = extract_ui_guid(&self_val)?;
                    let (Some(r), Some(gr), Some(b), Some(a)) = (
                        finite_f32_opt(r),
                        finite_f32_opt(gr),
                        finite_f32_opt(b),
                        finite_f32_opt(a.unwrap_or(0.0)),
                    ) else {
                        return Ok(());
                    };
                    let mut guard = lock_graph(&g)?;
                    let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                        .ui_anim
                        .get_or_insert_with(UiAnimNode::default)
                        .add_colour = [r, gr, b, a];
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetFacing",
            lua.create_function(move |_, (self_val, facing): (Value, i32)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                    .ui_anim
                    .get_or_insert_with(UiAnimNode::default)
                    .facing = facing;
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetScale",
            lua.create_function(
                move |_, (self_val, sx, sy, sz): (Value, f64, Option<f64>, Option<f64>)| {
                    let guid = extract_ui_guid(&self_val)?;
                    let (Some(sx), Some(sy), Some(sz)) = (
                        finite_f32_opt(sx),
                        finite_f32_opt(sy.unwrap_or(sx)),
                        finite_f32_opt(sz.unwrap_or(sx)),
                    ) else {
                        return Ok(());
                    };
                    let mut guard = lock_graph(&g)?;
                    let Some(__node) = guard.get_mut(guid) else { return Ok(()); };
                __node
                        .ui_anim
                        .get_or_insert_with(UiAnimNode::default)
                        .scale = [sx, sy, sz];
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "GetCurrentFacing",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_ui_guid(&self_val)?;
                let guard = lock_graph(&g)?;
                Ok(guard
                    .get(guid)
                    .and_then(|n| n.ui_anim.as_ref())
                    .map(|a| a.facing)
                    .unwrap_or(0))
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "IsDone",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_ui_guid(&self_val)?;
                let guard = lock_graph(&g)?;
                Ok(guard
                    .get(guid)
                    .and_then(|n| n.ui_anim.as_ref())
                    .is_some_and(|a| a.done))
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "AnimDone",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_ui_guid(&self_val)?;
                let guard = lock_graph(&g)?;
                Ok(guard
                    .get(guid)
                    .and_then(|n| n.ui_anim.as_ref())
                    .is_some_and(|a| a.done))
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "IsCurrentAnimation",
            lua.create_function(move |_, (self_val, anim): (Value, String)| {
                let guid = extract_ui_guid(&self_val)?;
                let guard = lock_graph(&g)?;
                Ok(guard
                    .get(guid)
                    .and_then(|n| n.ui_anim.as_ref())
                    .is_some_and(|a| a.anim == anim))
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "GetVisualBB",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_ui_guid(&self_val)?;
                let [w, h] = lock_graph(&g)?
                    .get(guid)
                    .and_then(|n| n.ui_anim.as_ref())
                    .map(|a| a.size)
                    .unwrap_or([0.0, 0.0]);
                let hw = (w * 0.5) as f64;
                let hh = (h * 0.5) as f64;
                Ok((-hw, -hh, hw, hh))
            })?,
        )?;
    }
    // Official widgets/screens (PlayerHud, Leafcanopy, Controls, Badges) UIAnim shader/meta methods.
    for noop_method in [
        "SetDefaultEffectHandle",
        "SetBloomEffectHandle",
        "SetUILightParams",
        "UseColourCube",
        "SetWorldSpaceAmbientLightPos",
        "SetForceSinglePass",
        "SetRayTestOnBB",
        "SetSkin",
        "SetSymbolMultColour",
        "AnimateWhilePaused",
        "MakeFacingDirty",
    ] {
        proto.set(noop_method, lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "Hide",
            lua.create_function(move |_, (self_val, layer): (Value, String)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                if let Some(rec) = guard.get_mut(guid) {
                    let node = rec.ui_anim.get_or_insert_with(UiAnimNode::default);
                    if !node.hidden_layers.iter().any(|l| l == &layer) {
                        node.hidden_layers.push(layer);
                    }
                }
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "Show",
            lua.create_function(move |_, (self_val, layer): (Value, String)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                if let Some(node) = guard.get_mut(guid).and_then(|n| n.ui_anim.as_mut()) {
                    node.hidden_layers.retain(|l| l != &layer);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "HideSymbol",
            lua.create_function(move |_, (self_val, sym): (Value, String)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                if let Some(rec) = guard.get_mut(guid) {
                    let node = rec.ui_anim.get_or_insert_with(UiAnimNode::default);
                    if !node.hidden_symbols.iter().any(|s| s == &sym) {
                        node.hidden_symbols.push(sym);
                    }
                }
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "ShowSymbol",
            lua.create_function(move |_, (self_val, sym): (Value, String)| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                if let Some(node) = guard.get_mut(guid).and_then(|n| n.ui_anim.as_mut()) {
                    node.hidden_symbols.retain(|s| s != &sym);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "SetBankAndPlayAnimation",
            lua.create_function(
                move |_, (self_val, bank, anim, looping): (Value, String, String, Option<bool>)| {
                    let guid = extract_ui_guid(&self_val)?;
                    let mut guard = lock_graph(&g)?;
                    let Some(rec) = guard.get_mut(guid) else {
                        return Ok(());
                    };
                    let node = rec.ui_anim.get_or_insert_with(UiAnimNode::default);
                    node.bank = bank;
                    node.anim = anim;
                    node.looping = looping.unwrap_or(false);
                    node.time_sec = 0.0;
                    node.percent = None;
                    node.done = false;
                    node.queue.clear();
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "ClearAllOverrideSymbols",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_ui_guid(&self_val)?;
                let mut guard = lock_graph(&g)?;
                if let Some(a) = guard.get_mut(guid).and_then(|n| n.ui_anim.as_mut()) {
                    a.override_symbols.clear();
                }
                Ok(())
            })?,
        )?;
    }
    for ov_method in ["OverrideItemSkinSymbol", "OverrideSkinSymbol"] {
        let g = Arc::clone(graph);
        proto.set(
            ov_method,
            lua.create_function(
                move |_, (self_val, sym, build, ov_sym): (Value, String, String, String)| {
                    let guid = extract_ui_guid(&self_val)?;
                    let mut guard = lock_graph(&g)?;
                    if let Some(node) = guard.get_mut(guid) {
                        node.ui_anim
                            .get_or_insert_with(UiAnimNode::default)
                            .override_symbol(sym, build, ov_sym);
                    }
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "GetCurrentAnimationTime",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_ui_guid(&self_val)?;
                let guard = lock_graph(&g)?;
                Ok(guard
                    .get(guid)
                    .and_then(|n| n.ui_anim.as_ref())
                    .map(|a| a.time_sec as f64)
                    .unwrap_or(0.0))
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        proto.set(
            "GetCurrentAnimationFrame",
            lua.create_function(move |_, self_val: Value| {
                let guid = extract_ui_guid(&self_val)?;
                let guard = lock_graph(&g)?;
                Ok(guard
                    .get(guid)
                    .and_then(|n| n.ui_anim.as_ref())
                    .map(|a| (a.time_sec * 30.0).round() as i64)
                    .unwrap_or(0))
            })?,
        )?;
    }
    proto.set(
        "GetCurrentAnimationLength",
        lua.create_function(|_, _self_val: Value| Ok(0.0_f64))?,
    )?;

    Ok(())
}

fn install_font_manager_bridge(lua: &Lua, graph: &Arc<Mutex<UiWidgetGraph>>) -> mlua::Result<()> {
    let (fm, _) = install_class_table(lua, "FontManager")?;

    {
        let g = Arc::clone(graph);
        fm.set(
            "LoadFont",
            lua.create_function(move |_, args: MultiValue| {
                // Supports both `FontManager:LoadFont(alias, path)` and `FontManager.LoadFont(alias, path)`.
                let (alias, path) = extract_two_strings(args);
                if let (Some(a), Some(p)) = (alias, path) {
                    lock_graph(&g)?.fonts.register(&a, &p);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        fm.set(
            "RegisterFont",
            lua.create_function(move |_, args: MultiValue| {
                let (alias, path) = extract_two_strings(args);
                if let (Some(a), Some(p)) = (alias, path) {
                    lock_graph(&g)?.fonts.register(&a, &p);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        fm.set(
            "ResolveFont",
            lua.create_function(move |_, (_self, alias): (Value, String)| {
                Ok(lock_graph(&g)?.fonts.resolve(&alias).map(str::to_owned))
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        fm.set(
            "UnloadFont",
            lua.create_function(move |_, args: MultiValue| {
                let mut vals = args.into_iter();
                let first = vals.next();
                let second = vals.next();
                let alias = match (first, second) {
                    (Some(Value::String(a)), None) => a.to_str().ok().map(|s| s.to_owned()),
                    (_, Some(Value::String(a))) => a.to_str().ok().map(|s| s.to_owned()),
                    _ => None,
                };
                if let Some(a) = alias {
                    lock_graph(&g)?.fonts.unregister(&a);
                }
                Ok(())
            })?,
        )?;
    }
    Ok(())
}

fn extract_two_strings(args: MultiValue) -> (Option<String>, Option<String>) {
    let mut vals = args.into_iter();
    let first = vals.next();
    let second = vals.next();
    let third = vals.next();
    match (first, second, third) {
        (Some(Value::String(a)), Some(Value::String(p)), _) => {
            (a.to_str().ok().map(|s| s.to_owned()), p.to_str().ok().map(|s| s.to_owned()))
        }
        (_, Some(Value::String(a)), Some(Value::String(p))) => {
            (a.to_str().ok().map(|s| s.to_owned()), p.to_str().ok().map(|s| s.to_owned()))
        }
        _ => (None, None),
    }
}

fn install_frontend_bridge(lua: &Lua, graph: &Arc<Mutex<UiWidgetGraph>>) -> mlua::Result<()> {
    let fe = get_or_create_global_table(lua, "TheFrontEnd")?;

    {
        let g = Arc::clone(graph);
        fe.set(
            "PushScreen",
            lua.create_function(move |lua, (fe_self, screen): (Value, Value)| {
                let name = match &screen {
                    Value::String(s) => s.to_str()?.to_owned(),
                    Value::Table(t) => t
                        .get::<Option<String>>("name")?
                        .unwrap_or_else(|| "unnamed_screen".to_owned()),
                    _ => "unnamed_screen".to_owned(),
                };
                if let Value::Table(ft) = fe_self {
                    let stack = match ft.get::<Value>("screenstack")? {
                        Value::Table(t) => t,
                        _ => {
                            let t = lua.create_table()?;
                            ft.set("screenstack", t.clone())?;
                            t
                        }
                    };
                    let next = stack.raw_len() + 1;
                    stack.raw_set(next, screen)?;
                }
                lock_graph(&g)?.push_screen(name);
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        fe.set(
            "PopScreen",
            lua.create_function(move |_, fe_self: Value| {
                if let Value::Table(ft) = fe_self {
                    if let Ok(Value::Table(stack)) = ft.get::<Value>("screenstack") {
                        let len = stack.raw_len();
                        if len > 0 {
                            let _ = stack.raw_set(len, Value::Nil);
                        }
                    }
                }
                Ok(lock_graph(&g)?.pop_screen())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        fe.set(
            "GetActiveScreen",
            lua.create_function(move |_, _self: Value| {
                Ok(lock_graph(&g)?.active_screen().map(str::to_owned))
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        fe.set(
            "GetScreenStackSize",
            lua.create_function(move |_, _self: Value| {
                Ok(lock_graph(&g)?.screen_stack.len() as i64)
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        fe.set(
            "ClearScreens",
            lua.create_function(move |_, _self: Value| {
                lock_graph(&g)?.screen_stack.clear();
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        fe.set(
            "GetWidgetCount",
            lua.create_function(move |_, _self: Value| Ok(lock_graph(&g)?.len() as i64))?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        fe.set(
            "GetScreenSize",
            lua.create_function(move |_, _self: Value| {
                let [w, h] = lock_graph(&g)?.viewport;
                Ok((w as f64, h as f64))
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        fe.set(
            "SetScreenSize",
            lua.create_function(move |_, (_self, w, h): (Value, f64, f64)| {
                if let (Some(wf), Some(hf)) = (finite_f32_opt(w), finite_f32_opt(h)) {
                    if wf > 0.0 && hf > 0.0 {
                        lock_graph(&g)?.viewport = [wf, hf];
                    }
                }
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        fe.set(
            "SetForceProcessTextInput",
            lua.create_function(move |lua, (fe_self, take_focus, widget): (Value, bool, Value)| {
                // Mirror official FrontEnd:SetForceProcessTextInput (frontend.lua:1182-1197):
                // never clear focus owned by editor B when old editor A calls release.
                if let Value::Table(ref ft) = fe_self {
                    let cur = ft.get::<Value>("textProcessorWidget").unwrap_or(Value::Nil);
                    if take_focus {
                        if let Value::Table(ref prev) = cur {
                            let same = match &widget {
                                Value::Table(w) => prev == w,
                                _ => false,
                            };
                            if !same {
                                if let Ok(Value::Function(stop_fn)) =
                                    prev.get::<Value>("OnStopForceProcessTextInput")
                                {
                                    let _ = stop_fn.call::<()>(prev.clone());
                                }
                            }
                        }
                        ft.set("textProcessorWidget", widget)?;
                        ft.set("forceProcessText", true)?;
                    } else {
                        let same = matches!(widget, Value::Nil)
                            || match (&widget, &cur) {
                                (Value::Table(a), Value::Table(b)) => a == b,
                                _ => false,
                            };
                        if same {
                            if let Value::Table(ref prev) = cur {
                                if let Ok(Value::Function(stop_fn)) =
                                    prev.get::<Value>("OnStopForceProcessTextInput")
                                {
                                    let _ = stop_fn.call::<()>(prev.clone());
                                }
                            }
                            ft.set("textProcessorWidget", Value::Nil)?;
                            ft.set("forceProcessText", false)?;
                        }
                    }
                    let forced = ft.get::<bool>("forceProcessText").unwrap_or(false);
                    let tp = ft.get::<Value>("textProcessorWidget").unwrap_or(Value::Nil);
                    let (eff_guid, eff_widget) = if forced && !matches!(tp, Value::Nil) {
                        let g_opt = if let Value::Table(ref wt) = tp {
                            if let Ok(Value::Table(inst)) = wt.get::<Value>("inst") {
                                extract_ui_guid(&Value::Table(inst)).ok()
                            } else {
                                extract_ui_guid(&Value::Table(wt.clone())).ok()
                            }
                        } else {
                            None
                        };
                        (g_opt, tp)
                    } else {
                        (None, Value::Nil)
                    };
                    lock_graph(&g)?.focus_text_edit(eff_guid);
                    let _ = lua
                        .globals()
                        .raw_set("_opendst_active_text_edit", eff_widget);
                }
                Ok(())
            })?,
        )?;
    }
    fe.set("FlushInput", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    fe.set("Fade", lua.create_function(|_, _args: MultiValue| Ok(()))?)?;
    fe.set("GetFocusWidget", lua.create_function(|_, _self: Value| Ok(Value::Nil))?)?;

    Ok(())
}

fn install_input_bridge(
    lua: &Lua,
    graph: &Arc<Mutex<UiWidgetGraph>>,
    queue: &Arc<Mutex<UiInputQueue>>,
) -> mlua::Result<()> {
    let input = get_or_create_global_table(lua, "TheInput")?;

    {
        let q = Arc::clone(queue);
        input.set(
            "PushMouseMove",
            lua.create_function(move |_, (_self, x, y): (Value, f64, f64)| {
                if let (Some(x), Some(y)) = (finite_f32_opt(x), finite_f32_opt(y)) {
                    lock_queue(&q)?.push(UiInputEvent::MouseMove { x, y });
                }
                Ok(())
            })?,
        )?;
    }
    {
        let q = Arc::clone(queue);
        input.set(
            "PushMouseButton",
            lua.create_function(
                move |_, (_self, button, down, x, y): (Value, i32, bool, f64, f64)| {
                    if let (Some(x), Some(y)) = (finite_f32_opt(x), finite_f32_opt(y)) {
                        lock_queue(&q)?.push(UiInputEvent::MouseButton { button, down, x, y });
                    }
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let q = Arc::clone(queue);
        input.set(
            "PushKey",
            lua.create_function(move |_, (_self, key, down): (Value, i32, bool)| {
                lock_queue(&q)?.push(UiInputEvent::Key { key, down });
                Ok(())
            })?,
        )?;
    }
    {
        let q = Arc::clone(queue);
        input.set(
            "PushTextInput",
            lua.create_function(move |_, (_self, text): (Value, String)| {
                lock_queue(&q)?.push(UiInputEvent::TextInput(text));
                Ok(())
            })?,
        )?;
    }
    {
        let q = Arc::clone(queue);
        input.set(
            "PushControl",
            lua.create_function(move |_, (_self, control, down): (Value, i32, bool)| {
                lock_queue(&q)?.push(UiInputEvent::Control { control, down });
                Ok(())
            })?,
        )?;
    }
    {
        let q = Arc::clone(queue);
        input.set(
            "PushScroll",
            lua.create_function(move |_, (_self, delta_y): (Value, f64)| {
                if let Some(d) = finite_f32_opt(delta_y) {
                    lock_queue(&q)?.push(UiInputEvent::Scroll { delta_y: d });
                }
                Ok(())
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        let q = Arc::clone(queue);
        input.set(
            "FlushInputQueue",
            lua.create_function(
                move |lua, (_self, vp_w, vp_h): (Value, Option<f64>, Option<f64>)| {
                    let w = vp_w.and_then(finite_f32_opt).unwrap_or(DST_UI_WIDTH);
                    let h = vp_h.and_then(finite_f32_opt).unwrap_or(DST_UI_HEIGHT);
                    let dispatched =
                        UiInputQueue::dispatch_to_lua_handles(&q, &g, lua, w, h)?;
                    Ok(dispatched as i64)
                },
            )?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        input.set(
            "HitTest",
            lua.create_function(move |_, (_self, vp_w, vp_h, x, y): (Value, f64, f64, f64, f64)| {
                let (Some(w), Some(h), Some(x), Some(y)) = (
                    finite_f32_opt(vp_w),
                    finite_f32_opt(vp_h),
                    finite_f32_opt(x),
                    finite_f32_opt(y),
                ) else {
                    return Ok(None::<u32>);
                };
                Ok(lock_graph(&g)?.hit_test(w, h, x, y))
            })?,
        )?;
    }
    {
        let g = Arc::clone(graph);
        input.set(
            "GetMousePos",
            lua.create_function(move |_, _self: Value| {
                let [x, y] = lock_graph(&g)?.mouse_pos;
                Ok((x as f64, y as f64))
            })?,
        )?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_eq(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    fn make_image_node(
        graph: &mut UiWidgetGraph,
        name: &str,
        pos: [f32; 3],
        size: [f32; 2],
        clickable: bool,
    ) -> u32 {
        let id = graph.create_node(name);
        let n = graph.get_mut(id).unwrap();
        n.transform.position = pos;
        n.image = Some(ImageWidgetNode {
            atlas: "images/hud.xml".to_owned(),
            texture: format!("{name}.tex"),
            size,
            clickable,
            ..Default::default()
        });
        id
    }

    #[test]
    fn hierarchical_anchoring_and_proportional_scaling() {
        let mut g = UiWidgetGraph::new();

        let tl = make_image_node(&mut g, "tl_root", [100.0, -50.0, 0.0], [40.0, 20.0], false);
        g.get_mut(tl).unwrap().transform.h_anchor = HAnchor::Left.as_i32();
        g.get_mut(tl).unwrap().transform.v_anchor = VAnchor::Top.as_i32();
        g.get_mut(tl).unwrap().transform.scale_mode = ScaleMode::Proportional.as_i32();

        let tl_child = make_image_node(&mut g, "tl_child", [20.0, -10.0, 0.0], [10.0, 10.0], false);
        g.get_mut(tl_child).unwrap().transform.scale = [2.0, 2.0, 1.0];
        assert!(g.reparent(tl_child, Some(tl)));

        let br = make_image_node(&mut g, "br_root", [-100.0, 40.0, 0.0], [20.0, 20.0], false);
        g.get_mut(br).unwrap().transform.h_anchor = HAnchor::Right.as_i32();
        g.get_mut(br).unwrap().transform.v_anchor = VAnchor::Bottom.as_i32();
        g.get_mut(br).unwrap().transform.scale_mode = ScaleMode::Proportional.as_i32();

        let mid = make_image_node(&mut g, "mid_root", [0.0, 0.0, 0.0], [10.0, 10.0], false);
        g.get_mut(mid).unwrap().transform.h_anchor = HAnchor::Middle.as_i32();
        g.get_mut(mid).unwrap().transform.v_anchor = VAnchor::Middle.as_i32();
        g.get_mut(mid).unwrap().transform.scale_mode = ScaleMode::Proportional.as_i32();

        // 1920x1080 -> 1.5x proportional scale
        let list_1080 = g.build_draw_list(1920.0, 1080.0);
        assert_eq!(list_1080.viewport, [1920.0, 1080.0]);
        let find_pos_size = |list: &UiDrawList, guid: u32| -> ([f32; 2], [f32; 2]) {
            list.commands
                .iter()
                .find_map(|c| match c {
                    UiDrawCmd::ImageQuad {
                        guid: g,
                        position,
                        size,
                        ..
                    } if *g == guid => Some((*position, *size)),
                    _ => None,
                })
                .unwrap()
        };

        let (p, s) = find_pos_size(&list_1080, tl);
        assert!(approx_eq(p[0], 150.0) && approx_eq(p[1], 75.0));
        assert!(approx_eq(s[0], 60.0) && approx_eq(s[1], 30.0));

        let (p, s) = find_pos_size(&list_1080, tl_child);
        assert!(approx_eq(p[0], 180.0) && approx_eq(p[1], 90.0));
        assert!(approx_eq(s[0], 30.0) && approx_eq(s[1], 30.0));

        let (p, _) = find_pos_size(&list_1080, br);
        assert!(approx_eq(p[0], 1770.0) && approx_eq(p[1], 1020.0));

        let (p, _) = find_pos_size(&list_1080, mid);
        assert!(approx_eq(p[0], 960.0) && approx_eq(p[1], 540.0));

        // 2560x1440 -> 2.0x proportional scale
        let list_1440 = g.build_draw_list(2560.0, 1440.0);
        let (p, s) = find_pos_size(&list_1440, tl);
        assert!(approx_eq(p[0], 200.0) && approx_eq(p[1], 100.0));
        assert!(approx_eq(s[0], 80.0) && approx_eq(s[1], 40.0));

        let (p, s) = find_pos_size(&list_1440, tl_child);
        assert!(approx_eq(p[0], 240.0) && approx_eq(p[1], 120.0));
        assert!(approx_eq(s[0], 40.0) && approx_eq(s[1], 40.0));

        let (p, _) = find_pos_size(&list_1440, br);
        assert!(approx_eq(p[0], 2360.0) && approx_eq(p[1], 1360.0));

        let (p, _) = find_pos_size(&list_1440, mid);
        assert!(approx_eq(p[0], 1280.0) && approx_eq(p[1], 720.0));
    }

    #[test]
    fn scissor_intersection_tint_multiply_and_painter_order() {
        let mut g = UiWidgetGraph::new();

        let parent = g.create_node("panel");
        {
            let p = g.get_mut(parent).unwrap();
            p.transform.scissor = Some(ScissorRect::new(100.0, 100.0, 400.0, 300.0));
            p.tint_mul = [0.5, 1.0, 0.8, 0.5];
        }

        let clipped_child = make_image_node(&mut g, "inside", [0.0, 0.0, 0.0], [50.0, 50.0], false);
        {
            let c = g.get_mut(clipped_child).unwrap();
            c.transform.scissor = Some(ScissorRect::new(200.0, 150.0, 500.0, 200.0));
            c.transform.z_index = 10;
            c.image.as_mut().unwrap().tint = [1.0, 0.5, 0.5, 1.0];
        }
        assert!(g.reparent(clipped_child, Some(parent)));

        let culled_child = make_image_node(&mut g, "outside", [0.0, 0.0, 0.0], [50.0, 50.0], false);
        g.get_mut(culled_child).unwrap().transform.scissor =
            Some(ScissorRect::new(800.0, 600.0, 100.0, 100.0));
        assert!(g.reparent(culled_child, Some(parent)));

        let high_z_sibling = make_image_node(&mut g, "overlay", [0.0, 0.0, 0.0], [20.0, 20.0], false);
        g.get_mut(high_z_sibling).unwrap().transform.z_index = 2;

        let low_z_sibling = make_image_node(&mut g, "bg", [0.0, 0.0, 0.0], [20.0, 20.0], false);
        g.get_mut(low_z_sibling).unwrap().transform.z_index = -1;

        let list = g.build_draw_list(2560.0, 1440.0);
        let guids: Vec<u32> = list
            .commands
            .iter()
            .map(|c| match c {
                UiDrawCmd::ImageQuad { guid, .. } => *guid,
                UiDrawCmd::TextRun { guid, .. } => *guid,
                UiDrawCmd::UiAnimQuad { guid, .. } => *guid,
            })
            .collect();

        // culled_child must not appear; order follows ascending z_order.
        assert_eq!(guids, vec![low_z_sibling, high_z_sibling, clipped_child]);

        match &list.commands[2] {
            UiDrawCmd::ImageQuad { tint, scissor, .. } => {
                assert!(approx_eq(tint[0], 0.5));
                assert!(approx_eq(tint[1], 0.5));
                assert!(approx_eq(tint[2], 0.4));
                assert!(approx_eq(tint[3], 0.5));
                // Logical intersection [200, 150, 300, 200] scaled 2x -> [400, 300, 600, 400].
                let sc = scissor.unwrap();
                assert!(approx_eq(sc[0], 400.0));
                assert!(approx_eq(sc[1], 300.0));
                assert!(approx_eq(sc[2], 600.0));
                assert!(approx_eq(sc[3], 400.0));
            }
            _ => panic!("expected ImageQuad"),
        }
    }

    #[test]
    fn hit_test_overlap_non_clickable_scissor_and_rotation() {
        let mut g = UiWidgetGraph::new();

        let bottom = make_image_node(&mut g, "bottom", [0.0, 0.0, 0.0], [200.0, 100.0], true);
        let top_non_click =
            make_image_node(&mut g, "decorative", [0.0, 0.0, 0.0], [200.0, 100.0], false);
        let top_clipped = make_image_node(&mut g, "clipped", [0.0, 0.0, 0.0], [200.0, 100.0], true);
        g.get_mut(top_clipped).unwrap().transform.scissor =
            Some(ScissorRect::new(0.0, 0.0, 640.0, 360.0));
        // Put top_clipped above bottom, top_non_click above everything.
        g.get_mut(bottom).unwrap().transform.z_index = 1;
        g.get_mut(top_clipped).unwrap().transform.z_index = 5;
        g.get_mut(top_non_click).unwrap().transform.z_index = 10;

        // Center in 1280x720 is (640, 360): inside top_clipped's scissor -> hits top_clipped (ignores decorative).
        assert_eq!(g.hit_test(1280.0, 720.0, 630.0, 350.0), Some(top_clipped));
        // Right/below scissor (660, 380): top_clipped is clipped out -> falls through to bottom.
        assert_eq!(g.hit_test(1280.0, 720.0, 660.0, 380.0), Some(bottom));
        // Outside all widgets & non-finite guards.
        assert_eq!(g.hit_test(1280.0, 720.0, 10.0, 10.0), None);
        assert_eq!(g.hit_test(1280.0, 720.0, f32::NAN, 360.0), None);
        assert_eq!(g.hit_test(f32::INFINITY, 720.0, 640.0, 360.0), None);
        assert_eq!(g.hit_test(0.0, 720.0, 640.0, 360.0), None);

        // MoveToFront lifts bottom above top_clipped.
        assert!(g.move_to_front(bottom));
        g.get_mut(bottom).unwrap().transform.z_index = 5;
        assert_eq!(g.hit_test(1280.0, 720.0, 630.0, 350.0), Some(bottom));

        // Rotating bottom 90 deg CCW turns 200x100 horizontal bar into 100x200 vertical bar.
        g.get_mut(bottom).unwrap().transform.rotation_deg = 90.0;
        assert_eq!(g.hit_test(1280.0, 720.0, 640.0, 280.0), Some(bottom));
        assert_eq!(g.hit_test(1280.0, 720.0, 720.0, 360.0), None);
    }

    #[test]
    fn text_edit_utf8_cjk_ascii_backspace_limits_and_filters() {
        let mut te = TextEditWidgetNode {
            max_length: 5,
            password_mask: true,
            ..Default::default()
        };
        assert!(te.handle_char('A'));
        assert!(te.handle_char('哈'));
        assert!(te.handle_char('基'));
        assert!(te.handle_char('米'));
        assert!(te.handle_char('!'));
        // Sixth char rejected by max_length (measured in Unicode scalar chars, not UTF-8 bytes).
        assert!(!te.handle_char('Z'));
        assert_eq!(te.text, "A哈基米!");
        assert_eq!(te.char_len(), 5);
        assert_eq!(te.display_text(), "*****");

        // Deliberately point cursor_pos into the middle of '米' (multi-byte UTF-8 sequence).
        let mi_start = te.text.find('米').unwrap();
        te.set_cursor_pos(mi_start + 1);
        assert_eq!(te.cursor_pos, mi_start);
        assert!(te.text.is_char_boundary(te.cursor_pos));

        // Backspace removes '基' cleanly without corrupting UTF-8.
        assert!(te.handle_backspace());
        assert_eq!(te.text, "A哈米!");
        assert!(te.text.is_char_boundary(te.cursor_pos));

        // Newline rejected when allow_newline = false; Enter ends editing.
        te.editing = true;
        assert!(!te.handle_char('\n'));
        assert!(te.handle_enter());
        assert!(!te.editing);

        // Pass filter allows only specified characters.
        let mut numeric = TextEditWidgetNode {
            pass_filter: Some("0123456789".to_owned()),
            allow_newline: true,
            ..Default::default()
        };
        assert!(numeric.handle_char('7'));
        assert!(!numeric.handle_char('x'));
        assert!(numeric.handle_enter());
        assert_eq!(numeric.text, "7\n");
    }

    #[test]
    fn cycle_safe_reparenting_orphan_cleanup_and_non_finite_guards() {
        let mut g = UiWidgetGraph::new();
        let a = g.create_node("a");
        let b = g.create_node("b");
        let c = g.create_node("c");

        assert!(g.reparent(b, Some(a)));
        assert!(g.reparent(c, Some(b)));
        // Self-cycle and ancestor-cycle must be rejected cleanly.
        assert!(!g.reparent(a, Some(a)));
        assert!(!g.reparent(a, Some(c)));
        assert_eq!(g.get(a).unwrap().transform.parent, None);
        assert_eq!(g.get(c).unwrap().transform.parent, Some(b));

        // Inject NaN/Inf transform values; draw list & hit_test must stay finite and panic-free.
        {
            let node = g.get_mut(b).unwrap();
            node.transform.position = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
            node.transform.scale = [f32::NAN, 1.0, 1.0];
            node.transform.rotation_deg = f32::INFINITY;
            node.image = Some(ImageWidgetNode {
                size: [f32::NAN, 40.0],
                clickable: true,
                ..Default::default()
            });
        }
        let list = g.build_draw_list(1280.0, 720.0);
        assert_eq!(list.commands.len(), 1);
        match &list.commands[0] {
            UiDrawCmd::ImageQuad { position, size, .. } => {
                assert!(position[0].is_finite() && position[1].is_finite());
                assert!(size[0].is_finite() && size[1].is_finite());
            }
            _ => panic!("expected ImageQuad"),
        }
        assert_eq!(g.hit_test(1280.0, 720.0, 640.0, 360.0), None);

        // Removing b safely promotes c to roots without dangling parent pointers.
        assert!(g.remove_node(b));
        assert_eq!(g.get(b), None);
        assert_eq!(g.get(c).unwrap().transform.parent, None);
        assert!(g.roots().contains(&c));
        assert!(!g.get(a).unwrap().transform.children.contains(&b));
    }

    #[test]
    fn font_registry_and_lua_bridge_roundtrip() {
        let mut reg = FontRegistry::with_dst_defaults();
        assert_eq!(reg.resolve("buttonfont"), Some("fonts/buttonfont.zip"));
        assert_eq!(reg.resolve("STINT-UCR"), Some("fonts/stint-ucr50.zip"));
        assert_eq!(reg.resolve("opensans"), Some("fonts/opensans50.zip"));
        assert_eq!(reg.resolve("hammerhead"), Some("fonts/hammerhead50.zip"));
        assert_eq!(reg.resolve("spirequal"), Some("fonts/spirequal.zip"));
        reg.register("CustomFont", "fonts/custom.fnt");
        assert_eq!(reg.resolve("customfont"), Some("fonts/custom.fnt"));

        let lua = Lua::new();
        let graph = Arc::new(Mutex::new(UiWidgetGraph::new()));
        let queue = install_ui_widget_bridge(&lua, Arc::clone(&graph)).unwrap();

        {
            let mut g = graph.lock().unwrap();
            let node = g.ensure_node(42);
            node.text = Some(TextWidgetNode {
                font: "buttonfont".to_owned(),
                text: String::new(),
                ..Default::default()
            });
            node.image = Some(ImageWidgetNode {
                size: [120.0, 40.0],
                clickable: true,
                ..Default::default()
            });
        }

        queue.lock().unwrap().push(UiInputEvent::MouseButton {
            button: 0,
            down: true,
            x: 640.0,
            y: 360.0,
        });

        lua.load(
            r#"
            FontManager:LoadFont("buttonfont", "fonts/buttonfont_hd.zip")
            assert(FontManager:ResolveFont("BUTTONFONT") == "fonts/buttonfont_hd.zip")

            TheFrontEnd:PushScreen("MainScreen")
            TheFrontEnd:PushScreen({ name = "CharSelectScreen" })
            assert(TheFrontEnd:GetScreenStackSize() == 2)
            assert(TheFrontEnd:GetActiveScreen() == "CharSelectScreen")
            assert(TheFrontEnd:PopScreen() == "CharSelectScreen")

            local te = setmetatable({ _guid = 42 }, { __index = TextEditWidget })
            te:SetTextLengthLimit(6)
            te:SetEditing(true)
            te:OnTextInput("你好")

            local anim = setmetatable({ _guid = 42 }, { __index = UIAnim })
            anim:SetBank("ui_chest")
            anim:SetBuild("ui_chest_3x3")
            anim:PlayAnimation("open", true)
            anim:OverrideSymbol("swap_icon", "custom_build", "icon_1")
            anim:SetMultColour(1.0, 0.8, 0.6, 1.0)
            anim:SetScissor(100, 100, 800, 500)

            clicked_guid = nil
            TheInput.OnMouseButton = function(self, btn, down, x, y)
                if down then clicked_guid = self:HitTest(1280, 720, x, y) end
            end
            TheInput:PushTextInput("世界")
            TheInput:PushKey(8, true) -- KEY_BACKSPACE
            local count = TheInput:FlushInputQueue(1280, 720)
            assert(count == 3)
            assert(clicked_guid == 42)
            assert(te:GetString() == "你好世")
            assert(TheInput:HitTest(1280, 720, 640, 360) == 42)
        "#,
        )
        .exec()
        .unwrap();

        let dl = graph.lock().unwrap().build_draw_list(1280.0, 720.0);
        let text_cmd = dl.commands.iter().find_map(|c| match c {
            UiDrawCmd::TextRun {
                text, font_path, ..
            } => Some((text.as_str(), font_path.as_deref())),
            _ => None,
        });
        assert_eq!(text_cmd, Some(("你好世", Some("fonts/buttonfont_hd.zip"))));
    }

    #[test]
    fn scalemode_constants_child_anchors_local_scissor_and_overflow_guards() {
        // Official scripts/constants.lua SCALEMODE_* values.
        assert_eq!(ScaleMode::None.as_i32(), 0);
        assert_eq!(ScaleMode::FillScreen.as_i32(), 1);
        assert_eq!(ScaleMode::Proportional.as_i32(), 2);
        assert_eq!(ScaleMode::FixedProportional.as_i32(), 3);
        assert_eq!(ScaleMode::FixedScreen.as_i32(), 4);

        // Non-16:9 ultrawide 2560x1080 -> Proportional (2) = min(2.0, 1.5) = 1.5.
        assert_eq!(ScaleMode::Proportional.resolve_factor(2560.0, 1080.0, None), [1.5, 1.5]);
        assert_eq!(ScaleMode::FillScreen.resolve_factor(2560.0, 1080.0, None), [2.0, 1.5]);

        let mut g = UiWidgetGraph::new();
        let root = g.create_node("root");
        let child = make_image_node(&mut g, "top_left_child", [10.0, -10.0, 0.0], [40.0, 40.0], true);
        {
            let c = g.get_mut(child).unwrap();
            c.transform.h_anchor = HAnchor::Left.as_i32();
            c.transform.v_anchor = VAnchor::Top.as_i32();
            c.transform.has_h_anchor = true;
            c.transform.has_v_anchor = true;
            c.transform.local_scissor = Some(ScissorRect::new(-20.0, -20.0, 20.0, 40.0));
        }
        assert!(g.reparent(child, Some(root)));

        let r = g.resolve_node_world_transform(child, 2560.0, 1080.0).unwrap();
        assert!(approx_eq(r.pos_px[0], 10.0) && approx_eq(r.pos_px[1], 10.0));
        // Local rect [-20..0, -20..20] around (10, 10) in Y-down -> [-10..10, -10..30].
        let sc = r.scissor_px.unwrap();
        assert!(approx_eq(sc.x, -10.0) && approx_eq(sc.w, 20.0) && approx_eq(sc.y, -10.0) && approx_eq(sc.h, 40.0));

        // Half-open hit-test excludes exact right/bottom edge.
        let box_node = make_image_node(&mut g, "box", [0.0, 0.0, 0.0], [100.0, 100.0], true);
        assert_eq!(g.hit_test(1280.0, 720.0, 590.0, 310.0), Some(box_node));
        assert_eq!(g.hit_test(1280.0, 720.0, 690.0, 360.0), None);

        // Non-finite overflowed transform (1e20 * 1e20) is pruned instead of emitting Inf.
        let bad = make_image_node(&mut g, "overflow", [0.0, 0.0, 0.0], [10.0, 10.0], true);
        g.get_mut(bad).unwrap().transform.scale = [1e20, 1.0, 1.0];
        let bad_child = make_image_node(&mut g, "overflow_child", [1e20, 0.0, 0.0], [10.0, 10.0], true);
        assert!(g.reparent(bad_child, Some(bad)));
        assert!(g.resolve_node_world_transform(bad_child, 1280.0, 720.0).is_none());

        // Bidirectional edge reconciliation on insert_node replacement.
        let p1 = g.create_node("p1");
        let k1 = g.create_node("k1");
        assert!(g.reparent(k1, Some(p1)));
        g.insert_node(UiNodeRecord::new(p1, "p1_replaced"));
        assert_eq!(g.get(k1).unwrap().transform.parent, None);
        assert!(g.roots().contains(&k1));
    }

    #[test]
    fn removed_node_is_not_resurrected_and_anim_queue_advances() {
        let mut g = UiWidgetGraph::with_dst_defaults();
        {
            let node = g.ensure_node(99);
            node.ui_anim = Some(UiAnimNode {
                bank: "status_health".to_string(),
                build: "status_health".to_string(),
                anim: "effigy_activate".to_string(),
                looping: false,
                queue: vec![("effigy_idle".to_string(), true)],
                ..Default::default()
            });
        }
        g.advance_ui_anims(0.5, &|_, _, anim| {
            if anim == "effigy_activate" { Some(0.4) } else { Some(1.0) }
        });
        assert_eq!(
            g.get(99).and_then(|n| n.ui_anim.as_ref()).map(|a| (a.anim.as_str(), a.looping)),
            Some(("effigy_idle", true))
        );
        assert!(g.remove_node(99));
        assert!(g.get_mut(99).is_none());
    }

    #[test]
    fn utf8_text_edit_char_count_matches_multibyte_input() {
        let mut te = TextEditWidgetNode::default();
        te.set_text("你好");
        assert_eq!(te.char_len(), 2);
        assert!(te.handle_backspace());
        assert_eq!(te.text, "你");
        assert_eq!(te.char_len(), 1);
    }
}
