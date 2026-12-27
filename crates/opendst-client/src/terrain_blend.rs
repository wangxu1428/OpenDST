//! Vanilla tile texture selection and deduplicated, noise-masked land/ocean edge strips.

use bytemuck::{Pod, Zeroable};
use opendst_formats::save::WorldMapData;
use opendst_world::worldsim::world_tiles;

use crate::catalog::tile_visual;

/// Shader helpers shared by terrain edge blend implementations.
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
"#;

/// Terrain vertex data preserves both sides of an edge for shader-side opaque blending.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct TerrainBlendVertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub color_a: [f32; 4],
    pub color_b: [f32; 4],
    pub layer_a: u32,
    pub layer_b: u32,
    pub signed_edge_distance: f32,
}

/// Combined base terrain and feathered edge geometry.
#[derive(Debug, Clone, Default)]
pub struct BlendedTerrainMesh {
    pub base_vertices: Vec<TerrainBlendVertex>,
    pub skirt_vertices: Vec<TerrainBlendVertex>,
    pub blend_edges: usize,
    pub shoreline_edges: usize,
}

impl BlendedTerrainMesh {
    pub fn total_vertex_count(&self) -> usize {
        self.base_vertices.len() + self.skirt_vertices.len()
    }

    /// Concatenates tile quads followed by the deduplicated blend and shoreline strips.
    pub fn into_combined_vertices(mut self) -> Vec<TerrainBlendVertex> {
        self.base_vertices.extend(self.skirt_vertices);
        self.base_vertices
    }
}

/// Returns authentic DST turf layering priority for a canonical `WORLD_TILES` numeric ID.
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

/// Returns authentic DST turf layering priority for a named tile string.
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
        "UNDERROCK" | "WALL_ROCKY" => 20,
        "CAVE" | "CAVE_NOISE" => 24,
        "MUD" | "WALL_MUD" => 28,
        "MARSH" | "WALL_MARSH" => 32,
        "DIRT" | "DIRT_NOISE" => 36,
        "DESERT_DIRT" => 38,
        "SINKHOLE" | "WALL_SINKHOLE" => 40,
        "ROCKY" => 44,
        "METEOR" | "METEORMINE_NOISE" | "METEORCOAST_NOISE" => 48,
        "SAVANNA" => 52,
        "FUNGUS" | "FUNGUSRED" | "FUNGUSGREEN" | "FUNGUS_NOISE" => 54,
        "GRASS" => 58,
        "DECIDUOUS" => 60,
        "FOREST" => 62,
        "FUNGUSMOON" | "FUNGUSMOON_NOISE" | "MOON_FUNGUS" => 64,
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

#[derive(Clone, Copy)]
struct ResolvedTile<'a> {
    id: u16,
    name: &'a str,
    priority: u8,
    color: [f32; 4],
    layer: u32,
    ocean: bool,
}

#[inline]
fn resolve_tile(map: &WorldMapData, gx: u32, gy: u32) -> ResolvedTile<'_> {
    let idx = (gy * map.width + gx) as usize;
    let id = map.tiles.get(idx).copied().unwrap_or(world_tiles::INVALID);
    let name = map.tile_name_at(gx, gy);
    let priority = if name != "unknown" { turf_priority_by_name(name) } else { turf_priority(id) };
    let ocean = is_ocean_tile_name(name)
        || (name == "unknown" && (world_tiles::OCEAN_START..=world_tiles::OCEAN_END).contains(&id));
    let (color, layer) = tile_visual(name);
    ResolvedTile { id, name, priority, color, layer, ocean }
}

#[inline]
fn push_quad(
    out: &mut Vec<TerrainBlendVertex>,
    top_left: TerrainBlendVertex,
    top_right: TerrainBlendVertex,
    bottom_left: TerrainBlendVertex,
    bottom_right: TerrainBlendVertex,
) {
    out.extend_from_slice(&[
        top_left,
        bottom_left,
        bottom_right,
        top_left,
        bottom_right,
        top_right,
    ]);
}

#[inline]
fn vertex(
    pos: [f32; 3],
    uv: [f32; 2],
    color_a: [f32; 4],
    color_b: [f32; 4],
    layer_a: u32,
    layer_b: u32,
    signed_edge_distance: f32,
) -> TerrainBlendVertex {
    TerrainBlendVertex { pos, uv, color_a, color_b, layer_a, layer_b, signed_edge_distance }
}

/// Emits a single rectangular strip between tile A (negative signed distance) and B.
fn emit_strip(
    out: &mut Vec<TerrainBlendVertex>,
    a0: [f32; 3],
    a1: [f32; 3],
    b0: [f32; 3],
    b1: [f32; 3],
    color_a: [f32; 4],
    color_b: [f32; 4],
    layer_a: u32,
    layer_b: u32,
    half_width: f32,
) {
    let uv = |p: [f32; 3]| [p[0] * 0.125, p[2] * 0.125];
    let tl = vertex(a0, uv(a0), color_a, color_b, layer_a, layer_b, -half_width);
    let tr = vertex(b0, uv(b0), color_a, color_b, layer_a, layer_b, half_width);
    let bl = vertex(a1, uv(a1), color_a, color_b, layer_a, layer_b, -half_width);
    let br = vertex(b1, uv(b1), color_a, color_b, layer_a, layer_b, half_width);
    push_quad(out, tl, tr, bl, br);
}

/// Builds tile quads, one feather strip for each distinct land/land boundary, and shoreline strips.
pub fn build_blended_terrain_mesh(map: &WorldMapData) -> BlendedTerrainMesh {
    let w = map.width as usize;
    let h = map.height as usize;
    let scale = if map.tile_scale.is_finite() && map.tile_scale > 0.0 { map.tile_scale } else { 4.0 };
    let half_w = map.width as f32 * 0.5;
    let half_h = map.height as f32 * 0.5;
    let mut mesh = BlendedTerrainMesh {
        base_vertices: Vec::with_capacity(w * h * 6),
        skirt_vertices: Vec::new(),
        blend_edges: 0,
        shoreline_edges: 0,
    };
    let edge_width = scale * 0.28;
    let foam_width = scale * 0.26;
    let sand_color = [0.76, 0.67, 0.49, 1.0];
    let foam_color = [0.68, 0.86, 0.91, 0.0];

    for gy in 0..h {
        let z0 = (gy as f32 - half_h) * scale;
        let z1 = z0 + scale;
        for gx in 0..w {
            let x0 = (gx as f32 - half_w) * scale;
            let x1 = x0 + scale;
            let tile = resolve_tile(map, gx as u32, gy as u32);
            let y = if tile.color[3] > 0.5 { 0.0 } else { -0.06 };
            let make_base = |pos, uv| vertex(pos, uv, tile.color, tile.color, tile.layer, tile.layer, 0.0);
            let tl = make_base([x0, y, z0], [x0 * 0.125, z0 * 0.125]);
            let tr = make_base([x1, y, z0], [x1 * 0.125, z0 * 0.125]);
            let bl = make_base([x0, y, z1], [x0 * 0.125, z1 * 0.125]);
            let br = make_base([x1, y, z1], [x1 * 0.125, z1 * 0.125]);
            push_quad(&mut mesh.base_vertices, tl, tr, bl, br);

            for (dx, dy) in [(1i32, 0i32), (0, 1)] {
                let nx = gx as i32 + dx;
                let ny = gy as i32 + dy;
                if nx >= w as i32 || ny >= h as i32 {
                    continue;
                }
                let neighbor = resolve_tile(map, nx as u32, ny as u32);
                if tile.color[3] > 0.5
                    && neighbor.color[3] > 0.5
                    && !tile.ocean
                    && !neighbor.ocean
                    && (tile.id != neighbor.id || tile.name != neighbor.name)
                {
                    mesh.blend_edges += 1;
                    let skirt_y = 0.004 + f32::from(tile.priority.max(neighbor.priority)) * 0.0001;
                    if dx == 1 {
                        emit_strip(
                            &mut mesh.skirt_vertices,
                            [x1 - edge_width, skirt_y, z0],
                            [x1 - edge_width, skirt_y, z1],
                            [x1 + edge_width, skirt_y, z0],
                            [x1 + edge_width, skirt_y, z1],
                            tile.color,
                            neighbor.color,
                            tile.layer,
                            neighbor.layer,
                            edge_width,
                        );
                    } else {
                        emit_strip(
                            &mut mesh.skirt_vertices,
                            [x0, skirt_y, z1 - edge_width],
                            [x1, skirt_y, z1 - edge_width],
                            [x0, skirt_y, z1 + edge_width],
                            [x1, skirt_y, z1 + edge_width],
                            tile.color,
                            neighbor.color,
                            tile.layer,
                            neighbor.layer,
                            edge_width,
                        );
                    }
                }
            }

            if tile.color[3] <= 0.5 || tile.ocean {
                continue;
            }
            let shoreline_dirs = [(-1, 0), (1, 0), (0, -1), (0, 1)];
            for (dx, dy) in shoreline_dirs {
                let nx = gx as i32 + dx;
                let ny = gy as i32 + dy;
                if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                    continue;
                }
                let neighbor = resolve_tile(map, nx as u32, ny as u32);
                if !neighbor.ocean {
                    continue;
                }
                mesh.shoreline_edges += 1;
                let bank_color = mix_rgb(tile.color, sand_color, 0.55);
                let edge_foam = mix_rgb(neighbor.color, foam_color, 0.60);
                let (a0, a1, b0, b1) = match (dx, dy) {
                    (-1, 0) => (
                        [x0 + foam_width * 0.45, -0.018, z0],
                        [x0 + foam_width * 0.45, -0.018, z1],
                        [x0 - foam_width, -0.018, z0],
                        [x0 - foam_width, -0.018, z1],
                    ),
                    (1, 0) => (
                        [x1 - foam_width * 0.45, -0.018, z0],
                        [x1 - foam_width * 0.45, -0.018, z1],
                        [x1 + foam_width, -0.018, z0],
                        [x1 + foam_width, -0.018, z1],
                    ),
                    (0, -1) => (
                        [x0, -0.018, z0 + foam_width * 0.45],
                        [x1, -0.018, z0 + foam_width * 0.45],
                        [x0, -0.018, z0 - foam_width],
                        [x1, -0.018, z0 - foam_width],
                    ),
                    _ => (
                        [x0, -0.018, z1 - foam_width * 0.45],
                        [x1, -0.018, z1 - foam_width * 0.45],
                        [x0, -0.018, z1 + foam_width],
                        [x1, -0.018, z1 + foam_width],
                    ),
                };
                emit_strip(
                    &mut mesh.skirt_vertices,
                    a0,
                    a1,
                    b0,
                    b1,
                    bank_color,
                    edge_foam,
                    tile.layer,
                    neighbor.layer,
                    foam_width,
                );
            }
        }
    }
    mesh
}

#[inline]
fn mix_rgb(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let k = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * k,
        a[1] + (b[1] - a[1]) * k,
        a[2] + (b[2] - a[2]) * k,
        a[3] + (b[3] - a[3]) * k,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn make_map(w: u32, h: u32, tiles: Vec<u16>, map_names: &[(u16, &str)]) -> WorldMapData {
        let tile_id_to_name = map_names.iter().map(|&(id, name)| (id, name.to_string())).collect::<HashMap<_, _>>();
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
    fn multi_biome_map_generates_blend_strips_and_shorelines() {
        let map = make_map(
            4,
            4,
            vec![6, 6, 6, 6, 6, 1, 2, 6, 6, 1, 3, 6, 6, 6, 6, 6],
            &[(1, "GRASS"), (2, "FOREST"), (3, "WOODFLOOR"), (6, "OCEAN_COASTAL")],
        );
        let blended = build_blended_terrain_mesh(&map);
        assert_eq!(blended.base_vertices.len(), 4 * 4 * 6);
        assert!(blended.blend_edges > 0);
        assert_eq!(blended.shoreline_edges, 8);
        assert!(!blended.skirt_vertices.is_empty());
        assert_eq!(blended.skirt_vertices.len() % 6, 0);
        for v in blended.base_vertices.iter().chain(&blended.skirt_vertices) {
            for &c in v.pos.iter().chain(v.uv.iter()).chain(v.color_a.iter()).chain(v.color_b.iter()).chain(std::iter::once(&v.signed_edge_distance)) {
                assert!(c.is_finite(), "non-finite terrain vertex: {v:?}");
            }
        }
    }

    #[test]
    fn three_by_three_emits_each_equal_and_unequal_priority_boundary_once_with_both_layers() {
        let names = ["GRASS", "FUNGUS", "FUNGUSRED", "FOREST", "DIRT", "ROCKY", "SAVANNA", "MUD", "DECIDUOUS"];
        let map_names = names.iter().enumerate().map(|(i, name)| (i as u16 + 1, *name)).collect::<Vec<_>>();
        let map = make_map(3, 3, (1..=9).collect(), &map_names);
        let mesh = build_blended_terrain_mesh(&map);
        let mut expected = HashMap::<(u32, u32), usize>::new();
        for gy in 0..3 {
            for gx in 0..3 {
                let a = resolve_tile(&map, gx, gy);
                for (nx, ny) in [(gx + 1, gy), (gx, gy + 1)] {
                    if nx < 3 && ny < 3 {
                        let b = resolve_tile(&map, nx, ny);
                        if !a.ocean && !b.ocean && a.id != b.id && a.name != b.name {
                            *expected.entry((a.layer, b.layer)).or_default() += 1;
                        }
                    }
                }
            }
        }
        let mut emitted = HashMap::<(u32, u32), usize>::new();
        for strip in mesh.skirt_vertices.chunks_exact(6) {
            let a = strip[0];
            if a.layer_a != a.layer_b && a.color_a[3] > 0.5 && a.color_b[3] > 0.5 {
                assert!(strip.iter().all(|v| v.layer_a == a.layer_a && v.layer_b == a.layer_b));
                assert!(strip.iter().any(|v| v.signed_edge_distance < 0.0));
                assert!(strip.iter().any(|v| v.signed_edge_distance > 0.0));
                *emitted.entry((a.layer_a, a.layer_b)).or_default() += 1;
            }
        }
        assert_eq!(mesh.blend_edges, expected.values().sum::<usize>());
        assert_eq!(emitted, expected);
        assert!(turf_priority_by_name("FUNGUS") == turf_priority_by_name("FUNGUSRED"));
        assert_ne!(turf_priority_by_name("GRASS"), turf_priority_by_name("FOREST"));
    }
}
