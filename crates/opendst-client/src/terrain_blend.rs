//! DST-authentic turf layering priorities, soft border-blend skirt geometry,
//! shoreline foam/sand transitions, and WGSL noise/feathering helper snippets.

use opendst_formats::save::WorldMapData;
use opendst_world::worldsim::world_tiles;

use crate::catalog::tile_visual;
use crate::types::TerrainVertex;

/// WGSL helper snippet providing soft edge feathering and subtle world-space noise
/// variation for terrain blend skirts and organic biome expanses.
pub const TERRAIN_BLEND_WGSL: &str = r#"
fn terrain_hash21(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    p3 = p3 + dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn terrain_value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = terrain_hash21(i + vec2<f32>(0.0, 0.0));
    let b = terrain_hash21(i + vec2<f32>(1.0, 0.0));
    let c = terrain_hash21(i + vec2<f32>(0.0, 1.0));
    let d = terrain_hash21(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn terrain_blend_alpha(edge_t: f32, world_xz: vec2<f32>, feather: f32) -> f32 {
    let n = (terrain_value_noise(world_xz * 0.85) - 0.5) * 0.28;
    let w = max(feather, 0.02);
    return clamp(1.0 - smoothstep(0.0, w, edge_t + n), 0.0, 1.0);
}

fn terrain_organic_tint(base_rgb: vec3<f32>, world_xz: vec2<f32>) -> vec3<f32> {
    let macro_n = terrain_value_noise(world_xz * 0.14);
    let micro_n = terrain_value_noise(world_xz * 0.72);
    let var_mul = mix(0.90, 1.10, macro_n * 0.65 + micro_n * 0.35);
    return base_rgb * var_mul;
}
"#;

/// Combined base terrain and feathered edge-overlap skirt geometry.
#[derive(Debug, Clone, Default)]
pub struct BlendedTerrainMesh {
    pub base_vertices: Vec<TerrainVertex>,
    pub skirt_vertices: Vec<TerrainVertex>,
    pub blend_edges: usize,
    pub shoreline_edges: usize,
}

impl BlendedTerrainMesh {
    pub fn total_vertex_count(&self) -> usize {
        self.base_vertices.len() + self.skirt_vertices.len()
    }

    /// Concatenates base quads followed by priority-layered blend skirts into a single
    /// `TerrainVertex` buffer ready for `WgpuRenderer::upload_terrain_mesh`.
    pub fn into_combined_vertices(mut self) -> Vec<TerrainVertex> {
        self.base_vertices.extend(self.skirt_vertices);
        self.base_vertices
    }
}

/// Returns authentic DST turf layering priority for a canonical `WORLD_TILES` numeric ID.
///
/// Higher values overlap onto lower values along tile borders.
pub fn turf_priority(tile_id: u16) -> u8 {
    match tile_id {
        world_tiles::INVALID => 0,
        world_tiles::OCEAN_HAZARDOUS => 1,
        world_tiles::OCEAN_ROUGH => 2,
        world_tiles::OCEAN_SWELL => 3,
        world_tiles::OCEAN_BRINEPOOL => 4,
        world_tiles::OCEAN_BRINEPOOL_SHORE => 5,
        world_tiles::OCEAN_COASTAL | world_tiles::OCEAN_WATERLOG => 6,
        world_tiles::OCEAN_COASTAL_SHORE => 7,
        x if (world_tiles::OCEAN_START..=world_tiles::OCEAN_END).contains(&x) => 4,
        world_tiles::IMPASSABLE => 2,
        world_tiles::ABYSS_NOISE => 10,
        world_tiles::UNDERROCK | world_tiles::WALL_ROCKY | world_tiles::CAVE_NOISE => 20,
        world_tiles::CAVE => 24,
        world_tiles::MUD | world_tiles::WALL_MUD => 28,
        world_tiles::MARSH | world_tiles::WALL_MARSH => 32,
        world_tiles::DIRT | world_tiles::DIRT_NOISE => 36,
        world_tiles::DESERT_DIRT => 38,
        world_tiles::SINKHOLE | world_tiles::WALL_SINKHOLE => 40,
        world_tiles::ROCKY => 44,
        world_tiles::METEOR | world_tiles::METEORMINE_NOISE | world_tiles::METEORCOAST_NOISE => 48,
        world_tiles::SAVANNA => 52,
        world_tiles::FUNGUS | world_tiles::FUNGUSRED | world_tiles::FUNGUSGREEN | world_tiles::FUNGUS_NOISE => 54,
        world_tiles::GRASS | world_tiles::GROUND_NOISE => 58,
        world_tiles::DECIDUOUS => 60,
        world_tiles::FOREST => 62,
        world_tiles::FUNGUSMOON | world_tiles::FUNGUSMOON_NOISE => 64,
        world_tiles::PEBBLEBEACH => 68,
        world_tiles::SHELLBEACH => 70,
        world_tiles::WEB => 72,
        world_tiles::ROAD => 82,
        world_tiles::FARMING_SOIL => 84,
        world_tiles::WOODFLOOR => 90,
        world_tiles::BRICK | world_tiles::BRICK_GLOW => 92,
        world_tiles::TILES | world_tiles::TILES_GLOW => 93,
        world_tiles::TRIM | world_tiles::TRIM_GLOW => 94,
        world_tiles::CHECKER => 95,
        world_tiles::CARPET => 96,
        world_tiles::SCALE | world_tiles::ARCHIVE => 97,
        _ => 50,
    }
}

/// Returns authentic DST turf layering priority for a named tile string (case-insensitive).
pub fn turf_priority_by_name(name: &str) -> u8 {
    match name.to_ascii_uppercase().as_str() {
        "INVALID" => 0,
        "OCEAN_HAZARDOUS" => 1,
        "OCEAN_ROUGH" => 2,
        "OCEAN_SWELL" => 3,
        "OCEAN_BRINEPOOL" => 4,
        "OCEAN_BRINEPOOL_SHORE" => 5,
        "OCEAN_COASTAL" | "OCEAN_WATERLOG" => 6,
        "OCEAN_COASTAL_SHORE" => 7,
        n if n.starts_with("OCEAN_") => 4,
        "IMPASSABLE" => 2,
        "UNDERROCK" => 20,
        "CAVE" => 24,
        "MUD" => 28,
        "MARSH" => 32,
        "DIRT" => 36,
        "DESERT_DIRT" => 38,
        "SINKHOLE" => 40,
        "ROCKY" => 44,
        "METEOR" => 48,
        "SAVANNA" => 52,
        "FUNGUS" | "FUNGUSRED" | "FUNGUSGREEN" => 54,
        "GRASS" => 58,
        "DECIDUOUS" => 60,
        "FOREST" => 62,
        "FUNGUSMOON" | "MOON_FUNGUS" => 64,
        "MONKEY_GROUND" => 66,
        "PEBBLEBEACH" => 68,
        "SHELLBEACH" => 70,
        "WEB" => 72,
        "ROAD" => 82,
        "FARMING_SOIL" => 84,
        "WOODFLOOR" => 90,
        "BRICK" | "BRICK_GLOW" => 92,
        "TILES" | "TILES_GLOW" => 93,
        "TRIM" | "TRIM_GLOW" => 94,
        "CHECKER" => 95,
        "CARPET" | "CARPET2" => 96,
        "MONKEY_DOCK" => 98,
        n if n.contains("FLOOR") || n.contains("BRICK") || n.contains("TILES") => 90,
        _ => 50,
    }
}

/// Returns true when the tile name represents an ocean water tile.
pub fn is_ocean_tile_name(name: &str) -> bool {
    name.to_ascii_uppercase().starts_with("OCEAN_")
}

#[inline]
fn resolve_tile_priority(map: &WorldMapData, gx: u32, gy: u32) -> (u8, &str, bool) {
    let idx = (gy * map.width + gx) as usize;
    let id = map.tiles.get(idx).copied().unwrap_or(world_tiles::INVALID);
    let name = map.tile_name_at(gx, gy);
    let prio = if name != "unknown" {
        turf_priority_by_name(name)
    } else {
        turf_priority(id)
    };
    let is_ocean = is_ocean_tile_name(name)
        || (name == "unknown" && (world_tiles::OCEAN_START..=world_tiles::OCEAN_END).contains(&id));
    (prio, name, is_ocean)
}

#[inline]
fn push_quad(out: &mut Vec<TerrainVertex>, tl: TerrainVertex, tr: TerrainVertex, bl: TerrainVertex, br: TerrainVertex) {
    out.extend_from_slice(&[tl, bl, br, tl, br, tr]);
}

#[inline]
fn mix_rgb(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let k = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * k,
        a[1] + (b[1] - a[1]) * k,
        a[2] + (b[2] - a[2]) * k,
        a[3],
    ]
}

/// Builds a blended terrain mesh with base tiles, 4-neighbor feathered priority-overlap
/// skirts, 8-neighbor diagonal corner wedges, and soft sand/foam shoreline ribbons.
pub fn build_blended_terrain_mesh(map: &WorldMapData) -> BlendedTerrainMesh {
    let w = map.width as usize;
    let h = map.height as usize;
    let scale = if map.tile_scale.is_finite() && map.tile_scale > 0.0 {
        map.tile_scale
    } else {
        4.0
    };
    let half_w = map.width as f32 * 0.5;
    let half_h = map.height as f32 * 0.5;

    let mut mesh = BlendedTerrainMesh {
        base_vertices: Vec::with_capacity(w * h * 6),
        skirt_vertices: Vec::new(),
        blend_edges: 0,
        shoreline_edges: 0,
    };

    let skirt_w = scale * 0.28;
    let foam_w = scale * 0.26;
    let sand_rgb: [f32; 4] = [0.76, 0.67, 0.49, 1.0];
    let foam_rgb: [f32; 4] = [0.68, 0.86, 0.91, 0.0];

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

            let (prio, tile_name, is_ocean) = resolve_tile_priority(map, gx as u32, gy as u32);
            let (color, tex_layer) = tile_visual(tile_name);
            let is_land = color[3] > 0.5;
            let y = if is_land { 0.0 } else { -0.06 };

            let tl = TerrainVertex { pos: [x0, y, z0], uv: [u0, v0], color, tex_layer };
            let tr = TerrainVertex { pos: [x1, y, z0], uv: [u1, v0], color, tex_layer };
            let bl = TerrainVertex { pos: [x0, y, z1], uv: [u0, v1], color, tex_layer };
            let br = TerrainVertex { pos: [x1, y, z1], uv: [u1, v1], color, tex_layer };
            push_quad(&mut mesh.base_vertices, tl, tr, bl, br);

            // Slight deterministic height layering by priority prevents Z-fighting on overlapping skirts.
            let skirt_y = 0.004 + (prio as f32) * 0.0001;

            // 4 cardinal neighbors: (dx, dy)
            let neighbors: [(i32, i32); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];
            for &(dx, dy) in &neighbors {
                let nx = gx as i32 + dx;
                let ny = gy as i32 + dy;
                if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                    continue;
                }
                let (n_prio, n_name, n_is_ocean) = resolve_tile_priority(map, nx as u32, ny as u32);
                let (n_color, _) = tile_visual(n_name);

                // Land bordering ocean: emit soft sandy bank + ocean foam shoreline transition.
                if is_land && !is_ocean && n_is_ocean {
                    mesh.shoreline_edges += 1;
                    let bank_col = mix_rgb(color, sand_rgb, 0.55);
                    let edge_foam = mix_rgb(n_color, foam_rgb, 0.60);
                    let sy = -0.018;
                    let (st0, st1, st2, st3) = match (dx, dy) {
                        (-1, 0) => (
                            TerrainVertex { pos: [x0 - foam_w, sy, z0], uv: [u0 - 0.03, v0], color: edge_foam, tex_layer },
                            TerrainVertex { pos: [x0 + foam_w * 0.45, skirt_y, z0], uv: [u0 + 0.01, v0], color: bank_col, tex_layer },
                            TerrainVertex { pos: [x0 - foam_w, sy, z1], uv: [u0 - 0.03, v1], color: edge_foam, tex_layer },
                            TerrainVertex { pos: [x0 + foam_w * 0.45, skirt_y, z1], uv: [u0 + 0.01, v1], color: bank_col, tex_layer },
                        ),
                        (1, 0) => (
                            TerrainVertex { pos: [x1 - foam_w * 0.45, skirt_y, z0], uv: [u1 - 0.01, v0], color: bank_col, tex_layer },
                            TerrainVertex { pos: [x1 + foam_w, sy, z0], uv: [u1 + 0.03, v0], color: edge_foam, tex_layer },
                            TerrainVertex { pos: [x1 - foam_w * 0.45, skirt_y, z1], uv: [u1 - 0.01, v1], color: bank_col, tex_layer },
                            TerrainVertex { pos: [x1 + foam_w, sy, z1], uv: [u1 + 0.03, v1], color: edge_foam, tex_layer },
                        ),
                        (0, -1) => (
                            TerrainVertex { pos: [x0, sy, z0 - foam_w], uv: [u0, v0 - 0.03], color: edge_foam, tex_layer },
                            TerrainVertex { pos: [x1, sy, z0 - foam_w], uv: [u1, v0 - 0.03], color: edge_foam, tex_layer },
                            TerrainVertex { pos: [x0, skirt_y, z0 + foam_w * 0.45], uv: [u0, v0 + 0.01], color: bank_col, tex_layer },
                            TerrainVertex { pos: [x1, skirt_y, z0 + foam_w * 0.45], uv: [u1, v0 + 0.01], color: bank_col, tex_layer },
                        ),
                        _ => (
                            TerrainVertex { pos: [x0, skirt_y, z1 - foam_w * 0.45], uv: [u0, v1 - 0.01], color: bank_col, tex_layer },
                            TerrainVertex { pos: [x1, skirt_y, z1 - foam_w * 0.45], uv: [u1, v1 - 0.01], color: bank_col, tex_layer },
                            TerrainVertex { pos: [x0, sy, z1 + foam_w], uv: [u0, v1 + 0.03], color: edge_foam, tex_layer },
                            TerrainVertex { pos: [x1, sy, z1 + foam_w], uv: [u1, v1 + 0.03], color: edge_foam, tex_layer },
                        ),
                    };
                    push_quad(&mut mesh.skirt_vertices, st0, st1, st2, st3);
                    continue;
                }

                // Higher-priority turf spills softly over lower-priority neighbor tile.
                if prio > n_prio && is_land && !n_is_ocean {
                    mesh.blend_edges += 1;
                    let outer_color = mix_rgb(n_color, color, 0.22);
                    let inner_color = mix_rgb(color, n_color, 0.12);
                    let (q0, q1, q2, q3) = match (dx, dy) {
                        (-1, 0) => (
                            TerrainVertex { pos: [x0 - skirt_w, skirt_y, z0], uv: [u0 - 0.035, v0], color: outer_color, tex_layer },
                            TerrainVertex { pos: [x0, skirt_y, z0], uv: [u0, v0], color: inner_color, tex_layer },
                            TerrainVertex { pos: [x0 - skirt_w, skirt_y, z1], uv: [u0 - 0.035, v1], color: outer_color, tex_layer },
                            TerrainVertex { pos: [x0, skirt_y, z1], uv: [u0, v1], color: inner_color, tex_layer },
                        ),
                        (1, 0) => (
                            TerrainVertex { pos: [x1, skirt_y, z0], uv: [u1, v0], color: inner_color, tex_layer },
                            TerrainVertex { pos: [x1 + skirt_w, skirt_y, z0], uv: [u1 + 0.035, v0], color: outer_color, tex_layer },
                            TerrainVertex { pos: [x1, skirt_y, z1], uv: [u1, v1], color: inner_color, tex_layer },
                            TerrainVertex { pos: [x1 + skirt_w, skirt_y, z1], uv: [u1 + 0.035, v1], color: outer_color, tex_layer },
                        ),
                        (0, -1) => (
                            TerrainVertex { pos: [x0, skirt_y, z0 - skirt_w], uv: [u0, v0 - 0.035], color: outer_color, tex_layer },
                            TerrainVertex { pos: [x1, skirt_y, z0 - skirt_w], uv: [u1, v0 - 0.035], color: outer_color, tex_layer },
                            TerrainVertex { pos: [x0, skirt_y, z0], uv: [u0, v0], color: inner_color, tex_layer },
                            TerrainVertex { pos: [x1, skirt_y, z0], uv: [u1, v0], color: inner_color, tex_layer },
                        ),
                        _ => (
                            TerrainVertex { pos: [x0, skirt_y, z1], uv: [u0, v1], color: inner_color, tex_layer },
                            TerrainVertex { pos: [x1, skirt_y, z1], uv: [u1, v1], color: inner_color, tex_layer },
                            TerrainVertex { pos: [x0, skirt_y, z1 + skirt_w], uv: [u0, v1 + 0.035], color: outer_color, tex_layer },
                            TerrainVertex { pos: [x1, skirt_y, z1 + skirt_w], uv: [u1, v1 + 0.035], color: outer_color, tex_layer },
                        ),
                    };
                    push_quad(&mut mesh.skirt_vertices, q0, q1, q2, q3);
                }
            }

            // 8-neighbor diagonal corner bevel quads to round sharp checkerboard corners.
            let diags: [(i32, i32); 4] = [(-1, -1), (1, -1), (-1, 1), (1, 1)];
            if is_land && !is_ocean {
                for &(dx, dy) in &diags {
                    let nx = gx as i32 + dx;
                    let ny = gy as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                        continue;
                    }
                    let (n_prio, n_name, n_is_ocean) = resolve_tile_priority(map, nx as u32, ny as u32);
                    if prio <= n_prio || n_is_ocean {
                        continue;
                    }
                    let (n_color, _) = tile_visual(n_name);
                    let (sx_prio, _, _) = resolve_tile_priority(map, nx as u32, gy as u32);
                    let (sy_prio, _, _) = resolve_tile_priority(map, gx as u32, ny as u32);
                    // Only emit a rounded corner wedge when both flanking edges already step down.
                    if sx_prio >= prio || sy_prio >= prio {
                        continue;
                    }
                    let cx = if dx < 0 { x0 } else { x1 };
                    let cz = if dy < 0 { z0 } else { z1 };
                    let ex = cx + dx as f32 * skirt_w * 0.72;
                    let ez = cz + dy as f32 * skirt_w * 0.72;
                    let inner = mix_rgb(color, n_color, 0.16);
                    let outer = mix_rgb(n_color, color, 0.18);
                    mesh.skirt_vertices.push(TerrainVertex { pos: [cx, skirt_y, cz], uv: [u0, v0], color: inner, tex_layer });
                    mesh.skirt_vertices.push(TerrainVertex { pos: [ex, skirt_y, cz], uv: [u1, v0], color: outer, tex_layer });
                    mesh.skirt_vertices.push(TerrainVertex { pos: [cx, skirt_y, ez], uv: [u0, v1], color: outer, tex_layer });
                }
            }
        }
    }

    mesh
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn make_map(w: u32, h: u32, tiles: Vec<u16>, map_names: &[(u16, &str)]) -> WorldMapData {
        let mut tile_id_to_name = HashMap::new();
        for &(id, name) in map_names {
            tile_id_to_name.insert(id, name.to_string());
        }
        WorldMapData {
            width: w,
            height: h,
            tile_scale: 4.0,
            tiles,
            tile_id_to_name,
            entities: Vec::new(),
            seed: Some(1),
            world_name: "blend_test".into(),
        }
    }

    #[test]
    fn turf_priority_follows_authentic_dst_order() {
        assert!(turf_priority(world_tiles::OCEAN_HAZARDOUS) < turf_priority(world_tiles::OCEAN_COASTAL_SHORE));
        assert!(turf_priority(world_tiles::OCEAN_COASTAL_SHORE) < turf_priority(world_tiles::MARSH));
        assert!(turf_priority(world_tiles::MARSH) < turf_priority(world_tiles::DIRT));
        assert!(turf_priority(world_tiles::DIRT) < turf_priority(world_tiles::GRASS));
        assert!(turf_priority(world_tiles::GRASS) < turf_priority(world_tiles::FOREST));
        assert!(turf_priority(world_tiles::FOREST) < turf_priority(world_tiles::ROAD));
        assert!(turf_priority(world_tiles::ROAD) < turf_priority(world_tiles::WOODFLOOR));
        assert!(turf_priority(world_tiles::WOODFLOOR) < turf_priority(world_tiles::CARPET));
    }

    #[test]
    fn multi_biome_map_generates_blend_skirts_and_shorelines() {
        // 4x4 island: ocean border, grass ring, woodfloor center, forest corner
        let tiles = vec![
            6, 6, 6, 6,
            6, 1, 2, 6,
            6, 1, 3, 6,
            6, 6, 6, 6,
        ];
        let map = make_map(
            4,
            4,
            tiles,
            &[
                (1, "GRASS"),
                (2, "FOREST"),
                (3, "WOODFLOOR"),
                (6, "OCEAN_COASTAL"),
            ],
        );
        let blended = build_blended_terrain_mesh(&map);
        assert_eq!(blended.base_vertices.len(), 4 * 4 * 6);
        assert!(blended.blend_edges > 0, "expected priority blend skirts between land biomes");
        assert_eq!(blended.shoreline_edges, 8, "2x2 island must have 8 land-ocean edges");
        assert!(!blended.skirt_vertices.is_empty());
        assert_eq!(blended.skirt_vertices.len() % 3, 0);

        let combined = blended.into_combined_vertices();
        for v in &combined {
            for &c in v.pos.iter().chain(v.uv.iter()).chain(v.color.iter()) {
                assert!(c.is_finite(), "non-finite terrain vertex: {v:?}");
            }
        }
        assert!(TERRAIN_BLEND_WGSL.contains("fn terrain_blend_alpha("));
        assert!(TERRAIN_BLEND_WGSL.contains("fn terrain_organic_tint("));
    }

    #[test]
    fn uniform_map_emits_zero_skirts() {
        let map = make_map(3, 3, vec![world_tiles::GRASS; 9], &[]);
        let blended = build_blended_terrain_mesh(&map);
        assert_eq!(blended.base_vertices.len(), 3 * 3 * 6);
        assert_eq!(blended.blend_edges, 0);
        assert_eq!(blended.shoreline_edges, 0);
        assert!(blended.skirt_vertices.is_empty());
    }
}
