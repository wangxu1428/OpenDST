use std::collections::HashMap;
use std::sync::Arc;

use glam::Vec3;
use opendst_formats::save::{WorldEntityRecord, WorldMapData};
use opendst_sim::spatial::SpatialGrid2D;
use opendst_vfs::VirtualFs;

use crate::camera::DstCamera;
use crate::catalog::{load_ground_textures, prefab_spec, tile_visual, SpriteLibrary};
use crate::types::{
    CameraMode, CameraUniform, FrameRenderPacket, PointLightGpu, SpriteBatch, SpriteVertex,
    TerrainVertex, TextureUpload, TimeOfDay,
};

/// Klei 2D 骨骼像素坐标 → DST 3D 世界单位换算（约 150px = 1.0 wu）
pub const ANIM_PIXEL_TO_WU: f32 = 1.0 / 150.0;

#[derive(Debug, Clone)]
struct SceneEntity {
    prefab_key: &'static str,
    x: f32,
    z: f32,
    phase_offset: f32,
    scale_mul: f32,
    light: Option<(f32, [f32; 3], f32)>,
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
}

impl WorldScene {
    pub fn load_from_world_map(vfs: Arc<VirtualFs>, map: WorldMapData, world_label: String) -> Self {
        let ground_textures = load_ground_textures(&vfs);
        let terrain_vertices = build_terrain_mesh(&map);
        let world_span = (map.width.max(map.height) as f32) * map.tile_scale;
        let default_focus = find_best_focus(&map);
        let total_raw_entities = map.entities.len();

        let mut sprites = SpriteLibrary::new(vfs);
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
                    prefab_key: spec.key,
                    x: rec.x,
                    z: rec.z,
                    phase_offset: phase,
                    scale_mul: 1.0,
                    light: spec.light,
                });
                // If it's a firepit, add a crackling animated flame overlay right on top!
                if spec.key == "firepit" {
                    if let Some(fspec) = prefab_spec("campfire_fire") {
                        let fid = entities.len() as u32;
                        spatial.insert(fid, rec.x, rec.z + 0.02, 1u64);
                        entities.push(SceneEntity {
                            prefab_key: fspec.key,
                            x: rec.x,
                            z: rec.z + 0.02,
                            phase_offset: phase + 0.3,
                            scale_mul: 0.95,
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
                    prefab_key: wspec.key,
                    x: wx,
                    z: wz,
                    phase_offset: 0.0,
                    scale_mul: 1.05,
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
                    prefab_key: fp.key,
                    x: fx,
                    z: fz,
                    phase_offset: 0.0,
                    scale_mul: 1.0,
                    light: fp.light,
                });
                let id2 = entities.len() as u32;
                spatial.insert(id2, fx, fz + 0.02, 1u64);
                entities.push(SceneEntity {
                    prefab_key: fl.key,
                    x: fx,
                    z: fz + 0.02,
                    phase_offset: 0.2,
                    scale_mul: 0.95,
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
        }
    }

    pub fn build_from_ecs(
        vfs: Arc<VirtualFs>,
        map: &WorldMapData,
        ecs: &opendst_sim::ecs::EcsWorld,
        world_label: String,
    ) -> Self {
        let ground_textures = load_ground_textures(&vfs);
        let terrain_vertices = build_terrain_mesh(map);
        let world_span = (map.width.max(map.height) as f32) * map.tile_scale;
        let sprites = SpriteLibrary::new(vfs);
        let mut scene = Self {
            world_label,
            world_span,
            default_focus: (0.0, 0.0),
            terrain_vertices,
            ground_textures,
            entities: Vec::new(),
            spatial: SpatialGrid2D::new(8.0),
            sprites,
            total_raw_entities: ecs.alive_count(),
            query_buf: Vec::with_capacity(2048),
        };
        scene.sync_from_ecs(ecs);
        scene
    }

    /// 把 Rust 多线程 ECS 中的存活实体、坐标与动态光源实时同步到 Vulkan 渲染场景。
    pub fn sync_from_ecs(&mut self, ecs: &opendst_sim::ecs::EcsWorld) {
        self.entities.clear();
        self.spatial.clear();
        self.total_raw_entities = ecs.alive_count();
        for slot in 0..ecs.ids.len() {
            if ecs.alive[slot] == 0 {
                continue;
            }
            let pname = ecs.prefab_name(slot);
            let Some(spec) = prefab_spec(pname) else {
                continue;
            };
            let x = ecs.pos_x[slot];
            let z = ecs.pos_z[slot];
            let light = if ecs.light_radius[slot] > 0.2 {
                Some((ecs.light_radius[slot], [1.0, 0.72, 0.36], 1.85))
            } else {
                spec.light
            };
            let is_major = matches!(
                spec.key,
                "evergreen" | "evergreen_sparse" | "deciduoustree" | "twiggytree" | "pighouse"
                    | "firepit" | "campfire" | "multiplayer_portal" | "researchlab" | "researchlab2"
                    | "cookpot" | "tent" | "beefalo" | "pigman" | "wormhole" | "spiderden" | "beehive"
                    | "deerclops" | "dragonfly" | "wilson" | "rock1" | "rock2"
            );
            let tag_mask = if is_major { 1u64 } else { 2u64 };
            let id = self.entities.len() as u32;
            let phase = ((ecs.ids[slot]).wrapping_mul(2654435761) % 1000) as f32 * 0.01;
            self.spatial.insert(id, x, z, tag_mask);
            self.entities.push(SceneEntity {
                prefab_key: spec.key,
                x,
                z,
                phase_offset: phase,
                scale_mul: 1.0,
                light,
            });
            if (spec.key == "firepit" || spec.key == "campfire") && ecs.fuel_rem[slot] > 0.1 {
                if let Some(fspec) = prefab_spec("campfire_fire") {
                    let fid = self.entities.len() as u32;
                    self.spatial.insert(fid, x, z + 0.02, 1u64);
                    self.entities.push(SceneEntity {
                        prefab_key: fspec.key,
                        x,
                        z: z + 0.02,
                        phase_offset: phase + 0.3,
                        scale_mul: 0.95,
                        light: None,
                    });
                }
            }
        }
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
        self.sprites.drain_pending_textures()
    }

    pub fn total_entity_count(&self) -> usize {
        self.total_raw_entities.max(self.entities.len())
    }

    pub fn build_frame_packet(
        &mut self,
        camera: &DstCamera,
        aspect: f32,
        time_of_day: TimeOfDay,
        anim_time_sec: f32,
        mode: CameraMode,
    ) -> FrameRenderPacket {
        let (ambient_rgb, _sun_rgb, sun_dir, shadow_alpha, clear_color) = time_of_day.lighting_params();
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

        // Sort back-to-front along camera forward vector for crisp painter's alpha blending
        let mut visible: Vec<(f32, usize)> = self
            .query_buf
            .iter()
            .filter_map(|&id| {
                let idx = id as usize;
                let ent = self.entities.get(idx)?;
                let depth = Vec3::new(ent.x - eye.x, 0.0, ent.z - eye.z).dot(cam_forward);
                if depth < -4.0 {
                    return None;
                }
                Some((depth, idx))
            })
            .collect();

        if visible.len() > max_visible {
            visible.sort_by(|a, b| a.0.total_cmp(&b.0));
            visible.truncate(max_visible);
        }
        // Painter's order: largest depth (farthest) first -> smallest depth (closest) last
        visible.sort_by(|a, b| b.0.total_cmp(&a.0));

        // Gather up to 16 nearest point lights
        let mut light_candidates: Vec<(f32, PointLightGpu)> = Vec::new();
        for &(_, idx) in &visible {
            let ent = &self.entities[idx];
            if let Some((rad, col, base_intensity)) = ent.light {
                let d2 = (ent.x - camera.target_x).powi(2) + (ent.z - camera.target_z).powi(2);
                let flicker = 1.0 + 0.08 * (anim_time_sec * 7.5 + ent.phase_offset).sin();
                light_candidates.push((
                    d2,
                    PointLightGpu {
                        pos_radius: [ent.x, 1.0, ent.z, rad],
                        color_intensity: [col[0], col[1], col[2], base_intensity * flicker],
                    },
                ));
            }
        }
        light_candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
        let point_lights: Vec<PointLightGpu> = light_candidates.into_iter().take(16).map(|(_, l)| l).collect();

        // Sun shadow shear vector onto ground plane (y = 0.025)
        let sy = sun_dir[1].abs().max(0.35);
        let proj_x = -sun_dir[0] / sy;
        let proj_z = -sun_dir[2] / sy;

        let mut shadow_vertices = Vec::with_capacity(visible.len() * 36);
        let mut sprite_vertices = Vec::with_capacity(visible.len() * 96);
        let mut sprite_batches: Vec<SpriteBatch> = Vec::with_capacity(256);

        let mut rendered_count = 0usize;
        for &(_, idx) in &visible {
            let ent = self.entities[idx].clone();
            let Some(cached) = self.sprites.get_or_load(ent.prefab_key) else {
                continue;
            };
            if cached.frames.is_empty() {
                continue;
            }
            let frame_idx = ((anim_time_sec + ent.phase_offset) * cached.fps).floor() as usize % cached.frames.len();
            let eval_verts = &cached.frames[frame_idx];
            if eval_verts.is_empty() {
                continue;
            }

            let scale = ANIM_PIXEL_TO_WU * cached.spec.scale * ent.scale_mul;
            rendered_count += 1;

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

            let tint = if ent.prefab_key == "campfire_fire" {
                [1.35, 1.15, 0.92, 0.95]
            } else {
                [1.0, 1.0, 1.0, 1.0]
            };

            // Emit evaluated triangles grouped into contiguous texture_id batches
            for tri in eval_verts.chunks_exact(3) {
                let atlas_idx = tri[0].atlas_index as usize;
                let tex_id = *cached
                    .atlas_texture_ids
                    .get(atlas_idx)
                    .or_else(|| cached.atlas_texture_ids.first())
                    .unwrap_or(&0);
                let vstart = sprite_vertices.len() as u32;
                for v in tri {
                    let lx = v.x * scale;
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

        let vp = camera.view_proj(aspect);
        FrameRenderPacket {
            camera: CameraUniform {
                view_proj: vp.to_cols_array_2d(),
                camera_pos: [eye.x, eye.y, eye.z, 1.0],
                camera_right: [cam_right.x, cam_right.y, cam_right.z, 0.0],
                ambient_color: [ambient_rgb[0], ambient_rgb[1], ambient_rgb[2], anim_time_sec],
                sun_dir_shadow: [sun_dir[0], sun_dir[1], sun_dir[2], shadow_alpha],
                light_count_pad: [point_lights.len() as u32, 0, 0, 0],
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
}
