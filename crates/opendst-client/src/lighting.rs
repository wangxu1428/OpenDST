// SPDX-License-Identifier: LicenseRef-Freeware-Non-Commercial
// OpenDST v4.0 — 2D Dynamic Lightmap, Flicker Packing & Day/Dusk/Night/Charlie Curve

use std::f32::consts::TAU;

use crate::types::PointLightGpu;

pub const MAX_DYNAMIC_LIGHTS: usize = 16;
pub const CHARLIE_DARKNESS_THRESHOLD: f32 = 0.14;

/// Authoritative/simulation-side description of a dynamic point light source.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicLightSpec {
    pub id: u64,
    pub pos: [f32; 3],
    pub radius: f32,
    pub intensity: f32,
    pub color: [f32; 3],
    pub flicker_amp: f32,
    pub flicker_hz: f32,
}

impl DynamicLightSpec {
    pub fn campfire(id: u64, pos: [f32; 3]) -> Self {
        Self {
            id,
            pos,
            radius: 13.0,
            intensity: 1.05,
            color: [1.0, 0.58, 0.22],
            flicker_amp: 0.10,
            flicker_hz: 2.35,
        }
    }

    pub fn torch(id: u64, pos: [f32; 3]) -> Self {
        Self {
            id,
            pos,
            radius: 6.8,
            intensity: 0.82,
            color: [1.0, 0.66, 0.26],
            flicker_amp: 0.14,
            flicker_hz: 3.1,
        }
    }

    pub fn lantern(id: u64, pos: [f32; 3]) -> Self {
        Self {
            id,
            pos,
            radius: 8.2,
            intensity: 0.88,
            color: [0.95, 0.86, 0.56],
            flicker_amp: 0.04,
            flicker_hz: 1.2,
        }
    }

    pub fn phase_offset(&self) -> f32 {
        let mixed = self.id.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40;
        (mixed as f32 / ((1u32 << 24) as f32)) * TAU
    }
}

/// Resolved ambient/veil/halo lighting state for the current day phase or cave shard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightingState {
    pub ambient_rgb: [f32; 3],
    pub clear_rgb: [f32; 3],
    pub sun_dir: [f32; 3],
    pub shadow_alpha: f32,
    pub darkness_veil: f32,
    pub fire_halo_strength: f32,
    pub charlie_danger_active: bool,
}

/// Packed GPU light array plus count metadata.
#[derive(Debug, Clone)]
pub struct PackedLights {
    pub gpu_lights: Vec<PointLightGpu>,
    pub active_count: usize,
}

/// Smooth day / dusk / night / cave ambient & darkness-veil curve.
pub struct DayNightLightingCurve;

impl DayNightLightingCurve {
    /// Evaluates smooth lighting across `day_phase_01 in [0.0, 1.0]`:
    /// - `[0.00, 0.50)`: bright Day
    /// - `[0.50, 0.75)`: warm Dusk transition
    /// - `[0.75, 1.00]`: deep DST Night with active darkness veil & Charlie risk
    pub fn evaluate(day_phase_01: f32, in_cave: bool) -> LightingState {
        if in_cave {
            let ambient_rgb = [0.06, 0.08, 0.13];
            return LightingState {
                ambient_rgb,
                clear_rgb: [0.008, 0.012, 0.024],
                sun_dir: [-0.35, -0.88, -0.32],
                shadow_alpha: 0.24,
                darkness_veil: 0.88,
                fire_halo_strength: 1.0,
                charlie_danger_active: rgb_luminance(ambient_rgb) < CHARLIE_DARKNESS_THRESHOLD,
            };
        }

        let phase = if day_phase_01.is_finite() { day_phase_01.clamp(0.0, 1.0) } else { 0.0 };
        let day_amb = [0.98, 0.96, 0.91];
        let dusk_amb = [0.66, 0.50, 0.42];
        let night_amb = [0.07, 0.09, 0.16];

        let day_clear = [0.09, 0.21, 0.29];
        let dusk_clear = [0.07, 0.11, 0.18];
        let night_clear = [0.010, 0.014, 0.028];

        let day_sun = [0.62, -0.78, 0.36];
        let dusk_sun = [0.86, -0.48, 0.42];
        let night_sun = [-0.52, -0.74, -0.40];

        let (ambient_rgb, clear_rgb, sun_dir, shadow_alpha, darkness_veil, fire_halo_strength) =
            if phase < 0.50 {
                (day_amb, day_clear, day_sun, 0.42, 0.0, 0.12)
            } else if phase < 0.75 {
                let t = smoothstep01((phase - 0.50) / 0.25);
                (
                    lerp3(day_amb, dusk_amb, t),
                    lerp3(day_clear, dusk_clear, t),
                    lerp3(day_sun, dusk_sun, t),
                    lerp1(0.42, 0.52, t),
                    lerp1(0.0, 0.34, t),
                    lerp1(0.12, 0.65, t),
                )
            } else {
                let t = smoothstep01((phase - 0.75) / 0.25);
                (
                    lerp3(dusk_amb, night_amb, t),
                    lerp3(dusk_clear, night_clear, t),
                    lerp3(dusk_sun, night_sun, t),
                    lerp1(0.52, 0.30, t),
                    lerp1(0.34, 0.86, t),
                    lerp1(0.65, 1.0, t),
                )
            };

        LightingState {
            ambient_rgb,
            clear_rgb,
            sun_dir,
            shadow_alpha,
            darkness_veil,
            fire_halo_strength,
            charlie_danger_active: rgb_luminance(ambient_rgb) < CHARLIE_DARKNESS_THRESHOLD,
        }
    }
}

/// Deterministic bounded multi-harmonic organic fire flicker in `[1.0 - amp, 1.0 + amp]`.
pub fn flicker_factor(spec: &DynamicLightSpec, time_sec: f32) -> f32 {
    let amp = if spec.flicker_amp.is_finite() { spec.flicker_amp.clamp(0.0, 0.5) } else { 0.0 };
    if amp <= 0.0 || !time_sec.is_finite() || !spec.flicker_hz.is_finite() {
        return 1.0;
    }
    let phase = spec.phase_offset();
    let omega = spec.flicker_hz.max(0.0) * TAU;
    let wave = 0.68 * (time_sec * omega + phase).sin()
        + 0.32 * (time_sec * omega * 1.93 + phase * 1.7).sin();
    (1.0 + wave * amp).clamp(1.0 - amp, 1.0 + amp)
}

/// Prioritizes up to `MAX_DYNAMIC_LIGHTS` (16) lights by distance-attenuated intensity
/// and evaluates deterministic flicker for the GPU uniform buffer.
pub fn pack_dynamic_lights(
    lights: &[DynamicLightSpec],
    camera_target_xz: [f32; 2],
    time_sec: f32,
) -> PackedLights {
    let cam_x = if camera_target_xz[0].is_finite() { camera_target_xz[0] } else { 0.0 };
    let cam_z = if camera_target_xz[1].is_finite() { camera_target_xz[1] } else { 0.0 };
    let mut ranked: Vec<(f32, u64, &DynamicLightSpec)> = lights
        .iter()
        .filter(|l| {
            l.radius.is_finite()
                && l.intensity.is_finite()
                && l.radius > 0.0
                && l.intensity > 0.0
                && l.pos.iter().all(|v| v.is_finite())
                && l.color.iter().all(|v| v.is_finite())
        })
        .filter_map(|l| {
            let dx = l.pos[0] - cam_x;
            let dz = l.pos[2] - cam_z;
            let dist_sq = dx * dx + dz * dz;
            let score = l.intensity / (1.0 + dist_sq * 0.008);
            score.is_finite().then_some((score, l.id, l))
        })
        .collect();

    // Highest score first; tie-break deterministically by ascending id.
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    ranked.truncate(MAX_DYNAMIC_LIGHTS);

    let gpu_lights: Vec<PointLightGpu> = ranked
        .into_iter()
        .map(|(_, _, l)| {
            let flicker = flicker_factor(l, time_sec);
            PointLightGpu {
                pos_radius: [l.pos[0], l.pos[1], l.pos[2], l.radius],
                color_intensity: [
                    l.color[0].max(0.0),
                    l.color[1].max(0.0),
                    l.color[2].max(0.0),
                    l.intensity * flicker,
                ],
            }
        })
        .collect();
    let active_count = gpu_lights.len();
    PackedLights { gpu_lights, active_count }
}

/// CPU-side radiance query matching `shaders.wgsl::compute_point_lighting` for darkness/Charlie checks.
pub fn sample_light_level(
    world_xz: [f32; 2],
    ambient_rgb: [f32; 3],
    lights: &[PointLightGpu],
) -> f32 {
    let mut r = ambient_rgb[0].max(0.0);
    let mut g = ambient_rgb[1].max(0.0);
    let mut b = ambient_rgb[2].max(0.0);
    for l in lights.iter().take(MAX_DYNAMIC_LIGHTS) {
        let radius = l.pos_radius[3].max(0.001);
        let dx = world_xz[0] - l.pos_radius[0];
        let dz = world_xz[1] - l.pos_radius[2];
        let d = (dx * dx + dz * dz).sqrt();
        if d < radius {
            let t = 1.0 - smoothstep01(d / radius);
            let gain = l.color_intensity[3].max(0.0) * t * t;
            r += l.color_intensity[0].max(0.0) * gain;
            g += l.color_intensity[1].max(0.0) * gain;
            b += l.color_intensity[2].max(0.0) * gain;
        }
    }
    rgb_luminance([r, g, b])
}

pub fn is_safe_from_charlie(
    world_xz: [f32; 2],
    ambient_rgb: [f32; 3],
    lights: &[PointLightGpu],
) -> bool {
    sample_light_level(world_xz, ambient_rgb, lights) >= CHARLIE_DARKNESS_THRESHOLD
}

#[inline]
pub fn rgb_luminance(rgb: [f32; 3]) -> f32 {
    0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2]
}

#[inline]
fn smoothstep01(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn lerp1(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [lerp1(a[0], b[0], t), lerp1(a[1], b[1], t), lerp1(a[2], b[2], t)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lit_at_campfire_vs_dark_in_wilderness() {
        let night = DayNightLightingCurve::evaluate(1.0, false);
        assert!(night.charlie_danger_active);
        let fire = DynamicLightSpec::campfire(1, [0.0, 1.5, 0.0]);
        let packed = pack_dynamic_lights(&[fire], [0.0, 0.0], 0.5);
        assert_eq!(packed.active_count, 1);

        let lit_near = sample_light_level([1.0, 0.5], night.ambient_rgb, &packed.gpu_lights);
        let dark_far = sample_light_level([50.0, 50.0], night.ambient_rgb, &packed.gpu_lights);
        assert!(lit_near > CHARLIE_DARKNESS_THRESHOLD * 4.0);
        assert!(dark_far < CHARLIE_DARKNESS_THRESHOLD);
        assert!(is_safe_from_charlie([1.0, 0.5], night.ambient_rgb, &packed.gpu_lights));
        assert!(!is_safe_from_charlie([50.0, 50.0], night.ambient_rgb, &packed.gpu_lights));
    }

    #[test]
    fn flicker_stays_within_bounded_amplitude() {
        let spec = DynamicLightSpec::torch(42, [2.0, 1.6, -1.0]);
        let amp = spec.flicker_amp;
        let mut min_seen = f32::INFINITY;
        let mut max_seen = f32::NEG_INFINITY;
        for step in 0..1000 {
            let t = step as f32 * 0.013;
            let f = flicker_factor(&spec, t);
            assert!(f >= 1.0 - amp - 1e-6 && f <= 1.0 + amp + 1e-6);
            min_seen = min_seen.min(f);
            max_seen = max_seen.max(f);
        }
        assert!(max_seen - min_seen > amp * 0.5);
    }

    #[test]
    fn priority_culls_beyond_16_lights_deterministically() {
        let mut lights = Vec::new();
        for i in 0..24u64 {
            lights.push(DynamicLightSpec {
                id: i + 1,
                pos: [i as f32 * 5.0, 1.5, 0.0],
                radius: 10.0,
                intensity: 1.0 + (i == 23) as u8 as f32 * 10.0, // bright beacon at far end
                color: [1.0, 0.8, 0.4],
                flicker_amp: 0.0,
                flicker_hz: 1.0,
            });
        }
        let packed = pack_dynamic_lights(&lights, [0.0, 0.0], 0.0);
        assert_eq!(packed.active_count, MAX_DYNAMIC_LIGHTS);
        assert_eq!(packed.gpu_lights.len(), MAX_DYNAMIC_LIGHTS);
        // Closest light (id=1 at x=0) and bright far beacon (id=24 at x=115, score=11/(1+105.8)~=0.10)
        // must outrank mid-distance dim lights (e.g. id=23 at x=110, score=1/(1+97.8)~=0.01).
        assert!((packed.gpu_lights[0].pos_radius[0] - 0.0).abs() < 1e-5);
        assert!(packed.gpu_lights.iter().all(|l| (l.pos_radius[0] - 110.0).abs() > 1e-3));
        // Deterministic repeat packing
        let packed_again = pack_dynamic_lights(&lights, [0.0, 0.0], 0.0);
        assert_eq!(packed.active_count, packed_again.active_count);
        for (a, b) in packed.gpu_lights.iter().zip(packed_again.gpu_lights.iter()) {
            assert_eq!(a.pos_radius, b.pos_radius);
            assert_eq!(a.color_intensity, b.color_intensity);
        }
    }

    #[test]
    fn day_dusk_night_curve_is_monotonic_and_cave_is_dark() {
        let phases = [0.10, 0.49, 0.55, 0.65, 0.75, 0.85, 0.95, 1.00];
        let mut prev_luma = f32::INFINITY;
        let mut prev_veil = -1.0f32;
        for &p in &phases {
            let s = DayNightLightingCurve::evaluate(p, false);
            let luma = rgb_luminance(s.ambient_rgb);
            assert!(luma <= prev_luma + 1e-6, "luma non-monotonic at phase {p}: {luma} > {prev_luma}");
            assert!(s.darkness_veil >= prev_veil - 1e-6, "veil non-monotonic at phase {p}");
            prev_luma = luma;
            prev_veil = s.darkness_veil;
        }
        assert!(!DayNightLightingCurve::evaluate(0.25, false).charlie_danger_active);
        assert!(DayNightLightingCurve::evaluate(1.0, false).charlie_danger_active);

        let cave = DayNightLightingCurve::evaluate(0.25, true);
        assert!(cave.charlie_danger_active);
        assert!(cave.darkness_veil >= 0.85);
    }

    #[test]
    fn non_finite_lights_are_dropped_and_camera_target_is_guarded() {
        let mut lights = vec![
            DynamicLightSpec {
                id: 900,
                pos: [f32::NAN, 1.5, 0.0],
                radius: 10.0,
                intensity: 100.0,
                color: [1.0, 0.8, 0.4],
                flicker_amp: 0.0,
                flicker_hz: 1.0,
            },
            DynamicLightSpec {
                id: 901,
                pos: [0.0, 1.5, 0.0],
                radius: 10.0,
                intensity: 100.0,
                color: [f32::INFINITY, 0.8, 0.4],
                flicker_amp: 0.0,
                flicker_hz: 1.0,
            },
            DynamicLightSpec {
                id: 902,
                pos: [0.0, f32::NEG_INFINITY, 0.0],
                radius: 10.0,
                intensity: 100.0,
                color: [1.0, 0.8, 0.4],
                flicker_amp: 0.0,
                flicker_hz: 1.0,
            },
        ];
        for i in 0..MAX_DYNAMIC_LIGHTS as u64 {
            lights.push(DynamicLightSpec::campfire(i + 1, [i as f32 * 0.5, 1.5, 0.0]));
        }

        let packed = pack_dynamic_lights(&lights, [f32::NAN, f32::INFINITY], 0.25);
        assert_eq!(packed.active_count, MAX_DYNAMIC_LIGHTS);
        for gpu in &packed.gpu_lights {
            assert!(gpu.pos_radius.iter().all(|v| v.is_finite()));
            assert!(gpu.color_intensity.iter().all(|v| v.is_finite()));
            assert!(gpu.color_intensity[3] < 50.0, "poisoned high-intensity light leaked in");
        }
    }
}
