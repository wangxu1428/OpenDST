// SPDX-License-Identifier: LicenseRef-Freeware-Non-Commercial
//! Bridges `opendst-lua`'s retained `UiWidgetGraph` / `UiDrawList` into
//! `UiBatchCompiler` and `opendst-client`'s Vulkan `wgpu v24` UI render pass,
//! including real Steam BMFont atlases (`opensans50.zip`, `buttonfont.zip`, and
//! channel-packed CJK `fallback_full_packed.zip`), KTEX UI atlases
//! (`images/ui.xml`, `images/hud.xml`, `images/global.xml`), real `UIAnim`
//! skeleton badges (`anim/status_health.zip` clip `effigy_idle`), and the strict
//! `--verify-ui-e2e` 2x2 verification harness.

use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use opendst_lua::{
    dispatch_ui_input_with_viewport, export_ui_draw_list, set_anim_clip_meta_resolver,
    UiDrawCmd, UiDrawList, UiInputEvent, HAnchor, VAnchor, KEY_BACKSPACE, KEY_ENTER,
};
use opendst_vfs::{DstInstallation, VirtualFs};
use serde::{Deserialize, Serialize};
use zip::ZipArchive;

use crate::camera::DstCamera;
use crate::hybrid_runner::{
    boot_official_hybrid_host, save_rgba_png, write_hybrid_frame_to_snapshot,
    DEFAULT_HYBRID_SEED,
};
use crate::interp::RenderSnapshotChannel;
use crate::lighting::{pack_dynamic_lights, DayNightLightingCurve};
use crate::renderer::WgpuRenderer;
use crate::scene::WorldScene;
use crate::skeleton::{ClipResolutionKind, FacingDir, SkeletonCache, SkeletonEvaluator};
use crate::types::{CameraMode, HudStats, TextureUpload, TimeOfDay};
use crate::ui_batcher::{
    chnl_mask_for, UiAtlasCache, UiAtlasUv, UiBatchCompiler, UiBatchItem, UiBitmapFont,
    UiCompiledBatch, UiScissorPx, UiTextureKey, UiTextAlign, TEXT_ALIGN_CENTER,
};

const PANEL_W: u32 = 800;
const PANEL_H: u32 = 450;
const MAX_PNG_BYTES: u64 = 2 * 1024 * 1024;
const MAX_FONT_ZIP_BYTES: usize = 32 * 1024 * 1024;
const MAX_FONT_ZIP_ENTRY_BYTES: u64 = 32 * 1024 * 1024;
const MAX_FONT_ZIP_TOTAL_BYTES: u64 = 48 * 1024 * 1024;
const MAX_FONT_ZIP_ENTRIES: usize = 64;

/// Compiled UI batch plus GPU texture lifecycle deltas for a single frame.
pub struct CompiledUiFrame {
    pub batch: UiCompiledBatch,
    pub evicted_atlas_ids: Vec<u32>,
    pub anim_uploads: Vec<TextureUpload>,
    pub anim_evicted_ids: Vec<u32>,
    pub active_anim_tex_ids: HashSet<u32>,
    pub quads_emitted: usize,
    pub glyphs_emitted: usize,
    pub missing_glyphs: usize,
    pub scissor_batches: usize,
    pub skipped_items: usize,
    pub anim_clip_fallbacks: usize,
}

/// Persistent client-side bridge turning `opendst-lua` [`UiDrawList`] snapshots
/// into GPU-ready [`UiCompiledBatch`] frames with cached Steam atlases, per-font
/// BMFonts + CJK fallback, and pinned `UIAnim` skeleton textures.
pub struct HybridUiBridge {
    vfs: Arc<VirtualFs>,
    compiler: UiBatchCompiler,
    extra_fonts: HashMap<String, UiBitmapFont>,
    atlas_cache: UiAtlasCache,
    skeleton_cache: SkeletonCache,
    skeleton_eval: SkeletonEvaluator,
    font_source: String,
    glyphs_loaded: usize,
}

impl HybridUiBridge {
    /// Opens a bridge reading official Steam fonts/atlases/animations read-only from `vfs`.
    pub fn new(vfs: Arc<VirtualFs>) -> Self {
        let (fallback_font, font_source) = load_best_dst_font(&vfs);
        let glyphs_loaded = fallback_font.glyph_count();
        let mut extra_fonts = HashMap::new();
        for (zip_path, key) in [
            ("fonts/opensans50.zip", "dst_opensans50"),
            ("fonts/buttonfont.zip", "dst_buttonfont"),
        ] {
            if zip_path == font_source {
                continue;
            }
            if let Ok(f) = load_dst_bmfont(&vfs, zip_path, key) {
                eprintln!(
                    "[M43] loaded auxiliary Steam BMFont '{zip_path}' ({} glyphs)",
                    f.glyph_count()
                );
                extra_fonts.insert(key.to_string(), f);
            }
        }
        let skeleton_cache = SkeletonCache::new(Arc::clone(&vfs)).with_tex_id_start(50_000);
        Self {
            vfs,
            compiler: UiBatchCompiler::with_font(fallback_font),
            extra_fonts,
            atlas_cache: UiAtlasCache::default(),
            skeleton_cache,
            skeleton_eval: SkeletonEvaluator::new().with_subframe_blend(false),
            font_source,
            glyphs_loaded,
        }
    }

    pub fn font(&self) -> &UiBitmapFont {
        self.compiler.font()
    }

    pub fn extra_fonts(&self) -> impl Iterator<Item = &UiBitmapFont> {
        self.extra_fonts.values()
    }

    pub fn font_source(&self) -> &str {
        &self.font_source
    }

    pub fn font_glyph_count(&self) -> usize {
        self.glyphs_loaded
    }

    pub fn atlas_resident_ids(&self) -> HashSet<u32> {
        self.atlas_cache.resident_ids()
    }

    pub fn atlas_cache_bytes(&self) -> usize {
        self.atlas_cache.byte_size()
    }

    /// Returns a shared `AnimClipMetaResolver` reading real Steam `.zip` `anim.bin` clip durations.
    pub fn make_anim_clip_meta_resolver(&self) -> opendst_lua::entity_store::AnimClipMetaResolver {
        let cache = Arc::new(std::sync::Mutex::new(
            SkeletonCache::new_meta_only(Arc::clone(&self.vfs)).with_tex_id_start(91_000),
        ));
        Arc::new(move |bank, build, anim| {
            let mut c = cache.lock().ok()?;
            let (frames, fps) = c.clip_frame_info(bank, build, anim)?;
            Some((frames as f32 / fps, frames))
        })
    }

    fn resolve_font_for_cmd(&self, alias: &str, font_path: Option<&str>) -> &UiBitmapFont {
        let lower_alias = alias.to_ascii_lowercase();
        let lower_path = font_path.unwrap_or("").to_ascii_lowercase();
        if (lower_alias.contains("button") || lower_path.contains("buttonfont"))
            && self.extra_fonts.contains_key("dst_buttonfont")
        {
            return &self.extra_fonts["dst_buttonfont"];
        }
        if (lower_alias.contains("opensans")
            || lower_alias.contains("default")
            || lower_alias.contains("dialog")
            || lower_path.contains("opensans"))
            && self.extra_fonts.contains_key("dst_opensans50")
        {
            return &self.extra_fonts["dst_opensans50"];
        }
        self.compiler.font()
    }

    /// Emits a text run using `primary` font with **per-glyph fallback** to `self.compiler.font()`
    /// (typically `fallback_full_packed.zip` for CJK), respecting `h_align`, `v_align`,
    /// `rotation_deg` (DST Y-up CCW mapped to screen Y-down `-rad`), and scissor clipping.
    #[allow(clippy::too_many_arguments)]
    fn push_text_run_with_fallback(
        &self,
        batch: &mut UiCompiledBatch,
        primary: &UiBitmapFont,
        text: &str,
        pos_px: [f32; 2],
        size_px: f32,
        color: [f32; 4],
        h_align: i32,
        v_align: i32,
        rotation_deg: f32,
        max_width_px: Option<f32>,
        scissor: Option<UiScissorPx>,
        vp_w: u32,
        vp_h: u32,
    ) -> (usize, usize) {
        let fallback = self.compiler.font();
        let use_split_fallback = primary.font_key != fallback.font_key;
        let line_h = size_px * 1.15;
        let mut lines: Vec<String> = Vec::new();
        for para in text.replace("\r\n", "\n").split('\n') {
            if let Some(mw) = max_width_px.filter(|w| w.is_finite() && *w > 0.0) {
                let mut cur = String::new();
                let mut cur_w = 0.0f32;
                for ch in para.chars() {
                    let g_font = if use_split_fallback && primary.glyph(ch).is_none() {
                        fallback
                    } else {
                        primary
                    };
                    let adv = g_font
                        .glyph(ch)
                        .map(|g| g.x_advance * (size_px / g_font.base_size_px.max(1.0)))
                        .unwrap_or(size_px * if ch.is_ascii() { 0.55 } else { 1.0 });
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
        let total_h = lines.len() as f32 * line_h;
        let y_start = match VAnchor::from_i32(v_align) {
            VAnchor::Top => 0.0,
            VAnchor::Bottom => -total_h,
            VAnchor::Middle => -total_h * 0.5,
        };
        let (sin_r, cos_r) = (-rotation_deg.to_radians()).sin_cos();
        let mut emitted = 0usize;
        let mut missing = 0usize;
        for (line_idx, line) in lines.iter().enumerate() {
            let mut line_w = 0.0f32;
            let mut per_char = Vec::with_capacity(line.chars().count());
            for ch in line.chars() {
                let gf = if use_split_fallback && primary.glyph(ch).is_none() {
                    fallback
                } else {
                    primary
                };
                let scale = size_px / gf.base_size_px.max(1.0);
                let g_opt = gf.glyph(ch);
                if g_opt.is_none() {
                    missing += 1;
                }
                let adv = g_opt
                    .map(|g| g.x_advance * scale)
                    .unwrap_or(size_px * if ch.is_ascii() { 0.55 } else { 1.0 });
                per_char.push((ch, gf, scale, g_opt, adv));
                line_w += adv;
            }
            let x_start = match UiTextAlign::from_klei_anchor(h_align) {
                UiTextAlign::Left => 0.0,
                UiTextAlign::Right => -line_w,
                UiTextAlign::Center => -line_w * 0.5,
            };
            let mut cursor_x = x_start;
            let line_y = y_start + line_idx as f32 * line_h;
            for (_ch, gf, scale, g_opt, adv) in per_char {
                if let Some(g) = g_opt {
                    let gw = g.width * scale;
                    let gh = g.height * scale;
                    if gw > 0.0 && gh > 0.0 {
                        let lx = cursor_x + g.x_offset * scale;
                        let ly = line_y + g.y_offset * scale;
                        let (cx_local, cy_local) = (lx + gw * 0.5, ly + gh * 0.5);
                        let rx = pos_px[0] + cx_local * cos_r - cy_local * sin_r;
                        let ry = pos_px[1] + cx_local * sin_r + cy_local * cos_r;
                        if batch.push_rect_quad_chnl(
                            UiTextureKey::BitmapFont {
                                font_key: gf.font_key.clone(),
                                page: g.page,
                            },
                            scissor,
                            [rx - gw * 0.5, ry - gh * 0.5, gw, gh],
                            g.uv,
                            -rotation_deg.to_radians(),
                            color,
                            chnl_mask_for(g.chnl),
                            vp_w,
                            vp_h,
                        ) {
                            emitted += 1;
                        }
                    }
                }
                cursor_x += adv;
            }
        }
        (emitted, missing)
    }

    /// Compiles a retained [`UiDrawList`] into a merged GPU [`UiCompiledBatch`],
    /// preserving **exact painter order** across `ImageQuad`, `TextRun`, and `UiAnimQuad`.
    pub fn compile_draw_list(
        &mut self,
        draw_list: &UiDrawList,
        vp_w: u32,
        vp_h: u32,
        extra_backdrop_items: &[UiBatchItem],
    ) -> CompiledUiFrame {
        let mut batch = self.compiler.compile(
            extra_backdrop_items,
            vp_w,
            vp_h,
            &mut self.atlas_cache,
            Some(&self.vfs),
        );

        let mut glyphs_emitted = 0usize;
        let mut missing_glyphs = 0usize;
        let mut anim_clip_fallbacks = 0usize;
        let mut active_anim_tex_ids: HashSet<u32> = HashSet::new();
        let mut active_anim_pin_vec: Vec<u32> = Vec::new();
        let mut front_items = Vec::new();
        self.skeleton_cache.clear_ui_pinned_textures();

        for item in extra_backdrop_items {
            if let UiBatchItem::TextRun { text, size_px, h_align, max_width_px, .. } = item {
                glyphs_emitted += self
                    .compiler
                    .font()
                    .layout_text(text, *size_px, *h_align, *max_width_px)
                    .glyphs
                    .len();
            }
        }

        // Partition backdrop (z_order < 100) already compiled above; any banner item with
        // z_order >= 500 is emitted after draw_list commands so overlays sit on top.
        let mut post_items: Vec<&UiBatchItem> = extra_backdrop_items
            .iter()
            .filter(|it| item_z_order_of(it) >= 500)
            .collect();
        if !post_items.is_empty() {
            // Rebuild strictly backdrop (< 500) first.
            let pre: Vec<UiBatchItem> = extra_backdrop_items
                .iter()
                .filter(|it| item_z_order_of(it) < 500)
                .cloned()
                .collect();
            batch = self.compiler.compile(
                &pre,
                vp_w,
                vp_h,
                &mut self.atlas_cache,
                Some(&self.vfs),
            );
            post_items.sort_by_key(|it| item_z_order_of(it));
            front_items = post_items.into_iter().cloned().collect();
        }

        // Emit draw_list commands STRICTLY in painter order (P2-9).
        for cmd in &draw_list.commands {
            match cmd {
                UiDrawCmd::ImageQuad {
                    position,
                    size,
                    rotation_deg,
                    atlas,
                    texture,
                    uv_scale,
                    tint,
                    h_align,
                    v_align,
                    scissor,
                    ..
                } => {
                    let w = size[0].abs();
                    let h = size[1].abs();
                    if !position[0].is_finite()
                        || !position[1].is_finite()
                        || !w.is_finite()
                        || !h.is_finite()
                        || w <= 0.0
                        || h <= 0.0
                    {
                        batch.skipped_items += 1;
                        continue;
                    }
                    let sc = convert_scissor(*scissor, vp_w, vp_h);
                    // Alignment offsets in DST Y-up local space (matching ui_widgets::hit_bounds).
                    let (lx0, lx1) = match HAnchor::from_i32(*h_align) {
                        HAnchor::Middle => (-w * 0.5, w * 0.5),
                        HAnchor::Left => (0.0, w),
                        HAnchor::Right => (-w, 0.0),
                    };
                    let (ly0, ly1) = match VAnchor::from_i32(*v_align) {
                        VAnchor::Middle => (-h * 0.5, h * 0.5),
                        VAnchor::Top => (-h, 0.0),
                        VAnchor::Bottom => (0.0, h),
                    };
                    let (tex_key, uv) = if !atlas.is_empty() && !texture.is_empty() {
                        let Some((tex_id, base_uv)) =
                            self.atlas_cache.resolve_element(&self.vfs, atlas, texture)
                        else {
                            batch.skipped_items += 1;
                            continue;
                        };
                        self.atlas_cache.pin_texture(tex_id);
                        if let Some(arc) = self.atlas_cache.texture_arc_by_id(tex_id) {
                            batch.retained_atlases.entry(tex_id).or_insert(arc);
                        }
                        let cu = (base_uv.u0 + base_uv.u1) * 0.5;
                        let cv = (base_uv.v0 + base_uv.v1) * 0.5;
                        let hu = (base_uv.u1 - base_uv.u0) * 0.5 * uv_scale[0];
                        let hv = (base_uv.v1 - base_uv.v0) * 0.5 * uv_scale[1];
                        (
                            UiTextureKey::Atlas {
                                atlas_key: atlas.to_ascii_lowercase(),
                                texture_id: tex_id,
                            },
                            UiAtlasUv {
                                u0: cu - hu,
                                v0: cv - hv,
                                u1: cu + hu,
                                v1: cv + hv,
                            },
                        )
                    } else {
                        (
                            UiTextureKey::SolidWhite,
                            UiAtlasUv {
                                u0: 0.5,
                                v0: 0.5,
                                u1: 0.5,
                                v1: 0.5,
                            },
                        )
                    };
                    let corners_px =
                        project_dst_local_rect_corners(*position, [lx0, lx1, ly0, ly1], *rotation_deg);
                    let uvs = [
                        [uv.u0, uv.v0],
                        [uv.u1, uv.v0],
                        [uv.u1, uv.v1],
                        [uv.u0, uv.v1],
                    ];
                    let sc_eff = sc.unwrap_or_else(|| UiScissorPx::full_viewport(vp_w, vp_h));
                    if !batch.push_polygon_quad(tex_key, sc_eff, corners_px, uvs, *tint, vp_w, vp_h) {
                        batch.skipped_items += 1;
                    }
                }
                UiDrawCmd::TextRun {
                    position,
                    rotation_deg,
                    font,
                    font_path,
                    size_pt,
                    text,
                    colour,
                    h_align,
                    v_align,
                    region_size,
                    enable_word_wrap,
                    max_width,
                    scissor,
                    ..
                } => {
                    if text.is_empty() || !position[0].is_finite() || !position[1].is_finite() {
                        continue;
                    }
                    let size_px = size_pt.clamp(8.0, 128.0);
                    let wrap_w = if *enable_word_wrap {
                        max_width.or_else(|| region_size.map(|r| r[0]))
                    } else {
                        None
                    };
                    let primary = self.resolve_font_for_cmd(font, font_path.as_deref());
                    let (em, miss) = self.push_text_run_with_fallback(
                        &mut batch,
                        primary,
                        text,
                        *position,
                        size_px,
                        *colour,
                        *h_align,
                        *v_align,
                        *rotation_deg,
                        wrap_w,
                        convert_scissor(*scissor, vp_w, vp_h),
                        vp_w,
                        vp_h,
                    );
                    glyphs_emitted += em;
                    missing_glyphs += miss;
                }
                UiDrawCmd::UiAnimQuad {
                    position,
                    size,
                    rotation_deg,
                    bank,
                    build,
                    anim,
                    time_sec,
                    percent,
                    facing,
                    scale,
                    looping,
                    mult_colour,
                    override_symbols,
                    hidden_symbols,
                    hidden_layers,
                    scissor,
                    ..
                } => {
                    // Klei C++ AnimState semantics: an empty animation name (or missing bank+build)
                    // renders nothing silently without fallback evaluation or log spam.
                    if anim.trim().is_empty() || (bank.trim().is_empty() && build.trim().is_empty()) {
                        continue;
                    }
                    let ov_arcs: Vec<(Arc<str>, Arc<str>, Arc<str>)> = override_symbols
                        .iter()
                        .map(|(a, b, c)| (Arc::from(a.as_str()), Arc::from(b.as_str()), Arc::from(c.as_str())))
                        .collect();
                    let hid_sym_arcs: Vec<Arc<str>> =
                        hidden_symbols.iter().map(|s| Arc::from(s.as_str())).collect();
                    let hid_layer_arcs: Vec<Arc<str>> =
                        hidden_layers.iter().map(|s| Arc::from(s.as_str())).collect();
                    let (eval_time, eval_looping) = if let Some(pct) = *percent {
                        if let Some((num_frames, fps)) =
                            self.skeleton_cache.clip_frame_info(bank, build, anim)
                        {
                            // Clamp percentage strictly to final frame index (num_frames - 1),
                            // NEVER wrapping back to frame 0 even if looping was previously set (P2-06).
                            let last = num_frames.saturating_sub(1) as f32;
                            ((pct.clamp(0.0, 1.0) * last) / fps, false)
                        } else {
                            (*time_sec, false)
                        }
                    } else {
                        (*time_sec, *looping)
                    };
                    let face_dir = FacingDir::from_net_facing((*facing).clamp(0, 255) as u8);
                    let Some((eval, _, res_kind)) = self.skeleton_cache.eval_live_anim_detailed(
                        &self.skeleton_eval,
                        build,
                        bank,
                        build,
                        None,
                        anim,
                        eval_time,
                        eval_looping,
                        face_dir,
                        &ov_arcs,
                        &hid_sym_arcs,
                        &hid_layer_arcs,
                        *mult_colour,
                    ) else {
                        batch.skipped_items += 1;
                        continue;
                    };
                    // P2-04: Only Exact or FacingVariant allowed in strict verification.
                    if res_kind == ClipResolutionKind::SemanticFallback {
                        eprintln!("[M43] anim_clip_fallback bank='{bank}' build='{build}' anim='{anim}'");
                        anim_clip_fallbacks += 1;
                    }
                    let bounds = eval.bounds;
                    if !bounds.is_valid() {
                        continue;
                    }
                    let has_explicit_size = size[0].abs() > 0.0 || size[1].abs() > 0.0;
                    let sign_x = if scale[0] < 0.0 { -1.0 } else { 1.0 };
                    let sign_y = if scale[1] < 0.0 { -1.0 } else { 1.0 };
                    let sx_mag = scale[0].abs().max(0.01);
                    let sy_mag = scale[1].abs().max(0.01);
                    let (scale_x, scale_y, origin_x, origin_y) = if has_explicit_size {
                        let tw = if size[0].abs() > 0.0 { size[0].abs() } else { size[1].abs() };
                        let th = if size[1].abs() > 0.0 { size[1].abs() } else { size[0].abs() };
                        let fit = (tw / bounds.width().max(1.0)).min(th / bounds.height().max(1.0));
                        let [bcx, bcy] = bounds.center();
                        (fit * sign_x, fit * sign_y, bcx, bcy)
                    } else {
                        // Standard DST UIAnim renders around Klei pivot (0, 0) with signed scale
                        // (so Badge topperanim SetScale(1, -1, 1) and meter fills align accurately).
                        (sx_mag * sign_x, sy_mag * sign_y, 0.0, 0.0)
                    };
                    let (sin_r, cos_r) = rotation_deg.to_radians().sin_cos();
                    let sc = convert_scissor(*scissor, vp_w, vp_h)
                        .unwrap_or_else(|| UiScissorPx::full_viewport(vp_w, vp_h));
                    for layer in &eval.layers {
                        // P1-07: Pin incrementally before the next UIAnim command can trigger eviction.
                        self.skeleton_cache.pin_build_textures_for_eval(layer.texture_id);
                        if active_anim_tex_ids.insert(layer.texture_id) {
                            active_anim_pin_vec.push(layer.texture_id);
                        }
                        let mut corners_px = [[0.0f32; 2]; 4];
                        for (i, c) in layer.corners_local.iter().enumerate() {
                            let lx = (c[0] - origin_x) * scale_x;
                            let ly = (c[1] - origin_y) * scale_y;
                            let rx = lx * cos_r - ly * sin_r;
                            let ry = lx * sin_r + ly * cos_r;
                            corners_px[i] = [position[0] + rx, position[1] - ry];
                        }
                        let _ = batch.push_polygon_quad(
                            UiTextureKey::AnimTexture {
                                texture_id: layer.texture_id,
                            },
                            sc,
                            corners_px,
                            layer.uvs,
                            layer.color,
                            vp_w,
                            vp_h,
                        );
                    }
                }
            }
        }

        // Pin active UIAnim textures so LRU eviction cannot cancel pending uploads or drop live frames.
        self.skeleton_cache.set_ui_pinned_textures(&active_anim_pin_vec);
        self.atlas_cache.end_batch_pin();

        // Append any foreground overlay items (e.g. Panel 4 banner) after draw_list commands.
        if !front_items.is_empty() {
            let fg = self.compiler.compile(
                &front_items,
                vp_w,
                vp_h,
                &mut self.atlas_cache,
                Some(&self.vfs),
            );
            let base = batch.vertices.len();
            batch.vertices.extend_from_slice(&fg.vertices);
            for mut dc in fg.draw_calls {
                dc.vertex_range = (dc.vertex_range.start + base)..(dc.vertex_range.end + base);
                batch.draw_calls.push(dc);
            }
            batch.skipped_items += fg.skipped_items;
            for (k, v) in fg.retained_atlases {
                batch.retained_atlases.entry(k).or_insert(v);
            }
        }

        let full = UiScissorPx::full_viewport(vp_w, vp_h);
        let scissor_batches = batch.draw_calls.iter().filter(|dc| dc.scissor != full).count();
        let quads_emitted = batch.vertices.len() / 6;
        let skipped_items = batch.skipped_items;

        CompiledUiFrame {
            batch,
            evicted_atlas_ids: self.atlas_cache.drain_evicted_ids(),
            anim_uploads: self.skeleton_cache.drain_pending_textures(),
            anim_evicted_ids: self.skeleton_cache.drain_evicted_textures(),
            active_anim_tex_ids,
            quads_emitted,
            glyphs_emitted,
            missing_glyphs,
            scissor_batches,
            skipped_items,
            anim_clip_fallbacks,
        }
    }
}

/// Projects a DST Y-up local rect `[x_min, x_max, y_min, y_max]` rotated CCW by
/// `rot_deg` into top-left screen-space pixel corners `[tl, tr, br, bl]`.
/// Exact forward counterpart of `opendst_lua::ui_widgets::UiWidgetGraph::hit_test`.
pub fn project_dst_local_rect_corners(
    pos_px: [f32; 2],
    bounds_xy: [f32; 4],
    rot_deg: f32,
) -> [[f32; 2]; 4] {
    let [x0, x1, y0, y1] = bounds_xy;
    let (sin_r, cos_r) = rot_deg.to_radians().sin_cos();
    let xf = |lx: f32, ly: f32| {
        let rx = lx * cos_r - ly * sin_r;
        let ry = lx * sin_r + ly * cos_r;
        [pos_px[0] + rx, pos_px[1] - ry]
    };
    // Screen top-left corresponds to DST Y-up (x0, y1).
    [xf(x0, y1), xf(x1, y1), xf(x1, y0), xf(x0, y0)]
}

fn item_z_order_of(item: &UiBatchItem) -> i32 {
    match item {
        UiBatchItem::TexturedQuad { z_order, .. }
        | UiBatchItem::SolidQuad { z_order, .. }
        | UiBatchItem::Quad { z_order, .. }
        | UiBatchItem::TextRun { z_order, .. } => *z_order,
    }
}

fn convert_scissor(scissor: Option<[f32; 4]>, vp_w: u32, vp_h: u32) -> Option<UiScissorPx> {
    let [x, y, w, h] = scissor?;
    if ![x, y, w, h].iter().all(|v| v.is_finite()) || w <= 0.0 || h <= 0.0 {
        return None;
    }
    let x0 = x.floor().max(0.0).min(vp_w as f32) as u32;
    let y0 = y.floor().max(0.0).min(vp_h as f32) as u32;
    let x1 = (x + w).ceil().max(0.0).min(vp_w as f32) as u32;
    let y1 = (y + h).ceil().max(0.0).min(vp_h as f32) as u32;
    if x1 <= x0 || y1 <= y0 {
        return Some(UiScissorPx { x: 0, y: 0, w: 0, h: 0 });
    }
    Some(UiScissorPx {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    })
}

/// Loads a nested BMFont `.zip` (e.g. `fonts/fallback_full_packed.zip` or
/// `fonts/buttonfont.zip`) directly from read-only Steam `databundles/fonts.zip`,
/// enforcing strict bounded reads on outer file, entry count, per-entry bytes, and
/// aggregate decompressed size (P1-5).
pub fn load_dst_bmfont(vfs: &VirtualFs, zip_path: &str, font_key: &str) -> Result<UiBitmapFont, String> {
    let zip_bytes = vfs
        .read_file_bounded(zip_path, MAX_FONT_ZIP_BYTES)
        .map_err(|e| format!("failed to read '{zip_path}' bounded from VFS: {e}"))?;
    let mut archive = ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|e| format!("failed to open nested font zip '{zip_path}': {e}"))?;
    if archive.len() > MAX_FONT_ZIP_ENTRIES {
        return Err(format!(
            "font zip '{zip_path}' entry count {} exceeds cap {MAX_FONT_ZIP_ENTRIES}",
            archive.len()
        ));
    }

    let mut fnt_text = None;
    let mut tex_entries: HashMap<String, Vec<u8>> = HashMap::new();
    let mut unique_tex_paths: HashSet<String> = HashSet::new();
    let mut total_decompressed = 0u64;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| format!("font zip entry error: {e}"))?;
        let name = entry.name().replace('\\', "/").to_ascii_lowercase();
        if entry.size() > MAX_FONT_ZIP_ENTRY_BYTES {
            return Err(format!("font zip entry '{name}' declared size exceeds cap"));
        }
        let mut buf = Vec::new();
        entry
            .take(MAX_FONT_ZIP_ENTRY_BYTES.saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|e| format!("read '{name}' failed: {e}"))?;
        if buf.len() as u64 > MAX_FONT_ZIP_ENTRY_BYTES {
            return Err(format!("font zip entry '{name}' actual decompressed size exceeds cap"));
        }
        total_decompressed = total_decompressed
            .checked_add(buf.len() as u64)
            .ok_or_else(|| "font zip aggregate size overflow".to_string())?;
        if total_decompressed > MAX_FONT_ZIP_TOTAL_BYTES {
            return Err(format!(
                "font zip '{zip_path}' aggregate decompressed bytes {total_decompressed} exceed cap {MAX_FONT_ZIP_TOTAL_BYTES}"
            ));
        }
        if name.ends_with(".fnt") && fnt_text.is_none() {
            fnt_text = Some(
                String::from_utf8(buf).map_err(|e| format!("'{name}' invalid UTF-8: {e}"))?,
            );
        } else if name.ends_with(".tex") {
            unique_tex_paths.insert(name.clone());
            let base = name.rsplit('/').next().unwrap_or(&name).to_string();
            tex_entries.insert(name, buf.clone());
            tex_entries.entry(base).or_insert(buf);
        }
    }

    let fnt = fnt_text.ok_or_else(|| format!("'{zip_path}' missing .fnt descriptor"))?;
    if unique_tex_paths.is_empty() {
        return Err(format!("'{zip_path}' missing .tex page"));
    }
    let mut font = UiBitmapFont::parse_bmfont_fnt(&fnt, font_key)
        .map_err(|e| format!("parse BMFont '{zip_path}' failed: {e}"))?;
    // P2-08: Iterate actual BMFont descriptor page IDs (not hardcoded 0..16),
    // allow filename fallback ONLY when strictly 1 descriptor page AND 1 physical texture,
    // and validate every glyph's referenced page ID exists.
    let page_ids = font.page_ids();
    let allow_single_fallback = page_ids.len() == 1 && unique_tex_paths.len() == 1;
    let mut matched_pages = 0usize;
    for page_idx in page_ids {
        if let Some(file_ref) = font.page_file(page_idx).map(|s| s.replace('\\', "/").to_ascii_lowercase()) {
            let base_ref = file_ref.rsplit('/').next().unwrap_or(&file_ref).to_string();
            let stem_ref = base_ref.strip_suffix(".png").or_else(|| base_ref.strip_suffix(".tex")).unwrap_or(&base_ref);
            let ktex_key = format!("{stem_ref}.tex");
            let found = tex_entries
                .get(&file_ref)
                .or_else(|| tex_entries.get(&base_ref))
                .or_else(|| tex_entries.get(&ktex_key))
                .or_else(|| allow_single_fallback.then(|| tex_entries.values().next()).flatten());
            let Some(tex) = found else {
                return Err(format!("font '{zip_path}' missing KTEX page for descriptor '{file_ref}' (page {page_idx})"));
            };
            font.load_page_ktex(page_idx, tex)
                .map_err(|e| format!("decode BMFont KTEX '{zip_path}' page {page_idx} failed: {e}"))?;
            matched_pages += 1;
        }
    }
    if matched_pages == 0 {
        if unique_tex_paths.len() != 1 {
            return Err(format!(
                "font '{zip_path}' has no page descriptors and {} .tex textures (ambiguous)",
                unique_tex_paths.len()
            ));
        }
        let tex = tex_entries.values().next().ok_or_else(|| format!("'{zip_path}' missing .tex page"))?;
        font.load_page_ktex(0, tex)
            .map_err(|e| format!("decode BMFont KTEX '{zip_path}' failed: {e}"))?;
    }
    font.validate_glyph_pages()
        .map_err(|e| format!("font '{zip_path}' glyph page validation failed: {e}"))?;
    Ok(font)
}

fn load_best_dst_font(vfs: &VirtualFs) -> (UiBitmapFont, String) {
    for (zip_path, key) in [
        ("fonts/fallback_full_packed.zip", "dst_fallback_cjk"),
        ("fonts/opensans50.zip", "dst_opensans50"),
        ("fonts/buttonfont.zip", "dst_buttonfont"),
    ] {
        match load_dst_bmfont(vfs, zip_path, key) {
            Ok(font) => {
                eprintln!(
                    "[M43] loaded official Steam BMFont '{zip_path}' ({} glyphs)",
                    font.glyph_count()
                );
                return (font, zip_path.to_string());
            }
            Err(e) => {
                eprintln!("[M43] font fallback past '{zip_path}': {e}");
            }
        }
    }
    (UiBitmapFont::builtin(), "builtin_5x7".to_string())
}

/// Per-panel metrics emitted in [`UiE2eReport`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiPanelReport {
    pub id: String,
    pub quads: usize,
    pub batches: usize,
    pub scissor_batches: usize,
    pub skipped_items: usize,
    pub unresolved_bindings: usize,
    pub missing_glyphs: usize,
    pub anim_clip_fallbacks: usize,
    pub non_black_pixel_ratio: f32,
    pub gpu_errors: u32,
}

/// Structured JSON report produced by `--verify-ui-e2e` (zero fabricated metrics).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiE2eReport {
    pub adapter_name: String,
    pub font_source: String,
    pub font_glyph_count: usize,
    pub auxiliary_fonts_loaded: Vec<String>,
    pub viewport: [u32; 2],
    pub panel_size: [u32; 2],
    pub quads_rendered: usize,
    pub batches_rendered: usize,
    pub atlas_textures_uploaded: usize,
    pub glyphs_rasterized: usize,
    pub missing_glyphs: usize,
    pub button_clicks_fired: i64,
    pub button_hovered_state: bool,
    pub text_edit_commit_count: i64,
    pub text_edit_committed: bool,
    pub text_edit_final_text: String,
    pub scissor_batches: usize,
    pub scissor_inside_diff_ratio: f32,
    pub scissor_outside_max_channel_diff: u8,
    pub scissor_interior_edge_min_diff_ratio: f32,
    pub player_hud_verified: bool,
    pub player_hud_draw_cmds: usize,
    pub authorative_player_hp: [f32; 2],
    pub health_states_verified: [f32; 2],
    pub health_meter_pixel_diff_ratio: f32,
    pub non_black_pixel_ratio: [f32; 4],
    pub live_hybrid_sim_ticks: u64,
    pub static_ui_composite_fps: f32,
    pub avg_frame_ms: f32,
    pub gpu_errors: u32,
    pub png_bytes: u64,
    pub panels: Vec<UiPanelReport>,
}

fn non_black_ratio(rgba: &[u8]) -> f32 {
    let total = rgba.len() / 4;
    if total == 0 {
        return 0.0;
    }
    let lit = rgba
        .chunks_exact(4)
        .filter(|px| px[0] > 8 || px[1] > 8 || px[2] > 8)
        .count();
    lit as f32 / total as f32
}

fn stitch_2x2_panels(panels: &[Vec<u8>; 4], panel_w: u32, panel_h: u32) -> Result<Vec<u8>, String> {
    let expected = (panel_w as usize)
        .checked_mul(panel_h as usize)
        .and_then(|p| p.checked_mul(4))
        .ok_or_else(|| "panel byte size overflow".to_string())?;
    for (i, buf) in panels.iter().enumerate() {
        if buf.len() != expected {
            return Err(format!("panel {i} size mismatch: {} != {expected}", buf.len()));
        }
    }
    let out_w = panel_w as usize * 2;
    let out_h = panel_h as usize * 2;
    let mut out = vec![0u8; out_w * out_h * 4];
    let row_bytes = panel_w as usize * 4;
    for (i, buf) in panels.iter().enumerate() {
        let col = i % 2;
        let row = i / 2;
        let dst_x = col * row_bytes;
        let dst_y = row * panel_h as usize;
        for y in 0..panel_h as usize {
            let src_off = y * row_bytes;
            let dst_off = (dst_y + y) * out_w * 4 + dst_x;
            out[dst_off..dst_off + row_bytes].copy_from_slice(&buf[src_off..src_off + row_bytes]);
        }
    }
    Ok(out)
}

fn compile_and_render_panel(
    id: &str,
    renderer: &mut WgpuRenderer,
    ui_bridge: &mut HybridUiBridge,
    draw_list: &UiDrawList,
    world_backdrop: Option<(&crate::types::FrameRenderPacket, &HudStats)>,
    clear_color: [f32; 4],
    extra_backdrop: &[UiBatchItem],
) -> Result<(Vec<u8>, UiPanelReport, usize, usize), String> {
    let frame = ui_bridge.compile_draw_list(draw_list, PANEL_W, PANEL_H, extra_backdrop);
    let mut uploaded = renderer.upload_ui_batch_resources(
        &frame.batch,
        &frame.evicted_atlas_ids,
        ui_bridge.font(),
    );
    for ef in ui_bridge.extra_fonts() {
        uploaded += renderer.upload_ui_font_if_needed(ef);
    }
    uploaded += renderer.upload_ui_anim_textures(&frame.anim_uploads);
    let unresolved = renderer.count_unresolved_ui_bindings(&frame.batch);
    let (rgba, _dc, _tris, gpu_errors) =
        renderer.render_headless_rgba_with_ui_batch(world_backdrop, clear_color, &frame.batch)?;
    // P1-04: Persist evicted atlas & animation IDs in WgpuRenderer and retire strictly AFTER queue.submit().
    let active_atlases: HashSet<u32> = frame.batch.retained_atlases.keys().copied().collect();
    let cpu_resident = ui_bridge.atlas_resident_ids();
    renderer.retire_pending_ui_atlas_textures(
        &frame.evicted_atlas_ids,
        &active_atlases,
        &cpu_resident,
    );
    renderer.retire_ui_anim_textures(&frame.anim_evicted_ids, &frame.active_anim_tex_ids);

    let ratio = non_black_ratio(&rgba);
    let rep = UiPanelReport {
        id: id.to_string(),
        quads: frame.quads_emitted,
        batches: frame.batch.draw_calls.len(),
        scissor_batches: frame.scissor_batches,
        skipped_items: frame.skipped_items,
        unresolved_bindings: unresolved,
        missing_glyphs: frame.missing_glyphs,
        anim_clip_fallbacks: frame.anim_clip_fallbacks,
        non_black_pixel_ratio: ratio,
        gpu_errors,
    };
    Ok((rgba, rep, uploaded, frame.glyphs_emitted))
}

fn header_items(title: &str, accent: [f32; 4]) -> Vec<UiBatchItem> {
    vec![
        UiBatchItem::SolidQuad {
            rect_px: [0.0, 0.0, PANEL_W as f32, PANEL_H as f32],
            color: [0.10, 0.12, 0.16, 1.0],
            scissor: None,
            z_order: 0,
        },
        UiBatchItem::SolidQuad {
            rect_px: [24.0, 20.0, PANEL_W as f32 - 48.0, 44.0],
            color: [0.16, 0.19, 0.25, 0.96],
            scissor: None,
            z_order: 1,
        },
        UiBatchItem::SolidQuad {
            rect_px: [24.0, 62.0, PANEL_W as f32 - 48.0, 3.0],
            color: accent,
            scissor: None,
            z_order: 2,
        },
        UiBatchItem::TextRun {
            text: title.to_string(),
            x_px: PANEL_W as f32 * 0.5,
            y_px: 30.0,
            size_px: 20.0,
            color: [0.97, 0.92, 0.76, 1.0],
            h_align: TEXT_ALIGN_CENTER,
            max_width_px: None,
            scissor: None,
            z_order: 3,
        },
    ]
}

fn assert_panel_clean(rep: &UiPanelReport) -> Result<(), String> {
    if rep.gpu_errors > 0 {
        return Err(format!("panel '{}' recorded {} wgpu validation error(s)", rep.id, rep.gpu_errors));
    }
    if rep.unresolved_bindings > 0 {
        return Err(format!("panel '{}' has {} unresolved GPU texture binding(s)", rep.id, rep.unresolved_bindings));
    }
    if rep.skipped_items > 0 {
        return Err(format!("panel '{}' skipped {} item(s) (missing asset/clip?)", rep.id, rep.skipped_items));
    }
    if rep.missing_glyphs > 0 {
        return Err(format!("panel '{}' is missing {} glyph(s)", rep.id, rep.missing_glyphs));
    }
    if rep.anim_clip_fallbacks > 0 {
        return Err(format!("panel '{}' fell back on {} UIAnim clip(s)", rep.id, rep.anim_clip_fallbacks));
    }
    if rep.non_black_pixel_ratio < 0.05 {
        return Err(format!("panel '{}' is unexpectedly blank (non_black_pixel_ratio={:.3})", rep.id, rep.non_black_pixel_ratio));
    }
    Ok(())
}

/// Runs the Stage M4.3 end-to-end Vulkan official UI verification harness,
/// emitting a 1600x900 2x2 PNG and strict structured JSON metrics report.
pub fn run_verify_ui_e2e(
    out_png: &Path,
    out_json: &Path,
    data_root: Option<&Path>,
) -> Result<UiE2eReport, String> {
    let install = match data_root {
        Some(root) => DstInstallation::from_root(root),
        None => DstInstallation::discover(),
    }
    .map_err(|e| format!("failed to locate Steam DST install: {e}"))?;
    let vfs = Arc::new(
        VirtualFs::open(install).map_err(|e| format!("failed to open Steam DST VFS: {e}"))?,
    );

    let (mut host, mut init, _label) = boot_official_hybrid_host(Arc::clone(&vfs), DEFAULT_HYBRID_SEED)?;

    // P1-01: Verify the PRODUCTION hybrid bootstrap constructed real local-player ThePlayer +
    // official PlayerHud bound to Wilson and exports non-empty HUD commands BEFORE any verifier screen!
    let player_hud_verified: bool = host
        .runtime()
        .lua()
        .load(
            r#"
            local p = rawget(_G, "ThePlayer")
            return p ~= nil
                and p.GUID == ...
                and p.HUD ~= nil
                and p.HUD.owner == p
                and p.HUD.controls ~= nil
                and TheFrontEnd:GetActiveScreen() == p.HUD
            "#,
        )
        .call(init.player_guid as i64)
        .map_err(|e| format!("verify production PlayerHud failed: {e}"))?;
    if !player_hud_verified {
        return Err("production hybrid bootstrap did not activate official PlayerHud bound to Wilson".to_string());
    }
    let prod_hud_dl = export_ui_draw_list(host.runtime().lua(), PANEL_W as f32, PANEL_H as f32)
        .map_err(|e| format!("export production PlayerHud draw list failed: {e}"))?;
    let player_hud_draw_cmds = prod_hud_dl.commands.len();
    if player_hud_draw_cmds == 0 {
        return Err("production PlayerHud exported 0 UI draw commands".to_string());
    }
    // Hide the live production PlayerHud entity subtree (incl. overlayroot/vig, since official
    // PlayerHud:Hide() only hides self.root) while running the isolated 2x2 verification panels.
    host.runtime()
        .lua()
        .load("if ThePlayer ~= nil and ThePlayer.HUD ~= nil and ThePlayer.HUD.inst ~= nil and ThePlayer.HUD.inst.entity ~= nil then ThePlayer.HUD.inst.entity:Hide() end")
        .exec()
        .map_err(|e| format!("hide PlayerHud for isolated panels failed: {e}"))?;

    {
        let lua = host.runtime().lua();
        // Verify client-capable mode (P1-2).
        let is_ded: bool = lua
            .load("return TheNet:IsDedicated()")
            .eval()
            .map_err(|e| format!("check TheNet:IsDedicated failed: {e}"))?;
        if is_ded {
            return Err("expected client-capable frontend mode (TheNet:IsDedicated() == false)".to_string());
        }

        // Build unmodified official Steam UI widgets using REAL verified Steam assets:
        // - images/hud.xml: inv_slot.tex, craft_slot.tex, inv_slot_spoiled.tex, inv_slot_morsel.tex
        // - anim/status_health.zip: clip "effigy_idle"
        lua.load(
            r#"
            local Widget = require "widgets/widget"
            local Image = require "widgets/image"
            local Text = require "widgets/text"
            local TextEdit = require "widgets/textedit"
            local UIAnim = require "widgets/uianim"
            local ImageButton = require "widgets/imagebutton"
            local Screen = require "widgets/screen"

            assert(Widget and Image and Text and TextEdit and UIAnim and ImageButton and Screen)

            local screen = Screen("M43UiE2eScreen")
            screen:SetHAnchor(ANCHOR_MIDDLE)
            screen:SetVAnchor(ANCHOR_MIDDLE)
            screen:SetScaleMode(SCALEMODE_NONE)
            TheFrontEnd:PushScreen(screen)

            local card = screen:AddChild(Image("images/ui.xml", "bg_plain.tex"))
            card:SetPosition(0, -15, 0)
            card:SetSize(700, 320)
            card:SetTint(0.20, 0.18, 0.16, 0.96)

            local title = screen:AddChild(Text(TITLEFONT, 30, "Official Steam DST Widgets"))
            title:SetPosition(-85, 92, 0)
            title:SetColour(0.98, 0.91, 0.68, 1)

            rawset(_G, "_m43_clicks", 0)
            rawset(_G, "_m43_hovered", false)
            rawset(_G, "_m43_hover_target", nil)

            local play_btn = screen:AddChild(ImageButton(
                "images/ui.xml",
                "button_large.tex",
                "button_large_over.tex",
                "button_large_disabled.tex"
            ))
            play_btn:SetPosition(-105, 10, 0)
            play_btn.image:SetSize(250, 82)
            play_btn:SetText("Launch World")
            play_btn:SetTextSize(26)
            play_btn:SetTextColour(0.12, 0.08, 0.04, 1)

            local status = screen:AddChild(Text(BODYTEXTFONT, 22, "State: Idle | Clicks: 0"))
            status:SetPosition(-105, -62, 0)
            status:SetColour(0.95, 0.95, 0.95, 1)

            play_btn:SetOnClick(function()
                local c = rawget(_G, "_m43_clicks") + 1
                rawset(_G, "_m43_clicks", c)
                status:SetString(string.format("State: Active | Clicks: %d", c))
            end)

            local slot_specs = {
                { x = -230, y = -126, tex = "inv_slot.tex" },
                { x = -150, y = -126, tex = "craft_slot.tex" },
                { x = -70,  y = -126, tex = "inv_slot_spoiled.tex" },
                { x = 10,   y = -126, tex = "inv_slot_morsel.tex" },
            }
            for _, s in ipairs(slot_specs) do
                local slot = screen:AddChild(Image("images/hud.xml", s.tex))
                slot:SetPosition(s.x, s.y, 0)
                slot:SetSize(64, 64)
            end

            local badge = screen:AddChild(UIAnim())
            badge:SetPosition(190, 26, 0)
            badge:GetAnimState():SetBank("status_health")
            badge:GetAnimState():SetBuild("status_health")
            badge:GetAnimState():PlayAnimation("effigy_idle", true)
            badge:GetAnimState():SetPercent("effigy_idle", 0.72)

            local badge_lbl = screen:AddChild(Text(BODYTEXTFONT, 18, "UIAnim: status_health"))
            badge_lbl:SetPosition(190, -56, 0)
            badge_lbl:SetColour(1, 0.85, 0.6, 1)

            rawset(_G, "_m43_commit_count", 0)
            rawset(_G, "_m43_committed_text", "")

            local edit_bg = screen:AddChild(Image("images/ui.xml", "single_option_bg_large_white.tex"))
            edit_bg:SetPosition(0, -10, 0)
            edit_bg:SetSize(520, 74)
            edit_bg:SetTint(0.14, 0.16, 0.22, 0.98)
            edit_bg:Hide()

            local chat_edit = screen:AddChild(TextEdit(CHATFONT, 30, ""))
            chat_edit:SetPosition(0, -10, 0)
            chat_edit:SetRegionSize(480, 56)
            chat_edit:SetColour(0.98, 0.95, 0.80, 1)
            if chat_edit.SetIdleTextColour then chat_edit:SetIdleTextColour(0.98, 0.95, 0.80, 1) end
            if chat_edit.SetEditTextColour then chat_edit:SetEditTextColour(0.98, 0.95, 0.80, 1) end
            chat_edit:SetForceEdit(true)
            chat_edit:Hide()

            local edit_status = screen:AddChild(Text(BODYTEXTFONT, 22, "Committed: (waiting)"))
            edit_status:SetPosition(0, -90, 0)
            edit_status:SetColour(0.68, 0.95, 0.72, 1)
            edit_status:Hide()

            chat_edit.OnTextEntered = function(str)
                rawset(_G, "_m43_commit_count", rawget(_G, "_m43_commit_count") + 1)
                rawset(_G, "_m43_committed_text", str)
                edit_status:SetString("Committed: " .. str)
            end

            rawset(_G, "_m43_screen", screen)
            rawset(_G, "_m43_title", title)
            rawset(_G, "_m43_play_btn", play_btn)
            rawset(_G, "_m43_status", status)
            rawset(_G, "_m43_badge", badge)
            rawset(_G, "_m43_badge_lbl", badge_lbl)
            rawset(_G, "_m43_edit_bg", edit_bg)
            rawset(_G, "_m43_chat_edit", chat_edit)
            rawset(_G, "_m43_edit_status", edit_status)
            "#,
        )
        .exec()
        .map_err(|e| format!("failed to build official Steam UI widgets: {e}"))?;
    }

    let mut renderer = WgpuRenderer::new_headless(PANEL_W, PANEL_H)?;
    let adapter_name = renderer.adapter_name();
    let mut ui_bridge = HybridUiBridge::new(Arc::clone(&vfs));
    set_anim_clip_meta_resolver(
        host.runtime().lua(),
        ui_bridge.make_anim_clip_meta_resolver(),
    )
    .map_err(|e| format!("set_anim_clip_meta_resolver failed: {e}"))?;
    // P1-09: Require official Steam BMFont (never silently fall back to built-in 5x7 ASCII).
    if ui_bridge.font_source() == "builtin_5x7" {
        return Err("strict verification requires an official Steam BMFont (got builtin_5x7)".to_string());
    }
    for ch in "你好DS!".chars() {
        if ui_bridge.font().glyph(ch).is_none() {
            return Err(format!("loaded Steam BMFont '{}' missing required glyph '{ch}'", ui_bridge.font_source()));
        }
    }
    let auxiliary_fonts_loaded: Vec<String> = ui_bridge
        .extra_fonts()
        .map(|f| f.font_key.clone())
        .collect();
    let mut total_uploaded = 0usize;
    let mut total_glyphs = 0usize;

    // ---- Panel 1: Official Widgets + Steam KTEX + BMFont + Real UIAnim effigy_idle ----
    let dl1 = export_ui_draw_list(host.runtime().lua(), PANEL_W as f32, PANEL_H as f32)
        .map_err(|e| format!("export Panel 1 draw list failed: {e}"))?;
    let (p1_rgba, p1_rep, up1, gl1) = compile_and_render_panel(
        "panel1_official_widgets",
        &mut renderer,
        &mut ui_bridge,
        &dl1,
        None,
        [0.08, 0.10, 0.14, 1.0],
        &header_items("1. Official Steam Widgets + UIAnim", [0.88, 0.68, 0.28, 1.0]),
    )?;
    assert_panel_clean(&p1_rep)?;
    total_uploaded += up1;
    total_glyphs += gl1;

    // ---- Panel 2: Real Hover + Click Interaction via TheSim:GetEntitiesAtScreenPoint ----
    let btn_x = 400.0 - 105.0;
    let btn_y = 225.0 - 10.0;
    dispatch_ui_input_with_viewport(
        host.runtime().lua(),
        PANEL_W as f32,
        PANEL_H as f32,
        UiInputEvent::MouseMove { x: btn_x, y: btn_y },
    )
    .map_err(|e| format!("hover dispatch failed: {e}"))?;
    for _ in 0..2 {
        dispatch_ui_input_with_viewport(
            host.runtime().lua(),
            PANEL_W as f32,
            PANEL_H as f32,
            UiInputEvent::MouseButton {
                button: 1000,
                down: true,
                x: btn_x,
                y: btn_y,
            },
        )
        .map_err(|e| format!("click down dispatch failed: {e}"))?;
        dispatch_ui_input_with_viewport(
            host.runtime().lua(),
            PANEL_W as f32,
            PANEL_H as f32,
            UiInputEvent::MouseButton {
                button: 1000,
                down: false,
                x: btn_x,
                y: btn_y,
            },
        )
        .map_err(|e| format!("click up dispatch failed: {e}"))?;
    }
    let (button_clicks_fired, button_hovered_state): (i64, bool) = host
        .runtime()
        .lua()
        .load("return rawget(_G, '_m43_clicks'), rawget(_G, '_opendst_hover_widget') == rawget(_G, '_m43_play_btn')")
        .eval()
        .map_err(|e| format!("read click state failed: {e}"))?;
    if button_clicks_fired != 2 || !button_hovered_state {
        return Err(format!(
            "official ImageButton interaction failed: clicks={button_clicks_fired}, hovered={button_hovered_state}"
        ));
    }
    let dl2 = export_ui_draw_list(host.runtime().lua(), PANEL_W as f32, PANEL_H as f32)
        .map_err(|e| format!("export Panel 2 draw list failed: {e}"))?;
    let (p2_rgba, p2_rep, up2, gl2) = compile_and_render_panel(
        "panel2_hover_click_callback",
        &mut renderer,
        &mut ui_bridge,
        &dl2,
        None,
        [0.08, 0.12, 0.12, 1.0],
        &header_items(
            "2. Hover + Click Callback (dispatch_ui_input_with_viewport)",
            [0.32, 0.85, 0.56, 1.0],
        ),
    )?;
    assert_panel_clean(&p2_rep)?;
    total_uploaded += up2;
    total_glyphs += gl2;

    // ---- Panel 3: Genuine UTF-8 TextEdit Interaction (ZERO fabricated fallbacks!) ----
    host.runtime()
        .lua()
        .load(
            r#"
            _G._m43_play_btn:Hide()
            _G._m43_status:Hide()
            _G._m43_badge:Hide()
            _G._m43_badge_lbl:Hide()
            _G._m43_title:SetString("UTF-8 TextEdit + Steam CJK BMFont Atlas")
            _G._m43_title:SetPosition(0, 82, 0)
            _G._m43_edit_bg:Show()
            _G._m43_chat_edit:Show()
            _G._m43_edit_status:Show()
            _G._m43_chat_edit:SetEditing(true)
            "#,
        )
        .exec()
        .map_err(|e| format!("prepare Panel 3 failed: {e}"))?;
    dispatch_ui_input_with_viewport(
        host.runtime().lua(),
        PANEL_W as f32,
        PANEL_H as f32,
        UiInputEvent::TextInput("你好DST".to_string()),
    )
    .map_err(|e| format!("TextEdit UTF-8 input failed: {e}"))?;
    for down in [true, false] {
        dispatch_ui_input_with_viewport(
            host.runtime().lua(),
            PANEL_W as f32,
            PANEL_H as f32,
            UiInputEvent::Key {
                key: KEY_BACKSPACE,
                down,
            },
        )
        .map_err(|e| format!("TextEdit backspace({down}) failed: {e}"))?;
    }
    dispatch_ui_input_with_viewport(
        host.runtime().lua(),
        PANEL_W as f32,
        PANEL_H as f32,
        UiInputEvent::TextInput("!".to_string()),
    )
    .map_err(|e| format!("TextEdit append failed: {e}"))?;
    // P1-01: ONLY dispatch real KEY_ENTER down+up; the shared production router in
    // opendst-lua translates Enter -> CONTROL_ACCEPT identically for live and verifier!
    let focused_pre_enter = opendst_lua::get_ui_bridge_handles(host.runtime().lua())
        .and_then(|h| h.graph.lock().ok().and_then(|g| g.focused_text_edit));
    let lua_diag: String = host
        .runtime()
        .lua()
        .load("local ce=_G._m43_chat_edit; return string.format('editing=%s enable_acc=%s enabled=%s focus=%s clicked_in=%s CA=%s fe_sfpti=%s ti_oc=%s', tostring(ce.editing), tostring(ce.enable_accept_control), tostring(ce:IsEnabled()), tostring(ce.focus), tostring(ce._clicked_inside), tostring(rawget(_G,'CONTROL_ACCEPT')), type(TheFrontEnd.SetForceProcessTextInput), type(TheInput.OnControl))")
        .eval()
        .unwrap_or_default();
    for down in [true, false] {
        dispatch_ui_input_with_viewport(
            host.runtime().lua(),
            PANEL_W as f32,
            PANEL_H as f32,
            UiInputEvent::Key {
                key: KEY_ENTER,
                down,
            },
        )
        .map_err(|e| format!("TextEdit enter({down}) failed: {e}"))?;
    }
    let (text_edit_commit_count, text_edit_final_text, live_buf): (i64, String, String) = host
        .runtime()
        .lua()
        .load("return rawget(_G, '_m43_commit_count'), rawget(_G, '_m43_committed_text'), _G._m43_chat_edit:GetString()")
        .eval()
        .map_err(|e| format!("read TextEdit commit state failed: {e}"))?;
    if text_edit_commit_count != 1 || text_edit_final_text != "你好DS!" {
        return Err(format!(
            "TextEdit genuine commit assertion failed: commit_count={text_edit_commit_count}, final_text={text_edit_final_text:?}, live_buf={live_buf:?}, focused_pre_enter={focused_pre_enter:?}, lua_diag=({lua_diag}) (expected count=1, text=\"你好DS!\")"
        ));
    }
    let dl3 = export_ui_draw_list(host.runtime().lua(), PANEL_W as f32, PANEL_H as f32)
        .map_err(|e| format!("export Panel 3 draw list failed: {e}"))?;
    let (p3_rgba, p3_rep, up3, gl3) = compile_and_render_panel(
        "panel3_utf8_text_edit_cjk_atlas",
        &mut renderer,
        &mut ui_bridge,
        &dl3,
        None,
        [0.09, 0.10, 0.16, 1.0],
        &header_items(
            "3. UTF-8 TextEdit (\"你好DST\" -> BS -> \"!\" -> Enter)",
            [0.44, 0.68, 0.98, 1.0],
        ),
    )?;
    assert_panel_clean(&p3_rep)?;
    total_uploaded += up3;
    total_glyphs += gl3;

    // ---- Panel 4: Live Hybrid World + Scissored Official HUD + Pixel Clip Proof ----
    let focus_xz = [
        (init.player_xz[0] + init.campfire_xz[0]) * 0.5,
        (init.player_xz[1] + init.campfire_xz[1]) * 0.5,
    ];
    let mut world_scene = WorldScene::from_hybrid_terrain(
        Arc::clone(&vfs),
        init.terrain.width,
        init.terrain.height,
        init.terrain.tile_scale,
        init.terrain.tiles.clone(),
        focus_xz,
        init.world_label.clone(),
    );
    world_scene.enable_skeleton_rendering();
    let ground = world_scene.take_ground_textures();
    renderer.upload_ground_textures(&ground);
    renderer.upload_terrain_mesh(world_scene.terrain_vertices());

    // Advance live OfficialSimHost by 5 real ticks before capturing Panel 4.
    let live_sim_start = init.initial_frame.sim_tick;
    let _ = host
        .step_n_ticks_fast(5)
        .map_err(|e| format!("live sim tick advance failed: {e}"))?;
    let latest_frame = host
        .export_hybrid_frame(focus_xz, 48.0, init.player_guid)
        .map_err(|e| format!("export live frame failed: {e}"))?;
    let live_hybrid_sim_ticks = latest_frame.sim_tick.saturating_sub(live_sim_start);
    init.initial_frame = latest_frame;

    let (mut producer, mut consumer) = RenderSnapshotChannel::split();
    producer.publish_with(|slot| {
        write_hybrid_frame_to_snapshot(&init.initial_frame, focus_xz, 18.0, slot);
    });
    if !consumer.poll_latest() {
        return Err("failed to poll published live hybrid snapshot".to_string());
    }
    let interp = consumer.sample(1.0, 1.0 / 240.0);
    let ls = DayNightLightingCurve::evaluate(interp.day_phase_01, false);
    let packed = pack_dynamic_lights(&interp.lights, focus_xz, interp.anim_phase_sec as f32);
    world_scene.apply_hybrid_interpolated_frame(&interp, ls, packed);

    let mut cam = DstCamera::new(focus_xz[0], focus_xz[1]);
    cam.set_mode(CameraMode::Base, (focus_xz[0], focus_xz[1]), world_scene.world_span);
    cam.distance = 22.0;
    cam.update(0.016);
    let pkt = world_scene.build_frame_packet(
        &cam,
        PANEL_W as f32 / PANEL_H as f32,
        TimeOfDay::Day,
        interp.anim_phase_sec as f32,
        CameraMode::Base,
    );
    let uploads = world_scene.drain_pending_sprite_textures();
    if !uploads.is_empty() {
        renderer.upload_sprite_textures(&uploads);
    }
    // Honest zeroed HudStats (hidden by replace_debug_hud=true in world pass).
    let world_hud = HudStats {
        fps: 0.0,
        p1_low_fps: 0.0,
        frame_ms: 0.0,
        visible_entities: pkt.visible_entities,
        total_entities: pkt.total_entities,
        draw_calls: 0,
        triangles: 0,
        heading_deg: cam.heading_deg,
        zoom: cam.distance,
        time_of_day: TimeOfDay::Day,
        world_label: init.world_label.clone(),
        gameplay: None,
    };

    // Baseline world-only render (used strictly to prove GPU scissor clipping in pixels!).
    let empty_batch = UiCompiledBatch::default();
    let (world_only_rgba, _, _, base_errs) = renderer.render_headless_rgba_with_ui_batch(
        Some((&pkt, &world_hud)),
        [0.05, 0.07, 0.10, 1.0],
        &empty_batch,
    )?;
    if base_errs > 0 {
        return Err(format!("Panel 4 world baseline had {base_errs} wgpu validation error(s)"));
    }

    // P2-07: Query authoritative live Wilson player health (state 1: full 150/150),
    // render with genuine percentage-dependent Steam meter clip status_meter/anim (161 frames,
    // SetPercent("anim", 1 - pct) per official widgets/badge.lua:134), then damage Wilson
    // via components.health:DoDelta(-75) (state 2: 75/150) and verify BOTH label & pixels change!
    let (hp_full, hp_max): (f32, f32) = host
        .runtime()
        .lua()
        .load(
            r#"
            local p = Ents[...]
            assert(p ~= nil and p.components ~= nil and p.components.health ~= nil, "Wilson missing health component")
            return p.components.health.currenthealth or 0, p.components.health.maxhealth or 1
            "#,
        )
        .call(init.player_guid as i64)
        .map_err(|e| format!("query authoritative Wilson HP (full) failed: {e}"))?;
    let hp_full_pct = (hp_full / hp_max.max(1.0)).clamp(0.0, 1.0);

    host.runtime()
        .lua()
        .load(
            r#"
            local hp_cur, hp_max, hp_pct = ...
            _G._m43_screen:Kill()
            local Widget = require "widgets/widget"
            local Image = require "widgets/image"
            local Text = require "widgets/text"
            local UIAnim = require "widgets/uianim"
            local Screen = require "widgets/screen"

            local hud = Screen("M43HudComposite")
            hud:SetHAnchor(ANCHOR_MIDDLE)
            hud:SetVAnchor(ANCHOR_MIDDLE)
            hud:SetScaleMode(SCALEMODE_NONE)
            TheFrontEnd:PushScreen(hud)

            -- Scissored bottom-left HUD dock: screen rect [35..375, 311..415] (340x104).
            local dock = hud:AddChild(Widget("ScissorDock"))
            dock:SetPosition(-195, -138, 0)
            dock.inst.UITransform:SetScissor(-170, -52, 340, 104)

            -- Intentionally oversized child [460x160] extending beyond ALL FOUR scissor edges!
            local dock_bg = dock:AddChild(Image("images/ui.xml", "bg_plain.tex"))
            dock_bg:SetSize(460, 160)
            dock_bg:SetTint(0.14, 0.16, 0.22, 0.94)

            for i, tex in ipairs({ "inv_slot.tex", "craft_slot.tex", "inv_slot_spoiled.tex", "inv_slot_morsel.tex" }) do
                local slot = dock:AddChild(Image("images/hud.xml", tex))
                slot:SetPosition(-114 + (i - 1) * 76, 0, 0)
                slot:SetSize(64, 64)
            end

            local badge_bg = hud:AddChild(Image("images/hud.xml", "inv_slot.tex"))
            badge_bg:SetPosition(325, 130, 0)
            badge_bg:SetSize(96, 96)
            badge_bg:SetTint(0.95, 0.90, 0.80, 0.95)

            local badge = hud:AddChild(UIAnim())
            badge:SetPosition(325, 130, 0)
            badge:GetAnimState():SetBank("status_meter")
            badge:GetAnimState():SetBuild("status_meter")
            badge:GetAnimState():SetMultColour(0.86, 0.22, 0.20, 1.0)
            badge:GetAnimState():SetPercent("anim", 1 - hp_pct)

            local badge_frame = hud:AddChild(UIAnim())
            badge_frame:SetPosition(325, 130, 0)
            badge_frame:GetAnimState():SetBank("status_meter")
            badge_frame:GetAnimState():SetBuild("status_meter")
            badge_frame:GetAnimState():PlayAnimation("frame", true)

            local badge_txt = hud:AddChild(Text(BODYTEXTFONT, 16, string.format("HP %.0f/%.0f", hp_cur, hp_max)))
            badge_txt:SetPosition(325, 66, 0)
            badge_txt:SetColour(1, 0.92, 0.72, 1)

            rawset(_G, "_m43_hud", hud)
            rawset(_G, "_m43_meter_badge", badge)
            rawset(_G, "_m43_meter_txt", badge_txt)
            "#,
        )
        .call::<()>((hp_full, hp_max, hp_full_pct))
        .map_err(|e| format!("prepare Panel 4 HUD failed: {e}"))?;

    let p4_banner = vec![
        UiBatchItem::SolidQuad {
            rect_px: [20.0, 16.0, 560.0, 38.0],
            color: [0.08, 0.10, 0.14, 0.84],
            scissor: None,
            z_order: 500,
        },
        UiBatchItem::TextRun {
            text: "4. Live Hybrid World + Scissored Official HUD".to_string(),
            x_px: 300.0,
            y_px: 25.0,
            size_px: 19.0,
            color: [0.98, 0.91, 0.72, 1.0],
            h_align: TEXT_ALIGN_CENTER,
            max_width_px: None,
            scissor: None,
            z_order: 501,
        },
    ];
    let dl4_full = export_ui_draw_list(host.runtime().lua(), PANEL_W as f32, PANEL_H as f32)
        .map_err(|e| format!("export Panel 4 full-HP draw list failed: {e}"))?;
    let (p4_full_rgba, p4_full_rep, up4_full, gl4_full) = compile_and_render_panel(
        "panel4_full_hp_baseline",
        &mut renderer,
        &mut ui_bridge,
        &dl4_full,
        Some((&pkt, &world_hud)),
        [0.05, 0.07, 0.10, 1.0],
        &p4_banner,
    )?;
    assert_panel_clean(&p4_full_rep)?;
    total_uploaded += up4_full;
    total_glyphs += gl4_full;

    // Apply authoritative damage via Wilson's official components.health:DoDelta(-75).
    let (hp_damaged, hp_dmg_label): (f32, String) = host
        .runtime()
        .lua()
        .load(
            r#"
            local p, hp_max = ...
            local ent = Ents[p]
            ent.components.health:DoDelta(-75)
            local cur = ent.components.health.currenthealth or 0
            local pct = math.max(0, math.min(1, cur / math.max(1, hp_max)))
            _G._m43_meter_badge:GetAnimState():SetPercent("anim", 1 - pct)
            local lbl = string.format("HP %.0f/%.0f", cur, hp_max)
            _G._m43_meter_txt:SetString(lbl)
            return cur, lbl
            "#,
        )
        .call((init.player_guid as i64, hp_max))
        .map_err(|e| format!("apply authoritative Wilson damage failed: {e}"))?;
    if (hp_damaged - hp_full).abs() < 1.0 {
        return Err(format!(
            "authoritative Wilson HP did not change after DoDelta(-75): full={hp_full}, damaged={hp_damaged}"
        ));
    }
    let hp_cur = hp_damaged;
    let dl4 = export_ui_draw_list(host.runtime().lua(), PANEL_W as f32, PANEL_H as f32)
        .map_err(|e| format!("export Panel 4 draw list failed: {e}"))?;
    let (p4_rgba, p4_rep, up4, gl4) = compile_and_render_panel(
        "panel4_world_plus_scissored_hud",
        &mut renderer,
        &mut ui_bridge,
        &dl4,
        Some((&pkt, &world_hud)),
        [0.05, 0.07, 0.10, 1.0],
        &p4_banner,
    )?;
    assert_panel_clean(&p4_rep)?;
    if p4_rep.scissor_batches == 0 {
        return Err("Panel 4 emitted 0 scissored GPU batches".to_string());
    }
    total_uploaded += up4;
    total_glyphs += gl4;

    // Verify rendered meter badge pixels measurably changed between full (150/150) and damaged (75/150).
    // Badge center = (400 + 325, 225 - 130) = (725, 95), check [685..765, 55..135].
    let mut meter_diff = 0usize;
    let mut meter_total = 0usize;
    for y in 55..135usize {
        for x in 685..765usize {
            let off = (y * PANEL_W as usize + x) * 4;
            meter_total += 1;
            if p4_rgba[off].abs_diff(p4_full_rgba[off]) > 4
                || p4_rgba[off + 1].abs_diff(p4_full_rgba[off + 1]) > 4
                || p4_rgba[off + 2].abs_diff(p4_full_rgba[off + 2]) > 4
            {
                meter_diff += 1;
            }
        }
    }
    let health_meter_pixel_diff_ratio = meter_diff as f32 / meter_total.max(1) as f32;
    if health_meter_pixel_diff_ratio < 0.02 || !hp_dmg_label.contains("75/") {
        return Err(format!(
            "Panel 4 health meter did not measurably reflect HP change ({hp_full}->{hp_damaged}, label='{hp_dmg_label}', meter_diff_ratio={health_meter_pixel_diff_ratio:.4})"
        ));
    }

    // Independent pixel proof of GPU set_scissor_rect:
    // dock center = (400 - 195, 225 + 138) = (205, 363), scissor = [35..375, 311..415],
    // oversized dock_bg = [-25..435, 283..443].
    let mut inside_diff = 0usize;
    let mut inside_total = 0usize;
    for y in 311..415usize {
        for x in 35..375usize {
            let off = (y * PANEL_W as usize + x) * 4;
            inside_total += 1;
            if p4_rgba[off] != world_only_rgba[off]
                || p4_rgba[off + 1] != world_only_rgba[off + 1]
                || p4_rgba[off + 2] != world_only_rgba[off + 2]
            {
                inside_diff += 1;
            }
        }
    }
    let scissor_inside_diff_ratio = inside_diff as f32 / inside_total.max(1) as f32;
    // P2-10: Check ALL FOUR interior boundary rows/columns (x=35, x=374, y=311, y=414).
    let edge_diff_ratio = |x0: usize, x1: usize, y0: usize, y1: usize| -> f32 {
        let mut diff = 0usize;
        let mut total = 0usize;
        for y in y0..y1 {
            for x in x0..x1 {
                let off = (y * PANEL_W as usize + x) * 4;
                total += 1;
                if p4_rgba[off] != world_only_rgba[off]
                    || p4_rgba[off + 1] != world_only_rgba[off + 1]
                    || p4_rgba[off + 2] != world_only_rgba[off + 2]
                {
                    diff += 1;
                }
            }
        }
        diff as f32 / total.max(1) as f32
    };
    let in_left = edge_diff_ratio(35, 36, 311, 415);
    let in_right = edge_diff_ratio(374, 375, 311, 415);
    let in_top = edge_diff_ratio(35, 375, 311, 312);
    let in_bottom = edge_diff_ratio(35, 375, 414, 415);
    let scissor_interior_edge_min_diff_ratio = in_left.min(in_right).min(in_top).min(in_bottom);
    if scissor_interior_edge_min_diff_ratio < 0.80 {
        return Err(format!(
            "Panel 4 interior scissor edge not filled: left={in_left:.3} right={in_right:.3} top={in_top:.3} bottom={in_bottom:.3}"
        ));
    }

    let mut scissor_outside_max_channel_diff = 0u8;
    let mut first_leak: Option<(&str, usize, usize, [u8; 3], [u8; 3])> = None;
    let mut max_leak: Option<(&str, usize, usize, [u8; 3], [u8; 3])> = None;
    // P2-10: Sample ALL FOUR exterior strips INCLUDING the immediately adjacent 1px rows/cols
    // (x=34, x=375, y=310, y=415) strictly outside scissor [35..375, 311..415] while inside dock_bg.
    let mut check_strip = |side: &'static str, x0: usize, x1: usize, y0: usize, y1: usize| {
        for y in y0..y1 {
            for x in x0..x1 {
                let off = (y * PANEL_W as usize + x) * 4;
                for ch in 0..3 {
                    let d = p4_rgba[off + ch].abs_diff(world_only_rgba[off + ch]);
                    if d > scissor_outside_max_channel_diff {
                        scissor_outside_max_channel_diff = d;
                        max_leak = Some((
                            side,
                            x,
                            y,
                            [p4_rgba[off], p4_rgba[off + 1], p4_rgba[off + 2]],
                            [world_only_rgba[off], world_only_rgba[off + 1], world_only_rgba[off + 2]],
                        ));
                    }
                    if d > 0 && first_leak.is_none() {
                        first_leak = Some((
                            side,
                            x,
                            y,
                            [p4_rgba[off], p4_rgba[off + 1], p4_rgba[off + 2]],
                            [world_only_rgba[off], world_only_rgba[off + 1], world_only_rgba[off + 2]],
                        ));
                    }
                }
            }
        }
    };
    check_strip("right", 375, 430, 311, 415); // Right (incl. x=375)
    check_strip("left", 2, 35, 311, 415);     // Left (incl. x=34)
    check_strip("top", 35, 375, 288, 311);    // Top (incl. y=310)
    check_strip("bottom", 35, 375, 415, 440); // Bottom (incl. y=415)
    if scissor_inside_diff_ratio < 0.80 {
        return Err(format!(
            "Panel 4 scissor proof failed inside dock: diff_ratio={scissor_inside_diff_ratio:.3}"
        ));
    }
    if scissor_outside_max_channel_diff > 0 {
        let sc_list: Vec<_> = dl4
            .commands
            .iter()
            .filter_map(|c| match c {
                UiDrawCmd::ImageQuad { guid, position, size, scissor, .. } => {
                    Some((*guid, *position, *size, *scissor))
                }
                _ => None,
            })
            .collect();
        return Err(format!(
            "Panel 4 scissor leak outside dock (1px adjacent 4-edge check): max_channel_diff={scissor_outside_max_channel_diff} max_leak={max_leak:?} first_leak={first_leak:?} quads={sc_list:?}"
        ));
    }

    // Honest static UI composite throughput benchmark (renamed clearly per P1-7).
    let bench_frame = ui_bridge.compile_draw_list(&dl4, PANEL_W, PANEL_H, &p4_banner);
    let t_bench = Instant::now();
    let bench_iters = 60usize;
    let mut bench_gpu_errors = 0u32;
    for _ in 0..bench_iters {
        let (_buf, _dc, _tr, errs) = renderer.render_headless_rgba_with_ui_batch(
            Some((&pkt, &world_hud)),
            [0.05, 0.07, 0.10, 1.0],
            &bench_frame.batch,
        )?;
        bench_gpu_errors += errs;
    }
    if bench_gpu_errors > 0 {
        return Err(format!("UI composite benchmark recorded {bench_gpu_errors} GPU validation errors"));
    }
    let elapsed_s = t_bench.elapsed().as_secs_f32().max(0.0001);
    let static_ui_composite_fps = bench_iters as f32 / elapsed_s;
    let avg_frame_ms = (elapsed_s * 1000.0) / bench_iters as f32;

    if total_glyphs == 0 {
        return Err("glyphs_rasterized must be > 0".to_string());
    }

    let _ = host
        .runtime()
        .lua()
        .load("if _G._m43_hud then _G._m43_hud:Kill() end")
        .exec();

    let stitched = stitch_2x2_panels(&[p1_rgba, p2_rgba, p3_rgba, p4_rgba], PANEL_W, PANEL_H)?;
    save_rgba_png(stitched, PANEL_W * 2, PANEL_H * 2, out_png)?;
    let png_bytes = std::fs::metadata(out_png)
        .map_err(|e| format!("failed to stat PNG '{}': {e}", out_png.display()))?
        .len();
    if png_bytes == 0 || png_bytes > MAX_PNG_BYTES {
        return Err(format!(
            "output PNG size {png_bytes} bytes outside valid range (1..={MAX_PNG_BYTES})"
        ));
    }

    let panels = vec![p1_rep, p2_rep, p3_rep, p4_rep];
    let total_quads: usize = panels.iter().map(|p| p.quads).sum();
    let total_batches: usize = panels.iter().map(|p| p.batches).sum();
    let total_scissors: usize = panels.iter().map(|p| p.scissor_batches).sum();
    let total_gpu_errors: u32 = panels.iter().map(|p| p.gpu_errors).sum::<u32>() + bench_gpu_errors;

    let total_missing_glyphs: usize = panels.iter().map(|p| p.missing_glyphs).sum();

    let report = UiE2eReport {
        adapter_name,
        font_source: ui_bridge.font_source().to_string(),
        font_glyph_count: ui_bridge.font_glyph_count(),
        auxiliary_fonts_loaded,
        viewport: [PANEL_W * 2, PANEL_H * 2],
        panel_size: [PANEL_W, PANEL_H],
        quads_rendered: total_quads,
        batches_rendered: total_batches,
        atlas_textures_uploaded: total_uploaded,
        glyphs_rasterized: total_glyphs,
        missing_glyphs: total_missing_glyphs,
        button_clicks_fired,
        button_hovered_state,
        text_edit_commit_count,
        text_edit_committed: text_edit_commit_count == 1,
        text_edit_final_text,
        scissor_batches: total_scissors,
        scissor_inside_diff_ratio,
        scissor_outside_max_channel_diff,
        scissor_interior_edge_min_diff_ratio,
        player_hud_verified,
        player_hud_draw_cmds,
        authorative_player_hp: [hp_cur, hp_max],
        health_states_verified: [hp_full, hp_damaged],
        health_meter_pixel_diff_ratio,
        non_black_pixel_ratio: [
            panels[0].non_black_pixel_ratio,
            panels[1].non_black_pixel_ratio,
            panels[2].non_black_pixel_ratio,
            panels[3].non_black_pixel_ratio,
        ],
        live_hybrid_sim_ticks,
        static_ui_composite_fps,
        avg_frame_ms,
        gpu_errors: total_gpu_errors,
        png_bytes,
        panels,
    };

    if let Some(parent) = out_json.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create JSON dir: {e}"))?;
        }
    }
    let json = serde_json::to_string_pretty(&report)
        .map_err(|e| format!("failed to serialize UiE2eReport: {e}"))?;
    std::fs::write(out_json, json)
        .map_err(|e| format!("failed to write JSON '{}': {e}", out_json.display()))?;

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opendst_lua::UiWidgetGraph;

    #[test]
    fn stitch_2x2_and_scissor_clamping_work() {
        let p = |r: u8| vec![r, 10, 20, 255].repeat(4);
        let out = stitch_2x2_panels(&[p(1), p(2), p(3), p(4)], 2, 2).expect("stitch");
        assert_eq!(out.len(), 4 * 4 * 4);
        assert_eq!(out[0], 1);
        assert_eq!(out[2 * 4], 2);
        assert_eq!(out[2 * 4 * 4], 3);
        assert_eq!(out[(2 * 4 + 2) * 4], 4);

        assert_eq!(
            convert_scissor(Some([-10.0, 5.0, 50.0, 40.0]), 100, 100),
            Some(UiScissorPx { x: 0, y: 5, w: 40, h: 40 })
        );
        assert_eq!(
            convert_scissor(Some([120.0, 5.0, 10.0, 10.0]), 100, 100),
            Some(UiScissorPx { x: 0, y: 0, w: 0, h: 0 })
        );
        assert!(non_black_ratio(&p(50)) > 0.99);
        assert!(non_black_ratio(&p(0)) > 0.99);
    }

    #[test]
    fn rotated_45deg_render_corners_match_hit_test_inverse() {
        // P2-10: 45-degree rotated 100x20 widget centered at (200, 150).
        // Local point (40, 0) in DST Y-up maps to screen (200 + 40*cos45, 150 - 40*sin45).
        let mut g = UiWidgetGraph::with_dst_defaults();
        let node = g.ensure_node(7);
        node.transform.h_anchor = HAnchor::Left.as_i32();
        node.transform.v_anchor = VAnchor::Top.as_i32();
        node.transform.scale_mode = 0;
        node.transform.position = [200.0, -150.0, 0.0];
        node.transform.rotation_deg = 45.0;
        node.image = Some(opendst_lua::ImageWidgetNode {
            size: [100.0, 20.0],
            clickable: true,
            ..Default::default()
        });
        let s = 45.0f32.to_radians().sin();
        let c = 45.0f32.to_radians().cos();
        let corners = project_dst_local_rect_corners([200.0, 150.0], [-50.0, 50.0, -10.0, 10.0], 45.0);
        // Rendered right edge midpoint matches forward transform of local (50, 0).
        let right_mid_x = (corners[1][0] + corners[2][0]) * 0.5;
        let right_mid_y = (corners[1][1] + corners[2][1]) * 0.5;
        assert!((right_mid_x - (200.0 + 50.0 * c)).abs() < 1e-3);
        assert!((right_mid_y - (150.0 - 50.0 * s)).abs() < 1e-3);

        let hit_x = 200.0 + 40.0 * c;
        let hit_y = 150.0 - 40.0 * s;
        assert_eq!(g.hit_test(800.0, 450.0, hit_x, hit_y), Some(7));
        // Mirrored wrong-sign point must MISS.
        assert_eq!(g.hit_test(800.0, 450.0, 200.0 + 40.0 * c, 150.0 + 40.0 * s), None);
    }

    #[test]
    fn over_budget_multi_frame_gpu_atlas_residency_stays_bounded() {
        // P1-04 regression: evicted atlas IDs still retained by frame N MUST stay in
        // pending_evict_atlas_ids and be deleted on frame N+1 once no longer retained!
        let mut renderer = match WgpuRenderer::new_headless(64, 64) {
            Ok(r) => r,
            Err(_) => return,
        };
        let mut cache = UiAtlasCache::with_limits(2, 4 * 1024 * 1024, 16);
        let font = UiBitmapFont::builtin();
        let make_elems = |name: &str| {
            let mut m = HashMap::new();
            m.insert(
                name.to_string(),
                UiAtlasUv { u0: 0.0, v0: 0.0, u1: 1.0, v1: 1.0 },
            );
            m
        };
        let ids: Vec<u32> = (0..5)
            .map(|i| {
                cache
                    .insert_decoded(
                        &format!("images/a{i}.xml"),
                        &format!("images/a{i}.tex"),
                        16,
                        16,
                        vec![255u8; 16 * 16 * 4],
                        make_elems(&format!("e{i}.tex")),
                    )
                    .expect("insert")
            })
            .collect();
        let mut retained = HashSet::new();
        retained.insert(ids[0]);
        let mut batch0 = UiCompiledBatch::default();
        batch0.retained_atlases.insert(
            ids[0],
            Arc::new(crate::ui_batcher::UiAtlasTexture {
                id: ids[0],
                key: "a0".to_string(),
                texture_path: "a0".to_string(),
                width: 16,
                height: 16,
                rgba: vec![255u8; 16 * 16 * 4],
                elements: HashMap::new(),
            }),
        );
        let base_bytes = renderer.tracked_gpu_bytes();
        let evicted = cache.drain_evicted_ids();
        assert_eq!(evicted.len(), 3, "expected ids 0,1,2 evicted from max_atlases=2 cache");
        renderer.upload_ui_batch_resources(&batch0, &evicted, &font);
        let _ = renderer.render_headless_rgba_with_ui_batch(None, [0.0; 4], &batch0).expect("render f0");
        // ids[0] is STILL retained in batch0; ids[1], ids[2] are not.
        let still = renderer.retire_pending_ui_atlas_textures(&[], &retained, &cache.resident_ids());
        assert_eq!(still, vec![ids[0]], "evicted id retained by submitted frame must remain queued");
        assert_eq!(renderer.ui_atlas_gpu_count(), 1);

        // Next frame drops ids[0] from retained set -> MUST now retire from GPU and reclaim bytes.
        let empty_retained = HashSet::new();
        let empty_batch = UiCompiledBatch::default();
        let _ = renderer.render_headless_rgba_with_ui_batch(None, [0.0; 4], &empty_batch).expect("render f1");
        let still2 = renderer.retire_pending_ui_atlas_textures(&[], &empty_retained, &cache.resident_ids());
        assert!(still2.is_empty(), "queued evicted id must retire on next frame");
        assert_eq!(renderer.ui_atlas_gpu_count(), 0);
        assert_eq!(renderer.pending_ui_atlas_retirements(), 0);
        assert!(
            renderer.tracked_gpu_bytes() <= base_bytes + 512 * 1024,
            "GPU bytes must stay bounded after deferred eviction (base={base_bytes}, now={})",
            renderer.tracked_gpu_bytes()
        );
    }
}
