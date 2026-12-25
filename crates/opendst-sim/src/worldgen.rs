//! OpenDST v0.2 确定性 Voronoi 7 群系程序化饥荒世界生成器。

use opendst_formats::save::{WorldEntityRecord, WorldMapData};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const TILE_OCEAN_COASTAL: u16 = 201;
pub const TILE_ROAD: u16 = 2;
pub const TILE_ROCKY: u16 = 3;
pub const TILE_SAVANNA: u16 = 5;
pub const TILE_GRASS: u16 = 6;
pub const TILE_FOREST: u16 = 7;
pub const TILE_MARSH: u16 = 8;
pub const TILE_DECIDUOUS: u16 = 30;
pub const TILE_DESERT_DIRT: u16 = 31;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum Biome {
    Ocean = 0,
    SpawnMeadow = 1,
    EvergreenForest = 2,
    DeciduousForest = 3,
    Savanna = 4,
    RockyLand = 5,
    Swamp = 6,
    DragonflyDesert = 7,
}

impl Biome {
    pub fn tile_id(self) -> u16 {
        match self {
            Biome::Ocean => TILE_OCEAN_COASTAL,
            Biome::SpawnMeadow => TILE_GRASS,
            Biome::EvergreenForest => TILE_FOREST,
            Biome::DeciduousForest => TILE_DECIDUOUS,
            Biome::Savanna => TILE_SAVANNA,
            Biome::RockyLand => TILE_ROCKY,
            Biome::Swamp => TILE_MARSH,
            Biome::DragonflyDesert => TILE_DESERT_DIRT,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpawnBlueprint {
    pub prefab: String,
    pub x: f32,
    pub z: f32,
    pub biome: Biome,
}

#[derive(Debug, Clone)]
pub struct GeneratedWorld {
    pub seed: u64,
    pub width: u32,
    pub height: u32,
    pub tile_scale: f32,
    pub map: WorldMapData,
    pub blueprints: Vec<SpawnBlueprint>,
    pub biome_tiles: Vec<u8>,
    pub spawn_point: (f32, f32),
}

struct Rng64(u64);
impl Rng64 {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 { 0x9e37_79b9_7f4a_7c15 } else { seed })
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u64 << 24) as f32)
    }
    fn range_f32(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }
}

fn tile_to_world_pos(tx: u32, tz: u32, width: u32, height: u32, tile_scale: f32) -> (f32, f32) {
    let wx = (tx as f32 - width as f32 * 0.5 + 0.5) * tile_scale;
    let wz = (tz as f32 - height as f32 * 0.5 + 0.5) * tile_scale;
    (wx, wz)
}

fn draw_road(
    tiles: &mut [u16],
    width: u32,
    height: u32,
    x0: i32,
    z0: i32,
    x1: i32,
    z1: i32,
) {
    let dx = (x1 - x0).abs();
    let dz = -(z1 - z0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let sz = if z0 < z1 { 1 } else { -1 };
    let mut err = dx + dz;
    let mut x = x0;
    let mut z = z0;
    loop {
        for oz in 0..=1 {
            for ox in 0..=1 {
                let px = x + ox;
                let pz = z + oz;
                if px >= 0 && pz >= 0 && (px as u32) < width && (pz as u32) < height {
                    let idx = (pz as u32 * width + px as u32) as usize;
                    if tiles[idx] != TILE_OCEAN_COASTAL {
                        tiles[idx] = TILE_ROAD;
                    }
                }
            }
        }
        if x == x1 && z == z1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dz {
            err += dz;
            x += sx;
        }
        if e2 <= dx {
            err += dx;
            z += sz;
        }
    }
}

pub fn generate_voronoi_world(seed: u64, width: u32, height: u32) -> GeneratedWorld {
    let width = width.max(32);
    let height = height.max(32);
    let tile_scale = 4.0f32;
    let mut rng = Rng64::new(seed);

    let cx = width as f32 * 0.5;
    let cz = height as f32 * 0.5;
    let base_rx = width as f32 * 0.41;
    let base_rz = height as f32 * 0.41;
    let phase1 = rng.range_f32(0.0, std::f32::consts::TAU);
    let phase2 = rng.range_f32(0.0, std::f32::consts::TAU);

    // 7 个 Voronoi 群系种子点（中心出生草原 + 周围 6 个扇区）
    let outer_biomes = [
        Biome::EvergreenForest,
        Biome::DeciduousForest,
        Biome::Savanna,
        Biome::RockyLand,
        Biome::Swamp,
        Biome::DragonflyDesert,
    ];
    let mut sites: Vec<(f32, f32, Biome)> = Vec::with_capacity(7);
    sites.push((cx + rng.range_f32(-3.0, 3.0), cz + rng.range_f32(-3.0, 3.0), Biome::SpawnMeadow));
    let base_angle = rng.range_f32(0.0, std::f32::consts::TAU);
    for (i, biome) in outer_biomes.iter().copied().enumerate() {
        let angle = base_angle + (i as f32 / 6.0) * std::f32::consts::TAU + rng.range_f32(-0.18, 0.18);
        let r_frac = rng.range_f32(0.50, 0.68);
        let sx = cx + angle.cos() * base_rx * r_frac;
        let sz = cz + angle.sin() * base_rz * r_frac;
        sites.push((sx, sz, biome));
    }

    let total = (width as usize) * (height as usize);
    let mut tiles = vec![TILE_OCEAN_COASTAL; total];
    let mut biome_tiles = vec![Biome::Ocean as u8; total];

    for tz in 0..height {
        for tx in 0..width {
            let nx = (tx as f32 - cx) / base_rx;
            let ny = (tz as f32 - cz) / base_rz;
            let angle = ny.atan2(nx);
            let wobble = 1.0
                + 0.12 * (angle * 3.0 + phase1).sin()
                + 0.06 * (angle * 5.0 + phase2).cos();
            let dist = (nx * nx + ny * ny).sqrt();
            let idx = (tz * width + tx) as usize;
            if dist > wobble {
                tiles[idx] = TILE_OCEAN_COASTAL;
                biome_tiles[idx] = Biome::Ocean as u8;
                continue;
            }
            let mut best_b = Biome::SpawnMeadow;
            let mut best_d2 = f32::MAX;
            for &(sx, sz, biome) in &sites {
                let dx = tx as f32 - sx;
                let dz = tz as f32 - sz;
                let d2 = dx * dx + dz * dz;
                if d2 < best_d2 {
                    best_d2 = d2;
                    best_b = biome;
                }
            }
            biome_tiles[idx] = best_b as u8;
            tiles[idx] = best_b.tile_id();
        }
    }

    // 用卵石路连接中心草原到所有 6 个外围群系中心
    let (mx, mz) = (sites[0].0.round() as i32, sites[0].1.round() as i32);
    for &(sx, sz, _) in &sites[1..] {
        draw_road(&mut tiles, width, height, mx, mz, sx.round() as i32, sz.round() as i32);
    }

    let spawn_point = tile_to_world_pos(
        sites[0].0.round() as u32,
        sites[0].1.round() as u32,
        width,
        height,
        tile_scale,
    );

    let mut blueprints: Vec<SpawnBlueprint> = Vec::with_capacity(4096);
    // 出生点与必有地标
    blueprints.push(SpawnBlueprint {
        prefab: "multiplayer_portal".into(),
        x: spawn_point.0,
        z: spawn_point.1,
        biome: Biome::SpawnMeadow,
    });
    for &(sx, sz, biome) in &sites[1..] {
        let (wx, wz) = tile_to_world_pos(sx.round() as u32, sz.round() as u32, width, height, tile_scale);
        match biome {
            Biome::DeciduousForest => {
                blueprints.push(SpawnBlueprint { prefab: "pighouse".into(), x: wx, z: wz, biome });
                blueprints.push(SpawnBlueprint { prefab: "pigman".into(), x: wx + 2.5, z: wz, biome });
            }
            Biome::EvergreenForest => {
                blueprints.push(SpawnBlueprint { prefab: "spiderden".into(), x: wx, z: wz, biome });
                blueprints.push(SpawnBlueprint { prefab: "spider".into(), x: wx + 2.0, z: wz + 1.0, biome });
            }
            Biome::DragonflyDesert => {
                blueprints.push(SpawnBlueprint { prefab: "dragonfly".into(), x: wx, z: wz, biome });
                blueprints.push(SpawnBlueprint { prefab: "hound".into(), x: wx + 4.0, z: wz, biome });
            }
            Biome::Swamp => {
                blueprints.push(SpawnBlueprint { prefab: "tentacle".into(), x: wx, z: wz, biome });
            }
            Biome::RockyLand => {
                blueprints.push(SpawnBlueprint { prefab: "rock2".into(), x: wx, z: wz, biome });
            }
            Biome::Savanna => {
                blueprints.push(SpawnBlueprint { prefab: "beefalo".into(), x: wx, z: wz, biome });
            }
            _ => {}
        }
    }

    // 按群系散布资源与生物
    let step = if width >= 200 { 3u32 } else { 2u32 };
    for tz in (2..height - 2).step_by(step as usize) {
        for tx in (2..width - 2).step_by(step as usize) {
            let idx = (tz * width + tx) as usize;
            let b_val = biome_tiles[idx];
            if b_val == Biome::Ocean as u8 || tiles[idx] == TILE_ROAD {
                continue;
            }
            let r = rng.next_f32();
            if r > 0.36 {
                continue;
            }
            let (wx, wz) = tile_to_world_pos(tx, tz, width, height, tile_scale);
            let jx = wx + rng.range_f32(-1.4, 1.4);
            let jz = wz + rng.range_f32(-1.4, 1.4);
            // 出生传送门 8 wu 保护圈
            let pdx = jx - spawn_point.0;
            let pdz = jz - spawn_point.1;
            if pdx * pdx + pdz * pdz < 49.0 {
                continue;
            }
            let (prefab, biome) = match b_val {
                1 => (
                    if r < 0.10 { "berrybush" } else if r < 0.20 { "sapling" } else if r < 0.28 { "grass" } else if r < 0.32 { "flint" } else if r < 0.34 { "twigs" } else { "cutgrass" },
                    Biome::SpawnMeadow,
                ),
                2 => (
                    if r < 0.22 { "evergreen" } else if r < 0.30 { "evergreen_sparse" } else if r < 0.33 { "spider" } else { "spiderden" },
                    Biome::EvergreenForest,
                ),
                3 => (
                    if r < 0.22 { "deciduoustree" } else if r < 0.28 { "berrybush" } else if r < 0.32 { "pigman" } else { "pighouse" },
                    Biome::DeciduousForest,
                ),
                4 => (
                    if r < 0.24 { "grass" } else if r < 0.31 { "rabbit" } else { "beefalo" },
                    Biome::Savanna,
                ),
                5 => (
                    if r < 0.16 { "rock1" } else if r < 0.25 { "rock2" } else if r < 0.30 { "flint" } else if r < 0.33 { "rocks" } else { "goldnugget" },
                    Biome::RockyLand,
                ),
                6 => (
                    if r < 0.16 { "twiggytree" } else if r < 0.28 { "tentacle" } else { "spider" },
                    Biome::Swamp,
                ),
                7 => (
                    if r < 0.20 { "rock1" } else if r < 0.32 { "hound" } else { "flint" },
                    Biome::DragonflyDesert,
                ),
                _ => continue,
            };
            blueprints.push(SpawnBlueprint {
                prefab: prefab.to_owned(),
                x: jx,
                z: jz,
                biome,
            });
        }
    }

    let mut tile_names = HashMap::new();
    tile_names.insert(TILE_OCEAN_COASTAL, "OCEAN_COASTAL".to_owned());
    tile_names.insert(TILE_ROAD, "ROAD".to_owned());
    tile_names.insert(TILE_ROCKY, "ROCKY".to_owned());
    tile_names.insert(TILE_SAVANNA, "SAVANNA".to_owned());
    tile_names.insert(TILE_GRASS, "GRASS".to_owned());
    tile_names.insert(TILE_FOREST, "FOREST".to_owned());
    tile_names.insert(TILE_MARSH, "MARSH".to_owned());
    tile_names.insert(TILE_DECIDUOUS, "DECIDUOUS".to_owned());
    tile_names.insert(TILE_DESERT_DIRT, "DESERT_DIRT".to_owned());

    let entities = blueprints
        .iter()
        .map(|bp| WorldEntityRecord {
            prefab: bp.prefab.clone(),
            x: bp.x,
            y: 0.0,
            z: bp.z,
        })
        .collect();

    let map = WorldMapData {
        width,
        height,
        tile_scale,
        seed: Some(seed),
        tiles,
        tile_id_to_name: tile_names,
        entities,
        world_name: format!("VORONOI_{seed}"),
    };

    GeneratedWorld {
        seed,
        width,
        height,
        tile_scale,
        map,
        blueprints,
        biome_tiles,
        spawn_point,
    }
}

pub fn is_road_tile(map: &WorldMapData, x: f32, z: f32) -> bool {
    let Some((tx, tz)) = map.world_to_tile(x, z) else {
        return false;
    };
    let idx = (tz * map.width + tx) as usize;
    map.tiles.get(idx).copied() == Some(TILE_ROAD)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voronoi_world_deterministic_and_has_all_7_biomes() {
        let a = generate_voronoi_world(20261225, 128, 128);
        let b = generate_voronoi_world(20261225, 128, 128);
        assert_eq!(a.map.tiles, b.map.tiles);
        assert_eq!(a.blueprints.len(), b.blueprints.len());

        let mut seen = [false; 8];
        for &bt in &a.biome_tiles {
            if (bt as usize) < seen.len() {
                seen[bt as usize] = true;
            }
        }
        for b_idx in 0..8 {
            assert!(seen[b_idx], "missing biome index {b_idx}");
        }
        assert!(a.map.tiles.contains(&TILE_ROAD));
        assert!(a.map.tiles.contains(&TILE_OCEAN_COASTAL));
        for req in [
            "multiplayer_portal",
            "evergreen",
            "deciduoustree",
            "rock1",
            "tentacle",
            "dragonfly",
        ] {
            assert!(
                a.blueprints.iter().any(|bp| bp.prefab == req),
                "missing landmark prefab {req}"
            );
        }
    }
}
