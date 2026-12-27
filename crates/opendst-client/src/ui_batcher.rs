// SPDX-License-Identifier: LicenseRef-Freeware-Non-Commercial
//! Screen-space GPU UI atlas/text/scissor batcher, pointer hit-tester, and
//! deterministic software rasterizer for OpenDST.
//!
//! Designed to feed `wgpu` v24 directly via [`UiBatchVertex`] and
//! [`UiDrawCall`] while remaining completely testable headlessly.
//!
//! # Coordinate & UV conventions
//! - Screen space is top-left pixel coordinates: `(0, 0)` is top-left,
//!   `(vp_w, vp_h)` is bottom-right.
//! - NDC matches [`crate::hud`] and [`crate::renderer`]: `(0, 0) -> (-1, 1)`
//!   and `(vp_w, vp_h) -> (1, -1)`.
//! - Klei `.tex` payloads are stored bottom-up (OpenGL convention), and Klei
//!   atlas XML `v1`/`v2` coordinates use that same bottom-up axis (`v1` bottom,
//!   `v2` top). Because OpenDST decodes KTEX with `decode_mip0(bytes, true)`
//!   (top-down RGBA8 for `wgpu`), [`UiAtlasCache`] maps XML elements to
//!   top-down `wgpu` UVs: `v0 = 1.0 - element.v2`, `v1 = 1.0 - element.v1`.
//! - BMFont `.fnt` coordinates are already top-down, so font glyph UVs map
//!   directly via `y / scale_h` after `decode_mip0(bytes, true)`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use opendst_formats::atlas::parse_atlas_xml;
use opendst_formats::ktex::{decode_mip0, KtexHeader};
use opendst_vfs::VirtualFs;

/// Default maximum number of decoded UI atlases kept resident in [`UiAtlasCache`].
pub const DEFAULT_MAX_ATLAS_COUNT: usize = 128;
/// Default maximum decoded RGBA byte budget (512 MiB) in [`UiAtlasCache`] so vanilla DST
/// HUD + `inventoryimages1/2/3.xml` + crafting atlases never thrash mid-frame.
pub const DEFAULT_MAX_ATLAS_BYTES: usize = 512 * 1024 * 1024;
/// Default maximum number of missing/invalid atlas keys cached negatively.
pub const DEFAULT_MAX_NEGATIVE_CACHE: usize = 1024;
/// Pre-allocation ceiling for raw atlas XML files read from VFS.
pub const MAX_ATLAS_XML_BYTES: usize = 8 * 1024 * 1024;
/// Pre-allocation ceiling for raw KTEX payloads read from VFS or font pages.
pub const MAX_KTEX_RAW_BYTES: usize = 64 * 1024 * 1024;
/// Default decoded RGBA byte cap for BMFont KTEX page textures.
pub const DEFAULT_MAX_FONT_PAGE_BYTES: usize = 64 * 1024 * 1024;

/// Typed horizontal text alignment matching Klei's `scripts/constants.lua`
/// (`ANCHOR_MIDDLE = 0`, `ANCHOR_LEFT = 1`, `ANCHOR_RIGHT = 2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiTextAlign {
    Center = 0,
    Left = 1,
    Right = 2,
}

impl UiTextAlign {
    /// Converts a Klei anchor constant (`0 = MIDDLE`, `1 = LEFT`, `2 = RIGHT`).
    pub const fn from_klei_anchor(anchor: i32) -> Self {
        match anchor {
            1 => Self::Left,
            2 => Self::Right,
            _ => Self::Center,
        }
    }
}

/// Horizontal text alignment values for [`UiBatchItem::TextRun::h_align`]
/// (aligned with Klei's `ANCHOR_MIDDLE = 0`, `ANCHOR_LEFT = 1`, `ANCHOR_RIGHT = 2`).
pub const TEXT_ALIGN_CENTER: i32 = 0;
pub const TEXT_ALIGN_LEFT: i32 = 1;
pub const TEXT_ALIGN_RIGHT: i32 = 2;

const BUILTIN_FONT_KEY: &str = "__builtin_5x7__";
const BUILTIN_CELL_W: u32 = 6;
const BUILTIN_CELL_H: u32 = 8;
const BUILTIN_COLS: u32 = 16;
const BUILTIN_GLYPH_FIRST: u32 = 32;
const BUILTIN_GLYPH_LAST: u32 = 126;
const BUILTIN_FALLBACK_INDEX: u32 = BUILTIN_GLYPH_LAST - BUILTIN_GLYPH_FIRST + 1;
const BUILTIN_BASE_HEIGHT: f32 = 8.0;

/// GPU vertex format for screen-space batched UI rendering (`wgpu` v24 ready).
///
/// When `chnl_mask` is all zeroes, the shader samples full RGBA texels tinted
/// by `color`. When one channel bit is set (BMFont channel-packed glyph pages
/// such as DST's `fallback_full_packed.zip`), the shader uses
/// `dot(tex, chnl_mask)` as glyph coverage alpha tinted by `color`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct UiBatchVertex {
    pub pos_ndc: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub chnl_mask: [f32; 4],
}

impl UiBatchVertex {
    /// Returns a `wgpu::VertexBufferLayout` matching locations 0, 1, 2, and 3.
    pub fn vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
            0 => Float32x2,
            1 => Float32x2,
            2 => Float32x4,
            3 => Float32x4,
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &ATTRS,
        }
    }
}

/// Converts a BMFont `chnl` bitfield (`1=B, 2=G, 4=R, 8=A, 15=RGBA`) into a GPU mask.
pub const fn chnl_mask_for(chnl: u8) -> [f32; 4] {
    match chnl {
        1 => [0.0, 0.0, 1.0, 0.0],
        2 => [0.0, 1.0, 0.0, 0.0],
        4 => [1.0, 0.0, 0.0, 0.0],
        8 => [0.0, 0.0, 0.0, 1.0],
        _ => [0.0, 0.0, 0.0, 0.0],
    }
}

/// Validates a KTEX payload against raw bytes, decoded RGBA byte budget, and
/// negotiated GPU `max_texture_dimension_2d`.
pub fn validate_ktex_budget_with_dim(
    ktex_bytes: &[u8],
    max_raw_bytes: usize,
    max_rgba_bytes: usize,
    max_dim: u32,
) -> Result<(u32, u32), UiFontError> {
    let (w, h) = validate_ktex_budget(ktex_bytes, max_raw_bytes, max_rgba_bytes)?;
    if w > max_dim || h > max_dim {
        return Err(UiFontError::DecodeFailed(format!(
            "KTEX dimensions {w}x{h} exceed device max_texture_dimension_2d={max_dim}"
        )));
    }
    Ok((w, h))
}

/// Top-left pixel-space scissor rectangle safely clamped to viewport bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UiScissorPx {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl UiScissorPx {
    /// Constructs a scissor rectangle covering the entire viewport.
    pub const fn full_viewport(vp_w: u32, vp_h: u32) -> Self {
        Self {
            x: 0,
            y: 0,
            w: vp_w,
            h: vp_h,
        }
    }

    /// Clamps this rectangle to `[0..vp_w, 0..vp_h]`. Returns `None` if the
    /// resulting scissor has zero area or lies completely outside the viewport.
    pub fn clamp_to_viewport(self, vp_w: u32, vp_h: u32) -> Option<Self> {
        if vp_w == 0 || vp_h == 0 || self.w == 0 || self.h == 0 || self.x >= vp_w || self.y >= vp_h
        {
            return None;
        }
        let max_w = vp_w - self.x;
        let max_h = vp_h - self.y;
        let w = self.w.min(max_w);
        let h = self.h.min(max_h);
        if w == 0 || h == 0 {
            return None;
        }
        Some(Self {
            x: self.x,
            y: self.y,
            w,
            h,
        })
    }

    /// Intersects two scissor rectangles, returning `None` if disjoint.
    pub fn intersect(self, other: Self) -> Option<Self> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self
            .x
            .saturating_add(self.w)
            .min(other.x.saturating_add(other.w));
        let y1 = self
            .y
            .saturating_add(self.h)
            .min(other.y.saturating_add(other.h));
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        Some(Self {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        })
    }

    /// Returns true if the finite screen-space coordinate falls inside `[x..x+w, y..y+h)`.
    pub fn contains_px(self, px: f32, py: f32) -> bool {
        if !px.is_finite() || !py.is_finite() {
            return false;
        }
        let x0 = self.x as f32;
        let y0 = self.y as f32;
        let x1 = self.x.saturating_add(self.w) as f32;
        let y1 = self.y.saturating_add(self.h) as f32;
        px >= x0 && py >= y0 && px < x1 && py < y1
    }
}

/// Texture binding key emitted on each [`UiDrawCall`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum UiTextureKey {
    /// Built-in 1x1 opaque white texture used by solid quads.
    SolidWhite,
    /// Decoded Klei XML+KTEX atlas resident in [`UiAtlasCache`].
    Atlas { atlas_key: String, texture_id: u32 },
    /// Bitmap font atlas page resident in a [`UiBitmapFont`].
    BitmapFont { font_key: String, page: u32 },
    /// Skeleton build atlas texture uploaded for an official `UIAnim` badge.
    AnimTexture { texture_id: u32 },
}

/// High-level UI primitive submitted to [`UiBatchCompiler`].
#[derive(Debug, Clone, PartialEq)]
pub enum UiBatchItem {
    TexturedQuad {
        atlas_key: String,
        texture_name: String,
        rect_px: [f32; 4],
        tint: [f32; 4],
        scissor: Option<UiScissorPx>,
        z_order: i32,
    },
    SolidQuad {
        rect_px: [f32; 4],
        color: [f32; 4],
        scissor: Option<UiScissorPx>,
        z_order: i32,
    },
    /// General screen-space quad supporting rotation and UV scaling for lossless
    /// mapping from `UiWidgetGraph` transforms.
    Quad {
        atlas_key: Option<String>,
        texture_name: Option<String>,
        rect_px: [f32; 4],
        rotation_rad: f32,
        uv_scale: [f32; 2],
        tint: [f32; 4],
        scissor: Option<UiScissorPx>,
        z_order: i32,
    },
    TextRun {
        text: String,
        x_px: f32,
        y_px: f32,
        size_px: f32,
        color: [f32; 4],
        h_align: i32,
        max_width_px: Option<f32>,
        scissor: Option<UiScissorPx>,
        z_order: i32,
    },
}

/// Contiguous state-sorted draw call referencing [`UiCompiledBatch::vertices`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiDrawCall {
    pub texture_id: UiTextureKey,
    pub scissor: UiScissorPx,
    pub vertex_range: Range<usize>,
}

/// Compiled GPU-ready vertex list, minimal merged draw calls, and retained atlas
/// handles preventing mid-batch or post-compile eviction from invalidating draws.
#[derive(Debug, Clone, Default)]
pub struct UiCompiledBatch {
    pub vertices: Vec<UiBatchVertex>,
    pub draw_calls: Vec<UiDrawCall>,
    pub retained_atlases: HashMap<u32, Arc<UiAtlasTexture>>,
    pub skipped_items: usize,
}

impl UiCompiledBatch {
    /// Appends an arbitrary 4-corner textured quad (e.g. an evaluated `UIAnim`
    /// skeleton layer) using top-left pixel corners `[tl, tr, br, bl]` and UVs,
    /// merging into the previous draw call when texture and scissor match.
    #[allow(clippy::too_many_arguments)]
    pub fn push_polygon_quad(
        &mut self,
        texture_id: UiTextureKey,
        scissor: UiScissorPx,
        corners_px: [[f32; 2]; 4],
        uvs: [[f32; 2]; 4],
        color: [f32; 4],
        vp_w: u32,
        vp_h: u32,
    ) -> bool {
        let Some(sc) = scissor.clamp_to_viewport(vp_w, vp_h) else {
            return false;
        };
        let col = sanitize_color(color);
        if col[3] <= 0.0 {
            return false;
        }
        let ndc = [
            px_to_ndc(corners_px[0][0], corners_px[0][1], vp_w, vp_h),
            px_to_ndc(corners_px[1][0], corners_px[1][1], vp_w, vp_h),
            px_to_ndc(corners_px[2][0], corners_px[2][1], vp_w, vp_h),
            px_to_ndc(corners_px[3][0], corners_px[3][1], vp_w, vp_h),
        ];
        if !ndc.iter().flatten().all(|v| v.is_finite())
            || !uvs.iter().flatten().all(|v| v.is_finite())
        {
            return false;
        }
        let mk = |i: usize| UiBatchVertex {
            pos_ndc: ndc[i],
            uv: uvs[i],
            color: col,
            chnl_mask: [0.0; 4],
        };
        let start = self.vertices.len();
        self.vertices
            .extend_from_slice(&[mk(0), mk(3), mk(2), mk(0), mk(2), mk(1)]);
        let end = self.vertices.len();
        if let Some(last) = self.draw_calls.last_mut() {
            if last.texture_id == texture_id
                && last.scissor == sc
                && last.vertex_range.end == start
            {
                last.vertex_range.end = end;
                return true;
            }
        }
        self.draw_calls.push(UiDrawCall {
            texture_id,
            scissor: sc,
            vertex_range: start..end,
        });
        true
    }

    /// Splits this compiled batch into chunks whose vertex buffers each fit within
    /// `max_buffer_bytes` (aligned to 6-vertex quad boundaries).
    pub fn split_by_buffer_limit(&self, max_buffer_bytes: u64) -> Result<Vec<UiCompiledBatch>, String> {
        let v_size = std::mem::size_of::<UiBatchVertex>() as u64;
        let max_verts = (max_buffer_bytes / v_size) as usize;
        let aligned_max = (max_verts / 6) * 6;
        if aligned_max < 6 {
            return Err(format!(
                "max_buffer_bytes={max_buffer_bytes} cannot fit a single UI quad ({} bytes)",
                6 * v_size
            ));
        }
        if (self.vertices.len() as u64) * v_size <= max_buffer_bytes {
            return Ok(vec![self.clone()]);
        }
        let mut chunks = Vec::new();
        let mut cur = UiCompiledBatch {
            retained_atlases: self.retained_atlases.clone(),
            skipped_items: self.skipped_items,
            ..Default::default()
        };
        for dc in &self.draw_calls {
            let mut cursor = dc.vertex_range.start;
            let end = dc.vertex_range.end.min(self.vertices.len());
            while cursor < end {
                if cur.vertices.len() + 6 > aligned_max && !cur.vertices.is_empty() {
                    chunks.push(std::mem::replace(
                        &mut cur,
                        UiCompiledBatch {
                            retained_atlases: self.retained_atlases.clone(),
                            ..Default::default()
                        },
                    ));
                }
                let avail = ((aligned_max - cur.vertices.len()) / 6) * 6;
                let rem = end - cursor;
                let take = rem.min(avail.max(6));
                if take == 0 || take > rem {
                    return Err("draw call vertex range is not quad-aligned".to_string());
                }
                let dst_start = cur.vertices.len();
                cur.vertices
                    .extend_from_slice(&self.vertices[cursor..cursor + take]);
                let dst_end = cur.vertices.len();
                cur.draw_calls.push(UiDrawCall {
                    texture_id: dc.texture_id.clone(),
                    scissor: dc.scissor,
                    vertex_range: dst_start..dst_end,
                });
                cursor += take;
            }
        }
        if !cur.vertices.is_empty() {
            chunks.push(cur);
        }
        Ok(chunks)
    }

    /// Appends a rotated quad using an explicit BMFont channel mask.
    #[allow(clippy::too_many_arguments)]
    pub fn push_rect_quad_chnl(
        &mut self,
        texture_id: UiTextureKey,
        scissor: Option<UiScissorPx>,
        rect_px: [f32; 4],
        uv: UiAtlasUv,
        rotation_rad: f32,
        color: [f32; 4],
        chnl_mask: [f32; 4],
        vp_w: u32,
        vp_h: u32,
    ) -> bool {
        let Some(sc) = resolve_scissor(scissor, vp_w, vp_h) else {
            return false;
        };
        let Some(rect) = sanitize_rect(rect_px) else {
            return false;
        };
        let col = sanitize_color(color);
        if col[3] <= 0.0 {
            return false;
        }
        push_quad_chnl(
            self,
            texture_id,
            sc,
            rect,
            uv,
            rotation_rad,
            col,
            chnl_mask,
            vp_w,
            vp_h,
        )
    }
}

/// Top-down `wgpu` UV rectangle (`v0` is top edge, `v1` is bottom edge).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiAtlasUv {
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
}

impl UiAtlasUv {
    fn from_klei_opengl_uv(u1: f32, u2: f32, v1: f32, v2: f32) -> Option<Self> {
        if ![u1, u2, v1, v2].iter().all(|v| v.is_finite()) {
            return None;
        }
        // Klei XML uses OpenGL bottom-up V; KTEX is decoded with flip_vertical=true.
        Some(Self {
            u0: u1.clamp(0.0, 1.0),
            v0: (1.0 - v2).clamp(0.0, 1.0),
            u1: u2.clamp(0.0, 1.0),
            v1: (1.0 - v1).clamp(0.0, 1.0),
        })
    }

    fn is_valid(self) -> bool {
        [self.u0, self.v0, self.u1, self.v1]
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
    }
}

/// Decoded RGBA8 UI atlas and normalized element UV lookup table.
#[derive(Debug, Clone)]
pub struct UiAtlasTexture {
    pub id: u32,
    pub key: String,
    pub texture_path: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub elements: HashMap<String, UiAtlasUv>,
}

impl UiAtlasTexture {
    /// Looks up a named element such as `button_long.tex` or `images/inv_slot.tex`.
    pub fn element_uv(&self, texture_name: &str) -> Option<UiAtlasUv> {
        let lower = normalize_path(texture_name);
        if lower.is_empty() {
            return None;
        }
        if let Some(uv) = self.elements.get(&lower) {
            return Some(*uv);
        }
        let base = basename_lower(&lower);
        if let Some(uv) = self.elements.get(&base) {
            return Some(*uv);
        }
        if !base.ends_with(".tex") {
            let with_ext = format!("{base}.tex");
            return self.elements.get(&with_ext).copied();
        }
        None
    }

    fn byte_len(&self) -> usize {
        self.rgba.len()
    }
}

/// Bounded LRU cache of decoded Klei XML+KTEX UI atlases with negative caching.
pub struct UiAtlasCache {
    max_atlases: usize,
    max_bytes: usize,
    max_negative: usize,
    current_bytes: usize,
    next_texture_id: u32,
    entries: HashMap<String, Arc<UiAtlasTexture>>,
    id_to_key: HashMap<u32, String>,
    lru_order: VecDeque<String>,
    pinned_ids: HashSet<u32>,
    negative_set: HashSet<String>,
    negative_order: VecDeque<String>,
    evicted_ids: Vec<u32>,
}

impl Default for UiAtlasCache {
    fn default() -> Self {
        Self::with_limits(
            DEFAULT_MAX_ATLAS_COUNT,
            DEFAULT_MAX_ATLAS_BYTES,
            DEFAULT_MAX_NEGATIVE_CACHE,
        )
    }
}

impl UiAtlasCache {
    /// Creates an atlas cache with explicit LRU count, RGBA byte, and negative-cache caps.
    pub fn with_limits(max_atlases: usize, max_bytes: usize, max_negative: usize) -> Self {
        Self {
            max_atlases,
            max_bytes,
            max_negative,
            current_bytes: 0,
            next_texture_id: 1,
            entries: HashMap::new(),
            id_to_key: HashMap::new(),
            lru_order: VecDeque::new(),
            pinned_ids: HashSet::new(),
            negative_set: HashSet::new(),
            negative_order: VecDeque::new(),
            evicted_ids: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn byte_size(&self) -> usize {
        self.current_bytes
    }

    pub fn negative_cache_len(&self) -> usize {
        self.negative_set.len()
    }

    #[cfg(test)]
    fn negative_order_len(&self) -> usize {
        self.negative_order.len()
    }

    pub fn clear_negative_cache(&mut self) {
        self.negative_set.clear();
        self.negative_order.clear();
    }

    /// Pins a texture ID so LRU eviction skips it until [`Self::end_batch_pin`].
    pub fn pin_texture(&mut self, id: u32) {
        self.pinned_ids.insert(id);
    }

    /// Releases all batch pins and trims cache occupancy back within configured limits.
    pub fn end_batch_pin(&mut self) {
        self.pinned_ids.clear();
        self.evict_excess(0);
    }

    /// Drains texture IDs evicted since the previous call so GPU caches can release them.
    pub fn drain_evicted_ids(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.evicted_ids)
    }

    /// Returns the IDs of all currently CPU-resident atlases.
    pub fn resident_ids(&self) -> HashSet<u32> {
        self.id_to_key.keys().copied().collect()
    }

    /// Iterates over all currently resident atlases.
    pub fn iter_textures(&self) -> impl Iterator<Item = &UiAtlasTexture> {
        self.entries.values().map(Arc::as_ref)
    }

    /// Looks up a resident atlas by its unique texture ID without touching LRU order.
    pub fn texture_by_id(&self, id: u32) -> Option<&UiAtlasTexture> {
        let key = self.id_to_key.get(&id)?;
        self.entries.get(key).map(Arc::as_ref)
    }

    /// Returns a cloned `Arc` handle to a resident atlas by its texture ID.
    pub fn texture_arc_by_id(&self, id: u32) -> Option<Arc<UiAtlasTexture>> {
        let key = self.id_to_key.get(&id)?;
        self.entries.get(key).cloned()
    }

    /// Looks up a resident atlas by normalized key without loading from disk.
    pub fn get_cached(&self, atlas_key: &str) -> Option<&UiAtlasTexture> {
        let key = normalize_path(atlas_key);
        self.entries.get(&key).map(Arc::as_ref)
    }

    /// Inserts a pre-decoded atlas (useful for synthetic tests and procedural assets).
    /// Returns `None` if the atlas is invalid or exceeds configured cache limits.
    pub fn insert_decoded(
        &mut self,
        atlas_key: &str,
        texture_path: &str,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        elements: HashMap<String, UiAtlasUv>,
    ) -> Option<u32> {
        let key = normalize_path(atlas_key);
        if key.is_empty() || width == 0 || height == 0 || self.max_atlases == 0 {
            return None;
        }
        let expected_bytes = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        if rgba.len() != expected_bytes || expected_bytes > self.max_bytes {
            return None;
        }
        if self.entries.contains_key(&key) {
            self.remove_entry(&key);
        }
        self.remove_negative(&key);
        let id = self.allocate_id();
        let tex = Arc::new(UiAtlasTexture {
            id,
            key: key.clone(),
            texture_path: normalize_path(texture_path),
            width,
            height,
            rgba,
            elements,
        });
        self.insert_entry(key, tex);
        Some(id)
    }

    /// Loads or retrieves an official DST or mod XML atlas + companion KTEX texture from `vfs`.
    pub fn get_or_load(&mut self, vfs: &VirtualFs, atlas_key: &str) -> Option<&UiAtlasTexture> {
        let key = normalize_path(atlas_key);
        if key.is_empty() || self.max_atlases == 0 {
            return None;
        }
        if self.entries.contains_key(&key) {
            self.touch_lru(&key);
            return self.entries.get(&key).map(Arc::as_ref);
        }
        if self.negative_set.contains(&key) {
            return None;
        }
        let Some(tex) = self.load_from_vfs(vfs, &key) else {
            self.record_negative(&key);
            return None;
        };
        if tex.byte_len() > self.max_bytes {
            return None;
        }
        self.remove_negative(&key);
        self.insert_entry(key.clone(), Arc::new(tex));
        self.entries.get(&key).map(Arc::as_ref)
    }

    /// Resolves `(texture_id, uv)` for `texture_name` inside `atlas_key`, loading on demand.
    pub fn resolve_element(
        &mut self,
        vfs: &VirtualFs,
        atlas_key: &str,
        texture_name: &str,
    ) -> Option<(u32, UiAtlasUv)> {
        let atlas = self.get_or_load(vfs, atlas_key)?;
        let uv = atlas.element_uv(texture_name)?;
        Some((atlas.id, uv))
    }

    /// Resolves `(texture_id, uv)` only from already-resident atlases (zero VFS I/O).
    pub fn resolve_cached_element(
        &mut self,
        atlas_key: &str,
        texture_name: &str,
    ) -> Option<(u32, UiAtlasUv)> {
        let key = normalize_path(atlas_key);
        if !self.entries.contains_key(&key) {
            return None;
        }
        self.touch_lru(&key);
        let atlas = self.entries.get(&key)?;
        let uv = atlas.element_uv(texture_name)?;
        Some((atlas.id, uv))
    }

    fn load_from_vfs(&mut self, vfs: &VirtualFs, key: &str) -> Option<UiAtlasTexture> {
        let xml_bytes = vfs.read_file(key).ok()?;
        if xml_bytes.len() > MAX_ATLAS_XML_BYTES {
            return None;
        }
        let xml_text = String::from_utf8(xml_bytes).ok()?;
        let parsed = parse_atlas_xml(&xml_text).ok()?;
        let tex_path = resolve_companion_texture_path(key, &parsed.texture_filename, vfs)?;
        let tex_bytes = vfs.read_file(&tex_path).ok()?;
        let raw_cap = MAX_KTEX_RAW_BYTES.max(self.max_bytes.saturating_add(1024));
        validate_ktex_budget(&tex_bytes, raw_cap, self.max_bytes).ok()?;
        let (decoded, _) = decode_mip0(&tex_bytes, true).ok()?;
        if decoded.width == 0 || decoded.height == 0 {
            return None;
        }
        let expected_bytes = (decoded.width as usize)
            .checked_mul(decoded.height as usize)?
            .checked_mul(4)?;
        if expected_bytes > self.max_bytes || decoded.rgba.len() != expected_bytes {
            return None;
        }
        let mut elements = HashMap::with_capacity(parsed.elements.len());
        for (name, elem) in parsed.elements {
            let Some(uv) = UiAtlasUv::from_klei_opengl_uv(elem.u1, elem.u2, elem.v1, elem.v2)
            else {
                continue;
            };
            let norm_name = normalize_path(&name);
            if norm_name.is_empty() {
                continue;
            }
            let base = basename_lower(&norm_name);
            elements.entry(norm_name).or_insert(uv);
            if !base.is_empty() {
                elements.entry(base).or_insert(uv);
            }
        }
        let id = self.allocate_id();
        Some(UiAtlasTexture {
            id,
            key: key.to_owned(),
            texture_path: tex_path,
            width: decoded.width,
            height: decoded.height,
            rgba: decoded.rgba,
            elements,
        })
    }

    fn allocate_id(&mut self) -> u32 {
        let id = self.next_texture_id;
        self.next_texture_id = self.next_texture_id.wrapping_add(1).max(1);
        id
    }

    fn evict_excess(&mut self, incoming_bytes: usize) {
        let reserve_slot = usize::from(incoming_bytes > 0);
        let mut idx = 0usize;
        while idx < self.lru_order.len()
            && (self.entries.len() + reserve_slot > self.max_atlases
                || self.current_bytes.saturating_add(incoming_bytes) > self.max_bytes)
        {
            let is_pinned = self
                .entries
                .get(&self.lru_order[idx])
                .is_some_and(|tex| self.pinned_ids.contains(&tex.id));
            if is_pinned {
                idx += 1;
                continue;
            }
            let victim_key = self.lru_order.remove(idx).expect("index checked");
            self.remove_entry(&victim_key);
        }
    }

    fn insert_entry(&mut self, key: String, tex: Arc<UiAtlasTexture>) {
        let bytes = tex.byte_len();
        self.evict_excess(bytes);
        let id = tex.id;
        self.current_bytes = self.current_bytes.saturating_add(bytes);
        self.id_to_key.insert(id, key.clone());
        self.entries.insert(key.clone(), tex);
        self.lru_order.push_back(key);
    }

    fn remove_entry(&mut self, key: &str) {
        if let Some(removed) = self.entries.remove(key) {
            self.current_bytes = self.current_bytes.saturating_sub(removed.byte_len());
            self.id_to_key.remove(&removed.id);
            self.pinned_ids.remove(&removed.id);
            self.evicted_ids.push(removed.id);
        }
        self.lru_order.retain(|k| k != key);
    }

    fn touch_lru(&mut self, key: &str) {
        if self.lru_order.back().map(String::as_str) == Some(key) {
            return;
        }
        self.lru_order.retain(|k| k != key);
        self.lru_order.push_back(key.to_owned());
    }

    fn remove_negative(&mut self, key: &str) {
        if self.negative_set.remove(key) {
            self.negative_order.retain(|k| k != key);
        }
    }

    fn record_negative(&mut self, key: &str) {
        if self.max_negative == 0 || self.negative_set.contains(key) {
            return;
        }
        while self.negative_set.len() >= self.max_negative {
            let Some(oldest) = self.negative_order.pop_front() else {
                break;
            };
            self.negative_set.remove(&oldest);
        }
        if self.negative_set.insert(key.to_owned()) {
            self.negative_order.push_back(key.to_owned());
        }
    }
}

fn validate_ktex_budget(
    ktex_bytes: &[u8],
    max_raw_bytes: usize,
    max_rgba_bytes: usize,
) -> Result<(u32, u32), UiFontError> {
    if ktex_bytes.len() > max_raw_bytes {
        return Err(UiFontError::DecodeFailed(format!(
            "KTEX raw size {} exceeds cap {max_raw_bytes}",
            ktex_bytes.len()
        )));
    }
    let (header, _) =
        KtexHeader::parse(ktex_bytes).map_err(|e| UiFontError::DecodeFailed(e.to_string()))?;
    let mip0 = header
        .mips
        .first()
        .ok_or_else(|| UiFontError::DecodeFailed("KTEX has no mip0 descriptor".into()))?;
    if mip0.width == 0 || mip0.height == 0 {
        return Err(UiFontError::DecodeFailed("KTEX mip0 has zero dimensions".into()));
    }
    let rgba_bytes = (mip0.width as usize)
        .checked_mul(mip0.height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| UiFontError::DecodeFailed("KTEX dimensions overflow".into()))?;
    if rgba_bytes > max_rgba_bytes {
        return Err(UiFontError::DecodeFailed(format!(
            "KTEX decoded size {rgba_bytes} exceeds budget {max_rgba_bytes}"
        )));
    }
    Ok((u32::from(mip0.width), u32::from(mip0.height)))
}

fn resolve_companion_texture_path(
    atlas_xml_key: &str,
    texture_filename: &str,
    vfs: &VirtualFs,
) -> Option<String> {
    let raw_tex = normalize_path(texture_filename);
    if raw_tex.is_empty() {
        return None;
    }
    if let Some((parent, _)) = atlas_xml_key.rsplit_once('/') {
        let relative = normalize_path(&format!("{parent}/{raw_tex}"));
        if vfs.exists(&relative) {
            return Some(relative);
        }
    }
    if vfs.exists(&raw_tex) {
        return Some(raw_tex);
    }
    None
}

/// Errors produced when parsing BMFont `.fnt` descriptors or loading font pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiFontError {
    InvalidFormat(String),
    DecodeFailed(String),
}

impl std::fmt::Display for UiFontError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidFormat(msg) => write!(f, "invalid BMFont descriptor: {msg}"),
            Self::DecodeFailed(msg) => write!(f, "font texture decode failed: {msg}"),
        }
    }
}

impl std::error::Error for UiFontError {}

/// Single glyph metric record from a bitmap font atlas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiGlyph {
    pub id: u32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub x_offset: f32,
    pub y_offset: f32,
    pub x_advance: f32,
    pub page: u32,
    pub chnl: u8,
    pub uv: UiAtlasUv,
}

/// Decoded RGBA8 page texture attached to a [`UiBitmapFont`].
#[derive(Debug, Clone)]
pub struct UiFontPageTexture {
    pub file: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Laid-out glyph ready for vertex emission or software rasterization.
#[derive(Debug, Clone, PartialEq)]
pub struct UiPlacedGlyph {
    pub ch: char,
    pub page: u32,
    pub chnl: u8,
    pub rect_px: [f32; 4],
    pub uv: UiAtlasUv,
}

/// Line metadata returned by [`UiBitmapFont::layout_text`].
#[derive(Debug, Clone, PartialEq)]
pub struct UiTextLine {
    pub text: String,
    pub width_px: f32,
    pub y_offset_px: f32,
}

/// Result of laying out and optionally word-wrapping a UTF-8 string.
#[derive(Debug, Clone, Default)]
pub struct UiTextLayout {
    pub lines: Vec<UiTextLine>,
    pub glyphs: Vec<UiPlacedGlyph>,
    pub bounds_w: f32,
    pub bounds_h: f32,
}

/// Bitmap font supporting both built-in crisp ASCII+CJK fallback glyphs and
/// official DST BMFont `.fnt` (XML or plain-text) + `.tex` font pages.
#[derive(Debug, Clone)]
pub struct UiBitmapFont {
    pub font_key: String,
    pub base_size_px: f32,
    pub line_height_px: f32,
    pub scale_w: f32,
    pub scale_h: f32,
    glyphs: HashMap<u32, UiGlyph>,
    kernings: HashMap<(u32, u32), f32>,
    fallback_glyph: Option<UiGlyph>,
    pages: HashMap<u32, UiFontPageTexture>,
    page_files: HashMap<u32, String>,
}

impl UiBitmapFont {
    /// Builds the zero-dependency crisp 5x7 ASCII font with a clean CJK/Unicode box fallback.
    pub fn builtin() -> Self {
        let count = BUILTIN_FALLBACK_INDEX + 1;
        let rows = count.div_ceil(BUILTIN_COLS);
        let tex_w = BUILTIN_COLS * BUILTIN_CELL_W;
        let tex_h = rows * BUILTIN_CELL_H;
        let mut rgba = vec![0u8; (tex_w * tex_h * 4) as usize];
        let mut glyphs = HashMap::with_capacity(count as usize);

        for idx in 0..count {
            let cell_x = (idx % BUILTIN_COLS) * BUILTIN_CELL_W;
            let cell_y = (idx / BUILTIN_COLS) * BUILTIN_CELL_H;
            let code = BUILTIN_GLYPH_FIRST + idx;
            let is_fallback = idx == BUILTIN_FALLBACK_INDEX;
            let bitmap = if is_fallback {
                [0x1F, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1F]
            } else {
                builtin_glyph_5x7(char::from_u32(code).unwrap_or('?'))
            };
            for (ry, bits) in bitmap.iter().enumerate() {
                for rx in 0..5u32 {
                    if (bits & (1 << (4 - rx))) != 0 {
                        let px = cell_x + rx;
                        let py = cell_y + ry as u32;
                        let off = ((py * tex_w + px) * 4) as usize;
                        rgba[off..off + 4].copy_from_slice(&[255, 255, 255, 255]);
                    }
                }
            }
            let uv = UiAtlasUv {
                u0: cell_x as f32 / tex_w as f32,
                v0: cell_y as f32 / tex_h as f32,
                u1: (cell_x + 5) as f32 / tex_w as f32,
                v1: (cell_y + 7) as f32 / tex_h as f32,
            };
            let glyph = UiGlyph {
                id: code,
                x: cell_x as f32,
                y: cell_y as f32,
                width: 5.0,
                height: 7.0,
                x_offset: 0.0,
                y_offset: 0.0,
                x_advance: if is_fallback { 7.0 } else { 6.0 },
                page: 0,
                chnl: 15,
                uv,
            };
            if !is_fallback {
                glyphs.insert(code, glyph);
            }
        }

        let fb_cell_x = (BUILTIN_FALLBACK_INDEX % BUILTIN_COLS) * BUILTIN_CELL_W;
        let fb_cell_y = (BUILTIN_FALLBACK_INDEX / BUILTIN_COLS) * BUILTIN_CELL_H;
        let fallback_glyph = Some(UiGlyph {
            id: 0xFFFD,
            x: fb_cell_x as f32,
            y: fb_cell_y as f32,
            width: 5.0,
            height: 7.0,
            x_offset: 0.0,
            y_offset: 0.0,
            x_advance: 7.0,
            page: 0,
            chnl: 15,
            uv: UiAtlasUv {
                u0: fb_cell_x as f32 / tex_w as f32,
                v0: fb_cell_y as f32 / tex_h as f32,
                u1: (fb_cell_x + 5) as f32 / tex_w as f32,
                v1: (fb_cell_y + 7) as f32 / tex_h as f32,
            },
        });

        let mut pages = HashMap::new();
        pages.insert(
            0,
            UiFontPageTexture {
                file: BUILTIN_FONT_KEY.to_owned(),
                width: tex_w,
                height: tex_h,
                rgba,
            },
        );

        Self {
            font_key: BUILTIN_FONT_KEY.to_owned(),
            base_size_px: BUILTIN_BASE_HEIGHT,
            line_height_px: BUILTIN_BASE_HEIGHT,
            scale_w: tex_w as f32,
            scale_h: tex_h as f32,
            glyphs,
            kernings: HashMap::new(),
            fallback_glyph,
            pages,
            page_files: HashMap::new(),
        }
    }

    /// Parses a BMFont `.fnt` descriptor in either XML format (shipped by DST's
    /// `fonts/*.zip`) or plain-text format.
    pub fn parse_bmfont_fnt(src: &str, font_key: impl Into<String>) -> Result<Self, UiFontError> {
        let trimmed = src.trim_start_matches('\u{feff}').trim_start();
        let key = font_key.into();
        if trimmed.starts_with('<') {
            parse_bmfont_xml(trimmed, key)
        } else {
            parse_bmfont_text(trimmed, key)
        }
    }

    /// Attaches a decoded top-down RGBA8 texture for a BMFont page index.
    pub fn attach_page_texture(
        &mut self,
        page: u32,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Result<(), UiFontError> {
        if width == 0 || height == 0 {
            return Err(UiFontError::DecodeFailed("zero-sized font page".into()));
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| UiFontError::DecodeFailed("font page size overflow".into()))?;
        if rgba.len() != expected {
            return Err(UiFontError::DecodeFailed(format!(
                "font page byte mismatch: got {}, expected {expected}",
                rgba.len()
            )));
        }
        let file = self
            .page_files
            .get(&page)
            .cloned()
            .unwrap_or_else(|| format!("{}_page_{page}.tex", self.font_key));
        self.pages.insert(
            page,
            UiFontPageTexture {
                file,
                width,
                height,
                rgba,
            },
        );
        Ok(())
    }

    /// Decodes a KTEX `.tex` font page (e.g. `font.tex` from DST `fonts/*.zip`)
    /// using top-down orientation and attaches it to `page`.
    pub fn load_page_ktex(&mut self, page: u32, ktex_bytes: &[u8]) -> Result<(), UiFontError> {
        self.load_page_ktex_with_limit(page, ktex_bytes, DEFAULT_MAX_FONT_PAGE_BYTES)
    }

    /// Decodes a KTEX `.tex` font page after verifying header dimensions fit `max_rgba_bytes`.
    pub fn load_page_ktex_with_limit(
        &mut self,
        page: u32,
        ktex_bytes: &[u8],
        max_rgba_bytes: usize,
    ) -> Result<(), UiFontError> {
        let raw_cap = MAX_KTEX_RAW_BYTES.max(max_rgba_bytes.saturating_add(1024));
        validate_ktex_budget(ktex_bytes, raw_cap, max_rgba_bytes)?;
        let (decoded, _) =
            decode_mip0(ktex_bytes, true).map_err(|e| UiFontError::DecodeFailed(e.to_string()))?;
        self.attach_page_texture(page, decoded.width, decoded.height, decoded.rgba)
    }

    pub fn glyph_count(&self) -> usize {
        self.glyphs.len()
    }

    pub fn glyph(&self, ch: char) -> Option<&UiGlyph> {
        self.glyphs.get(&(ch as u32))
    }

    pub fn page_file(&self, page: u32) -> Option<&str> {
        self.page_files.get(&page).map(String::as_str)
    }

    /// Returns all descriptor page IDs sorted ascending (not restricted to `0..16`).
    pub fn page_ids(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.page_files.keys().copied().collect();
        ids.sort_unstable();
        ids
    }

    /// Validates that every glyph references a loaded page texture ID.
    pub fn validate_glyph_pages(&self) -> Result<(), UiFontError> {
        for g in self.glyphs.values() {
            if !self.pages.contains_key(&g.page) {
                return Err(UiFontError::InvalidFormat(format!(
                    "glyph {} references missing BMFont page {}",
                    g.id, g.page
                )));
            }
        }
        Ok(())
    }

    pub fn page_texture(&self, page: u32) -> Option<&UiFontPageTexture> {
        self.pages.get(&page)
    }

    pub fn pages(&self) -> impl Iterator<Item = (u32, &UiFontPageTexture)> {
        self.pages.iter().map(|(&id, tex)| (id, tex))
    }

    pub fn kerning(&self, first: char, second: char) -> f32 {
        self.kernings
            .get(&(first as u32, second as u32))
            .copied()
            .unwrap_or(0.0)
    }

    /// Measures a single glyph advance at `size_px`, giving CJK/wide runes a clean box advance.
    fn glyph_metrics(&self, ch: char, scale: f32) -> (Option<UiGlyph>, f32) {
        if let Some(g) = self.glyphs.get(&(ch as u32)) {
            return (Some(*g), g.x_advance * scale);
        }
        if let Some(fb) = self.fallback_glyph {
            let wide_mult = if is_cjk_or_wide(ch) { 1.4 } else { 1.0 };
            return (Some(fb), fb.x_advance * wide_mult * scale);
        }
        (None, self.base_size_px * 0.5 * scale)
    }

    /// Lays out and word-wraps `text` safely for ASCII and UTF-8/CJK strings.
    pub fn layout_text(
        &self,
        text: &str,
        size_px: f32,
        h_align: i32,
        max_width_px: Option<f32>,
    ) -> UiTextLayout {
        if text.is_empty() || !size_px.is_finite() || size_px <= 0.0 || self.base_size_px <= 0.0 {
            return UiTextLayout::default();
        }
        let scale = size_px / self.base_size_px;
        let line_h = (self.line_height_px * scale).max(size_px * 0.8);
        let wrap_w = max_width_px.filter(|w| w.is_finite() && *w > 0.0);

        let wrapped_lines = self.wrap_lines(text, scale, wrap_w);
        let mut lines = Vec::with_capacity(wrapped_lines.len());
        let mut glyphs = Vec::new();
        let mut max_line_w = 0.0f32;

        for (line_idx, line_str) in wrapped_lines.into_iter().enumerate() {
            let line_w = self.measure_line_px(&line_str, scale);
            max_line_w = max_line_w.max(line_w);
            let align_x = match UiTextAlign::from_klei_anchor(h_align) {
                UiTextAlign::Center => -line_w * 0.5,
                UiTextAlign::Left => 0.0,
                UiTextAlign::Right => -line_w,
            };
            let line_y = line_idx as f32 * line_h;
            let mut cursor_x = align_x;
            let mut prev: Option<char> = None;

            for ch in line_str.chars() {
                if let Some(p) = prev {
                    cursor_x += self.kerning(p, ch) * scale;
                }
                let (glyph_opt, advance) = self.glyph_metrics(ch, scale);
                if let Some(g) = glyph_opt {
                    let is_wide_fallback = !self.glyphs.contains_key(&(ch as u32))
                        && is_cjk_or_wide(ch);
                    let w_mult = if is_wide_fallback { 1.4 } else { 1.0 };
                    let gw = g.width * w_mult * scale;
                    let gh = g.height * scale;
                    if gw > 0.0 && gh > 0.0 && g.uv.is_valid() {
                        glyphs.push(UiPlacedGlyph {
                            ch,
                            page: g.page,
                            chnl: g.chnl,
                            rect_px: [
                                cursor_x + g.x_offset * scale,
                                line_y + g.y_offset * scale,
                                gw,
                                gh,
                            ],
                            uv: g.uv,
                        });
                    }
                }
                cursor_x += advance;
                prev = Some(ch);
            }

            lines.push(UiTextLine {
                text: line_str,
                width_px: line_w,
                y_offset_px: line_y,
            });
        }

        let bounds_h = lines.len() as f32 * line_h;
        UiTextLayout {
            lines,
            glyphs,
            bounds_w: max_line_w,
            bounds_h,
        }
    }

    fn measure_line_px(&self, line: &str, scale: f32) -> f32 {
        let mut width = 0.0f32;
        let mut prev: Option<char> = None;
        for ch in line.chars() {
            if let Some(p) = prev {
                width += self.kerning(p, ch) * scale;
            }
            let (_, adv) = self.glyph_metrics(ch, scale);
            width += adv;
            prev = Some(ch);
        }
        width
    }

    fn wrap_lines(&self, text: &str, scale: f32, wrap_w: Option<f32>) -> Vec<String> {
        let mut out = Vec::new();
        for paragraph in text.replace("\r\n", "\n").split('\n') {
            let Some(max_w) = wrap_w else {
                out.push(paragraph.to_owned());
                continue;
            };
            if paragraph.is_empty() {
                out.push(String::new());
                continue;
            }
            let mut cur = String::new();
            let mut cur_w = 0.0f32;
            let mut cur_last: Option<char> = None;
            let mut word = String::new();
            let mut word_w = 0.0f32;
            let mut word_last: Option<char> = None;

            let push_broken_word =
                |out: &mut Vec<String>, cur: &mut String, cur_w: &mut f32, cur_last: &mut Option<char>, word: &str| {
                    for ch in word.chars() {
                        let (_, adv) = self.glyph_metrics(ch, scale);
                        let k = cur_last.map_or(0.0, |p| self.kerning(p, ch) * scale);
                        if !cur.is_empty() && *cur_w + k + adv > max_w {
                            out.push(std::mem::take(cur));
                            cur.push(ch);
                            *cur_w = adv;
                        } else {
                            cur.push(ch);
                            *cur_w += k + adv;
                        }
                        *cur_last = Some(ch);
                    }
                };

            let flush_word = |out: &mut Vec<String>,
                              cur: &mut String,
                              cur_w: &mut f32,
                              cur_last: &mut Option<char>,
                              word: &mut String,
                              word_w: &mut f32,
                              word_last: &mut Option<char>| {
                if word.is_empty() {
                    return;
                }
                let boundary_k = match (*cur_last, word.chars().next()) {
                    (Some(p), Some(n)) => self.kerning(p, n) * scale,
                    _ => 0.0,
                };
                if cur.is_empty() {
                    if *word_w <= max_w {
                        cur.push_str(word);
                        *cur_w = *word_w;
                        *cur_last = *word_last;
                    } else {
                        push_broken_word(out, cur, cur_w, cur_last, word);
                    }
                } else if *cur_w + boundary_k + *word_w <= max_w {
                    cur.push_str(word);
                    *cur_w += boundary_k + *word_w;
                    *cur_last = *word_last;
                } else {
                    let trimmed = cur.trim_end().to_owned();
                    out.push(trimmed);
                    cur.clear();
                    *cur_w = 0.0;
                    *cur_last = None;
                    if *word_w <= max_w {
                        cur.push_str(word);
                        *cur_w = *word_w;
                        *cur_last = *word_last;
                    } else {
                        push_broken_word(out, cur, cur_w, cur_last, word);
                    }
                }
                word.clear();
                *word_w = 0.0;
                *word_last = None;
            };

            for ch in paragraph.chars() {
                let (_, adv) = self.glyph_metrics(ch, scale);
                if ch.is_whitespace() {
                    flush_word(
                        &mut out,
                        &mut cur,
                        &mut cur_w,
                        &mut cur_last,
                        &mut word,
                        &mut word_w,
                        &mut word_last,
                    );
                    let k = cur_last.map_or(0.0, |p| self.kerning(p, ch) * scale);
                    if !cur.is_empty() && cur_w + k + adv <= max_w {
                        cur.push(ch);
                        cur_w += k + adv;
                        cur_last = Some(ch);
                    } else if !cur.is_empty() {
                        out.push(cur.trim_end().to_owned());
                        cur.clear();
                        cur_w = 0.0;
                        cur_last = None;
                    }
                } else if is_cjk_or_wide(ch) {
                    flush_word(
                        &mut out,
                        &mut cur,
                        &mut cur_w,
                        &mut cur_last,
                        &mut word,
                        &mut word_w,
                        &mut word_last,
                    );
                    let k = cur_last.map_or(0.0, |p| self.kerning(p, ch) * scale);
                    if !cur.is_empty() && cur_w + k + adv > max_w {
                        out.push(cur.trim_end().to_owned());
                        cur.clear();
                        cur.push(ch);
                        cur_w = adv;
                    } else {
                        cur.push(ch);
                        cur_w += k + adv;
                    }
                    cur_last = Some(ch);
                } else {
                    let k = word_last.map_or(0.0, |p| self.kerning(p, ch) * scale);
                    word.push(ch);
                    word_w += k + adv;
                    word_last = Some(ch);
                }
            }
            flush_word(
                &mut out,
                &mut cur,
                &mut cur_w,
                &mut cur_last,
                &mut word,
                &mut word_w,
                &mut word_last,
            );
            if !cur.is_empty() {
                out.push(cur.trim_end().to_owned());
            }
        }
        out
    }
}

fn parse_bmfont_xml(xml: &str, font_key: String) -> Result<UiBitmapFont, UiFontError> {
    let mut base_size_px = 0.0f32;
    let mut line_height_px = 0.0f32;
    let mut scale_w = 0.0f32;
    let mut scale_h = 0.0f32;
    let mut kernings = HashMap::new();
    let mut page_files = HashMap::new();
    let mut raw_chars = Vec::<(u32, f32, f32, f32, f32, f32, f32, f32, u32, u8)>::new();

    let mut cursor = 0usize;
    while let Some(rel) = xml[cursor..].find('<') {
        let start = cursor + rel;
        let Some(end_rel) = xml[start + 1..].find('>') else {
            return Err(UiFontError::InvalidFormat("unterminated XML tag".into()));
        };
        let end = start + 1 + end_rel;
        let raw = xml[start + 1..end].trim();
        cursor = end + 1;
        if raw.is_empty() || raw.starts_with('/') || raw.starts_with('?') || raw.starts_with('!') {
            continue;
        }
        let raw = raw.strip_suffix('/').unwrap_or(raw).trim();
        let split = raw.find(char::is_whitespace).unwrap_or(raw.len());
        let tag = &raw[..split];
        let attrs = &raw[split..];

        if tag.eq_ignore_ascii_case("info") {
            if let Some(sz) = parse_attr_f32(attrs, "size") {
                base_size_px = sz.abs();
            }
        } else if tag.eq_ignore_ascii_case("common") {
            if let Some(lh) = parse_attr_f32(attrs, "lineHeight") {
                line_height_px = lh;
            }
            if let Some(sw) = parse_attr_f32(attrs, "scaleW") {
                scale_w = sw;
            }
            if let Some(sh) = parse_attr_f32(attrs, "scaleH") {
                scale_h = sh;
            }
        } else if tag.eq_ignore_ascii_case("page") {
            if let (Some(id), Some(file)) = (parse_attr_u32(attrs, "id"), parse_attr_str(attrs, "file")) {
                page_files.insert(id, normalize_path(&file));
            }
        } else if tag.eq_ignore_ascii_case("char") {
            let Some(id) = parse_attr_u32(attrs, "id") else {
                continue;
            };
            let x = parse_attr_f32(attrs, "x").unwrap_or(0.0);
            let y = parse_attr_f32(attrs, "y").unwrap_or(0.0);
            let w = parse_attr_f32(attrs, "width").unwrap_or(0.0);
            let h = parse_attr_f32(attrs, "height").unwrap_or(0.0);
            let xo = parse_attr_f32(attrs, "xoffset").unwrap_or(0.0);
            let yo = parse_attr_f32(attrs, "yoffset").unwrap_or(0.0);
            let xa = parse_attr_f32(attrs, "xadvance").unwrap_or(w);
            let page = parse_attr_u32(attrs, "page").unwrap_or(0);
            let chnl = parse_attr_u32(attrs, "chnl").unwrap_or(15).min(255) as u8;
            raw_chars.push((id, x, y, w, h, xo, yo, xa, page, chnl));
        } else if tag.eq_ignore_ascii_case("kerning") {
            if let (Some(first), Some(second), Some(amount)) = (
                parse_attr_u32(attrs, "first"),
                parse_attr_u32(attrs, "second"),
                parse_attr_f32(attrs, "amount"),
            ) {
                if amount.is_finite() {
                    kernings.insert((first, second), amount);
                }
            }
        }
    }

    finalize_bmfont(
        font_key,
        base_size_px,
        line_height_px,
        scale_w,
        scale_h,
        raw_chars,
        kernings,
        page_files,
    )
}

fn parse_bmfont_text(src: &str, font_key: String) -> Result<UiBitmapFont, UiFontError> {
    let mut base_size_px = 0.0f32;
    let mut line_height_px = 0.0f32;
    let mut scale_w = 0.0f32;
    let mut scale_h = 0.0f32;
    let mut kernings = HashMap::new();
    let mut page_files = HashMap::new();
    let mut raw_chars = Vec::<(u32, f32, f32, f32, f32, f32, f32, f32, u32, u8)>::new();

    for line in src.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let split = line.find(char::is_whitespace).unwrap_or(line.len());
        let tag = &line[..split];
        let attrs = &line[split..];
        match tag {
            "info" => {
                if let Some(sz) = parse_kv_f32(attrs, "size") {
                    base_size_px = sz.abs();
                }
            }
            "common" => {
                if let Some(lh) = parse_kv_f32(attrs, "lineHeight") {
                    line_height_px = lh;
                }
                if let Some(sw) = parse_kv_f32(attrs, "scaleW") {
                    scale_w = sw;
                }
                if let Some(sh) = parse_kv_f32(attrs, "scaleH") {
                    scale_h = sh;
                }
            }
            "page" => {
                if let (Some(id), Some(file)) = (parse_kv_u32(attrs, "id"), parse_kv_str(attrs, "file")) {
                    page_files.insert(id, normalize_path(&file));
                }
            }
            "char" => {
                let Some(id) = parse_kv_u32(attrs, "id") else {
                    continue;
                };
                let x = parse_kv_f32(attrs, "x").unwrap_or(0.0);
                let y = parse_kv_f32(attrs, "y").unwrap_or(0.0);
                let w = parse_kv_f32(attrs, "width").unwrap_or(0.0);
                let h = parse_kv_f32(attrs, "height").unwrap_or(0.0);
                let xo = parse_kv_f32(attrs, "xoffset").unwrap_or(0.0);
                let yo = parse_kv_f32(attrs, "yoffset").unwrap_or(0.0);
                let xa = parse_kv_f32(attrs, "xadvance").unwrap_or(w);
                let page = parse_kv_u32(attrs, "page").unwrap_or(0);
                let chnl = parse_kv_u32(attrs, "chnl").unwrap_or(15).min(255) as u8;
                raw_chars.push((id, x, y, w, h, xo, yo, xa, page, chnl));
            }
            "kerning" => {
                if let (Some(first), Some(second), Some(amount)) = (
                    parse_kv_u32(attrs, "first"),
                    parse_kv_u32(attrs, "second"),
                    parse_kv_f32(attrs, "amount"),
                ) {
                    if amount.is_finite() {
                        kernings.insert((first, second), amount);
                    }
                }
            }
            _ => {}
        }
    }

    finalize_bmfont(
        font_key,
        base_size_px,
        line_height_px,
        scale_w,
        scale_h,
        raw_chars,
        kernings,
        page_files,
    )
}

#[allow(clippy::too_many_arguments)]
fn finalize_bmfont(
    font_key: String,
    base_size_px: f32,
    line_height_px: f32,
    scale_w: f32,
    scale_h: f32,
    raw_chars: Vec<(u32, f32, f32, f32, f32, f32, f32, f32, u32, u8)>,
    kernings: HashMap<(u32, u32), f32>,
    page_files: HashMap<u32, String>,
) -> Result<UiBitmapFont, UiFontError> {
    if !scale_w.is_finite() || !scale_h.is_finite() || scale_w <= 0.0 || scale_h <= 0.0 {
        return Err(UiFontError::InvalidFormat("missing or non-positive scaleW/scaleH".into()));
    }
    if raw_chars.is_empty() {
        return Err(UiFontError::InvalidFormat("no glyph entries found".into()));
    }
    let effective_line_h = if line_height_px.is_finite() && line_height_px > 0.0 {
        line_height_px
    } else if base_size_px.is_finite() && base_size_px > 0.0 {
        base_size_px
    } else {
        16.0
    };
    let effective_base = if base_size_px.is_finite() && base_size_px > 0.0 {
        base_size_px
    } else {
        effective_line_h
    };
    let mut glyphs = HashMap::with_capacity(raw_chars.len());
    for (id, x, y, width, height, x_offset, y_offset, x_advance, page, chnl) in raw_chars {
        if ![x, y, width, height, x_offset, y_offset, x_advance]
            .iter()
            .all(|v| v.is_finite())
        {
            continue;
        }
        let uv = UiAtlasUv {
            u0: (x / scale_w).clamp(0.0, 1.0),
            v0: (y / scale_h).clamp(0.0, 1.0),
            u1: ((x + width.max(0.0)) / scale_w).clamp(0.0, 1.0),
            v1: ((y + height.max(0.0)) / scale_h).clamp(0.0, 1.0),
        };
        glyphs.insert(
            id,
            UiGlyph {
                id,
                x,
                y,
                width: width.max(0.0),
                height: height.max(0.0),
                x_offset,
                y_offset,
                x_advance: x_advance.max(0.0),
                page,
                chnl,
                uv,
            },
        );
    }
    let fallback_glyph = glyphs
        .get(&(u32::from(b'?')))
        .or_else(|| glyphs.get(&(u32::from(b' '))))
        .copied();
    Ok(UiBitmapFont {
        font_key,
        base_size_px: effective_base,
        line_height_px: effective_line_h,
        scale_w,
        scale_h,
        glyphs,
        kernings,
        fallback_glyph,
        pages: HashMap::new(),
        page_files,
    })
}

/// Converts top-left pixel coordinates `(x_px, y_px)` into OpenDST NDC coordinates:
/// `(0, 0) -> (-1, 1)` and `(vp_w, vp_h) -> (1, -1)`.
pub fn px_to_ndc(x_px: f32, y_px: f32, vp_w: u32, vp_h: u32) -> [f32; 2] {
    let vw = vp_w.max(1) as f32;
    let vh = vp_h.max(1) as f32;
    let x = (x_px / vw) * 2.0 - 1.0;
    let y = 1.0 - (y_px / vh) * 2.0;
    [x, y]
}

/// Stateful compiler turning [`UiBatchItem`] lists into minimal draw calls.
pub struct UiBatchCompiler {
    font: UiBitmapFont,
}

impl Default for UiBatchCompiler {
    fn default() -> Self {
        Self {
            font: UiBitmapFont::builtin(),
        }
    }
}

impl UiBatchCompiler {
    pub fn with_font(font: UiBitmapFont) -> Self {
        Self { font }
    }

    pub fn font(&self) -> &UiBitmapFont {
        &self.font
    }

    pub fn set_font(&mut self, font: UiBitmapFont) {
        self.font = font;
    }

    /// Compiles `items` for viewport `(vp_w, vp_h)`, resolving atlases from `atlas_cache`
    /// and `vfs` on demand. Items are stably sorted by `z_order` ascending; adjacent
    /// quads sharing `(texture_id, scissor)` are merged into a single [`UiDrawCall`].
    pub fn compile(
        &self,
        items: &[UiBatchItem],
        vp_w: u32,
        vp_h: u32,
        atlas_cache: &mut UiAtlasCache,
        vfs: Option<&VirtualFs>,
    ) -> UiCompiledBatch {
        let mut batch = UiCompiledBatch::default();
        if vp_w == 0 || vp_h == 0 || items.is_empty() {
            batch.skipped_items = items.len();
            return batch;
        }

        let mut order: Vec<usize> = (0..items.len()).collect();
        order.sort_by_key(|&idx| item_z_order(&items[idx]));

        for idx in order {
            match &items[idx] {
                UiBatchItem::SolidQuad {
                    rect_px,
                    color,
                    scissor,
                    ..
                } => {
                    let Some(sc) = resolve_scissor(*scissor, vp_w, vp_h) else {
                        batch.skipped_items += 1;
                        continue;
                    };
                    let Some(rect) = sanitize_rect(*rect_px) else {
                        batch.skipped_items += 1;
                        continue;
                    };
                    let col = sanitize_color(*color);
                    if col[3] <= 0.0 {
                        batch.skipped_items += 1;
                        continue;
                    }
                    if !push_quad(
                        &mut batch,
                        UiTextureKey::SolidWhite,
                        sc,
                        rect,
                        UiAtlasUv {
                            u0: 0.5,
                            v0: 0.5,
                            u1: 0.5,
                            v1: 0.5,
                        },
                        0.0,
                        col,
                        vp_w,
                        vp_h,
                    ) {
                        batch.skipped_items += 1;
                    }
                }
                UiBatchItem::TexturedQuad {
                    atlas_key,
                    texture_name,
                    rect_px,
                    tint,
                    scissor,
                    ..
                } => {
                    let Some(sc) = resolve_scissor(*scissor, vp_w, vp_h) else {
                        batch.skipped_items += 1;
                        continue;
                    };
                    let Some(rect) = sanitize_rect(*rect_px) else {
                        batch.skipped_items += 1;
                        continue;
                    };
                    let col = sanitize_color(*tint);
                    if col[3] <= 0.0 {
                        batch.skipped_items += 1;
                        continue;
                    }
                    let resolved = if let Some(vfs) = vfs {
                        atlas_cache.resolve_element(vfs, atlas_key, texture_name)
                    } else {
                        atlas_cache.resolve_cached_element(atlas_key, texture_name)
                    };
                    let Some((texture_id, uv)) = resolved else {
                        batch.skipped_items += 1;
                        continue;
                    };
                    if !uv.is_valid() {
                        batch.skipped_items += 1;
                        continue;
                    }
                    atlas_cache.pin_texture(texture_id);
                    if let Some(arc) = atlas_cache.texture_arc_by_id(texture_id) {
                        batch.retained_atlases.entry(texture_id).or_insert(arc);
                    }
                    if !push_quad(
                        &mut batch,
                        UiTextureKey::Atlas {
                            atlas_key: normalize_path(atlas_key),
                            texture_id,
                        },
                        sc,
                        rect,
                        uv,
                        0.0,
                        col,
                        vp_w,
                        vp_h,
                    ) {
                        batch.skipped_items += 1;
                    }
                }
                UiBatchItem::Quad {
                    atlas_key,
                    texture_name,
                    rect_px,
                    rotation_rad,
                    uv_scale,
                    tint,
                    scissor,
                    ..
                } => {
                    let Some(sc) = resolve_scissor(*scissor, vp_w, vp_h) else {
                        batch.skipped_items += 1;
                        continue;
                    };
                    let Some(rect) = sanitize_rect(*rect_px) else {
                        batch.skipped_items += 1;
                        continue;
                    };
                    if !rotation_rad.is_finite()
                        || !uv_scale[0].is_finite()
                        || !uv_scale[1].is_finite()
                    {
                        batch.skipped_items += 1;
                        continue;
                    }
                    let col = sanitize_color(*tint);
                    if col[3] <= 0.0 {
                        batch.skipped_items += 1;
                        continue;
                    }
                    let (tex_key, base_uv) = match (atlas_key.as_deref(), texture_name.as_deref()) {
                        (Some(ak), Some(tn)) => {
                            let resolved = if let Some(vfs) = vfs {
                                atlas_cache.resolve_element(vfs, ak, tn)
                            } else {
                                atlas_cache.resolve_cached_element(ak, tn)
                            };
                            let Some((texture_id, uv)) = resolved else {
                                batch.skipped_items += 1;
                                continue;
                            };
                            if !uv.is_valid() {
                                batch.skipped_items += 1;
                                continue;
                            }
                            atlas_cache.pin_texture(texture_id);
                            if let Some(arc) = atlas_cache.texture_arc_by_id(texture_id) {
                                batch.retained_atlases.entry(texture_id).or_insert(arc);
                            }
                            (
                                UiTextureKey::Atlas {
                                    atlas_key: normalize_path(ak),
                                    texture_id,
                                },
                                uv,
                            )
                        }
                        (None, None) => (
                            UiTextureKey::SolidWhite,
                            UiAtlasUv {
                                u0: 0.5,
                                v0: 0.5,
                                u1: 0.5,
                                v1: 0.5,
                            },
                        ),
                        _ => {
                            batch.skipped_items += 1;
                            continue;
                        }
                    };
                    let scaled_uv = apply_uv_scale(base_uv, *uv_scale);
                    if !push_quad(
                        &mut batch,
                        tex_key,
                        sc,
                        rect,
                        scaled_uv,
                        *rotation_rad,
                        col,
                        vp_w,
                        vp_h,
                    ) {
                        batch.skipped_items += 1;
                    }
                }
                UiBatchItem::TextRun {
                    text,
                    x_px,
                    y_px,
                    size_px,
                    color,
                    h_align,
                    max_width_px,
                    scissor,
                    ..
                } => {
                    let Some(sc) = resolve_scissor(*scissor, vp_w, vp_h) else {
                        batch.skipped_items += 1;
                        continue;
                    };
                    if !x_px.is_finite() || !y_px.is_finite() || !size_px.is_finite() || *size_px <= 0.0 {
                        batch.skipped_items += 1;
                        continue;
                    }
                    let col = sanitize_color(*color);
                    if col[3] <= 0.0 || text.is_empty() {
                        batch.skipped_items += 1;
                        continue;
                    }
                    let layout = self.font.layout_text(text, *size_px, *h_align, *max_width_px);
                    for g in layout.glyphs {
                        let rect = [
                            *x_px + g.rect_px[0],
                            *y_px + g.rect_px[1],
                            g.rect_px[2],
                            g.rect_px[3],
                        ];
                        let Some(safe_rect) = sanitize_rect(rect) else {
                            continue;
                        };
                        let _ = push_quad_chnl(
                            &mut batch,
                            UiTextureKey::BitmapFont {
                                font_key: self.font.font_key.clone(),
                                page: g.page,
                            },
                            sc,
                            safe_rect,
                            g.uv,
                            0.0,
                            col,
                            chnl_mask_for(g.chnl),
                            vp_w,
                            vp_h,
                        );
                    }
                }
            }
        }
        atlas_cache.end_batch_pin();
        batch
    }
}

fn item_z_order(item: &UiBatchItem) -> i32 {
    match item {
        UiBatchItem::TexturedQuad { z_order, .. }
        | UiBatchItem::SolidQuad { z_order, .. }
        | UiBatchItem::Quad { z_order, .. }
        | UiBatchItem::TextRun { z_order, .. } => *z_order,
    }
}

fn resolve_scissor(scissor: Option<UiScissorPx>, vp_w: u32, vp_h: u32) -> Option<UiScissorPx> {
    scissor
        .unwrap_or_else(|| UiScissorPx::full_viewport(vp_w, vp_h))
        .clamp_to_viewport(vp_w, vp_h)
}

fn sanitize_rect(rect_px: [f32; 4]) -> Option<[f32; 4]> {
    let [x, y, w, h] = rect_px;
    if ![x, y, w, h].iter().all(|v| v.is_finite()) || w <= 0.0 || h <= 0.0 {
        return None;
    }
    if !(x + w).is_finite() || !(y + h).is_finite() {
        return None;
    }
    Some([x, y, w, h])
}

fn apply_uv_scale(uv: UiAtlasUv, uv_scale: [f32; 2]) -> UiAtlasUv {
    if uv_scale[0] == 1.0 && uv_scale[1] == 1.0 {
        return uv;
    }
    let cu = (uv.u0 + uv.u1) * 0.5;
    let cv = (uv.v0 + uv.v1) * 0.5;
    let hu = (uv.u1 - uv.u0) * 0.5 * uv_scale[0];
    let hv = (uv.v1 - uv.v0) * 0.5 * uv_scale[1];
    UiAtlasUv {
        u0: cu - hu,
        v0: cv - hv,
        u1: cu + hu,
        v1: cv + hv,
    }
}

fn sanitize_color(c: [f32; 4]) -> [f32; 4] {
    [
        if c[0].is_finite() { c[0].clamp(0.0, 1.0) } else { 0.0 },
        if c[1].is_finite() { c[1].clamp(0.0, 1.0) } else { 0.0 },
        if c[2].is_finite() { c[2].clamp(0.0, 1.0) } else { 0.0 },
        if c[3].is_finite() { c[3].clamp(0.0, 1.0) } else { 0.0 },
    ]
}

#[allow(clippy::too_many_arguments)]
fn push_quad(
    batch: &mut UiCompiledBatch,
    texture_id: UiTextureKey,
    scissor: UiScissorPx,
    rect_px: [f32; 4],
    uv: UiAtlasUv,
    rotation_rad: f32,
    color: [f32; 4],
    vp_w: u32,
    vp_h: u32,
) -> bool {
    push_quad_chnl(
        batch,
        texture_id,
        scissor,
        rect_px,
        uv,
        rotation_rad,
        color,
        [0.0; 4],
        vp_w,
        vp_h,
    )
}

#[allow(clippy::too_many_arguments)]
fn push_quad_chnl(
    batch: &mut UiCompiledBatch,
    texture_id: UiTextureKey,
    scissor: UiScissorPx,
    rect_px: [f32; 4],
    uv: UiAtlasUv,
    rotation_rad: f32,
    color: [f32; 4],
    chnl_mask: [f32; 4],
    vp_w: u32,
    vp_h: u32,
) -> bool {
    let [x, y, w, h] = rect_px;
    let (p_tl, p_tr, p_bl, p_br) = if rotation_rad == 0.0 {
        (
            px_to_ndc(x, y, vp_w, vp_h),
            px_to_ndc(x + w, y, vp_w, vp_h),
            px_to_ndc(x, y + h, vp_w, vp_h),
            px_to_ndc(x + w, y + h, vp_w, vp_h),
        )
    } else {
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        let hw = w * 0.5;
        let hh = h * 0.5;
        let (sin, cos) = rotation_rad.sin_cos();
        let rot = |dx: f32, dy: f32| {
            px_to_ndc(cx + dx * cos - dy * sin, cy + dx * sin + dy * cos, vp_w, vp_h)
        };
        (rot(-hw, -hh), rot(hw, -hh), rot(-hw, hh), rot(hw, hh))
    };
    let coords_finite = [p_tl, p_tr, p_bl, p_br]
        .iter()
        .all(|p| p[0].is_finite() && p[1].is_finite())
        && [uv.u0, uv.v0, uv.u1, uv.v1].iter().all(|v| v.is_finite());
    if !coords_finite {
        return false;
    }
    let tl = UiBatchVertex {
        pos_ndc: p_tl,
        uv: [uv.u0, uv.v0],
        color,
        chnl_mask,
    };
    let tr = UiBatchVertex {
        pos_ndc: p_tr,
        uv: [uv.u1, uv.v0],
        color,
        chnl_mask,
    };
    let bl = UiBatchVertex {
        pos_ndc: p_bl,
        uv: [uv.u0, uv.v1],
        color,
        chnl_mask,
    };
    let br = UiBatchVertex {
        pos_ndc: p_br,
        uv: [uv.u1, uv.v1],
        color,
        chnl_mask,
    };
    let start = batch.vertices.len();
    batch.vertices.extend_from_slice(&[tl, bl, br, tl, br, tr]);
    let end = batch.vertices.len();
    if let Some(last) = batch.draw_calls.last_mut() {
        if last.texture_id == texture_id && last.scissor == scissor && last.vertex_range.end == start
        {
            last.vertex_range.end = end;
            return true;
        }
    }
    batch.draw_calls.push(UiDrawCall {
        texture_id,
        scissor,
        vertex_range: start..end,
    });
    true
}

/// Interactive screen-space region registered in [`UiPointerHitTester`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiHitRegion {
    pub id: u64,
    pub rect_px: [f32; 4],
    pub scissor: Option<UiScissorPx>,
    pub z_order: i32,
    pub interactive: bool,
}

/// Z-order and scissor-aware screen-space pointer hit-tester.
#[derive(Debug, Clone, Default)]
pub struct UiPointerHitTester {
    regions: Vec<UiHitRegion>,
}

impl UiPointerHitTester {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.regions.clear();
    }

    pub fn push(&mut self, region: UiHitRegion) {
        if region.interactive && sanitize_rect(region.rect_px).is_some() {
            self.regions.push(region);
        }
    }

    /// Returns the topmost interactive region covering `(x_px, y_px)` within its scissor.
    /// Higher `z_order` wins; later insertion wins ties.
    pub fn hit_test(&self, x_px: f32, y_px: f32) -> Option<u64> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        let mut best: Option<(i32, usize, u64)> = None;
        for (idx, r) in self.regions.iter().enumerate() {
            if !r.interactive {
                continue;
            }
            let Some([x, y, w, h]) = sanitize_rect(r.rect_px) else {
                continue;
            };
            if let Some(sc) = r.scissor {
                if !sc.contains_px(x_px, y_px) {
                    continue;
                }
            }
            if x_px >= x && y_px >= y && x_px < x + w && y_px < y + h {
                let candidate = (r.z_order, idx, r.id);
                if best.is_none_or(|b| (candidate.0, candidate.1) >= (b.0, b.1)) {
                    best = Some(candidate);
                }
            }
        }
        best.map(|(_, _, id)| id)
    }
}

/// Deterministic CPU software rasterizer for unit verification and offscreen RGBA compositing.
pub struct UiSoftwareRasterizer;

impl UiSoftwareRasterizer {
    /// Composites a compiled UI batch onto a top-down RGBA8 buffer (`vp_w * vp_h * 4` bytes).
    /// Returns the number of blended pixels written.
    pub fn rasterize_into(
        batch: &UiCompiledBatch,
        vp_w: u32,
        vp_h: u32,
        dst_rgba: &mut [u8],
        atlas_cache: &UiAtlasCache,
        font: &UiBitmapFont,
    ) -> usize {
        Self::rasterize_into_checked(batch, vp_w, vp_h, dst_rgba, atlas_cache, font, None, None)
            .unwrap_or(0)
    }

    /// Strict reference rasterizer matching `UI_BATCH_WGSL` channel-packed glyph
    /// coverage math and resolving extra fonts / `AnimTexture` bindings. Returns
    /// `Err` if any draw call references an unbound texture instead of skipping silently.
    #[allow(clippy::too_many_arguments)]
    pub fn rasterize_into_checked(
        batch: &UiCompiledBatch,
        vp_w: u32,
        vp_h: u32,
        dst_rgba: &mut [u8],
        atlas_cache: &UiAtlasCache,
        font: &UiBitmapFont,
        extra_fonts: Option<&HashMap<String, UiBitmapFont>>,
        anim_textures: Option<&HashMap<u32, (u32, u32, &[u8])>>,
    ) -> Result<usize, String> {
        let Some(expected) = (vp_w as usize)
            .checked_mul(vp_h as usize)
            .and_then(|n| n.checked_mul(4))
        else {
            return Err("viewport RGBA byte size overflow".to_string());
        };
        if vp_w == 0 || vp_h == 0 || dst_rgba.len() < expected {
            return Err("invalid rasterizer target buffer dimensions".to_string());
        }
        let mut written = 0usize;
        for dc in &batch.draw_calls {
            let Some(sc) = dc.scissor.clamp_to_viewport(vp_w, vp_h) else {
                continue;
            };
            let range_end = dc.vertex_range.end.min(batch.vertices.len());
            if dc.vertex_range.start >= range_end {
                continue;
            }
            let verts = &batch.vertices[dc.vertex_range.start..range_end];
            let tex_ref: Option<(u32, u32, &[u8])> = match &dc.texture_id {
                UiTextureKey::SolidWhite => None,
                UiTextureKey::Atlas { texture_id, .. } => batch
                    .retained_atlases
                    .get(texture_id)
                    .map(Arc::as_ref)
                    .or_else(|| atlas_cache.texture_by_id(*texture_id))
                    .map(|t| (t.width, t.height, t.rgba.as_slice())),
                UiTextureKey::BitmapFont { font_key, page } => {
                    let f = if font.font_key == *font_key {
                        Some(font)
                    } else {
                        extra_fonts.and_then(|m| m.get(font_key))
                    };
                    f.and_then(|fm| fm.page_texture(*page))
                        .map(|p| (p.width, p.height, p.rgba.as_slice()))
                }
                UiTextureKey::AnimTexture { texture_id } => {
                    anim_textures.and_then(|m| m.get(texture_id).copied())
                }
            };
            if matches!(
                dc.texture_id,
                UiTextureKey::Atlas { .. }
                    | UiTextureKey::BitmapFont { .. }
                    | UiTextureKey::AnimTexture { .. }
            ) && tex_ref.is_none()
            {
                return Err(format!("unbound UI texture key: {:?}", dc.texture_id));
            }
            let sc_x0 = i64::from(sc.x);
            let sc_y0 = i64::from(sc.y);
            let sc_x1 = sc_x0.saturating_add(i64::from(sc.w)).min(i64::from(vp_w));
            let sc_y1 = sc_y0.saturating_add(i64::from(sc.h)).min(i64::from(vp_h));
            for tri in verts.chunks_exact(3) {
                let p0 = [
                    ndc_to_px_x(tri[0].pos_ndc[0], vp_w),
                    ndc_to_px_y(tri[0].pos_ndc[1], vp_h),
                ];
                let p1 = [
                    ndc_to_px_x(tri[1].pos_ndc[0], vp_w),
                    ndc_to_px_y(tri[1].pos_ndc[1], vp_h),
                ];
                let p2 = [
                    ndc_to_px_x(tri[2].pos_ndc[0], vp_w),
                    ndc_to_px_y(tri[2].pos_ndc[1], vp_h),
                ];
                if !p0[0].is_finite()
                    || !p0[1].is_finite()
                    || !p1[0].is_finite()
                    || !p1[1].is_finite()
                    || !p2[0].is_finite()
                    || !p2[1].is_finite()
                {
                    continue;
                }
                let area = edge_fn(p0, p1, p2);
                if !area.is_finite() || area.abs() <= 1e-6 {
                    continue;
                }
                let min_x = p0[0].min(p1[0]).min(p2[0]);
                let max_x = p0[0].max(p1[0]).max(p2[0]);
                let min_y = p0[1].min(p1[1]).min(p2[1]);
                let max_y = p0[1].max(p1[1]).max(p2[1]);
                // Clamp in signed i64 space first so offscreen quads never wrap to u32::MAX.
                let ix0 = min_x.floor().clamp(sc_x0 as f32, sc_x1 as f32) as i64;
                let ix1 = max_x.ceil().clamp(sc_x0 as f32, sc_x1 as f32) as i64;
                let iy0 = min_y.floor().clamp(sc_y0 as f32, sc_y1 as f32) as i64;
                let iy1 = max_y.ceil().clamp(sc_y0 as f32, sc_y1 as f32) as i64;
                if ix0 >= ix1 || iy0 >= iy1 {
                    continue;
                }
                let start_x = ix0.max(0) as u32;
                let end_x = ix1.min(i64::from(vp_w)) as u32;
                let start_y = iy0.max(0) as u32;
                let end_y = iy1.min(i64::from(vp_h)) as u32;
                if start_x >= end_x || start_y >= end_y {
                    continue;
                }
                let inv_area = 1.0 / area;
                let tint = tri[0].color;
                let chnl_mask = tri[0].chnl_mask;
                let mask_sum = chnl_mask[0] + chnl_mask[1] + chnl_mask[2] + chnl_mask[3];
                // Normalize winding to positive signed area in screen Y-down coordinates
                // for edge_fn(a, b, p) = (p.x-a.x)*(b.y-a.y) - (p.y-a.y)*(b.x-a.x).
                // Left edges go downward (dy > 0) and horizontal top edges go leftward (dy == 0, dx < 0),
                // ensuring a quad's shared diagonal is rasterized strictly ONCE (P2-09).
                let (ea, eb, ec) = if area > 0.0 { (p0, p1, p2) } else { (p0, p2, p1) };
                let is_top_left = |u: [f32; 2], v: [f32; 2]| -> bool {
                    let dy = v[1] - u[1];
                    let dx = v[0] - u[0];
                    (dy > 0.0) || (dy == 0.0 && dx < 0.0)
                };
                let tl0 = is_top_left(eb, ec);
                let tl1 = is_top_left(ec, ea);
                let tl2 = is_top_left(ea, eb);
                for py in start_y..end_y {
                    let cy = py as f32 + 0.5;
                    for px in start_x..end_x {
                        let cx = px as f32 + 0.5;
                        let p = [cx, cy];
                        let e0 = edge_fn(eb, ec, p);
                        let e1 = edge_fn(ec, ea, p);
                        let e2 = edge_fn(ea, eb, p);
                        let in0 = e0 > 0.0 || (e0 == 0.0 && tl0);
                        let in1 = e1 > 0.0 || (e1 == 0.0 && tl1);
                        let in2 = e2 > 0.0 || (e2 == 0.0 && tl2);
                        if !(in0 && in1 && in2) {
                            continue;
                        }
                        let (w0, w1, w2) = if area > 0.0 {
                            (e0 * inv_area, e1 * inv_area, e2 * inv_area)
                        } else {
                            let inv_abs = -inv_area;
                            (e0 * inv_abs, e2 * inv_abs, e1 * inv_abs)
                        };
                        let u = tri[0].uv[0] * w0 + tri[1].uv[0] * w1 + tri[2].uv[0] * w2;
                        let v = tri[0].uv[1] * w0 + tri[1].uv[1] * w1 + tri[2].uv[1] * w2;
                        let raw_sample = match tex_ref {
                            None => [1.0, 1.0, 1.0, 1.0],
                            Some((tw, th, bytes)) => sample_nearest(tw, th, bytes, u, v),
                        };
                        let sample = if mask_sum > 0.5 {
                            let cov = raw_sample[0] * chnl_mask[0]
                                + raw_sample[1] * chnl_mask[1]
                                + raw_sample[2] * chnl_mask[2]
                                + raw_sample[3] * chnl_mask[3];
                            [1.0, 1.0, 1.0, cov]
                        } else {
                            raw_sample
                        };
                        let sa = (sample[3] * tint[3]).clamp(0.0, 1.0);
                        if sa <= 0.0 {
                            continue;
                        }
                        let off = ((py as usize) * (vp_w as usize) + (px as usize)) * 4;
                        let inv_a = 1.0 - sa;
                        for ch in 0..3 {
                            let src = (sample[ch] * tint[ch]).clamp(0.0, 1.0);
                            let dst = dst_rgba[off + ch] as f32 / 255.0;
                            dst_rgba[off + ch] =
                                ((src * sa + dst * inv_a).clamp(0.0, 1.0) * 255.0).round() as u8;
                        }
                        let dst_a = dst_rgba[off + 3] as f32 / 255.0;
                        dst_rgba[off + 3] =
                            ((sa + dst_a * inv_a).clamp(0.0, 1.0) * 255.0).round() as u8;
                        written += 1;
                    }
                }
            }
        }
        Ok(written)
    }
}

fn edge_fn(a: [f32; 2], b: [f32; 2], p: [f32; 2]) -> f32 {
    (p[0] - a[0]) * (b[1] - a[1]) - (p[1] - a[1]) * (b[0] - a[0])
}

fn ndc_to_px_x(ndc_x: f32, vp_w: u32) -> f32 {
    // Snap to 1/256 subpixel grid (matching Vulkan rasterizer precision) so f32 NDC
    // round-trips on non-PoT viewports (e.g. vp_w=3, 800, 1920) preserve exact edge ownership.
    let raw = ((ndc_x as f64) + 1.0) * 0.5 * (vp_w as f64);
    ((raw * 256.0).round() / 256.0) as f32
}

fn ndc_to_px_y(ndc_y: f32, vp_h: u32) -> f32 {
    let raw = (1.0 - (ndc_y as f64)) * 0.5 * (vp_h as f64);
    ((raw * 256.0).round() / 256.0) as f32
}

fn sample_nearest(w: u32, h: u32, rgba: &[u8], u: f32, v: f32) -> [f32; 4] {
    if w == 0 || h == 0 {
        return [0.0; 4];
    }
    let tx = (u.clamp(0.0, 1.0) * (w.saturating_sub(1)) as f32).round() as usize;
    let ty = (v.clamp(0.0, 1.0) * (h.saturating_sub(1)) as f32).round() as usize;
    let off = (ty * w as usize + tx) * 4;
    if off + 4 > rgba.len() {
        return [0.0; 4];
    }
    [
        rgba[off] as f32 / 255.0,
        rgba[off + 1] as f32 / 255.0,
        rgba[off + 2] as f32 / 255.0,
        rgba[off + 3] as f32 / 255.0,
    ]
}

fn normalize_path(path: &str) -> String {
    let mut s = path.trim().replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_owned();
    }
    while let Some(rest) = s.strip_prefix('/') {
        s = rest.to_owned();
    }
    s.to_ascii_lowercase()
}

fn basename_lower(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase()
}

fn is_cjk_or_wide(ch: char) -> bool {
    let c = ch as u32;
    matches!(
        c,
        0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60
    )
}

fn parse_attr_str(attrs: &str, key: &str) -> Option<String> {
    let bytes = attrs.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let k_start = pos;
        while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() && bytes[pos] != b'=' {
            pos += 1;
        }
        if k_start == pos {
            pos += 1;
            continue;
        }
        let found = &attrs[k_start..pos];
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= bytes.len() || bytes[pos] != b'=' {
            continue;
        }
        pos += 1;
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let quote = *bytes.get(pos)?;
        if quote != b'"' && quote != b'\'' {
            return None;
        }
        pos += 1;
        let v_start = pos;
        while pos < bytes.len() && bytes[pos] != quote {
            pos += 1;
        }
        if pos >= bytes.len() {
            return None;
        }
        if found == key {
            return Some(attrs[v_start..pos].to_owned());
        }
        pos += 1;
    }
    None
}

fn parse_attr_f32(attrs: &str, key: &str) -> Option<f32> {
    parse_attr_str(attrs, key)?.parse::<f32>().ok()
}

fn parse_attr_u32(attrs: &str, key: &str) -> Option<u32> {
    parse_attr_str(attrs, key)?.parse::<u32>().ok()
}

fn parse_kv_str(attrs: &str, key: &str) -> Option<String> {
    let bytes = attrs.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let k_start = pos;
        while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() && bytes[pos] != b'=' {
            pos += 1;
        }
        if k_start == pos {
            pos += 1;
            continue;
        }
        let found = &attrs[k_start..pos];
        if pos >= bytes.len() || bytes[pos] != b'=' {
            continue;
        }
        pos += 1;
        let val = if bytes.get(pos) == Some(&b'"') {
            pos += 1;
            let v_start = pos;
            while pos < bytes.len() && bytes[pos] != b'"' {
                pos += 1;
            }
            let s = &attrs[v_start..pos];
            if pos < bytes.len() {
                pos += 1;
            }
            s
        } else {
            let v_start = pos;
            while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() {
                pos += 1;
            }
            &attrs[v_start..pos]
        };
        if found == key {
            return Some(val.to_owned());
        }
    }
    None
}

fn parse_kv_f32(attrs: &str, key: &str) -> Option<f32> {
    parse_kv_str(attrs, key)?.parse::<f32>().ok()
}

fn parse_kv_u32(attrs: &str, key: &str) -> Option<u32> {
    parse_kv_str(attrs, key)?.parse::<u32>().ok()
}

/// Crisp 5x7 uppercase/ASCII bitmap glyphs (high bit on left, zero external assets).
fn builtin_glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x06],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x06, 0x04, 0x08],
        ':' => [0x00, 0x06, 0x06, 0x00, 0x06, 0x06, 0x00],
        ';' => [0x00, 0x06, 0x06, 0x00, 0x06, 0x04, 0x08],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '\\' => [0x10, 0x08, 0x08, 0x04, 0x02, 0x02, 0x01],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '%' => [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '{' => [0x02, 0x04, 0x04, 0x08, 0x04, 0x04, 0x02],
        '}' => [0x08, 0x04, 0x04, 0x02, 0x04, 0x04, 0x08],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '?' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
        '=' => [0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '<' => [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02],
        '>' => [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08],
        '&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
        '\'' => [0x04, 0x04, 0x02, 0x00, 0x00, 0x00, 0x00],
        '"' => [0x0A, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x00],
        '#' => [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A],
        '$' => [0x04, 0x0F, 0x14, 0x0E, 0x05, 0x1E, 0x04],
        '*' => [0x00, 0x11, 0x0A, 0x1F, 0x0A, 0x11, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '@' => [0x0E, 0x11, 0x17, 0x15, 0x17, 0x10, 0x0E],
        '^' => [0x04, 0x0A, 0x11, 0x00, 0x00, 0x00, 0x00],
        '~' => [0x00, 0x00, 0x08, 0x15, 0x02, 0x00, 0x00],
        ' ' => [0x00; 7],
        _ => [0x1F, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1F],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opendst_vfs::DstInstallation;

    fn synthetic_cache_with_atlas(key: &str, elems: &[&str]) -> UiAtlasCache {
        let mut cache = UiAtlasCache::default();
        let mut map = HashMap::new();
        for &name in elems {
            map.insert(
                normalize_path(name),
                UiAtlasUv {
                    u0: 0.0,
                    v0: 0.0,
                    u1: 1.0,
                    v1: 1.0,
                },
            );
        }
        let rgba = vec![255u8; 4 * 4 * 4];
        cache.insert_decoded(key, "synthetic.tex", 4, 4, rgba, map);
        cache
    }

    #[test]
    fn merges_hundred_same_state_quads_and_splits_on_state_change() {
        let mut cache = synthetic_cache_with_atlas("images/a.xml", &["slot.tex"]);
        let mut map_b = HashMap::new();
        map_b.insert(
            "btn.tex".into(),
            UiAtlasUv {
                u0: 0.0,
                v0: 0.0,
                u1: 1.0,
                v1: 1.0,
            },
        );
        cache.insert_decoded("images/b.xml", "b.tex", 4, 4, vec![255u8; 64], map_b);

        let compiler = UiBatchCompiler::default();
        let mut items = Vec::with_capacity(100);
        for i in 0..100 {
            items.push(UiBatchItem::TexturedQuad {
                atlas_key: "images/a.xml".into(),
                texture_name: "slot.tex".into(),
                rect_px: [i as f32 * 4.0, 10.0, 32.0, 32.0],
                tint: [1.0, 1.0, 1.0, 1.0],
                scissor: None,
                z_order: 0,
            });
        }
        let merged = compiler.compile(&items, 1280, 720, &mut cache, None);
        assert_eq!(merged.draw_calls.len(), 1);
        assert_eq!(merged.vertices.len(), 600);
        assert_eq!(merged.draw_calls[0].vertex_range, 0..600);
        assert_eq!(merged.skipped_items, 0);

        // Changing scissor or atlas must split draw calls cleanly.
        let split_items = vec![
            UiBatchItem::TexturedQuad {
                atlas_key: "images/a.xml".into(),
                texture_name: "slot.tex".into(),
                rect_px: [0.0, 0.0, 16.0, 16.0],
                tint: [1.0; 4],
                scissor: Some(UiScissorPx { x: 0, y: 0, w: 64, h: 64 }),
                z_order: 0,
            },
            UiBatchItem::TexturedQuad {
                atlas_key: "images/a.xml".into(),
                texture_name: "slot.tex".into(),
                rect_px: [16.0, 0.0, 16.0, 16.0],
                tint: [1.0; 4],
                scissor: Some(UiScissorPx { x: 32, y: 0, w: 64, h: 64 }),
                z_order: 0,
            },
            UiBatchItem::TexturedQuad {
                atlas_key: "images/b.xml".into(),
                texture_name: "btn.tex".into(),
                rect_px: [32.0, 0.0, 16.0, 16.0],
                tint: [1.0; 4],
                scissor: Some(UiScissorPx { x: 32, y: 0, w: 64, h: 64 }),
                z_order: 0,
            },
        ];
        let split = compiler.compile(&split_items, 1280, 720, &mut cache, None);
        assert_eq!(split.draw_calls.len(), 3);
        assert_eq!(split.vertices.len(), 18);
    }

    #[test]
    fn scissor_clamping_and_zero_area_rejection() {
        let clamped = UiScissorPx { x: 100, y: 50, w: 5000, h: 4000 }
            .clamp_to_viewport(640, 480)
            .expect("clamped scissor");
        assert_eq!(clamped, UiScissorPx { x: 100, y: 50, w: 540, h: 430 });

        assert_eq!(UiScissorPx { x: 640, y: 0, w: 10, h: 10 }.clamp_to_viewport(640, 480), None);
        assert_eq!(UiScissorPx { x: u32::MAX, y: 0, w: 10, h: 10 }.clamp_to_viewport(640, 480), None);
        assert_eq!(UiScissorPx { x: 0, y: 0, w: 0, h: 10 }.clamp_to_viewport(640, 480), None);
        assert_eq!(UiScissorPx { x: 0, y: 0, w: 10, h: 10 }.clamp_to_viewport(0, 480), None);
        assert_eq!(
            UiScissorPx { x: 0, y: 0, w: 50, h: 50 }.intersect(UiScissorPx { x: 50, y: 0, w: 50, h: 50 }),
            None
        );
    }

    #[test]
    fn ndc_conversion_matches_opendst_convention() {
        let tl = px_to_ndc(0.0, 0.0, 1280, 720);
        let br = px_to_ndc(1280.0, 720.0, 1280, 720);
        let mid = px_to_ndc(640.0, 360.0, 1280, 720);
        assert!((tl[0] - (-1.0)).abs() < 1e-6 && (tl[1] - 1.0).abs() < 1e-6);
        assert!((br[0] - 1.0).abs() < 1e-6 && (br[1] - (-1.0)).abs() < 1e-6);
        assert!(mid[0].abs() < 1e-6 && mid[1].abs() < 1e-6);
    }

    #[test]
    fn bmfont_parsers_word_wrap_and_utf8_safety() {
        let fnt_text = r#"
info face="TestFont" size=16 bold=0
common lineHeight=20 base=14 scaleW=128 scaleH=64 pages=1
page id=0 file="test_0.tex"
chars count=3
char id=65 x=0 y=0 width=10 height=12 xoffset=0 yoffset=1 xadvance=10 page=0 chnl=15
char id=86 x=12 y=0 width=10 height=12 xoffset=0 yoffset=1 xadvance=10 page=0 chnl=15
char id=32 x=24 y=0 width=4 height=4 xoffset=0 yoffset=0 xadvance=4 page=0 chnl=15
kernings count=1
kerning first=65 second=86 amount=-2
"#;
        let font = UiBitmapFont::parse_bmfont_fnt(fnt_text, "test_txt").expect("parse text fnt");
        assert_eq!(font.glyph_count(), 3);
        assert_eq!(font.page_file(0), Some("test_0.tex"));
        assert_eq!(font.kerning('A', 'V'), -2.0);
        let av_layout = font.layout_text("AV", 16.0, TEXT_ALIGN_LEFT, None);
        assert!((av_layout.bounds_w - 18.0).abs() < 1e-4);

        let fnt_xml = r#"<?xml version="1.0"?>
<font>
  <info face="DST" size="50" bold="1"/>
  <common lineHeight="50" base="41" scaleW="512" scaleH="512" pages="1"/>
  <pages><page id="0" file="buttonfont_0.png" /></pages>
  <chars count="2">
    <char id="65" x="0" y="0" width="20" height="40" xoffset="0" yoffset="0" xadvance="22" page="0" chnl="15" />
    <char id="32" x="24" y="0" width="4" height="4" xoffset="0" yoffset="0" xadvance="9" page="0" chnl="15" />
  </chars>
</font>"#;
        let xml_font = UiBitmapFont::parse_bmfont_fnt(fnt_xml, "dst_xml").expect("parse xml fnt");
        assert_eq!(xml_font.glyph_count(), 2);
        let g = xml_font.glyph('A').expect("glyph A");
        assert!((g.uv.u1 - 20.0 / 512.0).abs() < 1e-5);
        assert!((g.uv.v1 - 40.0 / 512.0).abs() < 1e-5);

        assert!(UiBitmapFont::parse_bmfont_fnt("garbage without header", "bad").is_err());

        // Built-in font wraps ASCII words & CJK UTF-8 safely without panicking.
        let builtin = UiBitmapFont::builtin();
        let wrapped = builtin.layout_text("HELLO WORLD 中文测试", 8.0, TEXT_ALIGN_CENTER, Some(40.0));
        assert!(wrapped.lines.len() >= 3);
        assert!(!wrapped.glyphs.is_empty());
    }

    #[test]
    fn guards_nan_inf_negative_and_lru_negative_caps() {
        let mut cache = UiAtlasCache::with_limits(2, 64, 2);
        assert!(cache.insert_decoded("a.xml", "a.tex", 2, 2, vec![255; 16], HashMap::new()).is_some());
        assert!(cache.insert_decoded("b.xml", "b.tex", 2, 2, vec![255; 16], HashMap::new()).is_some());
        assert!(cache.insert_decoded("c.xml", "c.tex", 2, 2, vec![255; 16], HashMap::new()).is_some());
        assert_eq!(cache.len(), 2);
        assert!(cache.get_cached("a.xml").is_none());
        assert_eq!(cache.drain_evicted_ids().len(), 1);
        // Over byte budget rejected cleanly.
        assert!(cache.insert_decoded("big.xml", "big.tex", 8, 8, vec![255; 256], HashMap::new()).is_none());

        cache.record_negative("m1.xml");
        cache.record_negative("m2.xml");
        cache.record_negative("m3.xml");
        assert_eq!(cache.negative_cache_len(), 2);

        let compiler = UiBatchCompiler::default();
        let bad_items = vec![
            UiBatchItem::SolidQuad {
                rect_px: [f32::NAN, 0.0, 10.0, 10.0],
                color: [1.0; 4],
                scissor: None,
                z_order: 0,
            },
            UiBatchItem::SolidQuad {
                rect_px: [0.0, 0.0, -5.0, 10.0],
                color: [1.0; 4],
                scissor: None,
                z_order: 0,
            },
            UiBatchItem::SolidQuad {
                rect_px: [0.0, 0.0, 10.0, 10.0],
                color: [1.0, 1.0, 1.0, f32::INFINITY],
                scissor: None,
                z_order: 0,
            },
            UiBatchItem::TextRun {
                text: "BAD".into(),
                x_px: 10.0,
                y_px: f32::INFINITY,
                size_px: 12.0,
                color: [1.0; 4],
                h_align: TEXT_ALIGN_LEFT,
                max_width_px: None,
                scissor: None,
                z_order: 0,
            },
        ];
        let compiled = compiler.compile(&bad_items, 320, 240, &mut cache, None);
        assert!(compiled.vertices.is_empty());
        assert_eq!(compiled.skipped_items, bad_items.len());
    }

    #[test]
    fn pointer_hit_tester_and_software_rasterizer() {
        let mut hits = UiPointerHitTester::new();
        hits.push(UiHitRegion {
            id: 1,
            rect_px: [10.0, 10.0, 100.0, 100.0],
            scissor: None,
            z_order: 1,
            interactive: true,
        });
        hits.push(UiHitRegion {
            id: 2,
            rect_px: [20.0, 20.0, 80.0, 80.0],
            scissor: Some(UiScissorPx { x: 20, y: 20, w: 30, h: 30 }),
            z_order: 5,
            interactive: true,
        });
        hits.push(UiHitRegion {
            id: 3,
            rect_px: [0.0, 0.0, 100.0, 100.0],
            scissor: None,
            z_order: 10,
            interactive: false,
        });
        assert_eq!(hits.hit_test(25.0, 25.0), Some(2));
        assert_eq!(hits.hit_test(70.0, 70.0), Some(1));
        assert_eq!(hits.hit_test(f32::NAN, 25.0), None);

        let mut cache = UiAtlasCache::default();
        let compiler = UiBatchCompiler::default();
        let items = vec![
            UiBatchItem::SolidQuad {
                rect_px: [4.0, 4.0, 24.0, 24.0],
                color: [1.0, 0.0, 0.0, 1.0],
                scissor: Some(UiScissorPx { x: 0, y: 0, w: 16, h: 16 }),
                z_order: 0,
            },
            UiBatchItem::TextRun {
                text: "HI".into(),
                x_px: 2.0,
                y_px: 2.0,
                size_px: 8.0,
                color: [1.0, 1.0, 1.0, 1.0],
                h_align: TEXT_ALIGN_LEFT,
                max_width_px: None,
                scissor: None,
                z_order: 1,
            },
        ];
        let batch = compiler.compile(&items, 32, 32, &mut cache, None);
        let mut rgba = vec![0u8; 32 * 32 * 4];
        let written = UiSoftwareRasterizer::rasterize_into(&batch, 32, 32, &mut rgba, &cache, compiler.font());
        assert!(written > 0);
        // Inside scissor -> red (or white where text overlaps).
        assert_eq!(rgba[(10 * 32 + 10) * 4], 255);
        // Outside scissor (x=20, y=20) -> untouched transparent black.
        assert_eq!(rgba[(20 * 32 + 20) * 4 + 3], 0);
    }

    #[test]
    fn loads_real_steam_ui_atlases_and_verifies_uv_flip() {
        let Ok(install) = DstInstallation::discover() else {
            return;
        };
        let Ok(vfs) = VirtualFs::open(install) else {
            return;
        };
        let mut cache = UiAtlasCache::default();
        let compiler = UiBatchCompiler::default();
        let items = vec![
            UiBatchItem::TexturedQuad {
                atlas_key: "images/global.xml".into(),
                texture_name: "square.tex".into(),
                rect_px: [0.0, 0.0, 32.0, 32.0],
                tint: [1.0, 1.0, 1.0, 1.0],
                scissor: None,
                z_order: 0,
            },
            UiBatchItem::TexturedQuad {
                atlas_key: "images/hud.xml".into(),
                texture_name: "inv_slot.tex".into(),
                rect_px: [40.0, 8.0, 64.0, 64.0],
                tint: [1.0, 1.0, 1.0, 1.0],
                scissor: None,
                z_order: 1,
            },
            UiBatchItem::TexturedQuad {
                atlas_key: "images/ui.xml".into(),
                texture_name: "button_long.tex".into(),
                rect_px: [120.0, 8.0, 160.0, 48.0],
                tint: [1.0, 1.0, 1.0, 1.0],
                scissor: Some(UiScissorPx { x: 0, y: 0, w: 640, h: 360 }),
                z_order: 2,
            },
            UiBatchItem::TextRun {
                text: "PLAY".into(),
                x_px: 200.0,
                y_px: 22.0,
                size_px: 14.0,
                color: [1.0, 0.95, 0.85, 1.0],
                h_align: TEXT_ALIGN_CENTER,
                max_width_px: Some(120.0),
                scissor: None,
                z_order: 3,
            },
        ];
        let batch = compiler.compile(&items, 1280, 720, &mut cache, Some(&vfs));
        assert_eq!(batch.skipped_items, 0, "all real DST UI elements should resolve");
        assert!(!batch.vertices.is_empty());
        assert_eq!(batch.draw_calls.len(), 4);
        assert!(batch.vertices.iter().all(|v| {
            (0.0..=1.0).contains(&v.uv[0]) && (0.0..=1.0).contains(&v.uv[1])
        }));
        assert_eq!(cache.len(), 3);

        // Verify global.xml square.tex actually samples opaque white after KTEX vertical flip!
        let sq_batch = compiler.compile(&items[..1], 64, 64, &mut cache, Some(&vfs));
        let mut rgba = vec![0u8; 64 * 64 * 4];
        let written = UiSoftwareRasterizer::rasterize_into(
            &sq_batch,
            64,
            64,
            &mut rgba,
            &cache,
            compiler.font(),
        );
        assert!(written > 0);
        let center_off = (16 * 64 + 16) * 4;
        assert!(
            rgba[center_off] > 240
                && rgba[center_off + 1] > 240
                && rgba[center_off + 2] > 240
                && rgba[center_off + 3] > 240,
            "expected white opaque square.tex center pixel, got {:?}",
            &rgba[center_off..center_off + 4]
        );
    }

    #[test]
    fn offscreen_quad_rasterization_does_not_panic() {
        let mut cache = UiAtlasCache::default();
        let compiler = UiBatchCompiler::default();
        let items = vec![
            UiBatchItem::SolidQuad {
                rect_px: [-16.0, 0.0, 8.0, 8.0],
                color: [1.0, 0.0, 0.0, 1.0],
                scissor: None,
                z_order: 0,
            },
            UiBatchItem::SolidQuad {
                rect_px: [40.0, 40.0, 10.0, 10.0],
                color: [0.0, 1.0, 0.0, 1.0],
                scissor: None,
                z_order: 1,
            },
        ];
        let batch = compiler.compile(&items, 32, 32, &mut cache, None);
        let mut rgba = vec![0u8; 32 * 32 * 4];
        let written = UiSoftwareRasterizer::rasterize_into(
            &batch,
            32,
            32,
            &mut rgba,
            &cache,
            compiler.font(),
        );
        assert_eq!(written, 0);
    }

    #[test]
    fn single_slot_cache_retains_all_batch_atlases_without_mid_batch_eviction() {
        let mut cache = UiAtlasCache::with_limits(1, 1024, 4);
        let mut elems_a = HashMap::new();
        elems_a.insert("a.tex".into(), UiAtlasUv { u0: 0.0, v0: 0.0, u1: 1.0, v1: 1.0 });
        let mut elems_b = HashMap::new();
        elems_b.insert("b.tex".into(), UiAtlasUv { u0: 0.0, v0: 0.0, u1: 1.0, v1: 1.0 });
        let id_a = cache.insert_decoded("images/a.xml", "a.tex", 2, 2, vec![255, 0, 0, 255].repeat(4), elems_a).unwrap();
        let id_b = cache.insert_decoded("images/b.xml", "b.tex", 2, 2, vec![0, 255, 0, 255].repeat(4), elems_b).unwrap();
        assert_eq!(cache.len(), 1);
        assert!(cache.texture_by_id(id_a).is_none());
        assert!(cache.texture_by_id(id_b).is_some());

        // Simulate pinning both atlases within a batch frame (cap=1 allows temporary pin).
        cache.pin_texture(id_b);
        let mut elems_c = HashMap::new();
        elems_c.insert("c.tex".into(), UiAtlasUv { u0: 0.0, v0: 0.0, u1: 1.0, v1: 1.0 });
        let id_c = cache.insert_decoded("images/c.xml", "c.tex", 2, 2, vec![0, 0, 255, 255].repeat(4), elems_c).unwrap();
        cache.pin_texture(id_c);
        assert_eq!(cache.len(), 2, "pinned atlas B must not be evicted mid-batch");
        let compiler = UiBatchCompiler::default();
        let items = vec![
            UiBatchItem::TexturedQuad {
                atlas_key: "images/b.xml".into(),
                texture_name: "b.tex".into(),
                rect_px: [0.0, 0.0, 8.0, 8.0],
                tint: [1.0; 4],
                scissor: None,
                z_order: 0,
            },
            UiBatchItem::TexturedQuad {
                atlas_key: "images/c.xml".into(),
                texture_name: "c.tex".into(),
                rect_px: [8.0, 0.0, 8.0, 8.0],
                tint: [1.0; 4],
                scissor: None,
                z_order: 1,
            },
        ];
        let batch = compiler.compile(&items, 16, 16, &mut cache, None);
        assert_eq!(batch.skipped_items, 0);
        assert_eq!(cache.len(), 1, "cache trims back to max_atlases=1 after compile");
        assert_eq!(batch.retained_atlases.len(), 2);

        let mut rgba = vec![0u8; 16 * 16 * 4];
        let written = UiSoftwareRasterizer::rasterize_into(&batch, 16, 16, &mut rgba, &cache, compiler.font());
        assert!(written > 0);
        assert_eq!(&rgba[(4 * 16 + 4) * 4..(4 * 16 + 4) * 4 + 4], &[0, 255, 0, 255]);
        assert_eq!(&rgba[(4 * 16 + 12) * 4..(4 * 16 + 12) * 4 + 4], &[0, 0, 255, 255]);
    }

    #[test]
    fn rejects_oversized_ktex_header_before_allocation() {
        // Synthetic KTEX header claiming 4096x4096 RGBA8 (64 MiB decoded) with empty payload.
        let packed = (4u32 << 4) | (1u32 << 12);
        let mut fake = b"KTEX".to_vec();
        fake.extend_from_slice(&packed.to_le_bytes());
        fake.extend_from_slice(&4096u16.to_le_bytes());
        fake.extend_from_slice(&4096u16.to_le_bytes());
        fake.extend_from_slice(&64u32.to_le_bytes());
        fake.extend_from_slice(&0u16.to_le_bytes());

        assert!(validate_ktex_budget(&fake, 1024, 64 * 1024).is_err());
        let mut font = UiBitmapFont::builtin();
        assert!(font.load_page_ktex_with_limit(0, &fake, 64 * 1024).is_err());
    }

    #[test]
    fn atomic_negative_cache_and_endpoint_overflow_guards() {
        let mut cache = UiAtlasCache::with_limits(2, 1024, 2);
        cache.record_negative("m1.xml");
        cache.record_negative("m2.xml");
        assert_eq!(cache.negative_cache_len(), 2);
        assert_eq!(cache.negative_order_len(), 2);

        // Inserting m1 must atomically remove m1 from both negative_set and negative_order.
        assert!(cache.insert_decoded("m1.xml", "m1.tex", 2, 2, vec![255; 16], HashMap::new()).is_some());
        assert_eq!(cache.negative_cache_len(), 1);
        assert_eq!(cache.negative_order_len(), 1);

        // Recording m3 keeps m2 + m3 without stale entries.
        cache.record_negative("m3.xml");
        assert_eq!(cache.negative_cache_len(), 2);
        assert_eq!(cache.negative_order_len(), 2);
        assert!(cache.negative_set.contains("m2.xml"));
        assert!(cache.negative_set.contains("m3.xml"));

        // Huge finite floats whose endpoint overflows must be skipped cleanly.
        let compiler = UiBatchCompiler::default();
        let huge = [
            UiBatchItem::SolidQuad {
                rect_px: [f32::MAX, 0.0, f32::MAX, 10.0],
                color: [1.0; 4],
                scissor: None,
                z_order: 0,
            },
            UiBatchItem::Quad {
                atlas_key: None,
                texture_name: None,
                rect_px: [4.0, 4.0, 8.0, 8.0],
                rotation_rad: std::f32::consts::FRAC_PI_4,
                uv_scale: [1.0, 1.0],
                tint: [1.0, 1.0, 0.0, 1.0],
                scissor: None,
                z_order: 1,
            },
        ];
        let compiled = compiler.compile(&huge, 32, 32, &mut cache, None);
        assert_eq!(compiled.skipped_items, 1);
        assert_eq!(compiled.draw_calls.len(), 1);
        assert!(compiled.vertices.iter().all(|v| v.pos_ndc[0].is_finite() && v.pos_ndc[1].is_finite()));
    }

    #[test]
    fn kerning_aware_word_wrap_and_klei_anchor_alignment() {
        let fnt_text = r#"
info face="KernFont" size=16 bold=0
common lineHeight=20 base=14 scaleW=128 scaleH=64 pages=1
page id=0 file="kern_0.tex"
chars count=2
char id=65 x=0 y=0 width=10 height=12 xoffset=0 yoffset=0 xadvance=10 page=0 chnl=15
char id=86 x=12 y=0 width=10 height=12 xoffset=0 yoffset=0 xadvance=10 page=0 chnl=15
kernings count=1
kerning first=65 second=86 amount=-2
"#;
        let font = UiBitmapFont::parse_bmfont_fnt(fnt_text, "kern").expect("parse kern fnt");
        // "AV" unkerned is 20, kerned is 18, so max_width=19 MUST stay on a single line!
        let layout = font.layout_text("AV", 16.0, TEXT_ALIGN_LEFT, Some(19.0));
        assert_eq!(layout.lines.len(), 1);
        assert_eq!(layout.lines[0].text, "AV");
        assert!((layout.bounds_w - 18.0).abs() < 1e-4);

        // Verify Klei anchor mapping: 0=Center, 1=Left, 2=Right.
        assert_eq!(UiTextAlign::from_klei_anchor(0), UiTextAlign::Center);
        assert_eq!(UiTextAlign::from_klei_anchor(1), UiTextAlign::Left);
        assert_eq!(UiTextAlign::from_klei_anchor(2), UiTextAlign::Right);
        let centered = font.layout_text("AV", 16.0, 0, None);
        assert!((centered.glyphs[0].rect_px[0] - (-9.0)).abs() < 1e-4);
        let left = font.layout_text("AV", 16.0, 1, None);
        assert!((left.glyphs[0].rect_px[0] - 0.0).abs() < 1e-4);
        let right = font.layout_text("AV", 16.0, 2, None);
        assert!((right.glyphs[0].rect_px[0] - (-18.0)).abs() < 1e-4);
    }

    #[test]
    fn buffer_limit_split_and_checked_rasterizer_chnl_mask() {
        let mut cache = UiAtlasCache::with_limits(2, 64, 4);
        let compiler = UiBatchCompiler::default();
        let items: Vec<UiBatchItem> = (0..5)
            .map(|i| UiBatchItem::SolidQuad {
                rect_px: [i as f32 * 4.0, 0.0, 4.0, 4.0],
                color: [1.0, 0.5, 0.25, 1.0],
                scissor: None,
                z_order: 0,
            })
            .collect();
        let batch = compiler.compile(&items, 32, 8, &mut cache, None);
        let two_quad_bytes = (12 * std::mem::size_of::<UiBatchVertex>()) as u64;
        let chunks = batch.split_by_buffer_limit(two_quad_bytes).expect("split");
        assert_eq!(chunks.len(), 3);
        assert!(chunks.iter().all(|c| c.vertices.len() <= 12));

        let mut font = UiBitmapFont::builtin();
        font.attach_page_texture(0, 1, 1, vec![0, 128, 0, 0]).expect("attach");
        let mut chnl_batch = UiCompiledBatch::default();
        chnl_batch.push_rect_quad_chnl(
            UiTextureKey::BitmapFont {
                font_key: font.font_key.clone(),
                page: 0,
            },
            None,
            [0.0, 0.0, 2.0, 2.0],
            UiAtlasUv { u0: 0.0, v0: 0.0, u1: 1.0, v1: 1.0 },
            0.0,
            [1.0, 1.0, 1.0, 1.0],
            chnl_mask_for(2),
            4,
            4,
        );
        let mut rgba = vec![0u8; 4 * 4 * 4];
        let written = UiSoftwareRasterizer::rasterize_into_checked(
            &chnl_batch,
            4,
            4,
            &mut rgba,
            &cache,
            &font,
            None,
            None,
        )
        .expect("checked chnl raster");
        assert_eq!(written, 4, "top-left rule must rasterize 2x2 quad diagonal strictly once");
        for py in 0..2usize {
            for px in 0..2usize {
                let a = rgba[(py * 4 + px) * 4 + 3];
                assert_eq!(a, 128, "expected exact green chnl coverage 128 at ({px},{py}), got {a}");
            }
        }

        // Half-pixel exterior ownership regression (P2-09):
        // Quad (0.5, 0.5)..(2.5, 2.5) in a 3x3 buffer MUST produce rows:
        // [128, 128, 0] / [128, 128, 0] / [0, 0, 0] for BOTH CW and CCW winding.
        let expected_rows = [
            [128u8, 128, 0],
            [128, 128, 0],
            [0, 0, 0],
        ];
        for (label, corners) in [
            ("cw_screen", [[0.5, 0.5], [2.5, 0.5], [2.5, 2.5], [0.5, 2.5]]),
            ("ccw_screen", [[0.5, 0.5], [0.5, 2.5], [2.5, 2.5], [2.5, 0.5]]),
        ] {
            let mut hp_batch = UiCompiledBatch::default();
            hp_batch.push_polygon_quad(
                UiTextureKey::BitmapFont {
                    font_key: font.font_key.clone(),
                    page: 0,
                },
                UiScissorPx::full_viewport(3, 3),
                corners,
                [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
                [1.0, 1.0, 1.0, 1.0],
                3,
                3,
            );
            for v in &mut hp_batch.vertices {
                v.chnl_mask = chnl_mask_for(2);
            }
            let mut hp_rgba = vec![0u8; 3 * 3 * 4];
            let hp_written = UiSoftwareRasterizer::rasterize_into_checked(
                &hp_batch,
                3,
                3,
                &mut hp_rgba,
                &cache,
                &font,
                None,
                None,
            )
            .expect("half-pixel checked raster");
            assert_eq!(hp_written, 4, "{label}: expected 4 pixels owned strictly once");
            for (y, row) in expected_rows.iter().enumerate() {
                for (x, &exp) in row.iter().enumerate() {
                    let got = hp_rgba[(y * 3 + x) * 4 + 3];
                    assert_eq!(got, exp, "{label}: mismatch at ({x},{y}): got {got}, expected {exp}");
                }
            }
        }

        let mut bad_anim = UiCompiledBatch::default();
        bad_anim.push_polygon_quad(
            UiTextureKey::AnimTexture { texture_id: 9999 },
            UiScissorPx::full_viewport(4, 4),
            [[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]],
            [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            [1.0; 4],
            4,
            4,
        );
        let err = UiSoftwareRasterizer::rasterize_into_checked(
            &bad_anim,
            4,
            4,
            &mut rgba,
            &cache,
            &font,
            None,
            None,
        );
        assert!(err.is_err(), "unbound AnimTexture must fail checked rasterizer");
    }

    #[test]
    fn repeated_over_budget_atlas_eviction_keeps_residency_bounded() {
        let mut cache = UiAtlasCache::with_limits(2, 64, 4);
        for i in 1..=10u32 {
            let key = format!("images/evict_{i}.xml");
            cache.insert_entry(
                key.clone(),
                Arc::new(UiAtlasTexture {
                    id: i,
                    key,
                    texture_path: format!("evict_{i}.tex"),
                    width: 2,
                    height: 2,
                    rgba: vec![255; 16],
                    elements: HashMap::new(),
                }),
            );
            assert!(cache.len() <= 2);
            assert!(cache.byte_size() <= 64);
        }
        let evicted = cache.drain_evicted_ids();
        assert_eq!(evicted.len(), 8);
    }

    #[test]
    fn ktex_dimension_limit_rejects_oversized_header() {
        let mut fake = Vec::new();
        fake.extend_from_slice(b"KTEX");
        let packed = (4u32 << 4) | (1u32 << 12);
        fake.extend_from_slice(&packed.to_le_bytes());
        fake.extend_from_slice(&4096u16.to_le_bytes());
        fake.extend_from_slice(&4096u16.to_le_bytes());
        fake.extend_from_slice(&0u16.to_le_bytes());
        fake.extend_from_slice(&0u32.to_le_bytes());
        let res = validate_ktex_budget_with_dim(&fake, 1024, 128 * 1024 * 1024, 2048);
        assert!(res.is_err(), "4096x4096 must be rejected under max_dim=2048");
    }
}
