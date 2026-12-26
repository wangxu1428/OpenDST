// SPDX-License-Identifier: LicenseRef-Freeware-Non-Commercial
// OpenDST M4.2 — Live Hybrid Scene Types, Terrain Builder & Telemetry

use std::collections::HashMap;
use std::sync::Arc;

use opendst_formats::save::WorldMapData;
use opendst_world::worldsim::world_tiles;

use crate::lighting::LightingState;
use crate::skeleton::FacingDir;

/// Pure-client side-channel animation metadata carried alongside [`crate::interp::RenderSnapshot`]
/// and [`crate::interp::InterpolatedFrame`] for live official DST entity rendering.
///
/// Empty by default on legacy M4.0 snapshots so non-hybrid callers incur zero overhead.
#[derive(Debug, Clone, PartialEq)]
pub struct HybridAnimMeta {
    pub entity_id: u64,
    pub prefab: Arc<str>,
    pub bank: Arc<str>,
    pub build: Arc<str>,
    pub skin_build: Option<Arc<str>>,
    pub anim: Arc<str>,
    pub anim_time_sec: f32,
    pub looping: bool,
    pub scale_xyz: [f32; 3],
    pub add_colour: [f32; 4],
    pub override_symbols: Vec<(Arc<str>, Arc<str>, Arc<str>)>,
    pub hidden_symbols: Vec<Arc<str>>,
    pub hidden_layers: Vec<Arc<str>>,
    pub layer: i32,
    pub sort_order: i32,
}

impl Default for HybridAnimMeta {
    fn default() -> Self {
        Self {
            entity_id: 0,
            prefab: Arc::from(""),
            bank: Arc::from(""),
            build: Arc::from(""),
            skin_build: None,
            anim: Arc::from("idle_loop"),
            anim_time_sec: 0.0,
            looping: true,
            scale_xyz: [1.0, 1.0, 1.0],
            add_colour: [0.0, 0.0, 0.0, 0.0],
            override_symbols: Vec::new(),
            hidden_symbols: Vec::new(),
            hidden_layers: Vec::new(),
            layer: 0,
            sort_order: 0,
        }
    }
}

/// Honest per-frame telemetry reported by [`crate::scene::WorldScene`] in hybrid live mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HybridSceneStats {
    pub total_frame_entities: u32,
    pub skeleton_rendered_entities: u32,
    pub sprite_fallback_entities: u32,
    pub dynamic_lights_active: u32,
    pub unique_builds_loaded: u32,
    pub unique_banks_loaded: u32,
    pub override_swaps_applied: u32,
}

/// Constructs a genuine [`WorldMapData`] terrain descriptor directly from an authoritative
/// `ServerMap` tile grid exported by `OfficialSimHost`.
pub fn build_world_map_from_hybrid_terrain(
    width: u32,
    height: u32,
    tile_scale: f32,
    tiles: Vec<u16>,
    world_label: String,
) -> WorldMapData {
    let safe_scale = if tile_scale.is_finite() && tile_scale > 0.0 {
        tile_scale
    } else {
        4.0
    };
    let mut tile_id_to_name: HashMap<u16, String> = HashMap::with_capacity(80);
    for (name, id) in world_tiles::world_tile_entries() {
        // Preserve the canonical primary name when aliases share an ID (e.g. OCEAN_COASTAL = 201).
        tile_id_to_name
            .entry(id)
            .or_insert_with(|| name.to_string());
    }
    WorldMapData {
        width,
        height,
        tile_scale: safe_scale,
        tiles,
        tile_id_to_name,
        entities: Vec::new(),
        seed: None,
        world_name: world_label,
    }
}

/// Maps continuous world-space heading radians into a 4-way Klei [`FacingDir`].
pub fn facing_dir_from_rad(facing_rad: f32) -> FacingDir {
    if !facing_rad.is_finite() {
        return FacingDir::Down;
    }
    let c = facing_rad.cos();
    let s = facing_rad.sin();
    if c.abs() >= s.abs() {
        if c < 0.0 {
            FacingDir::SideLeft
        } else {
            FacingDir::SideRight
        }
    } else if s > 0.0 {
        FacingDir::Up
    } else {
        FacingDir::Down
    }
}

/// Sanitizes entity `mult_colour` and applies non-destructive `add_colour` highlight lift.
pub fn tint_with_add_colour(mult: [f32; 4], add: [f32; 4]) -> [f32; 4] {
    let m0 = if mult[0].is_finite() { mult[0].clamp(0.0, 2.0) } else { 1.0 };
    let m1 = if mult[1].is_finite() { mult[1].clamp(0.0, 2.0) } else { 1.0 };
    let m2 = if mult[2].is_finite() { mult[2].clamp(0.0, 2.0) } else { 1.0 };
    let m3 = if mult[3].is_finite() { mult[3].clamp(0.0, 1.0) } else { 1.0 };
    let a0 = if add[0].is_finite() { add[0].max(0.0) } else { 0.0 };
    let a1 = if add[1].is_finite() { add[1].max(0.0) } else { 0.0 };
    let a2 = if add[2].is_finite() { add[2].max(0.0) } else { 0.0 };
    [
        (m0 + a0).clamp(0.0, 2.0),
        (m1 + a1).clamp(0.0, 2.0),
        (m2 + a2).clamp(0.0, 2.0),
        m3,
    ]
}

/// Computes a safe uniform visual scale factor from `[sx, sy, sz]`.
pub fn hybrid_uniform_scale(scale: f32, scale_xyz: [f32; 3]) -> f32 {
    let sx = if scale_xyz[0].is_finite() && scale_xyz[0] > 0.0 {
        scale_xyz[0]
    } else {
        1.0
    };
    let sy = if scale_xyz[1].is_finite() && scale_xyz[1] > 0.0 {
        scale_xyz[1]
    } else {
        1.0
    };
    let base = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let avg = (sx + sy) * 0.5;
    (base * avg).clamp(0.05, 16.0)
}

/// Returns subtle DST seasonal colour-cube multipliers applied on top of ambient lighting.
pub fn season_ambient_tint(season: &str) -> [f32; 3] {
    if season.eq_ignore_ascii_case("winter") {
        [0.86, 0.94, 1.12]
    } else if season.eq_ignore_ascii_case("spring") {
        [0.94, 1.04, 0.96]
    } else if season.eq_ignore_ascii_case("summer") {
        [1.10, 0.99, 0.85]
    } else {
        [1.0, 1.0, 1.0]
    }
}

/// Applies optional authoritative Lua ambient lighting and seasonal colour-cube tinting
/// onto a [`LightingState`] while preserving veil, halo, and Charlie flags.
pub fn apply_hybrid_ambient(
    mut base: LightingState,
    ambient_override: Option<[f32; 3]>,
    season: &str,
) -> LightingState {
    if let Some(rgb) = ambient_override {
        if rgb.iter().all(|v| v.is_finite()) {
            base.ambient_rgb = [
                rgb[0].clamp(0.0, 2.0),
                rgb[1].clamp(0.0, 2.0),
                rgb[2].clamp(0.0, 2.0),
            ];
        }
    }
    let tint = season_ambient_tint(season);
    base.ambient_rgb = [
        (base.ambient_rgb[0] * tint[0]).clamp(0.0, 2.0),
        (base.ambient_rgb[1] * tint[1]).clamp(0.0, 2.0),
        (base.ambient_rgb[2] * tint[2]).clamp(0.0, 2.0),
    ];
    base
}

#[cfg(test)]
mod tests {
    use super::*;
    use opendst_vfs::{DstInstallation, VirtualFs};
    use opendst_world::worldsim::world_tiles;

    use crate::camera::DstCamera;
    use crate::interp::{RenderSnapshot, RenderSnapshotChannel, SnapshotEntity};
    use crate::lighting::{pack_dynamic_lights, DayNightLightingCurve, DynamicLightSpec};
    use crate::scene::WorldScene;
    use crate::skeleton::{SkeletonCache, SkeletonEvaluator};
    use crate::types::{CameraMode, TimeOfDay};

    #[test]
    fn hybrid_meta_eight_subframe_240hz_interpolation_and_nan_guard() {
        let (mut tx, mut rx) = RenderSnapshotChannel::split();
        let make_meta = |t: f32, add: [f32; 4]| HybridAnimMeta {
            entity_id: 1,
            prefab: Arc::from("wilson"),
            bank: Arc::from("wilson"),
            build: Arc::from("wilson"),
            skin_build: None,
            anim: Arc::from("run_loop"),
            anim_time_sec: t,
            looping: true,
            scale_xyz: [1.0, 1.0, 1.0],
            add_colour: add,
            override_symbols: vec![(
                Arc::from("swap_object"),
                Arc::from("swap_axe"),
                Arc::from("swap_axe"),
            )],
            hidden_symbols: vec![Arc::from("hair")],
            hidden_layers: vec![Arc::from("ARM_carry")],
            layer: 0,
            sort_order: 2,
        };
        tx.publish(RenderSnapshot {
            sim_tick: 1,
            sim_time_sec: 1.0 / 30.0,
            day_phase_01: 0.4,
            entities: vec![SnapshotEntity {
                entity_id: 1,
                prefab_id: 1,
                pos: [0.0, 0.0, 0.0],
                facing_rad: 0.0,
                scale: 1.0,
                anim_speed: 1.0,
                tint: [1.0; 4],
            }],
            hybrid_meta: vec![make_meta(0.25, [0.0; 4])],
            ambient_light: Some([0.8, 0.8, 0.8]),
            season: Arc::from("autumn"),
            ..Default::default()
        });
        assert!(rx.poll_latest());
        tx.publish(RenderSnapshot {
            sim_tick: 2,
            sim_time_sec: 2.0 / 30.0,
            day_phase_01: 0.45,
            entities: vec![SnapshotEntity {
                entity_id: 1,
                prefab_id: 1,
                pos: [2.0, 0.0, 1.0],
                facing_rad: 0.8,
                scale: 1.0,
                anim_speed: 1.0,
                tint: [1.0; 4],
            }],
            hybrid_meta: vec![make_meta(0.30, [f32::NAN, 0.1, 0.0, 0.0])],
            ambient_light: Some([0.6, 0.7, 0.9]),
            season: Arc::from("winter"),
            ..Default::default()
        });
        assert!(rx.poll_latest());

        let mut prev_x = -1.0f32;
        let mut prev_facing = -1.0f32;
        let mut prev_anim_t = 0.0f32;
        for step in 0..8 {
            let alpha = step as f32 / 8.0;
            let frame = rx.sample(alpha, 1.0 / 240.0);
            assert_eq!(frame.season.as_ref(), "winter");
            assert!(frame.ambient_light.is_some());
            let amb = frame.ambient_light.unwrap();
            assert!(amb.iter().all(|v| v.is_finite()));
            assert_eq!(frame.hybrid_meta.len(), 1);
            let m = &frame.hybrid_meta[0];
            assert_eq!(m.override_symbols.len(), 1);
            assert_eq!(m.override_symbols[0].1.as_ref(), "swap_axe");
            assert!(m.add_colour.iter().all(|v| v.is_finite()));
            assert!(m.anim_time_sec > prev_anim_t, "anim_time_sec must advance monotonically");
            assert!(frame.entities[0].pos[0] > prev_x);
            assert!(frame.entities[0].facing_rad > prev_facing);
            prev_x = frame.entities[0].pos[0];
            prev_facing = frame.entities[0].facing_rad;
            prev_anim_t = m.anim_time_sec;
        }
    }

    #[test]
    fn hybrid_terrain_and_frame_packet_build_with_dynamic_lights() {
        let Ok(install) = DstInstallation::discover() else {
            eprintln!("Steam DST not installed; skipping hybrid terrain VFS test");
            return;
        };
        let Ok(vfs) = VirtualFs::open(install) else {
            eprintln!("Failed to open Steam VirtualFs; skipping hybrid terrain VFS test");
            return;
        };
        let vfs = Arc::new(vfs);
        let w = 8u32;
        let h = 8u32;
        let mut tiles = vec![world_tiles::GRASS; (w * h) as usize];
        tiles[0] = world_tiles::OCEAN_COASTAL;
        tiles[1] = world_tiles::FOREST;
        tiles[2] = world_tiles::SAVANNA;
        let mut scene = WorldScene::from_hybrid_terrain(
            vfs,
            w,
            h,
            4.0,
            tiles,
            [0.0, 0.0],
            "HybridTestWorld".to_string(),
        );
        assert!(!scene.terrain_vertices().is_empty(), "terrain mesh must be populated");

        let (mut tx, mut rx) = RenderSnapshotChannel::split();
        tx.publish(RenderSnapshot {
            sim_tick: 1,
            sim_time_sec: 1.0 / 30.0,
            day_phase_01: 0.88,
            entities: vec![
                SnapshotEntity {
                    entity_id: 1,
                    prefab_id: 1,
                    pos: [0.0, 0.0, 0.0],
                    facing_rad: 0.0,
                    scale: 1.0,
                    anim_speed: 1.0,
                    tint: [1.0; 4],
                },
                SnapshotEntity {
                    entity_id: 2,
                    prefab_id: 0,
                    pos: [3.0, 0.0, 1.5],
                    facing_rad: 0.0,
                    scale: 1.0,
                    anim_speed: 1.0,
                    tint: [1.0; 4],
                },
                SnapshotEntity {
                    entity_id: 3,
                    prefab_id: 0,
                    pos: [-4.0, 0.0, 2.0],
                    facing_rad: 0.0,
                    scale: 1.0,
                    anim_speed: 1.0,
                    tint: [1.0; 4],
                },
            ],
            lights: vec![DynamicLightSpec::campfire(2, [3.0, 1.5, 1.5])],
            hybrid_meta: vec![
                HybridAnimMeta {
                    entity_id: 1,
                    prefab: Arc::from("wilson"),
                    bank: Arc::from("wilson"),
                    build: Arc::from("wilson"),
                    anim: Arc::from("run_loop"),
                    override_symbols: vec![(
                        Arc::from("swap_object"),
                        Arc::from("swap_axe"),
                        Arc::from("swap_axe"),
                    )],
                    ..Default::default()
                },
                HybridAnimMeta {
                    entity_id: 2,
                    prefab: Arc::from("campfire"),
                    bank: Arc::from("campfire"),
                    build: Arc::from("campfire"),
                    anim: Arc::from("level2"),
                    ..Default::default()
                },
                HybridAnimMeta {
                    entity_id: 3,
                    prefab: Arc::from("evergreen"),
                    bank: Arc::from("evergreen_tall_old"),
                    build: Arc::from("evergreen_new"),
                    anim: Arc::from("sway1_loop_tall"),
                    ..Default::default()
                },
            ],
            ambient_light: Some([0.35, 0.40, 0.55]),
            season: Arc::from("winter"),
            ..Default::default()
        });
        assert!(rx.poll_latest());
        let frame = rx.sample(1.0, 1.0 / 240.0);
        let light_state = DayNightLightingCurve::evaluate(frame.day_phase_01, false);
        let packed = pack_dynamic_lights(&frame.lights, [0.0, 0.0], 0.0);
        scene.apply_hybrid_interpolated_frame(&frame, light_state, packed);

        let camera = DstCamera::new(0.0, 0.0);
        let packet = scene.build_frame_packet(&camera, 16.0 / 9.0, TimeOfDay::Night, 0.25, CameraMode::Base);
        let stats = scene.hybrid_stats();
        assert_eq!(stats.total_frame_entities, 3);
        assert!(stats.skeleton_rendered_entities >= 1, "stats={stats:?}");
        assert!(stats.dynamic_lights_active >= 1, "stats={stats:?}");
        assert!(stats.unique_builds_loaded >= 1, "stats={stats:?}");
        assert!(stats.unique_banks_loaded >= 1, "stats={stats:?}");
        assert!(!packet.sprite_vertices.is_empty());
        assert!(!packet.point_lights.is_empty());
        assert_eq!(packet.camera.light_count_pad[0] as usize, packet.point_lights.len());
    }

    #[test]
    fn steam_live_anim_resolves_wilson_axe_evergreen_and_campfire() {
        let Ok(install) = DstInstallation::discover() else {
            eprintln!("Steam DST not installed; skipping live eval_live_anim test");
            return;
        };
        let Ok(vfs) = VirtualFs::open(install) else {
            eprintln!("Failed to open Steam VirtualFs; skipping live eval_live_anim test");
            return;
        };
        let mut cache = SkeletonCache::new(Arc::new(vfs));
        let evaluator = SkeletonEvaluator::new();

        let (wilson, swaps) = cache
            .eval_live_anim(
                &evaluator,
                "wilson",
                "wilson",
                "wilson",
                None,
                "run_loop",
                0.1,
                true,
                FacingDir::SideRight,
                &[(Arc::from("swap_object"), Arc::from("swap_axe"), Arc::from("swap_axe"))],
                &[],
                &[],
                [1.0; 4],
            )
            .expect("eval_live_anim wilson + swap_axe");
        assert!(wilson.layers.len() > 5, "wilson layers={}", wilson.layers.len());
        assert!(swaps >= 1, "expected swap_axe override applied, got {swaps}");

        let (evergreen, _) = cache
            .eval_live_anim(
                &evaluator,
                "evergreen",
                "evergreen_tall_old",
                "evergreen_new",
                None,
                "sway1_loop_tall",
                0.0,
                true,
                FacingDir::Down,
                &[],
                &[],
                &[],
                [1.0; 4],
            )
            .expect("eval_live_anim evergreen_new");
        assert!(!evergreen.layers.is_empty(), "evergreen_new layers must be > 0");

        let (campfire, _) = cache
            .eval_live_anim(
                &evaluator,
                "campfire",
                "campfire",
                "campfire",
                None,
                "level2",
                0.0,
                true,
                FacingDir::Down,
                &[],
                &[],
                &[],
                [1.0; 4],
            )
            .expect("eval_live_anim campfire");
        assert!(!campfire.layers.is_empty(), "campfire layers must be > 0");

        // Confirm missing entities hit the bounded negative cache without panic.
        assert!(cache
            .eval_live_anim(
                &evaluator,
                "nonexistent_prefab_xyz",
                "nonexistent_bank_xyz",
                "nonexistent_build_xyz",
                None,
                "idle_loop",
                0.0,
                true,
                FacingDir::Down,
                &[],
                &[],
                &[],
                [1.0; 4],
            )
            .is_none());
        assert!(cache.missing_zip_count() >= 1);
    }
}
