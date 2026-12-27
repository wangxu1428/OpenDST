use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

use glam::Vec3;
use opendst_formats::save::{WorldEntityRecord, WorldMapData};
use opendst_world::spatial::SpatialGrid2D;
use opendst_net::QuantizedEntityNetState;
use opendst_vfs::{DstInstallation, VirtualFs};

use crate::camera::DstCamera;
use crate::catalog::{fallback_ground_textures, load_ground_textures, prefab_spec, tile_visual, SpriteLibrary};
use crate::hybrid_scene::{
    apply_hybrid_ambient, build_world_map_from_hybrid_terrain, facing_dir_from_rad,
    hybrid_uniform_scale, tint_with_add_colour, HybridAnimMeta, HybridSceneStats,
};
use crate::interp::InterpolatedFrame;
use crate::lighting::{LightingState, PackedLights};
use crate::minimap::{AnimFrameClock, AnimPlaybackMode};
use crate::skeleton::{
    character_id_by_key, emit_sprite_vertices, entity_skeleton_spec, EquipmentPaperdollSpec,
    FacingDir, SgAnimState, SkeletonCache, SkeletonCategory, SkeletonEvaluator, SymbolOverrideMap,
};
use crate::terrain_blend::build_blended_terrain_mesh;
use crate::types::{
    CameraMode, CameraUniform, FrameRenderPacket, PointLightGpu, SpriteBatch, SpriteVertex,
    TerrainVertex, TextureUpload, TimeOfDay,
};

/// Klei 2D 骨骼像素坐标 → DST 3D 世界单位换算（约 150px = 1.0 wu）
pub const ANIM_PIXEL_TO_WU: f32 = 1.0 / 150.0;

/// Strict per-frame skeletal quad budget to prevent GPU vertex-buffer spikes with 500+ entities.
const MAX_SKELETON_QUAD_BUDGET: usize = 16_384;
/// Maximum number of distinct skeletal entities evaluated per frame (nearest entities prioritized).
const MAX_SKELETON_ENTITIES_PER_FRAME: usize = 128;
/// Squared camera-target LOD distances by skeleton category (beyond threshold -> billboard fallback).
const SKELETON_LOD_DIST_SQ_HERO: f32 = 120.0 * 120.0;
const SKELETON_LOD_DIST_SQ_MOB: f32 = 55.0 * 55.0;
const SKELETON_LOD_DIST_SQ_STRUCTURE: f32 = 38.0 * 38.0;

#[derive(Debug, Clone)]
struct SceneEntity {
    entity_id: u32,
    prefab_key: &'static str,
    anim_clip_state: &'static str,
    x: f32,
    z: f32,
    phase_offset: f32,
    facing: u8,
    scale_mul: f32,
    tint: [f32; 4],
    light: Option<(f32, [f32; 3], f32)>,
}

#[derive(Debug, Clone)]
struct ActiveHybridEntry {
    meta: HybridAnimMeta,
    facing_rad: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SceneBuildStats {
    pub boss_skeletons_rendered: u32,
    pub mob_skeletons_rendered: u32,
    pub structure_skeletons_rendered: u32,
    pub skeleton_layers_rendered: u32,
}

pub struct WorldScene {
    pub world_label: String,
    pub world_span: f32,
    pub default_focus: (f32, f32),
    terrain_vertices: Vec<TerrainVertex>,
    ground_textures: Vec<TextureUpload>,
    entities: Vec<SceneEntity>,
    spatial: SpatialGrid2D,
    sprites: SpriteLibrary,
    total_raw_entities: usize,
    query_buf: Vec<u32>,
    procedural_sprites: bool,
    cave_mood: bool,
    player_light_override: Option<(f32, [f32; 3], f32)>,
    active_character_id: u8,
    active_wolfgang_form: u8,
    entity_anim_clocks: HashMap<u32, (&'static str, AnimFrameClock)>,
    anim_clips_played: BTreeSet<String>,
    last_anim_time_sec: Option<f32>,
    skeleton_cache: Option<SkeletonCache>,
    skeleton_evaluator: SkeletonEvaluator,
    use_skeletons: bool,
    player_equipment: (u8, u8, u8),
    skeleton_layers_rendered: u32,
    paperdoll_swaps_active: u32,
    last_build_stats: SceneBuildStats,
    lighting_override: Option<(LightingState, Vec<PointLightGpu>)>,
    hybrid_mode: bool,
    hybrid_entries: HashMap<usize, ActiveHybridEntry>,
    hybrid_stats: HybridSceneStats,
    active_season: Arc<str>,
}

impl WorldScene {
    pub fn load_from_world_map(vfs: Arc<VirtualFs>, map: WorldMapData, world_label: String) -> Self {
        let ground_textures = load_ground_textures(&vfs);
        let terrain_vertices = build_terrain_mesh(&map);
        let world_span = (map.width.max(map.height) as f32) * map.tile_scale;
        let default_focus = find_best_focus(&map);
        let total_raw_entities = map.entities.len();

        let mut sprites = SpriteLibrary::new(vfs.clone());
        let skeleton_cache = Some(SkeletonCache::new(vfs));
        let mut entities = Vec::with_capacity(map.entities.len().min(65536));
        let mut spatial = SpatialGrid2D::new(8.0);

        // Pre-insert mapped entities from the genuine save/blueprint
        for (idx, rec) in map.entities.iter().enumerate() {
            if let Some(spec) = prefab_spec(&rec.prefab) {
                let id = entities.len() as u32;
                let phase = ((idx as u32).wrapping_mul(2654435761) % 1000) as f32 * 0.01;
                let is_major = matches!(
                    spec.key,
                    "evergreen" | "evergreen_sparse" | "deciduoustree" | "twiggytree" | "pighouse"
                        | "firepit" | "campfire" | "multiplayer_portal" | "researchlab" | "researchlab2"
                        | "cookpot" | "tent" | "beefalo" | "pigman" | "wormhole" | "spiderden" | "beehive"
                );
                let tag_mask = if is_major { 1u64 } else { 2u64 };
                spatial.insert(id, rec.x, rec.z, tag_mask);
                entities.push(SceneEntity {
                    entity_id: id,
                    prefab_key: spec.key,
                    anim_clip_state: "idle",
                    x: rec.x,
                    z: rec.z,
                    phase_offset: phase,
                    facing: 0,
                    scale_mul: 1.0,
                    tint: [1.0; 4],
                    light: spec.light,
                });
                // If it's a firepit, add a crackling animated flame overlay right on top!
                if spec.key == "firepit" {
                    if let Some(fspec) = prefab_spec("campfire_fire") {
                        let fid = entities.len() as u32;
                        spatial.insert(fid, rec.x, rec.z + 0.02, 1u64);
                        entities.push(SceneEntity {
                            entity_id: fid,
                            prefab_key: fspec.key,
                            anim_clip_state: "idle",
                            x: rec.x,
                            z: rec.z + 0.02,
                            phase_offset: phase + 0.3,
                            facing: 0,
                            scale_mul: 0.95,
                            tint: [1.0; 4],
                            light: None,
                        });
                    }
                }
            }
        }

        // Spawn an animated Wilson near the focal base camp ONLY if map doesn't already include one
        let (fx, fz) = default_focus;
        let has_wilson = entities.iter().any(|e| e.prefab_key == "wilson" || e.prefab_key == "wilson_run");
        if !has_wilson {
            if let Some(wspec) = prefab_spec("wilson") {
                let wid = entities.len() as u32;
                let (wx, wz) = (fx + 2.2, fz + 1.6);
                spatial.insert(wid, wx, wz, 1u64);
                entities.push(SceneEntity {
                    entity_id: wid,
                    prefab_key: wspec.key,
                    anim_clip_state: "idle",
                    x: wx,
                    z: wz,
                    phase_offset: 0.0,
                    facing: 0,
                    scale_mul: 1.05,
                    tint: [1.0; 4],
                    light: None,
                });
            }
        }
        // Ensure at least one warm firepit exists near focus if the save had none nearby
        let has_near_light = entities.iter().any(|e| {
            e.light.is_some() && (e.x - fx).hypot(e.z - fz) < 22.0
        });
        if !has_near_light {
            if let (Some(fp), Some(fl)) = (prefab_spec("firepit"), prefab_spec("campfire_fire")) {
                let id1 = entities.len() as u32;
                spatial.insert(id1, fx, fz, 1u64);
                entities.push(SceneEntity {
                    entity_id: id1,
                    prefab_key: fp.key,
                    anim_clip_state: "idle",
                    x: fx,
                    z: fz,
                    phase_offset: 0.0,
                    facing: 0,
                    scale_mul: 1.0,
                    tint: [1.0; 4],
                    light: fp.light,
                });
                let id2 = entities.len() as u32;
                spatial.insert(id2, fx, fz + 0.02, 1u64);
                entities.push(SceneEntity {
                    entity_id: id2,
                    prefab_key: fl.key,
                    anim_clip_state: "idle",
                    x: fx,
                    z: fz + 0.02,
                    phase_offset: 0.2,
                    facing: 0,
                    scale_mul: 0.95,
                    tint: [1.0; 4],
                    light: None,
                });
            }
        }

        // Warm core animation builds near focus
        for k in ["wilson", "firepit", "campfire_fire", "evergreen", "grass", "sapling", "berrybush"] {
            let _ = sprites.get_or_load(k);
        }

        Self {
            world_label,
            world_span,
            default_focus,
            terrain_vertices,
            ground_textures,
            entities,
            spatial,
            sprites,
            total_raw_entities,
            query_buf: Vec::with_capacity(2048),
            procedural_sprites: false,
            cave_mood: false,
            player_light_override: None,
            active_character_id: 0,
            active_wolfgang_form: 1,
            entity_anim_clocks: HashMap::new(),
            anim_clips_played: BTreeSet::new(),
            last_anim_time_sec: None,
            skeleton_cache,
            skeleton_evaluator: SkeletonEvaluator::new(),
            use_skeletons: false,
            player_equipment: (0, 0, 0),
            skeleton_layers_rendered: 0,
            paperdoll_swaps_active: 0,
            last_build_stats: SceneBuildStats::default(),
            lighting_override: None,
            hybrid_mode: false,
            hybrid_entries: HashMap::new(),
            hybrid_stats: HybridSceneStats::default(),
            active_season: Arc::from("autumn"),
        }
    }

    pub fn build_day1_ground_scene(dst_dir: Option<&Path>) -> Self {
        let installation = dst_dir
            .and_then(|path| DstInstallation::from_root(path).ok())
            .or_else(|| if dst_dir.is_none() { DstInstallation::discover().ok() } else { None });
        let vfs = installation.and_then(|install| VirtualFs::open(install).ok()).map(Arc::new);
        let ground_textures = vfs.as_ref().map_or_else(fallback_ground_textures, |fs| load_ground_textures(fs));
        let mut tiles = vec![0u16; 60 * 60];
        let mut tile_id_to_name = HashMap::new();
        tile_id_to_name.insert(0, "GRASS".to_string());
        tile_id_to_name.insert(1, "FOREST".to_string());
        tile_id_to_name.insert(2, "SAVANNA".to_string());
        tile_id_to_name.insert(3, "DIRT".to_string());
        for z in 0..60 {
            for x in 0..60 {
                let wx = (x as f32 - 30.0) * 4.0;
                let wz = (z as f32 - 30.0) * 4.0;
                let radius = wx.hypot(wz);
                let tid = if radius < 12.0 {
                    3
                } else if radius > 74.0 || (x * 13 + z * 7) % 11 < 5 {
                    1
                } else if x > 39 && z > 36 {
                    2
                } else {
                    0
                };
                tiles[z * 60 + x] = tid;
            }
        }
        let map = WorldMapData {
            width: 60,
            height: 60,
            tile_scale: 4.0,
            tiles,
            tile_id_to_name,
            entities: Vec::new(),
            seed: Some(1337),
            world_name: "OPENDST_DAY1_CLEARING".to_string(),
        };
        let sprites = vfs.clone().map_or_else(SpriteLibrary::fallback, SpriteLibrary::new);
        let skeleton_cache = vfs.clone().map(SkeletonCache::new);
        Self {
            world_label: "DAY1_FOREST".to_string(),
            world_span: 240.0,
            default_focus: (0.0, 0.0),
            terrain_vertices: build_blended_terrain_mesh(&map).into_combined_vertices(),
            ground_textures,
            entities: Vec::new(),
            spatial: SpatialGrid2D::new(8.0),
            sprites,
            total_raw_entities: 0,
            query_buf: Vec::with_capacity(2048),
            procedural_sprites: vfs.is_none(),
            cave_mood: false,
            player_light_override: None,
            active_character_id: 0,
            active_wolfgang_form: 1,
            entity_anim_clocks: HashMap::new(),
            anim_clips_played: BTreeSet::new(),
            last_anim_time_sec: None,
            skeleton_cache,
            skeleton_evaluator: SkeletonEvaluator::new(),
            use_skeletons: false,
            player_equipment: (0, 0, 0),
            skeleton_layers_rendered: 0,
            paperdoll_swaps_active: 0,
            last_build_stats: SceneBuildStats::default(),
            lighting_override: None,
            hybrid_mode: false,
            hybrid_entries: HashMap::new(),
            hybrid_stats: HybridSceneStats::default(),
            active_season: Arc::from("autumn"),
        }
    }

    /// Builds the Stage 4 (`v08_raid_coop`) winter fortified camp ground scene centered at `(0, 0)`.
    pub fn build_v08_raid_scene(dst_dir: Option<&Path>) -> Self {
        let installation = dst_dir
            .and_then(|path| DstInstallation::from_root(path).ok())
            .or_else(|| if dst_dir.is_none() { DstInstallation::discover().ok() } else { None });
        let vfs = installation
            .and_then(|install| VirtualFs::open(install).ok())
            .map(Arc::new);
        let ground_textures = vfs
            .as_ref()
            .map_or_else(fallback_ground_textures, |fs| load_ground_textures(fs));
        let mut tiles = vec![0u16; 60 * 60];
        let mut tile_id_to_name = HashMap::new();
        tile_id_to_name.insert(0, "ROCKY".to_string());
        tile_id_to_name.insert(1, "FOREST".to_string());
        tile_id_to_name.insert(2, "WOODFLOOR".to_string());
        tile_id_to_name.insert(3, "ROAD".to_string());
        tile_id_to_name.insert(4, "GRASS".to_string());
        for z in 0..60 {
            for x in 0..60 {
                let wx = (x as f32 - 30.0) * 4.0;
                let wz = (z as f32 - 30.0) * 4.0;
                let radius = wx.hypot(wz);
                let tid = if radius < 10.0 {
                    2
                } else if radius < 18.0 {
                    3
                } else if radius > 42.0 || (x * 11 + z * 5) % 13 < 4 {
                    1
                } else if (x + z) % 3 == 0 {
                    0
                } else {
                    4
                };
                tiles[z * 60 + x] = tid;
            }
        }
        let map = WorldMapData {
            width: 60,
            height: 60,
            tile_scale: 4.0,
            tiles,
            tile_id_to_name,
            entities: Vec::new(),
            seed: Some(1337),
            world_name: "OPENDST_V08_RAID_COOP".to_string(),
        };
        let sprites = vfs
            .clone()
            .map_or_else(SpriteLibrary::fallback, SpriteLibrary::new);
        Self {
            world_label: "V08_RAID_COOP".to_string(),
            world_span: 240.0,
            default_focus: (0.0, 0.0),
            terrain_vertices: build_terrain_mesh(&map),
            ground_textures,
            entities: Vec::new(),
            spatial: SpatialGrid2D::new(8.0),
            sprites,
            total_raw_entities: 0,
            query_buf: Vec::with_capacity(2048),
            procedural_sprites: vfs.is_none(),
            cave_mood: false,
            player_light_override: None,
            active_character_id: 0,
            active_wolfgang_form: 1,
            entity_anim_clocks: HashMap::new(),
            anim_clips_played: BTreeSet::new(),
            last_anim_time_sec: None,
            skeleton_cache: None,
            skeleton_evaluator: SkeletonEvaluator::new(),
            use_skeletons: false,
            player_equipment: (0, 0, 0),
            skeleton_layers_rendered: 0,
            paperdoll_swaps_active: 0,
            last_build_stats: SceneBuildStats::default(),
            lighting_override: None,
            hybrid_mode: false,
            hybrid_entries: HashMap::new(),
            hybrid_stats: HybridSceneStats::default(),
            active_season: Arc::from("autumn"),
        }
    }

    /// Generates the deterministic Stage 3 (`v07_world`) multi-biome continent scene using
    /// pure-Rust procedural biome terrain tiles (ZERO Klei `.tex` ground assets) and returns
    /// both the renderable [`WorldScene`] and the synchronized [`opendst_world::ServerMap`] for
    /// corner minimap fog-of-war rendering.
    pub fn build_v07_world_scene(
        seed: u64,
        width: u32,
        height: u32,
        dst_dir: Option<&Path>,
    ) -> (Self, opendst_world::ServerMap, (f32, f32)) {
        use opendst_world::worldgen::{generate_world, WorldGenConfig};
        use opendst_world::worldsim::world_tiles as wt;

        let w = width.max(16);
        let h = height.max(16);
        let config = WorldGenConfig::forest(seed, w, h);
        let generated = generate_world(&config);
        let (sx, sz) = generated.spawn;
        let mut server_map = generated.map;
        if let Some((tx, ty)) = server_map.world_to_tile(sx + 3.0, sz + 3.0) {
            server_map.set_tile(tx as i32, ty as i32, wt::FARMING_SOIL);
        }

        let mut tile_id_to_name = HashMap::new();
        for (name, id) in wt::world_tile_entries() {
            tile_id_to_name.entry(id).or_insert_with(|| name.to_string());
        }
        let world_map = WorldMapData {
            width: w,
            height: h,
            tile_scale: server_map.tile_scale(),
            tiles: server_map.tiles().to_vec(),
            tile_id_to_name,
            entities: Vec::new(),
            seed: Some(seed),
            world_name: format!("V07_CONTINENT_{seed}"),
        };

        let installation = dst_dir
            .and_then(|path| DstInstallation::from_root(path).ok())
            .or_else(|| if dst_dir.is_none() { DstInstallation::discover().ok() } else { None });
        let vfs = installation
            .and_then(|install| VirtualFs::open(install).ok())
            .map(Arc::new);
        let sprites = vfs
            .clone()
            .map_or_else(SpriteLibrary::fallback, SpriteLibrary::new);
        let skeleton_cache = vfs.clone().map(SkeletonCache::new);
        let ground_textures = vfs
            .as_ref()
            .map_or_else(fallback_ground_textures, |fs| load_ground_textures(fs));
        let terrain_vertices = build_blended_terrain_mesh(&world_map).into_combined_vertices();
        let world_span = (w.max(h) as f32) * server_map.tile_scale();

        let scene = Self {
            world_label: format!("V07_WORLD_{seed}"),
            world_span,
            default_focus: (sx, sz),
            terrain_vertices,
            ground_textures,
            entities: Vec::new(),
            spatial: SpatialGrid2D::new(8.0),
            sprites,
            total_raw_entities: 0,
            query_buf: Vec::with_capacity(2048),
            procedural_sprites: vfs.is_none(),
            cave_mood: false,
            player_light_override: None,
            active_character_id: 0,
            active_wolfgang_form: 1,
            entity_anim_clocks: HashMap::new(),
            anim_clips_played: BTreeSet::new(),
            last_anim_time_sec: None,
            skeleton_cache,
            skeleton_evaluator: SkeletonEvaluator::new(),
            use_skeletons: false,
            player_equipment: (0, 0, 0),
            skeleton_layers_rendered: 0,
            paperdoll_swaps_active: 0,
            last_build_stats: SceneBuildStats::default(),
            lighting_override: None,
            hybrid_mode: false,
            hybrid_entries: HashMap::new(),
            hybrid_stats: HybridSceneStats::default(),
            active_season: Arc::from("autumn"),
        };
        (scene, server_map, (sx, sz))
    }

    /// Builds the Stage 5 (`v09_caves_master`) forest sinkhole clearing scene using pure-Rust
    /// procedural ground textures (ZERO Klei `.tex` ground assets).
    pub fn build_v09_master_scene(dst_dir: Option<&Path>) -> Self {
        let installation = dst_dir
            .and_then(|path| DstInstallation::from_root(path).ok())
            .or_else(|| if dst_dir.is_none() { DstInstallation::discover().ok() } else { None });
        let vfs = installation
            .and_then(|install| VirtualFs::open(install).ok())
            .map(Arc::new);
        let ground_textures = fallback_ground_textures();
        let mut tiles = vec![0u16; 60 * 60];
        let mut tile_id_to_name = HashMap::new();
        tile_id_to_name.insert(0, "GRASS".to_string());
        tile_id_to_name.insert(1, "FOREST".to_string());
        tile_id_to_name.insert(2, "DIRT".to_string());
        tile_id_to_name.insert(3, "ROCKY".to_string());
        tile_id_to_name.insert(4, "SINKHOLE".to_string());
        for z in 0..60 {
            for x in 0..60 {
                let wx = (x as f32 - 30.0) * 4.0;
                let wz = (z as f32 - 30.0) * 4.0;
                let sinkhole_dist = (wx - 6.0).hypot(wz);
                let center_dist = wx.hypot(wz);
                let tid = if sinkhole_dist < 4.5 {
                    4
                } else if sinkhole_dist < 9.5 {
                    3
                } else if center_dist < 11.0 {
                    2
                } else if center_dist > 52.0 || (x * 13 + z * 7) % 11 < 4 {
                    1
                } else {
                    0
                };
                tiles[z * 60 + x] = tid;
            }
        }
        let map = WorldMapData {
            width: 60,
            height: 60,
            tile_scale: 4.0,
            tiles,
            tile_id_to_name,
            entities: Vec::new(),
            seed: Some(1337),
            world_name: "OPENDST_V09_MASTER_SINKHOLE".to_string(),
        };
        let sprites = vfs
            .clone()
            .map_or_else(SpriteLibrary::fallback, SpriteLibrary::new);
        Self {
            world_label: "V09_MASTER_SINKHOLE".to_string(),
            world_span: 240.0,
            default_focus: (2.5, 0.0),
            terrain_vertices: build_terrain_mesh(&map),
            ground_textures,
            entities: Vec::new(),
            spatial: SpatialGrid2D::new(8.0),
            sprites,
            total_raw_entities: 0,
            query_buf: Vec::with_capacity(2048),
            procedural_sprites: vfs.is_none(),
            cave_mood: false,
            player_light_override: None,
            active_character_id: 0,
            active_wolfgang_form: 1,
            entity_anim_clocks: HashMap::new(),
            anim_clips_played: BTreeSet::new(),
            last_anim_time_sec: None,
            skeleton_cache: None,
            skeleton_evaluator: SkeletonEvaluator::new(),
            use_skeletons: false,
            player_equipment: (0, 0, 0),
            skeleton_layers_rendered: 0,
            paperdoll_swaps_active: 0,
            last_build_stats: SceneBuildStats::default(),
            lighting_override: None,
            hybrid_mode: false,
            hybrid_entries: HashMap::new(),
            hybrid_stats: HybridSceneStats::default(),
            active_season: Arc::from("autumn"),
        }
    }

    /// Builds the Stage 5 (`v09_caves_under`) subterranean cave shard scene using official DST
    /// cave `GROUND` tile IDs (`CAVE=13`, `FUNGUS=14`, `SINKHOLE=15`, `UNDERROCK=16`, `MUD=17`,
    /// `FUNGUSRED=24`, `FUNGUSGREEN=25`) with pure-Rust procedural ground textures (ZERO Klei
    /// `.tex` ground assets) and subterranean darkness lighting mood.
    pub fn build_v09_caves_scene(dst_dir: Option<&Path>) -> Self {
        use opendst_sim::caves::cave_tiles;
        use opendst_sim::survival::Day1World;

        let installation = dst_dir
            .and_then(|path| DstInstallation::from_root(path).ok())
            .or_else(|| if dst_dir.is_none() { DstInstallation::discover().ok() } else { None });
        let vfs = installation
            .and_then(|install| VirtualFs::open(install).ok())
            .map(Arc::new);
        let ground_textures = fallback_ground_textures();
        let mut tiles = vec![cave_tiles::CAVE; 60 * 60];
        let mut tile_id_to_name = HashMap::new();
        for (name, id) in cave_tiles::v09_cave_tile_entries() {
            tile_id_to_name.insert(id, name.to_string());
        }
        for z in 0..60 {
            for x in 0..60 {
                let wx = (x as f32 - 30.0 + 0.5) * 4.0;
                let wz = (z as f32 - 30.0 + 0.5) * 4.0;
                tiles[z * 60 + x] = Day1World::cave_tile_at(wx, wz);
            }
        }
        let map = WorldMapData {
            width: 60,
            height: 60,
            tile_scale: 4.0,
            tiles,
            tile_id_to_name,
            entities: Vec::new(),
            seed: Some(1337),
            world_name: "OPENDST_V09_CAVES_UNDER".to_string(),
        };
        let sprites = vfs
            .clone()
            .map_or_else(SpriteLibrary::fallback, SpriteLibrary::new);
        Self {
            world_label: "V09_CAVES_UNDER".to_string(),
            world_span: 240.0,
            default_focus: (0.0, 0.0),
            terrain_vertices: build_terrain_mesh(&map),
            ground_textures,
            entities: Vec::new(),
            spatial: SpatialGrid2D::new(8.0),
            sprites,
            total_raw_entities: 0,
            query_buf: Vec::with_capacity(2048),
            procedural_sprites: vfs.is_none(),
            cave_mood: true,
            player_light_override: None,
            active_character_id: 0,
            active_wolfgang_form: 1,
            entity_anim_clocks: HashMap::new(),
            anim_clips_played: BTreeSet::new(),
            last_anim_time_sec: None,
            skeleton_cache: None,
            skeleton_evaluator: SkeletonEvaluator::new(),
            use_skeletons: false,
            player_equipment: (0, 0, 0),
            skeleton_layers_rendered: 0,
            paperdoll_swaps_active: 0,
            last_build_stats: SceneBuildStats::default(),
            lighting_override: None,
            hybrid_mode: false,
            hybrid_entries: HashMap::new(),
            hybrid_stats: HybridSceneStats::default(),
            active_season: Arc::from("autumn"),
        }
    }

    pub fn set_player_light(&mut self, light: Option<(f32, [f32; 3], f32)>) {
        self.player_light_override = light;
    }

    pub fn set_cave_mood(&mut self, cave_mood: bool) {
        self.cave_mood = cave_mood;
    }

    /// Applies an explicit dynamic lighting override (ambient, darkness veil, firelight halo, packed lights).
    /// Passing `None` restores legacy `TimeOfDay` behavior with zero darkness veil.
    pub fn set_lighting_override(
        &mut self,
        override_state: Option<(LightingState, Vec<PointLightGpu>)>,
    ) {
        self.lighting_override = override_state;
    }

    /// Updates visible entities and dynamic lighting from a 240Hz interpolated render frame.
    pub fn apply_interpolated_frame(
        &mut self,
        frame: &InterpolatedFrame,
        light_state: LightingState,
        packed_lights: PackedLights,
    ) {
        self.entities.clear();
        self.spatial = SpatialGrid2D::new(8.0);
        for ent in &frame.entities {
            let Some(raw_key) = prefab_name(ent.prefab_id) else { continue };
            let key = if ent.prefab_id == 1 {
                character_prefab_key(self.active_character_id)
            } else {
                raw_key
            };
            let spec = prefab_spec(key)
                .or_else(|| (ent.prefab_id == 1).then(|| prefab_spec("wilson")).flatten())
                .or_else(|| {
                    entity_skeleton_spec(key).map(|sk| crate::catalog::PrefabSpec {
                        key: sk.key,
                        build_zip: sk.build_zip,
                        extra_build_zip: None,
                        anim_zip: sk.bank_zips.first().copied().unwrap_or(sk.build_zip),
                        clip: "idle_loop",
                        symbol_override: None,
                        preferred_facing: 0x04,
                        scale: if sk.category == SkeletonCategory::Boss { 1.15 } else { 1.0 },
                        light: None,
                    })
                });
            let Some(spec) = spec else { continue };
            let idx = self.entities.len() as u32;
            let x = ent.pos[0];
            let z = ent.pos[2];
            let facing = if ent.facing_rad.cos() < 0.0 { 1u8 } else { 0u8 };
            let anim_clip_state = if ent.anim_speed > 0.25 && matches!(ent.prefab_id, 1 | 46 | 47 | 125) {
                "run"
            } else {
                "idle"
            };
            self.spatial.insert(idx, x, z, 1u64);
            self.entities.push(SceneEntity {
                entity_id: ent.entity_id as u32,
                prefab_key: spec.key,
                anim_clip_state,
                x,
                z,
                phase_offset: (ent.entity_id.wrapping_mul(2654435761) % 1000) as f32 * 0.005,
                facing,
                scale_mul: ent.scale,
                tint: ent.tint,
                light: None,
            });
            // Emit animated Klei campfire flame sprite inside any lit firepit ring.
            if spec.key == "firepit" {
                let is_lit = packed_lights.gpu_lights.iter().any(|l| {
                    let dx = l.pos_radius[0] - x;
                    let dz = l.pos_radius[2] - z;
                    dx * dx + dz * dz < 1.0
                });
                if is_lit {
                    if let Some(flame) = prefab_spec("campfire_fire") {
                        let fid = self.entities.len() as u32;
                        self.spatial.insert(fid, x, z + 0.03, 1u64);
                        self.entities.push(SceneEntity {
                            entity_id: (ent.entity_id as u32).wrapping_add(0x1000_0000),
                            prefab_key: flame.key,
                            anim_clip_state: "idle",
                            x,
                            z: z + 0.03,
                            phase_offset: 0.2,
                            facing: 0,
                            scale_mul: ent.scale * 0.96,
                            tint: [1.0; 4],
                            light: None,
                        });
                    }
                }
            }
        }
        self.total_raw_entities = self.entities.len();
        self.lighting_override = Some((light_state, packed_lights.gpu_lights));
    }

    /// Constructs a live hybrid [`WorldScene`] directly from `OfficialSimHost`'s
    /// `worldgen_main.lua`-generated `ServerMap` tile grid (zero fake demo terrain).
    pub fn from_hybrid_terrain(
        vfs: Arc<VirtualFs>,
        width: u32,
        height: u32,
        tile_scale: f32,
        tiles: Vec<u16>,
        spawn_xz: [f32; 2],
        world_label: String,
    ) -> Self {
        let map = build_world_map_from_hybrid_terrain(width, height, tile_scale, tiles, world_label.clone());
        let terrain_vertices = build_blended_terrain_mesh(&map).into_combined_vertices();
        let ground_textures = load_ground_textures(&vfs);
        let world_span = (map.width.max(map.height) as f32) * map.tile_scale;
        let fx = if spawn_xz[0].is_finite() { spawn_xz[0] } else { 0.0 };
        let fz = if spawn_xz[1].is_finite() { spawn_xz[1] } else { 0.0 };
        let sprites = SpriteLibrary::new(vfs.clone());
        let skeleton_cache = Some(SkeletonCache::new(vfs));
        Self {
            world_label,
            world_span,
            default_focus: (fx, fz),
            terrain_vertices,
            ground_textures,
            entities: Vec::new(),
            spatial: SpatialGrid2D::new(8.0),
            sprites,
            total_raw_entities: 0,
            query_buf: Vec::with_capacity(2048),
            procedural_sprites: false,
            cave_mood: false,
            player_light_override: None,
            active_character_id: 0,
            active_wolfgang_form: 0,
            entity_anim_clocks: HashMap::new(),
            anim_clips_played: BTreeSet::new(),
            last_anim_time_sec: None,
            skeleton_cache,
            skeleton_evaluator: SkeletonEvaluator::new(),
            use_skeletons: true,
            player_equipment: (0, 0, 0),
            skeleton_layers_rendered: 0,
            paperdoll_swaps_active: 0,
            last_build_stats: SceneBuildStats::default(),
            lighting_override: None,
            hybrid_mode: true,
            hybrid_entries: HashMap::new(),
            hybrid_stats: HybridSceneStats::default(),
            active_season: Arc::from("autumn"),
        }
    }

    /// Populates the live hybrid scene from an interpolated 240Hz frame and its side-channel
    /// [`HybridAnimMeta`] entries, preserving official Lua ambient light and season state.
    pub fn apply_hybrid_interpolated_frame(
        &mut self,
        frame: &InterpolatedFrame,
        light_state: LightingState,
        packed_lights: PackedLights,
    ) {
        self.entities.clear();
        self.hybrid_entries.clear();
        self.spatial = SpatialGrid2D::new(8.0);
        self.hybrid_mode = true;
        self.use_skeletons = true;
        self.active_season = Arc::clone(&frame.season);

        let effective_light =
            apply_hybrid_ambient(light_state, frame.ambient_light, &frame.season);
        let active_lights = packed_lights.active_count.min(16) as u32;

        // O(N) merge scan: both `frame.entities` and `frame.hybrid_meta` are sorted by entity_id.
        let mut meta_idx = 0usize;
        for ent in &frame.entities {
            while meta_idx < frame.hybrid_meta.len()
                && frame.hybrid_meta[meta_idx].entity_id < ent.entity_id
            {
                meta_idx += 1;
            }
            let meta = frame
                .hybrid_meta
                .get(meta_idx)
                .filter(|m| m.entity_id == ent.entity_id);

            let static_key = meta
                .and_then(|m| {
                    prefab_spec(&m.prefab)
                        .map(|s| s.key)
                        .or_else(|| entity_skeleton_spec(&m.prefab).map(|s| s.key))
                })
                .or_else(|| {
                    let raw = prefab_name(ent.prefab_id)?;
                    if ent.prefab_id == 1 {
                        let ck = character_prefab_key(self.active_character_id);
                        prefab_spec(ck).map(|s| s.key).or_else(|| prefab_spec("wilson").map(|s| s.key))
                    } else {
                        prefab_spec(raw)
                            .map(|s| s.key)
                            .or_else(|| entity_skeleton_spec(raw).map(|s| s.key))
                    }
                });

            let Some(prefab_key) = static_key.or_else(|| meta.map(|_| "unknown")) else {
                continue;
            };
            let idx = self.entities.len();
            let x = if ent.pos[0].is_finite() { ent.pos[0] } else { 0.0 };
            let z = if ent.pos[2].is_finite() { ent.pos[2] } else { 0.0 };
            let facing = if ent.facing_rad.cos() < 0.0 { 1u8 } else { 0u8 };
            let scale_mul = if let Some(m) = meta {
                hybrid_uniform_scale(1.0, m.scale_xyz)
            } else if ent.scale.is_finite() && ent.scale > 0.0 {
                ent.scale
            } else {
                1.0
            };
            let anim_clip_state = if let Some(m) = meta {
                if m.anim.contains("run") || m.anim.contains("walk") {
                    "run"
                } else {
                    "idle"
                }
            } else if ent.anim_speed > 0.25 && matches!(ent.prefab_id, 1 | 46 | 47 | 125) {
                "run"
            } else {
                "idle"
            };
            self.spatial.insert(idx as u32, x, z, 1u64);
            self.entities.push(SceneEntity {
                entity_id: ent.entity_id as u32,
                prefab_key,
                anim_clip_state,
                x,
                z,
                phase_offset: (ent.entity_id.wrapping_mul(2654435761) % 1000) as f32 * 0.005,
                facing,
                scale_mul,
                tint: ent.tint,
                light: None,
            });
            if let Some(m) = meta {
                self.hybrid_entries.insert(
                    idx,
                    ActiveHybridEntry {
                        meta: m.clone(),
                        facing_rad: ent.facing_rad,
                    },
                );
            }
        }
        self.total_raw_entities = self.entities.len();
        self.hybrid_stats.total_frame_entities = self.entities.len() as u32;
        self.hybrid_stats.dynamic_lights_active = active_lights;
        self.lighting_override = Some((effective_light, packed_lights.gpu_lights));
    }

    pub fn hybrid_stats(&self) -> HybridSceneStats {
        self.hybrid_stats
    }

    pub fn set_active_character(&mut self, character_id: u8, wolfgang_form: u8) {
        self.active_character_id = character_id.min(17);
        self.active_wolfgang_form = wolfgang_form.min(2);
    }

    pub fn enable_skeleton_rendering(&mut self) {
        self.use_skeletons = true;
    }

    pub fn set_player_equipment(&mut self, hand_item: u8, body_item: u8, head_item: u8) {
        self.player_equipment = (hand_item, body_item, head_item);
    }

    pub fn skeleton_layers_rendered(&self) -> u32 {
        self.skeleton_layers_rendered
    }

    pub fn last_build_stats(&self) -> SceneBuildStats {
        self.last_build_stats
    }

    pub fn paperdoll_swaps_active(&self) -> u32 {
        self.paperdoll_swaps_active
    }

    pub fn append_particle_batch(packet: &mut FrameRenderPacket, vertices: &[SpriteVertex]) {
        if vertices.is_empty() {
            return;
        }
        let vstart = packet.sprite_vertices.len() as u32;
        packet.sprite_vertices.extend_from_slice(vertices);
        packet.sprite_batches.push(SpriteBatch {
            texture_id: u32::MAX,
            vertex_start: vstart,
            vertex_count: vertices.len() as u32,
        });
    }

    pub fn anim_clips_played(&self) -> Vec<String> {
        self.anim_clips_played.iter().cloned().collect()
    }

    pub fn sync_from_net_entities(&mut self, entities: &BTreeMap<u32, QuantizedEntityNetState>) {
        self.entities.clear();
        self.spatial = SpatialGrid2D::new(8.0);
        for state in entities.values() {
            let Some(raw_key) = prefab_name(state.prefab_id) else { continue };
            let key = if state.prefab_id == 1 {
                character_prefab_key(self.active_character_id)
            } else {
                raw_key
            };
            let spec = prefab_spec(key)
                .or_else(|| (state.prefab_id == 1).then(|| prefab_spec("wilson")).flatten())
                .or_else(|| {
                    entity_skeleton_spec(key).map(|sk| crate::catalog::PrefabSpec {
                        key: sk.key,
                        build_zip: sk.build_zip,
                        extra_build_zip: None,
                        anim_zip: sk.bank_zips.first().copied().unwrap_or(sk.build_zip),
                        clip: "idle_loop",
                        symbol_override: None,
                        preferred_facing: 0x04,
                        scale: if sk.category == SkeletonCategory::Boss { 1.15 } else { 1.0 },
                        light: None,
                    })
                });
            let Some(spec) = spec else {
                continue;
            };
            let (x, z) = QuantizedEntityNetState::to_world_pos(state.x_q16, state.z_q16);
            let anim_state = state.sg_and_facing >> 2;
            let facing = state.sg_and_facing & 0x03;
            let phase_offset = (state.entity_id.wrapping_mul(2654435761) % 1000) as f32 * 0.01
                + facing as f32 * 0.001;
            let depleted = anim_state == 3 && matches!(key, "sapling" | "grass" | "berrybush" | "flower_cave");
            let is_fire = matches!(key, "campfire" | "firepit");
            let extinguished = anim_state == 7 && key == "campfire";
            let lit = is_fire && (4..=6).contains(&anim_state);
            let cooking = key == "cookpot" && anim_state == 5;
            let is_player = state.prefab_id == 1;
            let anim_clip_state = if is_player {
                match anim_state {
                    1 => "run",
                    2 => "chop",
                    3 => "mine",
                    4 => "work",
                    5 => "hit",
                    6 => "death",
                    7 | 9 => "sleep",
                    8 => "attack",
                    _ => "idle",
                }
            } else if cooking {
                "cook"
            } else if is_fire {
                "idle"
            } else if key == "abigail" {
                if anim_state == 2 || anim_state == 8 { "attack" } else { "idle" }
            } else if entity_skeleton_spec(key).is_some_and(|s| matches!(s.category, SkeletonCategory::Boss | SkeletonCategory::Mob))
                || matches!(key, "spider" | "pigman" | "hound" | "firehound" | "icehound" | "bat" | "worm" | "monkey")
            {
                match anim_state {
                    1 => "run",
                    2 | 8 => "attack",
                    5 => "hit",
                    6 => "death",
                    7 => "sleep",
                    _ => "idle",
                }
            } else {
                "idle"
            };
            let render_key = if extinguished { "ash" } else { spec.key };
            let tint = if key == "ghost_player" {
                [0.76, 0.92, 1.0, 0.68]
            } else if key == "abigail" {
                [0.88, 0.84, 1.0, 0.84]
            } else if key == "deerclops" && (state.hp_pct <= 50 || anim_state == 2) {
                [0.86, 0.96, 1.18, 1.0]
            } else if key == "firehound" {
                [1.18, 0.86, 0.72, 1.0]
            } else if key == "icehound" {
                [0.80, 0.96, 1.16, 1.0]
            } else if key == "cave_exit" && (4..=6).contains(&anim_state) {
                [0.86, 0.96, 1.15, 1.0]
            } else if key == "flower_cave" && (4..=6).contains(&anim_state) {
                [1.15, 1.18, 0.84, 1.0]
            } else if key == "ground_lantern" {
                [1.25, 1.12, 0.68, 1.0]
            } else if key == "quake_falling_debris" {
                [1.10, 0.76, 0.56, 1.0]
            } else if lit {
                [1.3, 0.72, 0.34, 1.0]
            } else if cooking {
                [1.22, 0.92, 0.56, 1.0]
            } else if extinguished || depleted {
                [0.42, 0.39, 0.34, 1.0]
            } else if self.procedural_sprites {
                fallback_prefab_tint(key)
            } else {
                [1.0; 4]
            };
            let scale_mul = if depleted {
                0.62
            } else if extinguished {
                0.78
            } else if is_player && self.active_character_id == 2 {
                match self.active_wolfgang_form {
                    2 => 1.16,
                    0 => 0.90,
                    _ => 1.0,
                }
            } else if key == "deerclops" && state.hp_pct <= 50 {
                1.14
            } else if key == "deerclops" || key == "bearger" {
                1.08
            } else if matches!(key, "dragonfly" | "moose" | "antlion" | "beequeen" | "minotaur" | "klaus" | "toadstool") {
                1.15
            } else if key == "cave_entrance" || key == "cave_exit" {
                1.12
            } else {
                1.0
            };
            let light = if is_player {
                self.player_light_override
            } else if lit {
                let frac = (state.hp_pct as f32 / 100.0).clamp(0.15, 1.0);
                let base_radius = if key == "firepit" { 13.5 } else { 11.0 };
                Some((base_radius + frac * 4.5, [1.0, 0.54, 0.22], 0.48 + frac * 0.48))
            } else if cooking {
                Some((6.5, [1.0, 0.62, 0.24], 0.55))
            } else if key == "cave_exit" && (4..=6).contains(&anim_state) {
                // Visible cool-blue sinkhole daylight cone pouring down around cave_exit
                Some((9.5, [0.58, 0.78, 1.0], 1.05))
            } else if key == "flower_cave" && (4..=6).contains(&anim_state) {
                Some((6.5, [0.70, 0.90, 0.46], 0.80))
            } else if key == "ground_lantern" {
                Some((10.5, [1.0, 0.82, 0.40], 1.15))
            } else if key == "worm" && (4..=6).contains(&anim_state) {
                Some((7.0, [0.96, 0.95, 0.52], 1.0))
            } else if key == "lightbulb" {
                Some((5.0, [0.86, 0.96, 0.58], 0.85))
            } else if key == "wormlight" {
                Some((6.5, [0.95, 0.96, 0.58], 1.05))
            } else if key == "ghost_player" {
                Some((5.5, [0.68, 0.88, 1.0], 0.55))
            } else if key == "abigail" {
                Some((7.5, [0.78, 0.72, 1.0], 0.90))
            } else if key == "researchlab2" {
                Some((6.5, [0.48, 0.86, 1.0], 0.55))
            } else if key == "researchlab4" {
                Some((7.0, [0.74, 0.48, 1.0], 0.65))
            } else if key == "firehound" {
                Some((5.5, [1.0, 0.42, 0.16], 0.65))
            } else if key == "icehound" {
                Some((5.5, [0.46, 0.84, 1.0], 0.60))
            } else if key == "deerclops" {
                Some((9.5, [0.58, 0.86, 1.0], 0.72))
            } else if key == "resurrectionstone" {
                Some((6.5, [0.62, 0.80, 1.0], 0.55))
            } else {
                spec.light
            };
            let index = self.entities.len() as u32;
            let is_major = matches!(
                key,
                "wilson" | "willow" | "wolfgang" | "wendy" | "wx78" | "wickerbottom"
                    | "ghost_player" | "abigail" | "evergreen" | "campfire" | "firepit" | "rock1"
                    | "researchlab" | "researchlab2" | "researchlab4" | "tent"
                    | "cookpot" | "spiderden" | "pighouse"
                    | "spider" | "pigman" | "hound" | "firehound" | "icehound"
                    | "deerclops" | "bearger" | "resurrectionstone"
                    | "treasurechest" | "icebox" | "farm_plot"
                    | "cave_entrance" | "cave_exit" | "flower_cave" | "batcave"
                    | "cavein_boulder" | "bat" | "worm" | "monkey"
                    | "ground_lantern" | "quake_falling_debris"
            ) || entity_skeleton_spec(key).is_some();
            self.spatial.insert(index, x, z, if is_major { 1 } else { 2 });
            self.entities.push(SceneEntity {
                entity_id: state.entity_id,
                prefab_key: render_key,
                anim_clip_state,
                x,
                z,
                phase_offset,
                facing,
                scale_mul,
                tint,
                light,
            });
            if key == "farm_plot" && (4..=6).contains(&anim_state) {
                let sprout_scale = match anim_state {
                    4 => 0.58,
                    5 => 0.90,
                    _ => 1.18,
                };
                let sprout_tint = match anim_state {
                    4 => [0.56, 0.86, 0.34, 1.0],
                    5 => [0.34, 0.94, 0.36, 1.0],
                    _ => [0.98, 0.62, 0.16, 1.0],
                };
                if let Some(crop_spec) = prefab_spec("carrot") {
                    let crop_index = self.entities.len() as u32;
                    self.spatial.insert(crop_index, x, z + 0.04, 1);
                    self.entities.push(SceneEntity {
                        entity_id: state.entity_id.wrapping_add(0x4000_0000),
                        prefab_key: crop_spec.key,
                        anim_clip_state: "idle",
                        x,
                        z: z + 0.04,
                        phase_offset: phase_offset + 0.15,
                        facing,
                        scale_mul: sprout_scale,
                        tint: sprout_tint,
                        light: None,
                    });
                }
            }
            if lit {
                if let Some(fire_spec) = prefab_spec("campfire_fire") {
                    let fire_index = self.entities.len() as u32;
                    self.spatial.insert(fire_index, x, z + 0.02, 1);
                    self.entities.push(SceneEntity {
                        entity_id: state.entity_id.wrapping_add(0x8000_0000),
                        prefab_key: fire_spec.key,
                        anim_clip_state: "idle",
                        x,
                        z: z + 0.02,
                        phase_offset: phase_offset + 0.2,
                        facing,
                        scale_mul: 0.95,
                        tint: [1.35, 0.86, 0.48, 0.96],
                        light: None,
                    });
                }
            }
        }
        self.total_raw_entities = entities.len();
    }

    pub fn build_showcase_scene(vfs: Arc<VirtualFs>) -> Self {
        let w = 28u32;
        let h = 28u32;
        let mut tiles = vec![1u16; (w * h) as usize];
        let mut tile_id_to_name = HashMap::new();
        tile_id_to_name.insert(1, "GRASS".to_string());
        tile_id_to_name.insert(2, "FOREST".to_string());
        tile_id_to_name.insert(3, "WOODFLOOR".to_string());
        tile_id_to_name.insert(4, "ROAD".to_string());
        tile_id_to_name.insert(5, "SAVANNA".to_string());
        tile_id_to_name.insert(6, "OCEAN_COASTAL".to_string());

        for gy in 0..h {
            for gx in 0..w {
                let dx = gx as f32 - 14.0;
                let dz = gy as f32 - 14.0;
                let dist = dx.hypot(dz);
                let tid = if dist > 12.2 {
                    6 // coastal ocean ring
                } else if dx.abs() <= 2.2 && dz.abs() <= 2.2 {
                    3 // cozy woodfloor camp center
                } else if (dx - dz).abs() < 1.1 && dist < 11.0 {
                    4 // cobblestone road
                } else if dx < -3.0 && dz < 2.0 {
                    2 // forest
                } else if dx > 3.5 && dz > 1.5 {
                    5 // savanna
                } else {
                    1 // grass
                };
                tiles[(gy * w + gx) as usize] = tid;
            }
        }

        let placements: &[(&str, f32, f32)] = &[
            ("firepit", 0.0, 0.0),
            ("wilson", -2.4, 1.4),
            ("pigman", 2.8, 1.2),
            ("chester", -0.6, 2.8),
            ("beefalo", 6.2, -3.2),
            ("researchlab2", -4.2, -3.5),
            ("cookpot", 3.6, -2.6),
            ("icebox", 5.6, -2.0),
            ("tent", -6.8, -1.2),
            ("pighouse", 8.8, -5.4),
            ("multiplayer_portal", -0.4, -8.5),
            ("evergreen", -9.5, -6.8),
            ("evergreen", -11.0, -3.0),
            ("evergreen", -8.6, 4.6),
            ("evergreen", 9.6, 1.4),
            ("evergreen_sparse", -11.6, 1.8),
            ("evergreen_sparse", 11.2, -1.8),
            ("deciduoustree", 4.8, -7.2),
            ("deciduoustree", -6.5, -7.5),
            ("twiggytree", -8.2, -8.8),
            ("berrybush", -5.2, 4.2),
            ("berrybush2", -3.4, 5.4),
            ("berrybush_juicy", 4.2, 4.8),
            ("sapling", 6.8, 0.4),
            ("sapling", -7.2, 1.6),
            ("grass", 7.8, 3.8),
            ("grass", 9.0, 4.6),
            ("grass", 6.6, 5.0),
            ("flower", -2.0, 4.6),
            ("flower", 1.8, 4.4),
            ("rock1", -9.8, 6.2),
            ("rock2", 10.4, 5.8),
            ("moonglass", -3.6, -7.2),
            ("fireflies", -4.8, 2.2),
            ("fireflies", 4.4, 2.6),
            ("wormhole", 9.5, -8.2),
        ];

        let entities = placements
            .iter()
            .map(|(p, x, z)| WorldEntityRecord { prefab: (*p).to_string(), x: *x, y: 0.0, z: *z })
            .collect();

        let map = WorldMapData {
            width: w,
            height: h,
            tile_scale: 4.0,
            tiles,
            tile_id_to_name,
            entities,
            seed: Some(20261224),
            world_name: "OPENDST_CAMP_SHOWCASE".to_string(),
        };

        let mut scene = Self::load_from_world_map(vfs, map, "OPENDST_SHOWCASE".to_string());
        scene.default_focus = (0.0, 0.5);
        scene
    }

    pub fn terrain_vertices(&self) -> &[TerrainVertex] {
        &self.terrain_vertices
    }

    pub fn take_ground_textures(&mut self) -> Vec<TextureUpload> {
        std::mem::take(&mut self.ground_textures)
    }

    pub fn drain_pending_sprite_textures(&mut self) -> Vec<TextureUpload> {
        let mut uploads = self.sprites.drain_pending_textures();
        if let Some(ref mut skel) = self.skeleton_cache {
            uploads.extend(skel.drain_pending_textures());
        }
        uploads
    }

    pub fn drain_evicted_sprite_textures(&mut self) -> Vec<u32> {
        self.skeleton_cache
            .as_mut()
            .map(SkeletonCache::drain_evicted_textures)
            .unwrap_or_default()
    }

    pub fn total_entity_count(&self) -> usize {
        self.total_raw_entities.max(self.entities.len())
    }

    /// Screen-space world entity picker (excluding `exclude_guid`, typically local player)
    /// projecting live entities with `camera.view_proj` and picking the closest frontmost match.
    pub fn pick_world_entity_at_screen(
        &self,
        mx: f32,
        my: f32,
        vp_w: f32,
        vp_h: f32,
        camera: &DstCamera,
        exclude_guid: Option<u32>,
    ) -> Option<u32> {
        if !(mx.is_finite() && my.is_finite() && vp_w > 1.0 && vp_h > 1.0) {
            return None;
        }
        let vp = camera.view_proj(vp_w / vp_h);
        let eye = camera.eye_position();
        let mut best: Option<(f32, f32, u32)> = None;
        for (idx, ent) in self.entities.iter().enumerate() {
            if exclude_guid == Some(ent.entity_id) {
                continue;
            }
            // Skip ground/FX layers that aren't normally clickable world objects.
            if let Some(h) = self.hybrid_entries.get(&idx) {
                if h.meta.anim.trim().is_empty() && h.meta.build.trim().is_empty() {
                    continue;
                }
            }
            let base = glam::Vec4::new(ent.x, 0.0, ent.z, 1.0);
            let top = glam::Vec4::new(ent.x, (2.4 * ent.scale_mul).clamp(1.2, 5.5), ent.z, 1.0);
            let cb = vp * base;
            let ct = vp * top;
            if cb.w <= 0.1 || ct.w <= 0.1 {
                continue;
            }
            let bx = (cb.x / cb.w * 0.5 + 0.5) * vp_w;
            let by = (0.5 - cb.y / cb.w * 0.5) * vp_h;
            let ty = (0.5 - ct.y / ct.w * 0.5) * vp_h;
            let h_px = (by - ty).abs().clamp(28.0, 220.0);
            let half_w = (h_px * 0.38).clamp(16.0, 96.0);
            let y_min = by.min(ty) - 6.0;
            let y_max = by.max(ty) + 8.0;
            if mx >= bx - half_w && mx <= bx + half_w && my >= y_min && my <= y_max {
                let cy = (y_min + y_max) * 0.5;
                let screen_d2 = (mx - bx).powi(2) + (my - cy).powi(2);
                let cam_d2 = (ent.x - eye.x).powi(2) + (ent.z - eye.z).powi(2);
                let better = match best {
                    None => true,
                    Some((b_cam_d2, b_scr_d2, _)) => {
                        cam_d2 + 4.0 < b_cam_d2 || ((cam_d2 - b_cam_d2).abs() <= 4.0 && screen_d2 < b_scr_d2)
                    }
                };
                if better {
                    best = Some((cam_d2, screen_d2, ent.entity_id));
                }
            }
        }
        best.map(|(_, _, id)| id)
    }

    pub fn build_frame_packet(
        &mut self,
        camera: &DstCamera,
        aspect: f32,
        time_of_day: TimeOfDay,
        anim_time_sec: f32,
        mode: CameraMode,
    ) -> FrameRenderPacket {
        let (mut ambient_rgb, _sun_rgb, mut sun_dir, mut shadow_alpha, mut clear_color) =
            time_of_day.lighting_params();
        let mut darkness_veil = 0.0f32;
        let mut fire_halo_strength = 0.0f32;
        if let Some((ref ls, _)) = self.lighting_override {
            ambient_rgb = ls.ambient_rgb;
            sun_dir = ls.sun_dir;
            shadow_alpha = ls.shadow_alpha;
            clear_color = ls.clear_rgb;
            darkness_veil = ls.darkness_veil;
            fire_halo_strength = ls.fire_halo_strength;
        } else if self.cave_mood {
            ambient_rgb = [0.16, 0.19, 0.27];
            shadow_alpha = 0.26;
            clear_color = [0.015, 0.02, 0.035];
        }
        let eye = camera.eye_position();
        let cam_right = camera.camera_right();
        let cam_forward = (Vec3::new(camera.target_x, 0.0, camera.target_z) - eye).normalize_or_zero();

        // Spatial grid radius cull around camera target
        let mut radius = camera.visible_radius();
        let (must_tags, max_visible) = match mode {
            CameraMode::Overview => {
                radius = radius.min(480.0);
                (1u64, 1800usize)
            }
            CameraMode::Base => (0u64, 2400usize),
            CameraMode::Showcase => (0u64, 512usize),
        };
        self.spatial.query_radius_into(camera.target_x, camera.target_z, radius, must_tags, 0, &mut self.query_buf);

        // Sort by (layer, sort_order, -depth) so hybrid layer/sort_order control draw order
        // while preserving back-to-front painter's blending within the same layer bucket.
        let mut visible: Vec<(i32, i32, f32, usize)> = self
            .query_buf
            .iter()
            .filter_map(|&id| {
                let idx = id as usize;
                let ent = self.entities.get(idx)?;
                let depth = Vec3::new(ent.x - eye.x, 0.0, ent.z - eye.z).dot(cam_forward);
                if depth < -4.0 {
                    return None;
                }
                let (layer, sort_order) = self
                    .hybrid_entries
                    .get(&idx)
                    .map(|e| (e.meta.layer, e.meta.sort_order))
                    .unwrap_or((0, 0));
                Some((layer, sort_order, depth, idx))
            })
            .collect();

        if visible.len() > max_visible {
            visible.sort_by(|a, b| a.2.total_cmp(&b.2));
            visible.truncate(max_visible);
        }
        visible.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)).then_with(|| b.2.total_cmp(&a.2)));

        // Use pre-packed dynamic lights when an interpolated lighting override is active.
        let point_lights: Vec<PointLightGpu> = if let Some((_, ref override_lights)) = self.lighting_override {
            override_lights.iter().copied().take(16).collect()
        } else {
            let mut light_candidates: Vec<(f32, PointLightGpu)> = Vec::new();
            for &(_, _, _, idx) in &visible {
                let ent = &self.entities[idx];
                if let Some((rad, col, base_intensity)) = ent.light {
                    let d2 = (ent.x - camera.target_x).powi(2) + (ent.z - camera.target_z).powi(2);
                    let flicker = 1.0 + 0.08 * (anim_time_sec * 7.5 + ent.phase_offset).sin();
                    light_candidates.push((
                        d2,
                        PointLightGpu {
                            pos_radius: [ent.x, 1.5, ent.z, rad],
                            color_intensity: [col[0], col[1], col[2], base_intensity * flicker],
                        },
                    ));
                }
            }
            light_candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
            light_candidates.into_iter().take(16).map(|(_, l)| l).collect()
        };

        // Sun shadow shear vector onto ground plane (y = 0.025)
        let sy = sun_dir[1].abs().max(0.35);
        let proj_x = -sun_dir[0] / sy;
        let proj_z = -sun_dir[2] / sy;

        let mut shadow_vertices = Vec::with_capacity(visible.len() * 36);
        let mut sprite_vertices = Vec::with_capacity(visible.len() * 96);
        let mut sprite_batches: Vec<SpriteBatch> = Vec::with_capacity(256);

        let dt_sec = match self.last_anim_time_sec {
            Some(prev) if anim_time_sec >= prev => (anim_time_sec - prev).min(0.25),
            _ => 1.0 / 30.0,
        };
        self.last_anim_time_sec = Some(anim_time_sec);

        // Prioritize nearest eligible entities for skeletal evaluation while preserving
        // back-to-front painter's order for alpha blending.
        let mut skeleton_allowed: std::collections::HashSet<usize> =
            std::collections::HashSet::new();
        if self.use_skeletons && self.skeleton_cache.is_some() {
            let mut candidates: Vec<(f32, usize)> = Vec::new();
            for &(_, _, _, idx) in &visible {
                let ent = &self.entities[idx];
                let dx = ent.x - camera.target_x;
                let dz = ent.z - camera.target_z;
                let dist_sq = dx * dx + dz * dz;
                if self.hybrid_mode && self.hybrid_entries.contains_key(&idx) {
                    let lod_limit_sq = entity_skeleton_spec(ent.prefab_key)
                        .map(|spec| match spec.category {
                            SkeletonCategory::Character | SkeletonCategory::Boss => {
                                SKELETON_LOD_DIST_SQ_HERO
                            }
                            SkeletonCategory::Mob | SkeletonCategory::Boat => {
                                SKELETON_LOD_DIST_SQ_MOB
                            }
                            SkeletonCategory::Structure => SKELETON_LOD_DIST_SQ_STRUCTURE,
                        })
                        .unwrap_or(SKELETON_LOD_DIST_SQ_MOB);
                    if dist_sq <= lod_limit_sq {
                        candidates.push((dist_sq, idx));
                    }
                    continue;
                }
                if let Some(spec) = entity_skeleton_spec(ent.prefab_key) {
                    let lod_limit_sq = match spec.category {
                        SkeletonCategory::Character | SkeletonCategory::Boss => {
                            SKELETON_LOD_DIST_SQ_HERO
                        }
                        SkeletonCategory::Mob | SkeletonCategory::Boat => SKELETON_LOD_DIST_SQ_MOB,
                        SkeletonCategory::Structure => SKELETON_LOD_DIST_SQ_STRUCTURE,
                    };
                    if dist_sq <= lod_limit_sq {
                        candidates.push((dist_sq, idx));
                    }
                }
            }
            if candidates.len() > MAX_SKELETON_ENTITIES_PER_FRAME {
                candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
                candidates.truncate(MAX_SKELETON_ENTITIES_PER_FRAME);
            }
            for (_, idx) in candidates {
                skeleton_allowed.insert(idx);
            }
        }

        let mut rendered_count = 0usize;
        let mut skeleton_quads_emitted = 0usize;
        let mut skeleton_entities_emitted = 0usize;
        let empty_overrides = SymbolOverrideMap::new();
        self.skeleton_layers_rendered = 0;
        self.paperdoll_swaps_active = 0;
        self.last_build_stats = SceneBuildStats::default();
        self.hybrid_stats.skeleton_rendered_entities = 0;
        self.hybrid_stats.sprite_fallback_entities = 0;
        self.hybrid_stats.override_swaps_applied = 0;
        for &(_, _, _, idx) in &visible {
            let ent = self.entities[idx].clone();
            if self.hybrid_mode && self.use_skeletons && skeleton_allowed.contains(&idx) {
                if let Some(entry) = self.hybrid_entries.get(&idx) {
                    if entry.meta.anim.trim().is_empty() {
                        continue;
                    }
                    let within_budget = skeleton_entities_emitted < MAX_SKELETON_ENTITIES_PER_FRAME
                        && skeleton_quads_emitted < MAX_SKELETON_QUAD_BUDGET;
                    if within_budget {
                        let facing = facing_dir_from_rad(entry.facing_rad);
                        let tint = tint_with_add_colour(ent.tint, entry.meta.add_colour);
                        let live_res = self.skeleton_cache.as_mut().and_then(|cache| {
                            cache.eval_live_anim(
                                &self.skeleton_evaluator,
                                &entry.meta.prefab,
                                &entry.meta.bank,
                                &entry.meta.build,
                                entry.meta.skin_build.as_deref(),
                                &entry.meta.anim,
                                entry.meta.anim_time_sec,
                                entry.meta.looping,
                                facing,
                                &entry.meta.override_symbols,
                                &entry.meta.hidden_symbols,
                                &entry.meta.hidden_layers,
                                tint,
                            )
                        });
                        if let Some((evaluated, swaps)) = live_res {
                            let layer_count = evaluated.layers.len();
                            if layer_count > 0
                                && skeleton_quads_emitted.saturating_add(layer_count)
                                    <= MAX_SKELETON_QUAD_BUDGET
                            {
                                let scale = ANIM_PIXEL_TO_WU * ent.scale_mul;
                                rendered_count += 1;
                                skeleton_entities_emitted += 1;
                                skeleton_quads_emitted =
                                    skeleton_quads_emitted.saturating_add(layer_count);
                                self.skeleton_layers_rendered = self
                                    .skeleton_layers_rendered
                                    .saturating_add(layer_count as u32);
                                self.last_build_stats.skeleton_layers_rendered =
                                    self.skeleton_layers_rendered;
                                self.hybrid_stats.skeleton_rendered_entities = self
                                    .hybrid_stats
                                    .skeleton_rendered_entities
                                    .saturating_add(1);
                                self.hybrid_stats.override_swaps_applied = self
                                    .hybrid_stats
                                    .override_swaps_applied
                                    .saturating_add(swaps);
                                self.paperdoll_swaps_active =
                                    self.paperdoll_swaps_active.max(swaps);
                                self.anim_clips_played
                                    .insert(entry.meta.anim.to_string());
                                emit_directional_shadow(
                                    &mut shadow_vertices,
                                    ent.x,
                                    ent.z,
                                    (evaluated.bounds.width() * scale * 0.45).clamp(0.45, 2.2),
                                    (evaluated.bounds.height() * scale).clamp(0.6, 5.5),
                                    proj_x,
                                    proj_z,
                                    shadow_alpha,
                                );
                                emit_sprite_vertices(
                                    Vec3::new(ent.x, 0.0, ent.z),
                                    cam_right,
                                    Vec3::Y,
                                    scale,
                                    [1.0, 1.0, 1.0, 1.0],
                                    &evaluated.layers,
                                    &mut sprite_vertices,
                                    &mut sprite_batches,
                                );
                                continue;
                            }
                        }
                    }
                }
            }
            if self.use_skeletons && self.skeleton_cache.is_some() && skeleton_allowed.contains(&idx)
            {
                let char_key_id = character_id_by_key(ent.prefab_key);
                let skel_spec = entity_skeleton_spec(ent.prefab_key);
                if let Some(spec) = skel_spec {
                    let within_budget = skeleton_entities_emitted < MAX_SKELETON_ENTITIES_PER_FRAME
                        && skeleton_quads_emitted < MAX_SKELETON_QUAD_BUDGET;
                    if within_budget {
                        let sg_code = SgAnimState::from_state_name(ent.anim_clip_state) as u8;
                        let facing = FacingDir::from_net_facing(ent.facing);
                        let is_player = char_key_id.is_some();
                        let skel_res = {
                            let cache = self.skeleton_cache.as_mut().unwrap();
                            if is_player {
                                let char_id =
                                    char_key_id.unwrap_or_else(|| self.active_character_id.min(17));
                                let paperdoll = EquipmentPaperdollSpec::from_equipment(
                                    char_id,
                                    self.player_equipment.0,
                                    self.player_equipment.1,
                                    self.player_equipment.2,
                                );
                                let overrides = paperdoll.apply_equipment_swaps(cache);
                                let swap_count = overrides.len() as u32;
                                let pkg = cache.load_character_package(char_id).cloned();
                                pkg.and_then(|p| {
                                    self.skeleton_evaluator
                                        .evaluate_sg_state(
                                            cache,
                                            &p,
                                            sg_code,
                                            anim_time_sec + ent.phase_offset,
                                            facing,
                                            &overrides,
                                            ent.tint,
                                        )
                                        .map(|ev| (ev, swap_count))
                                })
                            } else {
                                let pkg = cache.load_entity_package(spec.key).cloned();
                                pkg.and_then(|p| {
                                    self.skeleton_evaluator
                                        .evaluate_sg_state(
                                            cache,
                                            &p,
                                            sg_code,
                                            anim_time_sec + ent.phase_offset,
                                            facing,
                                            &empty_overrides,
                                            ent.tint,
                                        )
                                        .map(|ev| (ev, 0u32))
                                })
                            }
                        };
                        if let Some((evaluated, swaps)) = skel_res {
                            let layer_count = evaluated.layers.len();
                            if layer_count > 0
                                && skeleton_quads_emitted.saturating_add(layer_count)
                                    <= MAX_SKELETON_QUAD_BUDGET
                            {
                                let scale = ANIM_PIXEL_TO_WU * ent.scale_mul;
                                rendered_count += 1;
                                skeleton_entities_emitted += 1;
                                skeleton_quads_emitted =
                                    skeleton_quads_emitted.saturating_add(layer_count);
                                self.skeleton_layers_rendered = self
                                    .skeleton_layers_rendered
                                    .saturating_add(layer_count as u32);
                                self.last_build_stats.skeleton_layers_rendered =
                                    self.skeleton_layers_rendered;
                                match spec.category {
                                    SkeletonCategory::Boss => {
                                        self.last_build_stats.boss_skeletons_rendered =
                                            self.last_build_stats.boss_skeletons_rendered.saturating_add(1);
                                    }
                                    SkeletonCategory::Mob => {
                                        self.last_build_stats.mob_skeletons_rendered =
                                            self.last_build_stats.mob_skeletons_rendered.saturating_add(1);
                                    }
                                    SkeletonCategory::Structure => {
                                        self.last_build_stats.structure_skeletons_rendered =
                                            self.last_build_stats.structure_skeletons_rendered.saturating_add(1);
                                    }
                                    SkeletonCategory::Character | SkeletonCategory::Boat => {}
                                }
                                self.paperdoll_swaps_active =
                                    self.paperdoll_swaps_active.max(swaps);
                                self.anim_clips_played
                                    .insert(ent.anim_clip_state.to_string());
                                emit_directional_shadow(
                                    &mut shadow_vertices,
                                    ent.x,
                                    ent.z,
                                    (evaluated.bounds.width() * scale * 0.45).clamp(0.45, 2.2),
                                    (evaluated.bounds.height() * scale).clamp(0.6, 5.5),
                                    proj_x,
                                    proj_z,
                                    shadow_alpha,
                                );
                                emit_sprite_vertices(
                                    Vec3::new(ent.x, 0.0, ent.z),
                                    cam_right,
                                    Vec3::Y,
                                    scale,
                                    [1.0, 1.0, 1.0, 1.0],
                                    &evaluated.layers,
                                    &mut sprite_vertices,
                                    &mut sprite_batches,
                                );
                                continue;
                            }
                        }
                    }
                }
            }
            let Some(cached) = self.sprites.get_or_load_for_state(ent.prefab_key, ent.anim_clip_state) else {
                continue;
            };
            if cached.frames.is_empty() {
                continue;
            }
            let frame_count = cached.frames.len();
            let clip_fps = cached.fps;
            let mode = match ent.anim_clip_state {
                "sleep" => AnimPlaybackMode::OneShot,
                _ => AnimPlaybackMode::Loop,
            };
            let frame_idx = {
                let entry = self.entity_anim_clocks.entry(ent.entity_id).or_insert_with(|| {
                    let mut clk = AnimFrameClock::new(frame_count, clip_fps, mode);
                    clk.advance(ent.phase_offset);
                    (ent.anim_clip_state, clk)
                });
                if entry.0 != ent.anim_clip_state || entry.1.frame_count() != frame_count {
                    entry.0 = ent.anim_clip_state;
                    entry.1 = AnimFrameClock::new(frame_count, clip_fps, mode);
                }
                entry.1.advance(dt_sec);
                entry.1.current_frame() % frame_count
            };
            if matches!(
                ent.prefab_key,
                "wilson" | "willow" | "wolfgang" | "wendy" | "wx78" | "wickerbottom"
                    | "abigail" | "cookpot" | "spider"
            ) {
                self.anim_clips_played.insert(ent.anim_clip_state.to_string());
            }
            let eval_verts = &cached.frames[frame_idx];
            if eval_verts.is_empty() {
                continue;
            }

            let scale = ANIM_PIXEL_TO_WU * cached.spec.scale * ent.scale_mul;
            rendered_count += 1;
            if self.hybrid_mode {
                self.hybrid_stats.sprite_fallback_entities = self
                    .hybrid_stats
                    .sprite_fallback_entities
                    .saturating_add(1);
            }

            // Emit directional soft ground shadow (12-segment radial fan sheared along sun dir)
            if ent.prefab_key != "campfire_fire" && ent.prefab_key != "fireflies" {
                let h_wu = (cached.max_height_px * scale).clamp(0.4, 5.5);
                let r_wu = (cached.half_width_px * scale * 0.72).clamp(0.35, 2.2);
                emit_directional_shadow(
                    &mut shadow_vertices,
                    ent.x,
                    ent.z,
                    r_wu,
                    h_wu,
                    proj_x,
                    proj_z,
                    shadow_alpha,
                );
            }

            let tint = ent.tint;

            // Emit evaluated triangles grouped into contiguous texture_id batches
            let facing_scale = if ent.facing & 1 != 0 { -1.0 } else { 1.0 };
            for tri in eval_verts.chunks_exact(3) {
                let atlas_idx = tri[0].atlas_index as usize;
                let tex_id = *cached
                    .atlas_texture_ids
                    .get(atlas_idx)
                    .or_else(|| cached.atlas_texture_ids.first())
                    .unwrap_or(&0);
                let vstart = sprite_vertices.len() as u32;
                for v in tri {
                    let lx = v.x * scale * facing_scale;
                    let ly = v.y * scale;
                    let wx = ent.x + cam_right.x * lx;
                    let wy = ly;
                    let wz = ent.z + cam_right.z * lx;
                    sprite_vertices.push(SpriteVertex {
                        pos: [wx, wy, wz],
                        uv: [v.u, v.v],
                        color: tint,
                    });
                }
                if let Some(last) = sprite_batches.last_mut() {
                    if last.texture_id == tex_id && last.vertex_start + last.vertex_count == vstart {
                        last.vertex_count += 3;
                        continue;
                    }
                }
                sprite_batches.push(SpriteBatch {
                    texture_id: tex_id,
                    vertex_start: vstart,
                    vertex_count: 3,
                });
            }
        }

        if let Some(ref cache) = self.skeleton_cache {
            self.hybrid_stats.unique_builds_loaded = cache.build_count() as u32;
            self.hybrid_stats.unique_banks_loaded = cache.bank_count() as u32;
        }
        let vp = camera.view_proj(aspect);
        let veil_u32 = (darkness_veil.clamp(0.0, 1.0) * 1000.0).round() as u32;
        let halo_u32 = (fire_halo_strength.clamp(0.0, 1.0) * 1000.0).round() as u32;
        FrameRenderPacket {
            camera: CameraUniform {
                view_proj: vp.to_cols_array_2d(),
                camera_pos: [eye.x, eye.y, eye.z, 1.0],
                camera_right: [cam_right.x, cam_right.y, cam_right.z, 0.0],
                ambient_color: [ambient_rgb[0], ambient_rgb[1], ambient_rgb[2], anim_time_sec],
                sun_dir_shadow: [sun_dir[0], sun_dir[1], sun_dir[2], shadow_alpha],
                light_count_pad: [point_lights.len() as u32, 0, veil_u32, halo_u32],
            },
            clear_color,
            point_lights,
            shadow_vertices,
            sprite_vertices,
            sprite_batches,
            visible_entities: rendered_count,
            total_entities: self.total_entity_count(),
        }
    }
}

pub fn prefab_name(prefab_id: u16) -> Option<&'static str> {
    match prefab_id {
        1 => Some("wilson"),
        2 => Some("evergreen"),
        3 => Some("sapling"),
        4 => Some("grass"),
        5 => Some("flint"),
        6 => Some("berrybush"),
        7 => Some("campfire"),
        8 => Some("log"),
        9 => Some("twigs"),
        10 => Some("cutgrass"),
        11 => Some("berries"),
        12 => Some("pinecone"),
        13 => Some("axe"),
        14 => Some("rocks"),
        15 => Some("goldnugget"),
        16 => Some("pickaxe"),
        17 => Some("torch"),
        18 => Some("rope"),
        19 => Some("boards"),
        20 => Some("cutstone"),
        21 => Some("spear"),
        22 => Some("armorwood"),
        23 => Some("armorgrass"),
        24 => Some("meat"),
        25 => Some("cookedmeat"),
        26 => Some("monstermeat"),
        27 => Some("cookedmonstermeat"),
        28 => Some("berries_cooked"),
        29 => Some("silk"),
        30 => Some("spidergland"),
        31 => Some("charcoal"),
        32 => Some("meatballs"),
        33 => Some("meaty_stew"),
        34 => Some("ratatouille"),
        35 => Some("fistful_of_jam"),
        36 => Some("monsterlasagna"),
        37 => Some("wetgoop"),
        38 => Some("spoiled_food"),
        39 => Some("rock1"),
        40 => Some("researchlab"),
        41 => Some("firepit"),
        42 => Some("cookpot"),
        43 => Some("spiderden"),
        44 => Some("pighouse"),
        45 => Some("spider"),
        46 => Some("pigman"),
        47 => Some("hound"),
        48 => Some("winterhat"),
        49 => Some("beefalohat"),
        50 => Some("earmuffshat"),
        51 => Some("strawhat"),
        52 => Some("umbrella"),
        53 => Some("rainhat"),
        54 => Some("raincoat"),
        55 => Some("heatrock"),
        56 => Some("backpack"),
        57 => Some("seeds"),
        58 => Some("poop"),
        59 => Some("carrot"),
        60 => Some("carrot_cooked"),
        61 => Some("beefalowool"),
        62 => Some("pigskin"),
        63 => Some("treasurechest"),
        64 => Some("icebox"),
        65 => Some("farm_plot"),
        66 => Some("houndstooth"),
        67 => Some("deerclops_eyeball"),
        68 => Some("bearger_fur"),
        69 => Some("reviver"),
        70 => Some("redgem"),
        71 => Some("bluegem"),
        72 => Some("firehound"),
        73 => Some("icehound"),
        74 => Some("deerclops"),
        75 => Some("bearger"),
        76 => Some("resurrectionstone"),
        77 => Some("ghost_player"),
        78 => Some("lightbulb"),
        79 => Some("lantern"),
        80 => Some("minerhat"),
        81 => Some("batwing"),
        82 => Some("guano"),
        83 => Some("wormlight"),
        84 => Some("nitre"),
        85 => Some("marble"),
        86 => Some("cave_entrance"),
        87 => Some("cave_exit"),
        88 => Some("flower_cave"),
        89 => Some("batcave"),
        90 => Some("cavein_boulder"),
        91 => Some("bat"),
        92 => Some("worm"),
        93 => Some("monkey"),
        94 => Some("ground_lantern"),
        95 => Some("quake_falling_debris"),
        96 => Some("lighter"),
        97 => Some("abigail_flower"),
        98 => Some("gears"),
        99 => Some("book_horticulture"),
        100 => Some("transistor"),
        101 => Some("tophat"),
        102 => Some("footballhat"),
        103 => Some("hambat"),
        104 => Some("armormarble"),
        105 => Some("nightsword"),
        106 => Some("armorsanity"),
        107 => Some("panflute"),
        108 => Some("livinglog"),
        109 => Some("nightmarefuel"),
        110 => Some("papyrus"),
        111 => Some("cutreeds"),
        112 => Some("mandrake"),
        113 => Some("rabbit"),
        114 => Some("researchlab2"),
        115 => Some("researchlab4"),
        116 => Some("tent"),
        117 => Some("abigail"),
        118 => Some("dragonfly"),
        119 => Some("moose"),
        120 => Some("antlion"),
        121 => Some("beequeen"),
        122 => Some("minotaur"),
        123 => Some("klaus"),
        124 => Some("toadstool"),
        125 => Some("beefalo"),
        126 => Some("bunnyman"),
        127 => Some("knight"),
        128 => Some("tallbird"),
        129 => Some("walrus"),
        _ => None,
    }
}

pub fn character_prefab_key(character_id: u8) -> &'static str {
    match character_id {
        1 => "willow",
        2 => "wolfgang",
        3 => "wendy",
        4 => "wx78",
        5 => "wickerbottom",
        6 => "woodie",
        7 => "wes",
        8 => "waxwell",
        9 => "wathgrithr",
        10 => "webber",
        11 => "winona",
        12 => "warly",
        13 => "wortox",
        14 => "wormwood",
        15 => "wurt",
        16 => "walter",
        17 => "wanda",
        _ => "wilson",
    }
}

fn fallback_prefab_tint(key: &str) -> [f32; 4] {
    match key {
        "wilson" => [0.82, 0.24, 0.19, 1.0],
        "willow" => [0.96, 0.36, 0.16, 1.0],
        "wolfgang" => [0.92, 0.72, 0.24, 1.0],
        "wendy" => [0.76, 0.56, 0.88, 1.0],
        "wx78" => [0.44, 0.74, 0.86, 1.0],
        "wickerbottom" => [0.68, 0.62, 0.80, 1.0],
        "abigail" => [0.88, 0.84, 1.0, 0.84],
        "researchlab2" => [0.46, 0.84, 0.96, 1.0],
        "researchlab4" => [0.72, 0.44, 0.96, 1.0],
        "tent" => [0.86, 0.78, 0.62, 1.0],
        "lighter" => [0.98, 0.64, 0.22, 1.0],
        "abigail_flower" => [0.86, 0.68, 0.96, 1.0],
        "gears" | "transistor" => [0.78, 0.72, 0.44, 1.0],
        "book_horticulture" => [0.42, 0.72, 0.36, 1.0],
        "tophat" => [0.22, 0.22, 0.28, 1.0],
        "footballhat" => [0.76, 0.52, 0.28, 1.0],
        "hambat" => [0.86, 0.42, 0.36, 1.0],
        "armormarble" => [0.88, 0.90, 0.94, 1.0],
        "nightsword" | "armorsanity" | "nightmarefuel" => [0.46, 0.24, 0.76, 1.0],
        "panflute" | "cutreeds" => [0.66, 0.78, 0.42, 1.0],
        "livinglog" => [0.48, 0.32, 0.20, 1.0],
        "papyrus" => [0.92, 0.88, 0.72, 1.0],
        "mandrake" => [0.62, 0.84, 0.38, 1.0],
        "rabbit" => [0.88, 0.84, 0.78, 1.0],
        "evergreen" => [0.28, 0.47, 0.25, 1.0],
        "sapling" => [0.42, 0.67, 0.30, 1.0],
        "grass" => [0.70, 0.68, 0.34, 1.0],
        "flint" => [0.72, 0.75, 0.78, 1.0],
        "berrybush" => [0.38, 0.59, 0.28, 1.0],
        "campfire" | "firepit" => [0.95, 0.38, 0.12, 1.0],
        "log" | "boards" | "armorwood" => [0.48, 0.28, 0.14, 1.0],
        "twigs" | "rope" => [0.58, 0.39, 0.19, 1.0],
        "cutgrass" | "armorgrass" => [0.71, 0.69, 0.36, 1.0],
        "berries" | "berries_cooked" => [0.82, 0.12, 0.18, 1.0],
        "pinecone" => [0.52, 0.32, 0.15, 1.0],
        "axe" | "pickaxe" | "spear" => [0.72, 0.73, 0.76, 1.0],
        "rock1" | "rocks" | "cutstone" => [0.56, 0.57, 0.59, 1.0],
        "goldnugget" => [0.95, 0.78, 0.20, 1.0],
        "charcoal" => [0.22, 0.23, 0.25, 1.0],
        "researchlab" => [0.76, 0.66, 0.42, 1.0],
        "cookpot" => [0.34, 0.36, 0.40, 1.0],
        "spiderden" => [0.82, 0.80, 0.74, 1.0],
        "spider" => [0.20, 0.16, 0.24, 1.0],
        "pighouse" | "pigman" => [0.86, 0.62, 0.54, 1.0],
        "hound" => [0.45, 0.36, 0.32, 1.0],
        "monstermeat" | "cookedmonstermeat" | "monsterlasagna" => [0.58, 0.24, 0.52, 1.0],
        "meat" | "cookedmeat" | "meatballs" | "meaty_stew" => [0.80, 0.32, 0.22, 1.0],
        "silk" => [0.88, 0.88, 0.92, 1.0],
        "spidergland" => [0.42, 0.74, 0.46, 1.0],
        "winterhat" => [0.34, 0.58, 0.86, 1.0],
        "beefalohat" | "beefalowool" => [0.46, 0.34, 0.24, 1.0],
        "earmuffshat" => [0.88, 0.82, 0.78, 1.0],
        "strawhat" => [0.88, 0.78, 0.42, 1.0],
        "umbrella" => [0.86, 0.32, 0.36, 1.0],
        "rainhat" | "raincoat" => [0.92, 0.78, 0.24, 1.0],
        "heatrock" => [0.84, 0.56, 0.36, 1.0],
        "backpack" => [0.64, 0.48, 0.26, 1.0],
        "seeds" => [0.76, 0.72, 0.46, 1.0],
        "poop" => [0.42, 0.30, 0.16, 1.0],
        "carrot" | "carrot_cooked" => [0.95, 0.52, 0.16, 1.0],
        "pigskin" => [0.86, 0.58, 0.54, 1.0],
        "treasurechest" => [0.62, 0.42, 0.20, 1.0],
        "icebox" => [0.64, 0.78, 0.88, 1.0],
        "farm_plot" | "slow_farmplot" => [0.46, 0.32, 0.18, 1.0],
        "houndstooth" => [0.92, 0.90, 0.84, 1.0],
        "deerclops_eyeball" => [0.92, 0.96, 1.0, 1.0],
        "bearger_fur" => [0.36, 0.32, 0.30, 1.0],
        "reviver" => [0.92, 0.22, 0.28, 1.0],
        "redgem" => [0.96, 0.20, 0.22, 1.0],
        "bluegem" => [0.22, 0.60, 0.98, 1.0],
        "firehound" => [0.94, 0.34, 0.16, 1.0],
        "icehound" => [0.44, 0.82, 0.98, 1.0],
        "deerclops" => [0.82, 0.90, 0.96, 1.0],
        "bearger" => [0.34, 0.30, 0.28, 1.0],
        "dragonfly" => [0.92, 0.42, 0.18, 1.0],
        "moose" => [0.54, 0.62, 0.68, 1.0],
        "antlion" => [0.84, 0.62, 0.36, 1.0],
        "beequeen" => [0.94, 0.78, 0.24, 1.0],
        "minotaur" => [0.56, 0.48, 0.42, 1.0],
        "klaus" => [0.76, 0.28, 0.26, 1.0],
        "toadstool" => [0.56, 0.34, 0.68, 1.0],
        "beefalo" => [0.46, 0.34, 0.24, 1.0],
        "bunnyman" => [0.86, 0.80, 0.76, 1.0],
        "knight" => [0.68, 0.70, 0.74, 1.0],
        "tallbird" => [0.22, 0.22, 0.28, 1.0],
        "walrus" => [0.52, 0.56, 0.62, 1.0],
        "resurrectionstone" => [0.68, 0.72, 0.78, 1.0],
        "ghost_player" => [0.76, 0.92, 1.0, 0.68],
        "lightbulb" | "flower_cave" => [0.84, 0.96, 0.56, 1.0],
        "lantern" | "ground_lantern" => [1.0, 0.88, 0.46, 1.0],
        "minerhat" => [0.96, 0.90, 0.60, 1.0],
        "batwing" => [0.48, 0.28, 0.46, 1.0],
        "guano" => [0.86, 0.84, 0.78, 1.0],
        "wormlight" => [0.94, 0.95, 0.52, 1.0],
        "nitre" => [0.90, 0.88, 0.64, 1.0],
        "marble" => [0.90, 0.92, 0.94, 1.0],
        "cave_entrance" | "cave_exit" => [0.46, 0.52, 0.56, 1.0],
        "batcave" | "cavein_boulder" => [0.42, 0.40, 0.44, 1.0],
        "bat" => [0.36, 0.26, 0.44, 1.0],
        "worm" => [0.58, 0.28, 0.48, 1.0],
        "monkey" => [0.54, 0.40, 0.30, 1.0],
        "quake_falling_debris" => [0.76, 0.52, 0.38, 1.0],
        _ => [0.85, 0.85, 0.85, 1.0],
    }
}

fn emit_directional_shadow(
    out: &mut Vec<SpriteVertex>,
    cx: f32,
    cz: f32,
    radius: f32,
    height: f32,
    proj_x: f32,
    proj_z: f32,
    alpha: f32,
) {
    const SEG: usize = 12;
    let y = 0.025f32;
    let center_x = cx + proj_x * height * 0.35;
    let center_z = cz + proj_z * height * 0.35;
    let len = (proj_x.hypot(proj_z)).max(0.001);
    let dir_x = proj_x / len;
    let dir_z = proj_z / len;
    let perp_x = -dir_z;
    let perp_z = dir_x;
    let major = radius + height * 0.42 * len.min(1.6);
    let minor = radius * 0.85;

    let center_v = SpriteVertex {
        pos: [center_x, y, center_z],
        uv: [0.5, 0.5],
        color: [0.03, 0.04, 0.07, alpha],
    };
    for i in 0..SEG {
        let a0 = (i as f32 / SEG as f32) * std::f32::consts::TAU;
        let a1 = ((i + 1) as f32 / SEG as f32) * std::f32::consts::TAU;
        let p0x = center_x + dir_x * (a0.cos() * major) + perp_x * (a0.sin() * minor);
        let p0z = center_z + dir_z * (a0.cos() * major) + perp_z * (a0.sin() * minor);
        let p1x = center_x + dir_x * (a1.cos() * major) + perp_x * (a1.sin() * minor);
        let p1z = center_z + dir_z * (a1.cos() * major) + perp_z * (a1.sin() * minor);
        let edge_color = [0.03, 0.04, 0.07, 0.0];
        out.push(center_v);
        out.push(SpriteVertex { pos: [p0x, y, p0z], uv: [0.0, 0.0], color: edge_color });
        out.push(SpriteVertex { pos: [p1x, y, p1z], uv: [0.0, 0.0], color: edge_color });
    }
}

fn build_terrain_mesh(map: &WorldMapData) -> Vec<TerrainVertex> {
    let w = map.width as usize;
    let h = map.height as usize;
    let scale = map.tile_scale;
    let half_w = map.width as f32 * 0.5;
    let half_h = map.height as f32 * 0.5;
    let mut verts = Vec::with_capacity(w * h * 6);
    for gy in 0..h {
        let z0 = (gy as f32 - half_h) * scale;
        let z1 = z0 + scale;
        let v0 = z0 * 0.125;
        let v1 = z1 * 0.125;
        for gx in 0..w {
            let x0 = (gx as f32 - half_w) * scale;
            let x1 = x0 + scale;
            let u0 = x0 * 0.125;
            let u1 = x1 * 0.125;
            let tile_name = map.tile_name_at(gx as u32, gy as u32);
            let (color, tex_layer) = tile_visual(tile_name);
            let y = if color[3] > 0.5 { 0.0 } else { -0.06 };
            let tl = TerrainVertex { pos: [x0, y, z0], uv: [u0, v0], color, tex_layer };
            let tr = TerrainVertex { pos: [x1, y, z0], uv: [u1, v0], color, tex_layer };
            let bl = TerrainVertex { pos: [x0, y, z1], uv: [u0, v1], color, tex_layer };
            let br = TerrainVertex { pos: [x1, y, z1], uv: [u1, v1], color, tex_layer };
            verts.extend_from_slice(&[tl, bl, br, tl, br, tr]);
        }
    }
    verts
}

pub fn find_best_focus(map: &WorldMapData) -> (f32, f32) {
    // Score base landmarks (firepit/cookpot/researchlab/portal) to land directly inside the player's real base!
    let mut anchors: Vec<(f32, f32, f32)> = Vec::new();
    for e in &map.entities {
        let weight = match e.prefab.as_str() {
            "firepit" => 8.0,
            "cookpot" | "icebox" | "researchlab2" | "researchlab" | "tent" => 5.0,
            "multiplayer_portal" | "multiplayer_portal_moonrock" => 4.0,
            "pighouse" => 2.0,
            _ => 0.0,
        };
        if weight > 0.0 {
            anchors.push((e.x, e.z, weight));
        }
    }
    if !anchors.is_empty() {
        let mut best_score = -1.0f32;
        let mut best_pos = (anchors[0].0, anchors[0].1);
        for &(ax, az, _) in &anchors {
            let mut score = 0.0f32;
            for &(bx, bz, w) in &anchors {
                if (ax - bx).hypot(az - bz) <= 28.0 {
                    score += w;
                }
            }
            if score > best_score {
                best_score = score;
                best_pos = (ax, az);
            }
        }
        return best_pos;
    }

    // Fallback: average of land tile centers
    let mut sx = 0.0f64;
    let mut sz = 0.0f64;
    let mut count = 0usize;
    for gy in (0..map.height).step_by(4) {
        for gx in (0..map.width).step_by(4) {
            if tile_visual(map.tile_name_at(gx, gy)).0[3] > 0.5 {
                let (wx, wz) = map.tile_to_world(gx, gy);
                sx += wx as f64;
                sz += wz as f64;
                count += 1;
            }
        }
    }
    if count > 0 {
        ((sx / count as f64) as f32, (sz / count as f64) as f32)
    } else {
        (0.0, 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opendst_formats::save::parse_dst_save_bytes;
    use opendst_vfs::{discover_local_saves, DstInstallation};

    #[test]
    fn showcase_and_real_cluster_scene_build() {
        let Ok(install) = DstInstallation::discover() else {
            eprintln!("DST 未安装，跳过 scene 实机集成测试");
            return;
        };
        let vfs = Arc::new(VirtualFs::open(install).unwrap());
        let mut showcase = WorldScene::build_showcase_scene(vfs.clone());
        let mut cam = DstCamera::new(showcase.default_focus.0, showcase.default_focus.1);
        cam.set_mode_immediate(CameraMode::Showcase, showcase.default_focus, showcase.world_span);
        let pkt = showcase.build_frame_packet(&cam, 16.0 / 9.0, TimeOfDay::Dusk, 1.0, CameraMode::Showcase);
        let uploads = showcase.drain_pending_sprite_textures();
        assert!(pkt.visible_entities >= 15);
        assert!(!pkt.sprite_batches.is_empty());
        assert!(!pkt.shadow_vertices.is_empty());
        assert!(!pkt.point_lights.is_empty());
        assert!(uploads.len() >= 5, "expected >=5 real Klei sprite atlases, got {}", uploads.len());
        eprintln!("Showcase PASS: visible={}, batches={}, lights={}, atlases={}", pkt.visible_entities, pkt.sprite_batches.len(), pkt.point_lights.len(), uploads.len());

        let saves = discover_local_saves();
        if let Some(save_path) = saves.iter().find_map(|s| s.master_save.as_ref()) {
            let bytes = std::fs::read(save_path).unwrap();
            let map = parse_dst_save_bytes(&bytes).unwrap();
            let expected_terrain = (map.width * map.height * 6) as usize;
            let mut real_scene = WorldScene::load_from_world_map(vfs, map, "CLUSTER_REAL".into());
            assert_eq!(real_scene.terrain_vertices().len(), expected_terrain);
            let mut rcam = DstCamera::new(real_scene.default_focus.0, real_scene.default_focus.1);
            rcam.set_mode_immediate(CameraMode::Base, real_scene.default_focus, real_scene.world_span);
            let rpkt = real_scene.build_frame_packet(&rcam, 16.0 / 9.0, TimeOfDay::Day, 0.5, CameraMode::Base);
            assert!(rpkt.visible_entities > 10);
            assert!(!rpkt.sprite_batches.is_empty());
            assert!(!rpkt.shadow_vertices.is_empty());
            eprintln!(
                "Real save scene PASS: focus={:?}, visible={}/{}, batches={}, tris={}",
                real_scene.default_focus,
                rpkt.visible_entities,
                rpkt.total_entities,
                rpkt.sprite_batches.len(),
                rpkt.sprite_vertices.len() / 3
            );
        }
    }

    #[test]
    fn stage15b_multi_entity_scene_skeletons_and_budget_cap() {
        let Ok(install) = DstInstallation::discover() else {
            eprintln!("DST 未安装，跳过 Stage 15B scene 多实体骨骼测试");
            return;
        };
        let vfs = Arc::new(VirtualFs::open(install).unwrap());
        let mut scene = WorldScene::build_showcase_scene(vfs);
        scene.enable_skeleton_rendering();
        scene.set_player_equipment(15, 16, 33); // spear + armorwood + winterhat

        // Add representative bosses, mobs, boat, and structures near focus.
        let (fx, fz) = scene.default_focus;
        let extras = [
            ("dragonfly", 2.0, 0.0),
            ("moose", -2.5, 1.0),
            ("bunnyman", 1.5, 2.0),
            ("knight", -1.5, -2.0),
            ("tallbird", 3.0, -1.5),
            ("boat_player", -3.0, -2.5),
            ("cookpot", 0.5, -2.0),
            ("beebox", 2.5, 2.5),
            ("icebox", -0.5, 2.5),
            ("researchlab2", -2.0, 2.0),
        ];
        let mut next_id = 50_000u32;
        for (key, ox, oz) in extras {
            let idx = scene.entities.len() as u32;
            scene.entities.push(SceneEntity {
                entity_id: next_id,
                prefab_key: key,
                anim_clip_state: "idle",
                x: fx + ox,
                z: fz + oz,
                phase_offset: 0.0,
                facing: 0,
                scale_mul: 1.0,
                tint: [1.0; 4],
                light: None,
            });
            scene.spatial.insert(idx, fx + ox, fz + oz, 1);
            next_id += 1;
        }
        // Inject 500 distant mobs to stress LOD + quad budget cap!
        for i in 0..500u32 {
            let col = (i % 25) as f32;
            let row = (i / 25) as f32;
            let x = fx + 8.0 + col * 2.5;
            let z = fz + 8.0 + row * 2.5;
            let idx = scene.entities.len() as u32;
            scene.entities.push(SceneEntity {
                entity_id: next_id + i,
                prefab_key: if i % 2 == 0 { "spider" } else { "pigman" },
                anim_clip_state: "run",
                x,
                z,
                phase_offset: 0.0,
                facing: (i % 4) as u8,
                scale_mul: 1.0,
                tint: [1.0; 4],
                light: None,
            });
            scene.spatial.insert(idx, x, z, 1);
        }

        let mut cam = DstCamera::new(fx, fz);
        cam.set_mode_immediate(CameraMode::Base, (fx, fz), scene.world_span);
        let pkt = scene.build_frame_packet(&cam, 16.0 / 9.0, TimeOfDay::Day, 0.25, CameraMode::Base);
        assert!(scene.skeleton_layers_rendered() > 50, "layers={}", scene.skeleton_layers_rendered());
        assert!(
            scene.skeleton_layers_rendered() as usize <= MAX_SKELETON_QUAD_BUDGET,
            "skeleton layers exceeded budget: {}",
            scene.skeleton_layers_rendered()
        );
        let bstats = scene.last_build_stats();
        assert_eq!(bstats.skeleton_layers_rendered, scene.skeleton_layers_rendered());
        assert!(bstats.boss_skeletons_rendered >= 1, "bosses={}", bstats.boss_skeletons_rendered);
        assert!(bstats.mob_skeletons_rendered >= 1, "mobs={}", bstats.mob_skeletons_rendered);
        assert!(bstats.structure_skeletons_rendered >= 1, "structs={}", bstats.structure_skeletons_rendered);
        assert!(scene.paperdoll_swaps_active() >= 3, "swaps={}", scene.paperdoll_swaps_active());
        assert!(pkt.visible_entities > 20, "visible={}", pkt.visible_entities);
        eprintln!(
            "STAGE15B_SCENE_OK visible={} skel_layers={} swaps={} verts={} batches={}",
            pkt.visible_entities,
            scene.skeleton_layers_rendered(),
            scene.paperdoll_swaps_active(),
            pkt.sprite_vertices.len(),
            pkt.sprite_batches.len()
        );
    }

    #[test]
    fn hybrid_scale_is_not_squared_and_sort_key_orders_layer_and_sort_order() {
        let mut scene = WorldScene {
            world_label: "HYBRID_UNIT".to_string(),
            world_span: 64.0,
            default_focus: (0.0, 0.0),
            terrain_vertices: Vec::new(),
            ground_textures: Vec::new(),
            entities: Vec::new(),
            spatial: SpatialGrid2D::new(8.0),
            sprites: SpriteLibrary::fallback(),
            total_raw_entities: 0,
            query_buf: Vec::new(),
            procedural_sprites: true,
            cave_mood: false,
            player_light_override: None,
            active_character_id: 0,
            active_wolfgang_form: 0,
            entity_anim_clocks: HashMap::new(),
            anim_clips_played: BTreeSet::new(),
            last_anim_time_sec: None,
            skeleton_cache: None,
            skeleton_evaluator: SkeletonEvaluator::new(),
            use_skeletons: false,
            player_equipment: (0, 0, 0),
            skeleton_layers_rendered: 0,
            paperdoll_swaps_active: 0,
            last_build_stats: SceneBuildStats::default(),
            lighting_override: None,
            hybrid_mode: true,
            hybrid_entries: HashMap::new(),
            hybrid_stats: HybridSceneStats::default(),
            active_season: Arc::from("autumn"),
        };

        let frame = InterpolatedFrame {
            prev_tick: 1,
            curr_tick: 2,
            alpha: 0.5,
            sim_time_sec: 0.1,
            anim_phase_sec: 0.1,
            day_phase_01: 0.25,
            camera_target: [0.0; 3],
            camera_yaw: 0.0,
            camera_zoom: 16.0,
            entities: vec![
                crate::interp::InterpolatedEntity {
                    entity_id: 1,
                    prefab_id: 1,
                    pos: [0.0, 0.0, 2.0], // closer to camera
                    facing_rad: 0.0,
                    scale: 2.0,
                    anim_speed: 1.0,
                    tint: [1.0; 4],
                    snapped: false,
                },
                crate::interp::InterpolatedEntity {
                    entity_id: 2,
                    prefab_id: 1,
                    pos: [0.0, 0.0, -5.0], // farther, higher layer -> must sort after entity 1
                    facing_rad: 0.0,
                    scale: 1.5,
                    anim_speed: 1.0,
                    tint: [1.0; 4],
                    snapped: false,
                },
            ],
            lights: Vec::new(),
            hybrid_meta: vec![
                HybridAnimMeta {
                    entity_id: 1,
                    prefab: Arc::from("wilson"),
                    scale_xyz: [2.0, 2.0, 2.0],
                    layer: 0,
                    sort_order: 1,
                    ..Default::default()
                },
                HybridAnimMeta {
                    entity_id: 2,
                    prefab: Arc::from("wilson"),
                    scale_xyz: [1.5, 1.5, 1.5],
                    layer: 2,
                    sort_order: -5,
                    ..Default::default()
                },
            ],
            ambient_light: None,
            season: Arc::from("autumn"),
        };
        let ls = crate::lighting::DayNightLightingCurve::evaluate(0.25, false);
        let packed = crate::lighting::pack_dynamic_lights(&[], [0.0, 0.0], 0.0);
        scene.apply_hybrid_interpolated_frame(&frame, ls, packed);

        assert!((scene.entities[0].scale_mul - 2.0).abs() < 1e-6, "scale must be 2.0, got {}", scene.entities[0].scale_mul);
        assert!((scene.entities[1].scale_mul - 1.5).abs() < 1e-6, "scale must be 1.5, got {}", scene.entities[1].scale_mul);

        let cam = DstCamera::new(0.0, 0.0);
        let pkt = scene.build_frame_packet(&cam, 16.0 / 9.0, TimeOfDay::Day, 0.25, CameraMode::Base);
        assert_eq!(pkt.visible_entities, 2, "expected both hybrid entities rendered via build_frame_packet");
        let first_z = pkt.sprite_vertices.first().expect("first sprite vertex").pos[2];
        let last_z = pkt.sprite_vertices.last().expect("last sprite vertex").pos[2];
        assert!(
            (first_z - 2.0).abs() < 1.0 && (last_z - (-5.0)).abs() < 1.0,
            "expected entity 1 (layer=0, z=2.0) emitted before entity 2 (layer=2, z=-5.0), got first_z={first_z}, last_z={last_z}"
        );
    }
}
