//! Official Steam DST 32x32x32 colour-cube LUT loader, CPU trilinear evaluator,
//! cross-fade blender, and WGSL shader snippet.
//!
//! Steam DST ships horizontal-strip KTEX textures (`1024x32`, RGB8, OpenGL bottom-up)
//! under `data/images/colour_cubes/*.tex`. After vertical flip (`ktex::decode_mip0(bytes, true)`):
//! - row `y = 0` corresponds to `G = 0`, row `y = 31` to `G = 255`.
//! - column `x = b * 32 + r`, where `b` is the blue slice (`0..32`) and `r` is red (`0..32`).

use opendst_formats::ktex;
use opendst_vfs::VirtualFs;

use crate::types::TimeOfDay;

pub const LUT_SIZE: usize = 32;
pub const LUT_WIDTH: u32 = (LUT_SIZE * LUT_SIZE) as u32; // 1024
pub const LUT_HEIGHT: u32 = LUT_SIZE as u32; // 32
pub const LUT_RGBA_LEN: usize = (LUT_WIDTH * LUT_HEIGHT * 4) as usize;

/// WGSL helper snippet for sampling a 1024x32 colour-cube strip texture with
/// half-texel inset per blue slice to prevent inter-slice bleed.
pub const COLOUR_CUBE_WGSL_FN: &str = r#"
fn apply_colour_cube(rgb: vec3<f32>, lut_tex: texture_2d<f32>, lut_samp: sampler) -> vec3<f32> {
    let c = clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let scale = 31.0 / 32.0;
    let offset = 0.5 / 32.0;
    let b_coord = c.b * 31.0;
    let b0 = floor(b_coord);
    let b1 = min(b0 + 1.0, 31.0);
    let bf = b_coord - b0;
    let u_in_slice = (c.r * scale + offset) / 32.0;
    let v = c.g * scale + offset;
    let s0 = textureSample(lut_tex, lut_samp, vec2<f32>(b0 / 32.0 + u_in_slice, v)).rgb;
    let s1 = textureSample(lut_tex, lut_samp, vec2<f32>(b1 / 32.0 + u_in_slice, v)).rgb;
    return mix(s0, s1, bf);
}
"#;

/// Canonical DST colour cubes mapped to `data/images/colour_cubes/*.tex`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColourCubeId {
    Identity,
    Day,
    Dusk,
    Night,
    SnowDay,
    SnowDusk,
    SpringDay,
    SpringDusk,
    SpringNight,
    SummerDay,
    SummerDusk,
    SummerNight,
    Caves,
    InsaneDay,
    InsaneDusk,
    InsaneNight,
    Lunacy,
    Ghost,
    Blackout,
}

impl ColourCubeId {
    pub const ALL: &'static [ColourCubeId] = &[
        Self::Identity,
        Self::Day,
        Self::Dusk,
        Self::Night,
        Self::SnowDay,
        Self::SnowDusk,
        Self::SpringDay,
        Self::SpringDusk,
        Self::SpringNight,
        Self::SummerDay,
        Self::SummerDusk,
        Self::SummerNight,
        Self::Caves,
        Self::InsaneDay,
        Self::InsaneDusk,
        Self::InsaneNight,
        Self::Lunacy,
        Self::Ghost,
        Self::Blackout,
    ];

    pub const fn vfs_path(self) -> &'static str {
        match self {
            Self::Identity => "images/colour_cubes/identity_colourcube.tex",
            Self::Day => "images/colour_cubes/day05_cc.tex",
            Self::Dusk => "images/colour_cubes/dusk03_cc.tex",
            Self::Night => "images/colour_cubes/night03_cc.tex",
            Self::SnowDay => "images/colour_cubes/snow_cc.tex",
            Self::SnowDusk => "images/colour_cubes/snowdusk_cc.tex",
            Self::SpringDay => "images/colour_cubes/spring_day_cc.tex",
            Self::SpringDusk => "images/colour_cubes/spring_dusk_cc.tex",
            Self::SpringNight => "images/colour_cubes/spring_night_cc.tex",
            Self::SummerDay => "images/colour_cubes/summer_day_cc.tex",
            Self::SummerDusk => "images/colour_cubes/summer_dusk_cc.tex",
            Self::SummerNight => "images/colour_cubes/summer_night_cc.tex",
            Self::Caves => "images/colour_cubes/caves_default.tex",
            Self::InsaneDay => "images/colour_cubes/insane_day_cc.tex",
            Self::InsaneDusk => "images/colour_cubes/insane_dusk_cc.tex",
            Self::InsaneNight => "images/colour_cubes/insane_night_cc.tex",
            Self::Lunacy => "images/colour_cubes/lunacy_regular_cc.tex",
            Self::Ghost => "images/colour_cubes/ghost_cc.tex",
            Self::Blackout => "images/colour_cubes/blackout_cc.tex",
        }
    }

    const fn index(self) -> usize {
        self as usize
    }
}

/// CPU/GPU-ready 1024x32 RGBA8 colour-cube LUT texture payload.
#[derive(Debug, Clone)]
pub struct ColourCubeGpuData {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl ColourCubeGpuData {
    /// Returns true if dimensions and byte length exactly match `1024x32` RGBA8.
    pub fn validate(&self) -> bool {
        self.width == LUT_WIDTH && self.height == LUT_HEIGHT && self.rgba.len() == LUT_RGBA_LEN
    }

    /// Generates an exact identity 32x32x32 LUT.
    pub fn identity() -> Self {
        analytical_colour_cube(ColourCubeId::Identity)
    }

    /// Trilinear CPU lookup into the 32x32x32 LUT, returning RGB in `[0.0, 1.0]`.
    pub fn sample_lut(&self, rgb: [f32; 3]) -> [f32; 3] {
        if !self.validate() {
            return [
                rgb[0].clamp(0.0, 1.0),
                rgb[1].clamp(0.0, 1.0),
                rgb[2].clamp(0.0, 1.0),
            ];
        }
        let r = rgb[0].clamp(0.0, 1.0) * (LUT_SIZE - 1) as f32;
        let g = rgb[1].clamp(0.0, 1.0) * (LUT_SIZE - 1) as f32;
        let b = rgb[2].clamp(0.0, 1.0) * (LUT_SIZE - 1) as f32;

        let r0 = r.floor() as usize;
        let g0 = g.floor() as usize;
        let b0 = b.floor() as usize;
        let r1 = (r0 + 1).min(LUT_SIZE - 1);
        let g1 = (g0 + 1).min(LUT_SIZE - 1);
        let b1 = (b0 + 1).min(LUT_SIZE - 1);

        let fr = r - r0 as f32;
        let fg = g - g0 as f32;
        let fb = b - b0 as f32;

        let c000 = self.fetch_texel(r0, g0, b0);
        let c100 = self.fetch_texel(r1, g0, b0);
        let c010 = self.fetch_texel(r0, g1, b0);
        let c110 = self.fetch_texel(r1, g1, b0);
        let c001 = self.fetch_texel(r0, g0, b1);
        let c101 = self.fetch_texel(r1, g0, b1);
        let c011 = self.fetch_texel(r0, g1, b1);
        let c111 = self.fetch_texel(r1, g1, b1);

        let mut out = [0.0f32; 3];
        for ch in 0..3 {
            let x00 = c000[ch] + (c100[ch] - c000[ch]) * fr;
            let x10 = c010[ch] + (c110[ch] - c010[ch]) * fr;
            let x01 = c001[ch] + (c101[ch] - c001[ch]) * fr;
            let x11 = c011[ch] + (c111[ch] - c011[ch]) * fr;
            let y0 = x00 + (x10 - x00) * fg;
            let y1 = x01 + (x11 - x01) * fg;
            out[ch] = (y0 + (y1 - y0) * fb).clamp(0.0, 1.0);
        }
        out
    }

    #[inline]
    fn fetch_texel(&self, r: usize, g: usize, b: usize) -> [f32; 3] {
        let x = b * LUT_SIZE + r;
        let y = g;
        let idx = (y * LUT_WIDTH as usize + x) * 4;
        [
            self.rgba[idx] as f32 / 255.0,
            self.rgba[idx + 1] as f32 / 255.0,
            self.rgba[idx + 2] as f32 / 255.0,
        ]
    }
}

/// Linearly blends two 1024x32 colour-cube LUTs into `out` without allocating.
pub fn blend_colour_cubes_into(
    a: &ColourCubeGpuData,
    b: &ColourCubeGpuData,
    t: f32,
    out: &mut [u8],
) {
    debug_assert_eq!(a.rgba.len(), LUT_RGBA_LEN);
    debug_assert_eq!(b.rgba.len(), LUT_RGBA_LEN);
    debug_assert_eq!(out.len(), LUT_RGBA_LEN);

    let alpha = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
    if alpha <= 0.0 {
        out.copy_from_slice(&a.rgba);
        return;
    }
    if alpha >= 1.0 {
        out.copy_from_slice(&b.rgba);
        return;
    }

    let w_b = (alpha * 256.0).round() as u32;
    let w_a = 256 - w_b;
    for i in 0..LUT_RGBA_LEN {
        if (i & 3) == 3 {
            out[i] = 255;
        } else {
            let va = a.rgba[i] as u32;
            let vb = b.rgba[i] as u32;
            out[i] = ((va * w_a + vb * w_b + 128) >> 8) as u8;
        }
    }
}

/// Smoothly cross-fades two 1024x32 colour-cube LUTs, returning a new LUT.
pub fn blend_colour_cubes(a: &ColourCubeGpuData, b: &ColourCubeGpuData, t: f32) -> ColourCubeGpuData {
    let mut rgba = vec![255u8; LUT_RGBA_LEN];
    blend_colour_cubes_into(a, b, t, &mut rgba);
    ColourCubeGpuData {
        width: LUT_WIDTH,
        height: LUT_HEIGHT,
        rgba,
    }
}

/// Selects the authentic DST surface/cave colour cube for `(phase, season, is_cave)`.
///
/// Season encoding: `0 = Autumn`, `1 = Winter`, `2 = Spring`, `3 = Summer`.
pub const fn select_colour_cube(phase: TimeOfDay, season: u8, is_cave: bool) -> ColourCubeId {
    if is_cave {
        return ColourCubeId::Caves;
    }
    match (season, phase) {
        // Winter
        (1, TimeOfDay::Day) => ColourCubeId::SnowDay,
        (1, TimeOfDay::Dusk) => ColourCubeId::SnowDusk,
        (1, TimeOfDay::Night) => ColourCubeId::Night,
        // Spring
        (2, TimeOfDay::Day) => ColourCubeId::SpringDay,
        (2, TimeOfDay::Dusk) => ColourCubeId::SpringDusk,
        (2, TimeOfDay::Night) => ColourCubeId::SpringNight,
        // Summer
        (3, TimeOfDay::Day) => ColourCubeId::SummerDay,
        (3, TimeOfDay::Dusk) => ColourCubeId::SummerDusk,
        (3, TimeOfDay::Night) => ColourCubeId::SummerNight,
        // Autumn / default
        (_, TimeOfDay::Day) => ColourCubeId::Day,
        (_, TimeOfDay::Dusk) => ColourCubeId::Dusk,
        (_, TimeOfDay::Night) => ColourCubeId::Night,
    }
}

/// Selects the insanity grading cube corresponding to the current phase.
pub const fn select_insane_cube(phase: TimeOfDay) -> ColourCubeId {
    match phase {
        TimeOfDay::Day => ColourCubeId::InsaneDay,
        TimeOfDay::Dusk => ColourCubeId::InsaneDusk,
        TimeOfDay::Night => ColourCubeId::InsaneNight,
    }
}

/// Generates a deterministic analytical 32x32x32 grading LUT used as a graceful
/// fallback when local Steam DST `.tex` files are unavailable.
pub fn analytical_colour_cube(id: ColourCubeId) -> ColourCubeGpuData {
    // (rgb_gain, rgb_lift, saturation, contrast, gamma)
    let (gain, lift, sat, contrast, gamma): ([f32; 3], [f32; 3], f32, f32, f32) = match id {
        ColourCubeId::Identity => ([1.0, 1.0, 1.0], [0.0, 0.0, 0.0], 1.0, 1.0, 1.0),
        ColourCubeId::Day => ([1.03, 1.00, 0.94], [0.01, 0.01, 0.00], 1.04, 1.04, 1.0),
        ColourCubeId::Dusk => ([0.96, 0.78, 0.66], [0.02, 0.00, 0.01], 0.92, 1.08, 1.06),
        ColourCubeId::Night => ([0.42, 0.52, 0.80], [0.00, 0.01, 0.03], 0.70, 1.12, 1.25),
        ColourCubeId::SnowDay => ([0.92, 0.98, 1.08], [0.02, 0.03, 0.05], 0.82, 1.05, 0.98),
        ColourCubeId::SnowDusk => ([0.72, 0.76, 0.96], [0.01, 0.02, 0.05], 0.76, 1.10, 1.08),
        ColourCubeId::SpringDay => ([0.94, 1.04, 0.96], [0.00, 0.02, 0.01], 1.06, 1.02, 0.98),
        ColourCubeId::SpringDusk => ([0.76, 0.86, 0.84], [0.01, 0.02, 0.02], 0.88, 1.06, 1.05),
        ColourCubeId::SpringNight => ([0.38, 0.56, 0.74], [0.00, 0.02, 0.03], 0.72, 1.10, 1.22),
        ColourCubeId::SummerDay => ([1.10, 1.00, 0.82], [0.03, 0.02, 0.00], 1.12, 1.06, 0.96),
        ColourCubeId::SummerDusk => ([1.02, 0.74, 0.54], [0.03, 0.01, 0.00], 0.98, 1.09, 1.04),
        ColourCubeId::SummerNight => ([0.46, 0.44, 0.66], [0.01, 0.01, 0.02], 0.74, 1.10, 1.20),
        ColourCubeId::Caves => ([0.58, 0.64, 0.72], [0.00, 0.01, 0.02], 0.68, 1.14, 1.18),
        ColourCubeId::InsaneDay => ([0.92, 0.70, 0.98], [0.03, 0.00, 0.05], 0.55, 1.22, 1.08),
        ColourCubeId::InsaneDusk => ([0.78, 0.52, 0.86], [0.04, 0.00, 0.06], 0.48, 1.26, 1.14),
        ColourCubeId::InsaneNight => ([0.44, 0.28, 0.64], [0.02, 0.00, 0.04], 0.42, 1.28, 1.28),
        ColourCubeId::Lunacy => ([0.84, 0.94, 1.08], [0.02, 0.03, 0.06], 0.62, 1.12, 0.96),
        ColourCubeId::Ghost => ([0.78, 0.88, 1.00], [0.04, 0.05, 0.07], 0.35, 1.05, 0.95),
        ColourCubeId::Blackout => ([0.08, 0.08, 0.12], [0.00, 0.00, 0.00], 0.20, 1.00, 1.60),
    };

    let mut rgba = vec![255u8; LUT_RGBA_LEN];
    let inv_max = 1.0 / (LUT_SIZE - 1) as f32;
    for b in 0..LUT_SIZE {
        let fb = b as f32 * inv_max;
        for g in 0..LUT_SIZE {
            let fg = g as f32 * inv_max;
            for r in 0..LUT_SIZE {
                let fr = r as f32 * inv_max;
                let luma = 0.299 * fr + 0.587 * fg + 0.114 * fb;
                let mut c = [
                    luma + (fr - luma) * sat,
                    luma + (fg - luma) * sat,
                    luma + (fb - luma) * sat,
                ];
                for ch in 0..3 {
                    let v = c[ch].clamp(0.0, 1.0).powf(gamma);
                    let v = (v - 0.5) * contrast + 0.5;
                    c[ch] = (v * gain[ch] + lift[ch]).clamp(0.0, 1.0);
                }
                let x = b * LUT_SIZE + r;
                let idx = (g * LUT_WIDTH as usize + x) * 4;
                rgba[idx] = (c[0] * 255.0).round() as u8;
                rgba[idx + 1] = (c[1] * 255.0).round() as u8;
                rgba[idx + 2] = (c[2] * 255.0).round() as u8;
                rgba[idx + 3] = 255;
            }
        }
    }

    ColourCubeGpuData {
        width: LUT_WIDTH,
        height: LUT_HEIGHT,
        rgba,
    }
}

/// Manages official Steam DST colour cubes (with deterministic analytical fallback)
/// and provides zero-allocation per-frame cross-fade interpolation.
pub struct ColourCubeManager {
    cubes: Vec<ColourCubeGpuData>,
    is_real: Vec<bool>,
    real_loaded_count: usize,
    active_id: ColourCubeId,
    active_lut: ColourCubeGpuData,
    target_lut: ColourCubeGpuData,
    blend_source_lut: ColourCubeGpuData,
    blend_speed: f32,
}

impl ColourCubeManager {
    /// Loads official Steam DST `data/images/colour_cubes/*.tex` files when `vfs` is
    /// provided; any missing or malformed cube gracefully falls back to its analytical LUT.
    pub fn new(vfs: Option<&VirtualFs>) -> Self {
        let count = ColourCubeId::ALL.len();
        let mut cubes = Vec::with_capacity(count);
        let mut is_real = Vec::with_capacity(count);
        let mut real_loaded_count = 0usize;

        for &id in ColourCubeId::ALL {
            let loaded = vfs.and_then(|fs| try_load_cube_from_vfs(fs, id));
            if let Some(lut) = loaded {
                real_loaded_count += 1;
                is_real.push(true);
                cubes.push(lut);
            } else {
                is_real.push(false);
                cubes.push(analytical_colour_cube(id));
            }
        }

        let initial = cubes[ColourCubeId::Day.index()].clone();
        Self {
            cubes,
            is_real,
            real_loaded_count,
            active_id: ColourCubeId::Day,
            active_lut: initial.clone(),
            target_lut: initial.clone(),
            blend_source_lut: initial,
            blend_speed: 2.0,
        }
    }

    /// Creates a manager backed solely by analytical fallback LUTs.
    pub fn fallback_only() -> Self {
        Self::new(None)
    }

    pub fn real_loaded_count(&self) -> usize {
        self.real_loaded_count
    }

    pub fn is_real_cube(&self, id: ColourCubeId) -> bool {
        self.is_real[id.index()]
    }

    pub fn get(&self, id: ColourCubeId) -> &ColourCubeGpuData {
        &self.cubes[id.index()]
    }

    pub fn active_cube_id(&self) -> ColourCubeId {
        self.active_id
    }

    pub fn active_lut(&self) -> &ColourCubeGpuData {
        &self.active_lut
    }

    pub fn set_blend_speed(&mut self, speed: f32) {
        if speed.is_finite() && speed > 0.0 {
            self.blend_speed = speed;
        }
    }

    /// Computes the blended target cube for `(phase, season, is_cave, sanity_ratio)`
    /// into `self.target_lut` without heap allocation.
    fn compute_target(
        &mut self,
        phase: TimeOfDay,
        season: u8,
        is_cave: bool,
        sanity_ratio: f32,
    ) -> ColourCubeId {
        let base_id = select_colour_cube(phase, season, is_cave);
        let sane = if sanity_ratio.is_finite() {
            sanity_ratio.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let insanity_raw = ((0.50 - sane) / 0.50).clamp(0.0, 1.0);
        // Smoothstep ramp so sanity effects ease in naturally below 50%.
        let insanity_t = insanity_raw * insanity_raw * (3.0 - 2.0 * insanity_raw);
        let insane_id = select_insane_cube(phase);
        let base_lut = &self.cubes[base_id.index()];
        let insane_lut = &self.cubes[insane_id.index()];
        blend_colour_cubes_into(base_lut, insane_lut, insanity_t, &mut self.target_lut.rgba);
        base_id
    }

    /// Smoothly transitions the active colour cube toward `(phase, season, is_cave, sanity_ratio)`.
    /// Allocates zero heap memory.
    pub fn resolve_blended(
        &mut self,
        phase: TimeOfDay,
        season: u8,
        is_cave: bool,
        sanity_ratio: f32,
        dt_sec: f32,
    ) -> &ColourCubeGpuData {
        self.active_id = self.compute_target(phase, season, is_cave, sanity_ratio);
        let dt = if dt_sec.is_finite() { dt_sec.max(0.0) } else { 0.0 };
        let alpha = (1.0 - (-self.blend_speed * dt).exp()).clamp(0.0, 1.0);
        self.blend_source_lut.rgba.copy_from_slice(&self.active_lut.rgba);
        blend_colour_cubes_into(
            &self.blend_source_lut,
            &self.target_lut,
            alpha,
            &mut self.active_lut.rgba,
        );
        &self.active_lut
    }

    /// Immediately snaps the active colour cube to `(phase, season, is_cave, sanity_ratio)`.
    pub fn snap_to(
        &mut self,
        phase: TimeOfDay,
        season: u8,
        is_cave: bool,
        sanity_ratio: f32,
    ) -> &ColourCubeGpuData {
        self.active_id = self.compute_target(phase, season, is_cave, sanity_ratio);
        self.active_lut.rgba.copy_from_slice(&self.target_lut.rgba);
        &self.active_lut
    }
}

fn try_load_cube_from_vfs(vfs: &VirtualFs, id: ColourCubeId) -> Option<ColourCubeGpuData> {
    let bytes = vfs.read_file(id.vfs_path()).ok()?;
    // Flip vertically so row 0 is G=0 and row 31 is G=255 (top-down wgpu layout).
    let (decoded, _) = ktex::decode_mip0(&bytes, true).ok()?;
    if decoded.width != LUT_WIDTH || decoded.height != LUT_HEIGHT || decoded.rgba.len() != LUT_RGBA_LEN
    {
        return None;
    }
    Some(ColourCubeGpuData {
        width: decoded.width,
        height: decoded.height,
        rgba: decoded.rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use opendst_vfs::DstInstallation;

    #[test]
    fn identity_lut_preserves_rgb_within_quantization() {
        let id_lut = ColourCubeGpuData::identity();
        assert!(id_lut.validate());
        for &rgb in &[
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.25, 0.5, 0.75],
            [0.13, 0.87, 0.42],
        ] {
            let out = id_lut.sample_lut(rgb);
            for ch in 0..3 {
                assert!(
                    (out[ch] - rgb[ch]).abs() <= 0.02,
                    "channel {ch} mismatch for {rgb:?}: got {out:?}"
                );
            }
        }
    }

    #[test]
    fn blend_endpoints_and_midpoint_are_exact() {
        let day = analytical_colour_cube(ColourCubeId::Day);
        let night = analytical_colour_cube(ColourCubeId::Night);

        let b0 = blend_colour_cubes(&day, &night, 0.0);
        let b1 = blend_colour_cubes(&day, &night, 1.0);
        let bm = blend_colour_cubes(&day, &night, 0.5);
        assert_eq!(b0.rgba, day.rgba);
        assert_eq!(b1.rgba, night.rgba);

        let probe = [0.6, 0.5, 0.4];
        let sd = day.sample_lut(probe);
        let sn = night.sample_lut(probe);
        let sm = bm.sample_lut(probe);
        for ch in 0..3 {
            let expected = (sd[ch] + sn[ch]) * 0.5;
            assert!(
                (sm[ch] - expected).abs() <= 0.02,
                "midpoint ch {ch}: got {}, expected {}",
                sm[ch],
                expected
            );
        }
    }

    #[test]
    fn season_phase_cave_and_sanity_selection() {
        assert_eq!(select_colour_cube(TimeOfDay::Day, 0, false), ColourCubeId::Day);
        assert_eq!(select_colour_cube(TimeOfDay::Dusk, 0, false), ColourCubeId::Dusk);
        assert_eq!(select_colour_cube(TimeOfDay::Night, 0, false), ColourCubeId::Night);
        assert_eq!(select_colour_cube(TimeOfDay::Day, 1, false), ColourCubeId::SnowDay);
        assert_eq!(select_colour_cube(TimeOfDay::Dusk, 1, false), ColourCubeId::SnowDusk);
        assert_eq!(select_colour_cube(TimeOfDay::Day, 2, false), ColourCubeId::SpringDay);
        assert_eq!(select_colour_cube(TimeOfDay::Day, 3, false), ColourCubeId::SummerDay);
        assert_eq!(select_colour_cube(TimeOfDay::Day, 2, true), ColourCubeId::Caves);

        let mut mgr = ColourCubeManager::fallback_only();
        assert_eq!(mgr.real_loaded_count(), 0);

        let day_sane = mgr.snap_to(TimeOfDay::Day, 0, false, 1.0).sample_lut([0.5, 0.5, 0.5]);
        let day_insane = mgr.snap_to(TimeOfDay::Day, 0, false, 0.0).sample_lut([0.5, 0.5, 0.5]);
        let diff = (day_sane[0] - day_insane[0]).abs()
            + (day_sane[1] - day_insane[1]).abs()
            + (day_sane[2] - day_insane[2]).abs();
        assert!(diff > 0.10, "low sanity must noticeably shift LUT grading: {diff}");

        // Smooth transition from Day to Night should move monotonically.
        mgr.snap_to(TimeOfDay::Day, 0, false, 1.0);
        let l0 = mgr.active_lut().sample_lut([0.7, 0.7, 0.7])[0];
        let l1 = mgr.resolve_blended(TimeOfDay::Night, 0, false, 1.0, 0.15).sample_lut([0.7, 0.7, 0.7])[0];
        let l2 = mgr.resolve_blended(TimeOfDay::Night, 0, false, 1.0, 0.15).sample_lut([0.7, 0.7, 0.7])[0];
        assert!(l0 > l1 && l1 > l2, "expected monotonic transition {l0} -> {l1} -> {l2}");
    }

    #[test]
    fn loads_real_steam_colour_cubes_when_available() {
        let Ok(install) = DstInstallation::discover() else {
            eprintln!("skipping Steam colour_cubes test: local DST not found");
            return;
        };
        let vfs = VirtualFs::open(install).expect("open Steam VFS");
        let mgr = ColourCubeManager::new(Some(&vfs));
        eprintln!(
            "Loaded {}/{} real Steam DST colour cubes",
            mgr.real_loaded_count(),
            ColourCubeId::ALL.len()
        );
        assert!(
            mgr.real_loaded_count() >= 15,
            "expected at least 15 real Steam colour cubes, got {}",
            mgr.real_loaded_count()
        );
        assert!(mgr.is_real_cube(ColourCubeId::Identity));
        assert!(mgr.is_real_cube(ColourCubeId::Day));
        assert!(mgr.is_real_cube(ColourCubeId::Dusk));
        assert!(mgr.is_real_cube(ColourCubeId::Night));
        assert!(mgr.is_real_cube(ColourCubeId::SnowDay));
        assert!(mgr.is_real_cube(ColourCubeId::Caves));
        assert!(mgr.is_real_cube(ColourCubeId::InsaneDay));

        let id_lut = mgr.get(ColourCubeId::Identity);
        assert!(id_lut.validate());
        // Verify orientation after vertical flip against the genuine Klei file.
        for &rgb in &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 1.0, 1.0]] {
            let out = id_lut.sample_lut(rgb);
            for ch in 0..3 {
                assert!(
                    (out[ch] - rgb[ch]).abs() <= 0.04,
                    "real identity cube orientation mismatch for {rgb:?}: got {out:?}"
                );
            }
        }
        assert!(COLOUR_CUBE_WGSL_FN.contains("fn apply_colour_cube("));
    }
}
