//! Deterministic, per-world implementation of the DST world generation grid.
//!
//! The module deliberately has no scripting runtime, GPU, platform, or process-global state. Callers
//! pass closures directly to the rasterization methods.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use std::collections::VecDeque;

pub mod world_tiles {
    pub const INVALID: u16 = 65_535;
    pub const IMPASSABLE: u16 = 1;
    pub const ROAD: u16 = 2;
    pub const ROCKY: u16 = 3;
    pub const DIRT: u16 = 4;
    pub const SAVANNA: u16 = 5;
    pub const GRASS: u16 = 6;
    pub const FOREST: u16 = 7;
    pub const MARSH: u16 = 8;
    pub const WEB: u16 = 9;
    pub const WOODFLOOR: u16 = 10;
    pub const CARPET: u16 = 11;
    pub const CHECKER: u16 = 12;
    pub const CAVE: u16 = 13;
    pub const FUNGUS: u16 = 14;
    pub const SINKHOLE: u16 = 15;
    pub const UNDERROCK: u16 = 16;
    pub const MUD: u16 = 17;
    pub const BRICK: u16 = 18;
    pub const BRICK_GLOW: u16 = 19;
    pub const TILES: u16 = 20;
    pub const TILES_GLOW: u16 = 21;
    pub const TRIM: u16 = 22;
    pub const TRIM_GLOW: u16 = 23;
    pub const FUNGUSRED: u16 = 24;
    pub const FUNGUSGREEN: u16 = 25;
    pub const DECIDUOUS: u16 = 30;
    pub const DESERT_DIRT: u16 = 31;
    pub const SCALE: u16 = 32;
    pub const LAVAARENA_FLOOR: u16 = 33;
    pub const LAVAARENA_TRIM: u16 = 34;
    pub const QUAGMIRE_PEATFOREST: u16 = 35;
    pub const QUAGMIRE_PARKFIELD: u16 = 36;
    pub const QUAGMIRE_PARKSTONE: u16 = 37;
    pub const QUAGMIRE_GATEWAY: u16 = 38;
    pub const QUAGMIRE_SOIL: u16 = 39;
    pub const QUAGMIRE_CITYSTONE: u16 = 41;
    pub const PEBBLEBEACH: u16 = 42;
    pub const METEOR: u16 = 43;
    pub const SHELLBEACH: u16 = 44;
    pub const ARCHIVE: u16 = 45;
    pub const FUNGUSMOON: u16 = 46;
    pub const FARMING_SOIL: u16 = 47;
    pub const FUNGUSMOON_NOISE: u16 = 120;
    pub const METEORMINE_NOISE: u16 = 121;
    pub const METEORCOAST_NOISE: u16 = 122;
    pub const DIRT_NOISE: u16 = 123;
    pub const ABYSS_NOISE: u16 = 124;
    pub const GROUND_NOISE: u16 = 125;
    pub const CAVE_NOISE: u16 = 126;
    pub const FUNGUS_NOISE: u16 = 127;
    pub const UNDERGROUND: u16 = 128;
    pub const WALL_ROCKY: u16 = 151;
    pub const WALL_DIRT: u16 = 152;
    pub const WALL_MARSH: u16 = 153;
    pub const WALL_CAVE: u16 = 154;
    pub const WALL_FUNGUS: u16 = 155;
    pub const WALL_SINKHOLE: u16 = 156;
    pub const WALL_MUD: u16 = 157;
    pub const WALL_TOP: u16 = 158;
    pub const WALL_WOOD: u16 = 159;
    pub const WALL_HUNESTONE: u16 = 160;
    pub const WALL_HUNESTONE_GLOW: u16 = 161;
    pub const WALL_STONEEYE: u16 = 162;
    pub const WALL_STONEEYE_GLOW: u16 = 163;
    pub const FAKE_GROUND: u16 = 200;
    pub const OCEAN_COASTAL: u16 = 201;
    pub const OCEAN_START: u16 = 201;
    pub const OCEAN_COASTAL_SHORE: u16 = 202;
    pub const OCEAN_SWELL: u16 = 203;
    pub const OCEAN_ROUGH: u16 = 204;
    pub const OCEAN_BRINEPOOL: u16 = 205;
    pub const OCEAN_BRINEPOOL_SHORE: u16 = 206;
    pub const OCEAN_HAZARDOUS: u16 = 207;
    pub const OCEAN_WATERLOG: u16 = 208;
    pub const OCEAN_END: u16 = 247;

    /// Returns all 76 official Steam DST `GROUND` / `WORLD_TILES` name-to-ID pairs
    /// matching `.cache/dst_oracle/world_tiles.json`.
    pub fn world_tile_entries() -> [(&'static str, u16); 76] {
        [
            ("IMPASSABLE", IMPASSABLE),
            ("ROAD", ROAD),
            ("ROCKY", ROCKY),
            ("DIRT", DIRT),
            ("SAVANNA", SAVANNA),
            ("GRASS", GRASS),
            ("FOREST", FOREST),
            ("MARSH", MARSH),
            ("WEB", WEB),
            ("WOODFLOOR", WOODFLOOR),
            ("CARPET", CARPET),
            ("CHECKER", CHECKER),
            ("CAVE", CAVE),
            ("FUNGUS", FUNGUS),
            ("SINKHOLE", SINKHOLE),
            ("UNDERROCK", UNDERROCK),
            ("MUD", MUD),
            ("BRICK", BRICK),
            ("BRICK_GLOW", BRICK_GLOW),
            ("TILES", TILES),
            ("TILES_GLOW", TILES_GLOW),
            ("TRIM", TRIM),
            ("TRIM_GLOW", TRIM_GLOW),
            ("FUNGUSRED", FUNGUSRED),
            ("FUNGUSGREEN", FUNGUSGREEN),
            ("DECIDUOUS", DECIDUOUS),
            ("DESERT_DIRT", DESERT_DIRT),
            ("SCALE", SCALE),
            ("LAVAARENA_FLOOR", LAVAARENA_FLOOR),
            ("LAVAARENA_TRIM", LAVAARENA_TRIM),
            ("QUAGMIRE_PEATFOREST", QUAGMIRE_PEATFOREST),
            ("QUAGMIRE_PARKFIELD", QUAGMIRE_PARKFIELD),
            ("QUAGMIRE_PARKSTONE", QUAGMIRE_PARKSTONE),
            ("QUAGMIRE_GATEWAY", QUAGMIRE_GATEWAY),
            ("QUAGMIRE_SOIL", QUAGMIRE_SOIL),
            ("QUAGMIRE_CITYSTONE", QUAGMIRE_CITYSTONE),
            ("PEBBLEBEACH", PEBBLEBEACH),
            ("METEOR", METEOR),
            ("SHELLBEACH", SHELLBEACH),
            ("ARCHIVE", ARCHIVE),
            ("FUNGUSMOON", FUNGUSMOON),
            ("FARMING_SOIL", FARMING_SOIL),
            ("FUNGUSMOON_NOISE", FUNGUSMOON_NOISE),
            ("METEORMINE_NOISE", METEORMINE_NOISE),
            ("METEORCOAST_NOISE", METEORCOAST_NOISE),
            ("DIRT_NOISE", DIRT_NOISE),
            ("ABYSS_NOISE", ABYSS_NOISE),
            ("GROUND_NOISE", GROUND_NOISE),
            ("CAVE_NOISE", CAVE_NOISE),
            ("FUNGUS_NOISE", FUNGUS_NOISE),
            ("UNDERGROUND", UNDERGROUND),
            ("WALL_ROCKY", WALL_ROCKY),
            ("WALL_DIRT", WALL_DIRT),
            ("WALL_MARSH", WALL_MARSH),
            ("WALL_CAVE", WALL_CAVE),
            ("WALL_FUNGUS", WALL_FUNGUS),
            ("WALL_SINKHOLE", WALL_SINKHOLE),
            ("WALL_MUD", WALL_MUD),
            ("WALL_TOP", WALL_TOP),
            ("WALL_WOOD", WALL_WOOD),
            ("WALL_HUNESTONE", WALL_HUNESTONE),
            ("WALL_HUNESTONE_GLOW", WALL_HUNESTONE_GLOW),
            ("WALL_STONEEYE", WALL_STONEEYE),
            ("WALL_STONEEYE_GLOW", WALL_STONEEYE_GLOW),
            ("FAKE_GROUND", FAKE_GROUND),
            ("OCEAN_COASTAL", OCEAN_COASTAL),
            ("OCEAN_START", OCEAN_START),
            ("OCEAN_COASTAL_SHORE", OCEAN_COASTAL_SHORE),
            ("OCEAN_SWELL", OCEAN_SWELL),
            ("OCEAN_ROUGH", OCEAN_ROUGH),
            ("OCEAN_BRINEPOOL", OCEAN_BRINEPOOL),
            ("OCEAN_BRINEPOOL_SHORE", OCEAN_BRINEPOOL_SHORE),
            ("OCEAN_HAZARDOUS", OCEAN_HAZARDOUS),
            ("OCEAN_WATERLOG", OCEAN_WATERLOG),
            ("OCEAN_END", OCEAN_END),
            ("INVALID", INVALID),
        ]
    }
}

pub mod node_type {
    pub const DEFAULT: i32 = 0;
    pub const BLANK: i32 = 1;
    pub const BACKGROUND: i32 = 2;
    pub const RANDOM: i32 = 3;
    pub const BLOCKER: i32 = 4;
    pub const ROOM: i32 = 5;
    pub const BACKGROUND_ROOM: i32 = 6;
    pub const SEPARATED_ROOM: i32 = 7;
}

pub mod ca_seed_mode {
    pub const SEED_RANDOM: i32 = 0;
    pub const SEED_CENTROID: i32 = 1;
    pub const SEED_SITE: i32 = 2;
    pub const SEED_WALLS: i32 = 3;
}

pub mod maze_type {
    pub const DFS_4WAY_META: i32 = 0;
    pub const DFS_4WAY: i32 = 1;
    pub const DFS_8WAY: i32 = 2;
    pub const GROWINGTREE_4WAY: i32 = 3;
    pub const GROWINGTREE_8WAY: i32 = 4;
    pub const GROWINGTREE_4WAY_INV: i32 = 5;
}

pub mod layout_position {
    pub const RANDOM: i32 = 0;
    pub const CENTER: i32 = 1;
}

pub mod place_mask {
    pub const NORMAL: i32 = 0;
    pub const IGNORE_IMPASSABLE: i32 = 1;
    pub const IGNORE_BARREN: i32 = 2;
    pub const IGNORE_RESERVED: i32 = 4;
}

pub mod site_flags {
    pub const FORCE_CONNECTED: u32 = 0x000002;
    pub const ROAD_POISON: u32 = 0x000004;
}

pub mod maze_exits {
    pub const NORTH: i32 = 1;
    pub const EAST: i32 = 2;
    pub const SOUTH: i32 = 4;
    pub const WEST: i32 = 8;
}

const PERMUTATION: [u8; 256] = [
    151, 160, 137, 91, 90, 15, 131, 13, 201, 95, 96, 53, 194, 233, 7, 225, 140, 36, 103,
    30, 69, 142, 8, 99, 37, 240, 21, 10, 23, 190, 6, 148, 247, 120, 234, 75, 0, 26, 197,
    62, 94, 252, 219, 203, 117, 35, 11, 32, 57, 177, 33, 88, 237, 149, 56, 87, 174, 20,
    125, 136, 171, 168, 68, 175, 74, 165, 71, 134, 139, 48, 27, 166, 77, 146, 158, 231,
    83, 111, 229, 122, 60, 211, 133, 230, 220, 105, 92, 41, 55, 46, 245, 40, 244, 102,
    143, 54, 65, 25, 63, 161, 1, 216, 80, 73, 209, 76, 132, 187, 208, 89, 18, 169, 200,
    196, 135, 130, 116, 188, 159, 86, 164, 100, 109, 198, 173, 186, 3, 64, 52, 217, 226,
    250, 124, 123, 5, 202, 38, 147, 118, 126, 255, 82, 85, 212, 207, 206, 59, 227, 47,
    16, 58, 17, 182, 189, 28, 42, 223, 183, 170, 213, 119, 248, 152, 2, 44, 154, 163,
    70, 221, 153, 101, 155, 167, 43, 172, 9, 129, 22, 39, 253, 19, 98, 108, 110, 79,
    113, 224, 232, 178, 185, 112, 104, 218, 246, 97, 228, 251, 34, 242, 193, 238, 210,
    144, 12, 191, 179, 162, 241, 81, 51, 145, 235, 249, 14, 239, 107, 49, 192, 214, 31,
    181, 199, 106, 157, 184, 84, 204, 176, 115, 121, 50, 45, 127, 4, 150, 254, 138, 236,
    205, 93, 222, 114, 67, 29, 24, 72, 243, 141, 128, 195, 78, 66, 215, 61, 156, 180,
];

fn fade(t: f64) -> f64 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + t * (b - a)
}

fn grad(hash: u8, x: f64, y: f64, z: f64) -> f64 {
    let h = hash & 15;
    let u = if h < 8 { x } else { y };
    let v = if h < 4 {
        y
    } else if h == 12 || h == 14 {
        x
    } else {
        z
    };
    (if h & 1 == 0 { u } else { -u }) + (if h & 2 == 0 { v } else { -v })
}

/// Classic improved 3D Perlin gradient noise, mapped to `[0, 1]`.
pub fn perlin_3d(x: f64, y: f64, z: f64) -> f64 {
    if !x.is_finite() || !y.is_finite() || !z.is_finite() {
        return 0.5;
    }
    let xf = x.floor();
    let yf = y.floor();
    let zf = z.floor();
    let xi = (xf as i64 & 255) as usize;
    let yi = (yf as i64 & 255) as usize;
    let zi = (zf as i64 & 255) as usize;
    let x = x - xf;
    let y = y - yf;
    let z = z - zf;
    let u = fade(x);
    let v = fade(y);
    let w = fade(z);
    let p = |i: usize| PERMUTATION[i & 255] as usize;
    let aa = p(p(xi) + yi) + zi;
    let ab = p(p(xi) + yi + 1) + zi;
    let ba = p(p(xi + 1) + yi) + zi;
    let bb = p(p(xi + 1) + yi + 1) + zi;
    let x1 = lerp(grad(PERMUTATION[aa & 255], x, y, z), grad(PERMUTATION[ba & 255], x - 1.0, y, z), u);
    let x2 = lerp(grad(PERMUTATION[ab & 255], x, y - 1.0, z), grad(PERMUTATION[bb & 255], x - 1.0, y - 1.0, z), u);
    let y1 = lerp(x1, x2, v);
    let x3 = lerp(grad(PERMUTATION[(aa + 1) & 255], x, y, z - 1.0), grad(PERMUTATION[(ba + 1) & 255], x - 1.0, y, z - 1.0), u);
    let x4 = lerp(grad(PERMUTATION[(ab + 1) & 255], x, y - 1.0, z - 1.0), grad(PERMUTATION[(bb + 1) & 255], x - 1.0, y - 1.0, z - 1.0), u);
    (lerp(y1, lerp(x3, x4, v), w) * 0.5 + 0.5).clamp(0.0, 1.0)
}

pub fn perlin_3d_unit(x: f64, y: f64, z: f64) -> f64 {
    perlin_3d(x, y, z)
}

pub fn is_land_tile(tile: u16) -> bool {
    (2..=127).contains(&tile) || (256..=10_496).contains(&tile)
}

pub fn is_ocean_tile(tile: u16) -> bool {
    (201..=247).contains(&tile) || (10_497..=14_593).contains(&tile)
}

pub fn is_impassable_tile(tile: u16) -> bool {
    tile == world_tiles::IMPASSABLE || (128..=200).contains(&tile) || (14_594..=18_690).contains(&tile)
}

pub fn is_invalid_tile(tile: u16) -> bool {
    tile == 0 || tile == world_tiles::INVALID
}

pub fn is_noise_tile(tile: u16) -> bool {
    (110..=127).contains(&tile) || (8_449..=10_496).contains(&tile)
}

/// Even-odd point-in-polygon test. Boundary points count as inside.
pub fn point_in_polygon(x: f64, y: f64, poly: &[(f64, f64)]) -> bool {
    if poly.len() < 3 || !x.is_finite() || !y.is_finite() {
        return false;
    }
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        let cross = (x - xi) * (yj - yi) - (y - yi) * (xj - xi);
        if cross.abs() <= 1e-9
            && x >= xi.min(xj) - 1e-9
            && x <= xi.max(xj) + 1e-9
            && y >= yi.min(yj) - 1e-9
            && y <= yi.max(yj) + 1e-9
        {
            return true;
        }
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

pub fn parse_node_type_str(s: &str) -> i32 {
    match s.to_ascii_lowercase().as_str() {
        "blank" => node_type::BLANK,
        "background" => node_type::BACKGROUND,
        "random" => node_type::RANDOM,
        "blocker" => node_type::BLOCKER,
        "room" => node_type::ROOM,
        "backgroundroom" | "background_room" => node_type::BACKGROUND_ROOM,
        "separatedroom" | "separated_room" => node_type::SEPARATED_ROOM,
        _ => node_type::DEFAULT,
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct EncodedWorldMap {
    pub tiles: String,
    pub tiledata: String,
    pub nav: String,
    pub adj: String,
    pub nodeidtilemap: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RoadResult {
    pub num_roads: i32,
    pub weight: i32,
    pub xs: Vec<f64>,
    pub ys: Vec<f64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SitePoints {
    pub xs: Vec<i32>,
    pub ys: Vec<i32>,
    pub types: Vec<u16>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MazePoints {
    pub xs: Vec<i32>,
    pub ys: Vec<i32>,
    pub types: Vec<i32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct WormholeExtra {
    pub wx1: Vec<f64>,
    pub wy1: Vec<f64>,
    pub wx2: Vec<f64>,
    pub wy2: Vec<f64>,
}

#[derive(Debug, Clone)]
struct SiteNode {
    id: String,
    parent: Option<usize>,
    children: Vec<usize>,
    ground_tile: u16,
    color: [f64; 4],
    node_type: i32,
    internal_type: i32,
    flags: u32,
    links_cleared: bool,
    pos: (f64, f64),
    positioned: bool,
    island: bool,
    radius: f64,
    polygon: Vec<(f64, f64)>,
    centroid: (f64, f64),
    area: i32,
    total_sum: (f64, f64, usize),
    land_sum: (f64, f64, usize),
}

impl SiteNode {
    fn new(id: String) -> Self {
        Self {
            id,
            parent: None,
            children: Vec::new(),
            ground_tile: world_tiles::DIRT,
            color: [1.0; 4],
            node_type: node_type::DEFAULT,
            internal_type: 0,
            flags: 0,
            links_cleared: false,
            pos: (0.0, 0.0),
            positioned: false,
            island: false,
            radius: 4.0,
            polygon: Vec::new(),
            centroid: (0.0, 0.0),
            area: 0,
            total_sum: (0.0, 0.0, 0),
            land_sum: (0.0, 0.0, 0),
        }
    }

    fn refresh_centroid(&mut self) {
        let (sx, sy, n) = if self.node_type == node_type::BLANK || self.land_sum.2 == 0 {
            self.total_sum
        } else {
            self.land_sum
        };
        self.centroid = if n > 0 { (sx / n as f64, sy / n as f64) } else { self.pos };
    }
}

#[derive(Debug, Clone, Copy)]
struct Link {
    a: usize,
    b: usize,
    external: bool,
}

#[derive(Debug, Clone)]
struct GeneratedRoad {
    weight: i32,
    points: Vec<(f64, f64)>,
}

/// Pure Rust, deterministic world generation state. Each instance owns all mutable state.
#[derive(Debug, Clone)]
pub struct WorldSimState {
    width: u32,
    height: u32,
    base_seed: u64,
    rng_state: u64,
    retry_count: u64,
    sites: Vec<SiteNode>,
    site_index: HashMap<String, usize>,
    links: Vec<Link>,
    tiles: Vec<u16>,
    tiledata: Vec<[u8; 2]>,
    node_id_tile_map: Vec<u16>,
    site_owner: Vec<i32>,
    reserved: Vec<bool>,
    safe_from_disconnect: Vec<bool>,
    barren_or_reserved_tile: u16,
    ca_layers: HashMap<usize, Vec<(usize, u16)>>,
    road_params: (i32, f64, f64, f64, f64, f64),
    roads: Vec<GeneratedRoad>,
    extra_wormholes: WormholeExtra,
    save_buffer: String,
}

pub type WorldSimCore = WorldSimState;

impl Default for WorldSimState {
    fn default() -> Self {
        Self::new(0x4F50_454E_4453_5403)
    }
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

impl WorldSimState {
    pub fn new(seed: u64) -> Self {
        Self {
            width: 0,
            height: 0,
            base_seed: seed,
            rng_state: splitmix64(seed),
            retry_count: 0,
            sites: Vec::new(),
            site_index: HashMap::default(),
            links: Vec::new(),
            tiles: Vec::new(),
            tiledata: Vec::new(),
            node_id_tile_map: Vec::new(),
            site_owner: Vec::new(),
            reserved: Vec::new(),
            safe_from_disconnect: Vec::new(),
            barren_or_reserved_tile: world_tiles::ROAD,
            ca_layers: HashMap::default(),
            road_params: (50, 2.0, 3.0, 0.5, 1.0, 1.0),
            roads: Vec::new(),
            extra_wormholes: WormholeExtra::default(),
            save_buffer: String::new(),
        }
    }

    fn rand_u64(&mut self) -> u64 {
        self.rng_state = self.rng_state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng_state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn rand_index(&mut self, len: usize) -> usize {
        if len == 0 { 0 } else { (self.rand_u64() as usize) % len }
    }

    fn shuffle<T>(&mut self, values: &mut [T]) {
        for i in (1..values.len()).rev() {
            let j = self.rand_index(i + 1);
            values.swap(i, j);
        }
    }

    fn ensure_site(&mut self, id: &str) -> usize {
        if let Some(&idx) = self.site_index.get(id) {
            return idx;
        }
        let idx = self.sites.len();
        self.sites.push(SiteNode::new(id.to_owned()));
        self.site_index.insert(id.to_owned(), idx);
        idx
    }

    fn leaf_indices(&self) -> Vec<usize> {
        self.sites.iter().enumerate().filter_map(|(i, s)| {
            (!s.id.eq("root") && s.children.is_empty()).then_some(i)
        }).collect()
    }

    fn dimensions_len(&self) -> usize {
        (self.width as usize).saturating_mul(self.height as usize)
    }

    fn idx(&self, x: i32, y: i32) -> Option<usize> {
        if x < 0 || y < 0 || x as u32 >= self.width || y as u32 >= self.height {
            None
        } else {
            Some(y as usize * self.width as usize + x as usize)
        }
    }

    fn floor_xy(x: f64, y: f64) -> Option<(i32, i32)> {
        if !x.is_finite() || !y.is_finite() || x < i32::MIN as f64 || x > i32::MAX as f64 || y < i32::MIN as f64 || y > i32::MAX as f64 {
            None
        } else {
            Some((x.floor() as i32, y.floor() as i32))
        }
    }

    fn site_idx(&self, id: &str) -> Option<usize> {
        self.site_index.get(id).copied()
    }

    fn tile_value(&self, idx: usize) -> u16 {
        self.tiles.get(idx).copied().unwrap_or(world_tiles::IMPASSABLE)
    }

    fn neighbors4(&self, idx: usize) -> [Option<usize>; 4] {
        let w = self.width as usize;
        let h = self.height as usize;
        let x = idx % w;
        let y = idx / w;
        [
            (y > 0).then_some(idx.wrapping_sub(w)),
            (x + 1 < w).then_some(idx + 1),
            (y + 1 < h).then_some(idx + w),
            (x > 0).then_some(idx.wrapping_sub(1)),
        ]
    }

    fn components(&self, include_fake: bool) -> (Vec<i32>, Vec<Vec<usize>>) {
        let len = self.tiles.len();
        let mut labels = vec![-1; len];
        let mut components = Vec::new();
        for start in 0..len {
            let tile = self.tiles[start];
            if labels[start] >= 0 || !(is_land_tile(tile) || (include_fake && tile == world_tiles::FAKE_GROUND)) {
                continue;
            }
            let label = components.len() as i32;
            let mut queue = VecDeque::from([start]);
            let mut comp = Vec::new();
            labels[start] = label;
            while let Some(idx) = queue.pop_front() {
                comp.push(idx);
                for next in self.neighbors4(idx).into_iter().flatten() {
                    let t = self.tiles[next];
                    if labels[next] < 0 && (is_land_tile(t) || (include_fake && t == world_tiles::FAKE_GROUND)) {
                        labels[next] = label;
                        queue.push_back(next);
                    }
                }
            }
            components.push(comp);
        }
        (labels, components)
    }

    fn update_site_stats(&mut self) {
        let mut count = vec![0i32; self.sites.len()];
        let mut sums = vec![(0.0, 0.0, 0usize); self.sites.len()];
        let mut land_sums = vec![(0.0, 0.0, 0usize); self.sites.len()];
        let w = self.width as usize;
        for (idx, &owner) in self.site_owner.iter().enumerate() {
            if owner < 0 || owner as usize >= self.sites.len() { continue; }
            let owner = owner as usize;
            let x = (idx % w) as f64;
            let y = (idx / w) as f64;
            count[owner] += 1;
            sums[owner].0 += x;
            sums[owner].1 += y;
            sums[owner].2 += 1;
            if is_land_tile(self.tile_value(idx)) {
                land_sums[owner].0 += x;
                land_sums[owner].1 += y;
                land_sums[owner].2 += 1;
            }
        }
        for (i, site) in self.sites.iter_mut().enumerate() {
            site.area = count[i];
            site.total_sum = sums[i];
            site.land_sum = land_sums[i];
            site.refresh_centroid();
        }
    }

    pub fn set_seed(&mut self, seed: u64) {
        self.base_seed = seed;
        self.retry_count = 0;
        self.rng_state = splitmix64(seed);
    }

    pub fn reset_all(&mut self) {
        self.retry_count = self.retry_count.wrapping_add(1);
        self.rng_state = splitmix64(self.base_seed ^ self.retry_count.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        self.width = 0;
        self.height = 0;
        self.sites.clear();
        self.site_index.clear();
        self.links.clear();
        self.tiles.clear();
        self.tiledata.clear();
        self.node_id_tile_map.clear();
        self.site_owner.clear();
        self.reserved.clear();
        self.safe_from_disconnect.clear();
        self.barren_or_reserved_tile = world_tiles::ROAD;
        self.ca_layers.clear();
        self.road_params = (50, 2.0, 3.0, 0.5, 1.0, 1.0);
        self.roads.clear();
        self.extra_wormholes = WormholeExtra::default();
        self.save_buffer.clear();
    }

    pub fn set_world_size(&mut self, width: i32, height: i32) {
        self.width = width.max(0) as u32;
        self.height = height.max(0) as u32;
        let len = self.dimensions_len();
        self.tiles = vec![world_tiles::IMPASSABLE; len];
        self.tiledata = vec![[0xFF, 0x80]; len];
        self.node_id_tile_map = vec![0; len];
        self.site_owner = vec![-1; len];
        self.reserved = vec![false; len];
        self.safe_from_disconnect = vec![false; len];
    }

    pub fn get_world_size(&self) -> (i32, i32) {
        (self.width as i32, self.height as i32)
    }

    pub fn add_child(&mut self, parent_id: &str, child_id: &str, ground_tile: u16, r: f64, g: f64, b: f64, a: f64, node_type: i32, internal_type: i32) {
        let existed = self.site_index.contains_key(child_id);
        let parent = self.ensure_site(parent_id);
        let child = self.ensure_site(child_id);
        if !self.sites[parent].children.contains(&child) {
            self.sites[parent].children.push(child);
        }
        self.sites[child].parent = Some(parent);
        let site = &mut self.sites[child];
        site.ground_tile = ground_tile;
        site.color = [r, g, b, a];
        site.node_type = node_type.clamp(0, 7);
        site.internal_type = internal_type;
        if !existed {
            site.positioned = false;
            site.polygon.clear();
        }
        self.ca_layers.remove(&child);
    }

    fn add_link_inner(&mut self, node1_id: &str, node2_id: &str, external: bool) {
        let Some(a) = self.site_idx(node1_id) else { return; };
        let Some(b) = self.site_idx(node2_id) else { return; };
        if a == b { return; }
        let (a, b) = if a < b { (a, b) } else { (b, a) };
        if !self.links.iter().any(|link| link.a == a && link.b == b && link.external == external) {
            self.links.push(Link { a, b, external });
        }
    }

    pub fn add_link(&mut self, node1_id: &str, node2_id: &str) { self.add_link_inner(node1_id, node2_id, false); }
    pub fn add_edge(&mut self, node1_id: &str, node2_id: &str) { self.add_link(node1_id, node2_id); }
    pub fn add_external_link(&mut self, node1_id: &str, node2_id: &str) { self.add_link_inner(node1_id, node2_id, true); }

    pub fn clear_node_links(&mut self, node_id: &str) {
        if let Some(index) = self.site_idx(node_id) {
            self.links.retain(|link| link.a != index && link.b != index);
            self.sites[index].links_cleared = true;
        }
    }

    pub fn set_site_flags(&mut self, site_id: &str, flags: u32) {
        if let Some(index) = self.site_idx(site_id) { self.sites[index].flags = flags; }
    }

    pub fn get_children_for_site(&self, site_id: &str) -> Vec<String> {
        self.site_idx(site_id).map(|i| self.sites[i].children.iter().map(|&c| self.sites[c].id.clone()).collect()).unwrap_or_default()
    }

    pub fn set_points_barren_or_reserved_tile(&mut self, tile_id: u16) { self.barren_or_reserved_tile = tile_id; }

    fn top_task(&self, site: usize) -> usize {
        let mut current = site;
        let mut last = site;
        while let Some(parent) = self.sites[current].parent {
            if self.sites[parent].id == "root" { return current; }
            last = parent;
            current = parent;
        }
        last
    }

    fn stable_hash(text: &str) -> u64 {
        text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| (hash ^ byte as u64).wrapping_mul(0x100_0000_01b3))
    }

    pub fn world_gen_initialize_node_points(&mut self) {
        let leaves = self.leaf_indices();
        if leaves.is_empty() { return; }
        let mut tasks = Vec::new();
        for &leaf in &leaves {
            let task = self.top_task(leaf);
            if !tasks.contains(&task) { tasks.push(task); }
        }
        let task_pos: HashMap<usize, usize> = tasks.iter().enumerate().map(|(i, &task)| (task, i)).collect();
        let mut task_edges = vec![Vec::<usize>::new(); tasks.len()];
        for link in &self.links {
            if !leaves.contains(&link.a) || !leaves.contains(&link.b) { continue; }
            let a = task_pos[&self.top_task(link.a)];
            let b = task_pos[&self.top_task(link.b)];
            if a != b && !task_edges[a].contains(&b) { task_edges[a].push(b); task_edges[b].push(a); }
        }
        let mut task_centers = vec![None; tasks.len()];
        task_centers[0] = Some((0.0, 0.0));
        let mut placed = vec![0usize];
        while let Some(parent) = placed.pop() {
            let (px, py) = task_centers[parent].unwrap_or((0.0, 0.0));
            let mut children = task_edges[parent].clone();
            children.sort_unstable();
            for child in children {
                if task_centers[child].is_some() { continue; }
                let angle = ((Self::stable_hash(&self.sites[tasks[child]].id) % 6283) as f64 / 1000.0)
                    + (task_edges[parent].len() as f64 * 0.47);
                task_centers[child] = Some((px + angle.cos() * 82.0, py + angle.sin() * 82.0));
                placed.push(child);
            }
        }
        for i in 0..tasks.len() {
            if task_centers[i].is_none() {
                let angle = i as f64 * 2.399_963_229_728_653;
                let radius = 90.0 + (i as f64).sqrt() * 36.0;
                task_centers[i] = Some((angle.cos() * radius, angle.sin() * radius));
            }
        }

        let leaf_pos: HashMap<usize, usize> = leaves.iter().enumerate().map(|(i, &site)| (site, i)).collect();
        let mut room_edges = vec![Vec::<usize>::new(); leaves.len()];
        for link in &self.links {
            if let (Some(&a), Some(&b)) = (leaf_pos.get(&link.a), leaf_pos.get(&link.b)) {
                if !room_edges[a].contains(&b) { room_edges[a].push(b); room_edges[b].push(a); }
            }
        }
        let mut assigned = vec![false; leaves.len()];
        for task in 0..tasks.len() {
            let center = task_centers[task].unwrap_or((0.0, 0.0));
            let members: Vec<usize> = leaves.iter().enumerate().filter_map(|(p, &site)| (self.top_task(site) == tasks[task]).then_some(p)).collect();
            let Some(&start) = members.first() else { continue; };
            if assigned[start] { continue; }
            let mut queue = VecDeque::from([start]);
            assigned[start] = true;
            self.sites[leaves[start]].pos = center;
            self.sites[leaves[start]].positioned = true;
            while let Some(parent) = queue.pop_front() {
                let base = self.sites[leaves[parent]].pos;
                let mut neighbors = room_edges[parent].clone();
                neighbors.retain(|&n| self.top_task(leaves[n]) == tasks[task]);
                neighbors.sort_unstable();
                for (ordinal, child) in neighbors.into_iter().enumerate() {
                    if assigned[child] { continue; }
                    let angle = (Self::stable_hash(&self.sites[leaves[child]].id) % 6283) as f64 / 1000.0
                        + ordinal as f64 * 2.094_395_102_393_195_3;
                    self.sites[leaves[child]].pos = (base.0 + angle.cos() * 23.0, base.1 + angle.sin() * 23.0);
                    self.sites[leaves[child]].positioned = true;
                    assigned[child] = true;
                    queue.push_back(child);
                }
            }
            for &member in &members {
                if !assigned[member] {
                    let angle = (Self::stable_hash(&self.sites[leaves[member]].id) % 6283) as f64 / 1000.0;
                    let radius = 24.0 + (member % 5) as f64 * 5.0;
                    self.sites[leaves[member]].pos = (center.0 + angle.cos() * radius, center.1 + angle.sin() * radius);
                    self.sites[leaves[member]].positioned = true;
                    assigned[member] = true;
                }
            }
        }
        for (p, &site) in leaves.iter().enumerate() {
            if !assigned[p] {
                let angle = (Self::stable_hash(&self.sites[site].id) % 6283) as f64 / 1000.0;
                self.sites[site].pos = (angle.cos() * 16.0, angle.sin() * 16.0);
                self.sites[site].positioned = true;
            }
        }
    }

    pub fn world_gen_voronoi_pass(&mut self, iterations: i32) {
        let leaves = self.leaf_indices();
        if leaves.len() < 2 { return; }
        let leaf_pos: HashMap<usize, usize> = leaves.iter().enumerate().map(|(i, &site)| (site, i)).collect();
        let edges: Vec<(usize, usize)> = self.links.iter().filter_map(|link| {
            Some((*leaf_pos.get(&link.a)?, *leaf_pos.get(&link.b)?))
        }).collect();
        let passes = iterations.clamp(0, 120) as usize;
        for pass in 0..passes {
            let mut force = vec![(0.0f64, 0.0f64); leaves.len()];
            for a in 0..leaves.len() {
                for b in a + 1..leaves.len() {
                    let pa = self.sites[leaves[a]].pos;
                    let pb = self.sites[leaves[b]].pos;
                    let dx = pa.0 - pb.0;
                    let dy = pa.1 - pb.1;
                    let d2 = (dx * dx + dy * dy).max(4.0);
                    let scale = 22.0 / d2;
                    force[a].0 += dx * scale;
                    force[a].1 += dy * scale;
                    force[b].0 -= dx * scale;
                    force[b].1 -= dy * scale;
                }
            }
            for &(a, b) in &edges {
                let pa = self.sites[leaves[a]].pos;
                let pb = self.sites[leaves[b]].pos;
                let dx = pb.0 - pa.0;
                let dy = pb.1 - pa.1;
                let d = (dx * dx + dy * dy).sqrt().max(0.01);
                let strength = if self.sites[leaves[a]].island || self.sites[leaves[b]].island { 0.018 } else { 0.055 };
                let pull = (d - 25.0) * strength;
                force[a].0 += dx / d * pull;
                force[a].1 += dy / d * pull;
                force[b].0 -= dx / d * pull;
                force[b].1 -= dy / d * pull;
            }
            let cooling = 0.45 * (1.0 - pass as f64 / (passes.max(1) as f64 * 1.4));
            for (p, &site) in leaves.iter().enumerate() {
                if self.sites[site].island && edges.iter().all(|&(a, b)| leaves[a] != site && leaves[b] != site) { continue; }
                self.sites[site].pos.0 += force[p].0.clamp(-1.5, 1.5) * cooling;
                self.sites[site].pos.1 += force[p].1.clamp(-1.5, 1.5) * cooling;
            }
        }
    }

    fn positioned_descendant_center(&self, site: usize) -> Option<(f64, f64)> {
        if self.sites[site].children.is_empty() {
            return self.sites[site].positioned.then_some(self.sites[site].pos);
        }
        let mut x = 0.0;
        let mut y = 0.0;
        let mut count = 0.0;
        for &child in &self.sites[site].children {
            if let Some((cx, cy)) = self.positioned_descendant_center(child) { x += cx; y += cy; count += 1.0; }
        }
        (count > 0.0).then_some((x / count, y / count))
    }

    pub fn world_gen_add_new_positions(&mut self) {
        let leaves = self.leaf_indices();
        let positioned: Vec<usize> = leaves.iter().copied().filter(|&i| self.sites[i].positioned).collect();
        let mut groups = Vec::new();
        for &site in &leaves {
            if !self.sites[site].positioned {
                let group = self.top_task(site);
                if !groups.contains(&group) { groups.push(group); }
            }
        }
        if groups.is_empty() { return; }
        let mut cx = 0.0;
        let mut cy = 0.0;
        if !positioned.is_empty() {
            for &site in &positioned { cx += self.sites[site].pos.0; cy += self.sites[site].pos.1; }
            cx /= positioned.len() as f64;
            cy /= positioned.len() as f64;
        }
        let gap = 74.0;
        for (group_offset, &group) in groups.iter().enumerate() {
            let members: Vec<usize> = leaves.iter().copied().filter(|&site| !self.sites[site].positioned && self.top_task(site) == group).collect();
            let mut anchor = None;
            for external_only in [true, false] {
                if anchor.is_some() { break; }
                for link in self.links.iter().filter(|link| !external_only || link.external) {
                    let a_group = self.top_task(link.a);
                    let b_group = self.top_task(link.b);
                    let other = if a_group == group && b_group != group { Some(link.b) }
                        else if b_group == group && a_group != group { Some(link.a) } else { None };
                    if let Some(other) = other {
                        if let Some(position) = self.positioned_descendant_center(other) { anchor = Some(position); break; }
                    }
                }
            }
            let (ax, ay) = anchor.unwrap_or((cx, cy));
            let mut dx = if positioned.is_empty() { 1.0 } else { ax - cx };
            let mut dy = if positioned.is_empty() { 0.0 } else { ay - cy };
            let length = (dx * dx + dy * dy).sqrt();
            if length < 1e-6 { dx = 1.0; dy = 0.0; } else { dx /= length; dy /= length; }
            let max_projection = if positioned.is_empty() { 0.0 } else { positioned.iter().map(|&site| self.sites[site].pos.0 * dx + self.sites[site].pos.1 * dy).fold(f64::NEG_INFINITY, f64::max) };
            let anchor_projection = ax * dx + ay * dy;
            let target_projection = (max_projection + gap).max(anchor_projection + gap);
            let distance = target_projection - anchor_projection + group_offset as f64 * 24.0;
            let group_center = (ax + dx * distance, ay + dy * distance);
            let tangent = (-dy, dx);
            for (ordinal, site) in members.into_iter().enumerate() {
                let angle = (Self::stable_hash(&self.sites[site].id) % 6283) as f64 / 1000.0;
                let spread = if ordinal == 0 { 0.0 } else { 14.0 + (ordinal as f64 / 6.0).floor() * 8.0 };
                self.sites[site].pos = (group_center.0 + angle.cos() * spread + tangent.0 * group_offset as f64 * 24.0,
                    group_center.1 + angle.sin() * spread + tangent.1 * group_offset as f64 * 24.0);
                self.sites[site].positioned = true;
                self.sites[site].island = !positioned.is_empty();
            }
        }
    }

    fn clip_polygon(poly: Vec<(f64, f64)>, nx: f64, ny: f64, c: f64) -> Vec<(f64, f64)> {
        if poly.is_empty() { return poly; }
        let mut out = Vec::new();
        let mut prev = *poly.last().unwrap_or(&(0.0, 0.0));
        let mut prev_in = nx * prev.0 + ny * prev.1 <= c + 1e-9;
        for &cur in &poly {
            let cur_in = nx * cur.0 + ny * cur.1 <= c + 1e-9;
            if cur_in != prev_in {
                let denom = nx * (cur.0 - prev.0) + ny * (cur.1 - prev.1);
                if denom.abs() > 1e-12 {
                    let t = (c - nx * prev.0 - ny * prev.1) / denom;
                    out.push((prev.0 + t * (cur.0 - prev.0), prev.1 + t * (cur.1 - prev.1)));
                }
            }
            if cur_in { out.push(cur); }
            prev = cur;
            prev_in = cur_in;
        }
        out
    }

    fn make_site_polygons(&mut self, leaves: &[usize]) {
        let width = self.width as f64;
        let height = self.height as f64;
        let positions: Vec<(f64, f64)> = leaves.iter().map(|&s| self.sites[s].pos).collect();
        for (p, &site_idx) in leaves.iter().enumerate() {
            let (sx, sy) = positions[p];
            let radius = self.sites[site_idx].radius;
            let mut poly: Vec<(f64, f64)> = (0..16).map(|i| {
                let angle = (i as f64) * std::f64::consts::TAU / 16.0;
                (sx + radius * angle.cos(), sy + radius * angle.sin())
            }).collect();
            poly = Self::clip_polygon(poly, -1.0, 0.0, 0.0);
            poly = Self::clip_polygon(poly, 1.0, 0.0, width - 1.0);
            poly = Self::clip_polygon(poly, 0.0, -1.0, 0.0);
            poly = Self::clip_polygon(poly, 0.0, 1.0, height - 1.0);
            for (q, &(tx, ty)) in positions.iter().enumerate() {
                if p == q { continue; }
                let dx = tx - sx;
                let dy = ty - sy;
                let c = (tx * tx + ty * ty - sx * sx - sy * sy) * 0.5;
                poly = Self::clip_polygon(poly, dx, dy, c);
                if poly.is_empty() { break; }
            }
            if poly.len() < 3 {
                let eps = 0.5f64.min((width - 1.0) * 0.25).min((height - 1.0) * 0.25).max(0.1);
                let cx = sx.clamp(eps, (width - 1.0 - eps).max(eps));
                let cy = sy.clamp(eps, (height - 1.0 - eps).max(eps));
                poly = vec![(cx - eps, cy - eps), (cx + eps, cy - eps), (cx, cy + eps)];
            }
            self.sites[site_idx].polygon = poly;
        }
    }

    pub fn world_gen_commit(&mut self) -> bool {
        let leaves = self.leaf_indices();
        if leaves.is_empty() || self.width < 2 || self.height < 2 { return false; }
        let mut min_x = f64::INFINITY; let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY; let mut max_y = f64::NEG_INFINITY;
        for &site in &leaves {
            min_x = min_x.min(self.sites[site].pos.0); max_x = max_x.max(self.sites[site].pos.0);
            min_y = min_y.min(self.sites[site].pos.1); max_y = max_y.max(self.sites[site].pos.1);
        }
        if !min_x.is_finite() { return false; }
        let margin = (self.width.min(self.height) as f64 * 0.08).clamp(4.0, 34.0);
        let target_w = (self.width as f64 - 2.0 * margin).max(1.0) * 0.82;
        let target_h = (self.height as f64 - 2.0 * margin).max(1.0) * 0.82;
        let scale_x = if max_x - min_x < 1e-6 { 1.0 } else { target_w / (max_x - min_x) };
        let scale_y = if max_y - min_y < 1e-6 { 1.0 } else { target_h / (max_y - min_y) };
        let center_x = self.width as f64 * 0.5;
        let center_y = self.height as f64 * 0.5;
        for (ordinal, &site) in leaves.iter().enumerate() {
            let jitter_a = (ordinal as f64) * 2.399_963_229_728_653;
            let px = center_x + (self.sites[site].pos.0 - (min_x + max_x) * 0.5) * scale_x + jitter_a.cos() * 1e-3;
            let py = center_y + (self.sites[site].pos.1 - (min_y + max_y) * 0.5) * scale_y + jitter_a.sin() * 1e-3;
            self.sites[site].pos = (
                px.clamp(1.0, (self.width as f64 - 2.0).max(1.0)),
                py.clamp(1.0, (self.height as f64 - 2.0).max(1.0)),
            );
        }
        // Room nodes get a slightly tighter organic radius, while keeping linked rooms connected.
        let leaf_pos: HashMap<usize, usize> = leaves.iter().enumerate().map(|(i, &site)| (site, i)).collect();
        let mut linked_dist: Vec<Vec<f64>> = vec![Vec::new(); leaves.len()];
        for link in &self.links {
            if let (Some(&a), Some(&b)) = (leaf_pos.get(&link.a), leaf_pos.get(&link.b)) {
                let pa = self.sites[leaves[a]].pos;
                let pb = self.sites[leaves[b]].pos;
                let d = ((pa.0 - pb.0).powi(2) + (pa.1 - pb.1).powi(2)).sqrt();
                linked_dist[a].push(d);
                linked_dist[b].push(d);
            }
        }
        for (p, &site) in leaves.iter().enumerate() {
            let mut nearest = f64::INFINITY;
            for (q, &other) in leaves.iter().enumerate() {
                if p == q { continue; }
                let dx = self.sites[site].pos.0 - self.sites[other].pos.0;
                let dy = self.sites[site].pos.1 - self.sites[other].pos.1;
                nearest = nearest.min((dx * dx + dy * dy).sqrt());
            }
            let local = if nearest.is_finite() { nearest } else { self.width.min(self.height) as f64 * 0.1 };
            let max_radius = (self.width.min(self.height) as f64 * 0.11).max(0.25);
            let min_radius = 4.0f64.min(max_radius);
            let mut radius = (local * 1.45).clamp(min_radius, max_radius);
            if matches!(self.sites[site].node_type, node_type::ROOM | node_type::SEPARATED_ROOM) {
                // Keep enough interior radius that 1.5-tile room perimeter carving never collapses small rooms.
                radius = (radius * 0.88).max(4.2f64.min(max_radius));
            }
            // Gently expand rooms that are linked to neighbors slightly beyond half the link distance
            // so dense Caves/Forest branches touch cleanly (capped so Voronoi polygons stay tight!).
            if !linked_dist[p].is_empty() {
                let min_link = linked_dist[p].iter().copied().fold(f64::INFINITY, f64::min);
                if min_link.is_finite() {
                    radius = radius.max((min_link * 0.56).min(local * 2.2).min(max_radius));
                }
            }
            self.sites[site].radius = radius;
        }
        self.make_site_polygons(&leaves);
        leaves.iter().all(|&site| self.sites[site].polygon.len() >= 3)
    }

    pub fn convert_to_tile_map<RN, VG>(&mut self, min_size: i32, resolve_noise: &mut RN, validate_ground: &mut VG)
    where RN: FnMut(u16, f64) -> u16, VG: FnMut(u16) -> u16 {
        let width = self.width.max(min_size.max(1) as u32);
        let height = self.height.max(min_size.max(1) as u32);
        if width != self.width || height != self.height { self.set_world_size(width as i32, height as i32); }
        let leaves = self.leaf_indices();
        let len = self.dimensions_len();
        self.tiles.fill(world_tiles::IMPASSABLE);
        self.site_owner.fill(-1);
        self.reserved.fill(false);
        self.safe_from_disconnect.fill(false);
        self.node_id_tile_map.fill(0);
        if leaves.is_empty() { self.update_site_stats(); return; }
        let cell = 24usize;
        let cols = (self.width as usize).div_ceil(cell);
        let rows = (self.height as usize).div_ceil(cell);
        let mut buckets = vec![Vec::<usize>::new(); cols.saturating_mul(rows)];
        for &site in &leaves {
            let (sx, sy) = self.sites[site].pos;
            let radius = self.sites[site].radius + cell as f64 * 1.5 + 5.0;
            let x0 = ((sx - radius).floor().max(0.0) as usize / cell).min(cols.saturating_sub(1));
            let x1 = ((sx + radius).ceil().max(0.0) as usize / cell).min(cols.saturating_sub(1));
            let y0 = ((sy - radius).floor().max(0.0) as usize / cell).min(rows.saturating_sub(1));
            let y1 = ((sy + radius).ceil().max(0.0) as usize / cell).min(rows.saturating_sub(1));
            for cy in y0..=y1 { for cx in x0..=x1 { buckets[cy * cols + cx].push(site); } }
        }
        let warp_scale = (self.width.min(self.height) as f64 / 425.0).clamp(0.18, 1.0);
        let amp = 4.0 * warp_scale;
        for y in 0..self.height as usize {
            for x in 0..self.width as usize {
                let bucket = &buckets[(y / cell) * cols + x / cell];
                let warp_x = (perlin_3d(x as f64 * 0.045, y as f64 * 0.045, 0.17) - 0.5) * amp;
                let warp_y = (perlin_3d(x as f64 * 0.045 + 17.1, y as f64 * 0.045 - 4.7, 0.61) - 0.5) * amp;
                let px = x as f64 + warp_x;
                let py = y as f64 + warp_y;
                let mut best = f64::INFINITY;
                let mut owner = None;
                for &site in bucket {
                    let dx = px - self.sites[site].pos.0;
                    let dy = py - self.sites[site].pos.1;
                    let d2 = dx * dx + dy * dy;
                    if d2 <= self.sites[site].radius * self.sites[site].radius && d2 < best {
                        best = d2;
                        owner = Some(site);
                    }
                }
                if let Some(site) = owner {
                    let idx = y * self.width as usize + x;
                    self.site_owner[idx] = site as i32;
                    let perimeter = matches!(self.sites[site].node_type, node_type::ROOM | node_type::SEPARATED_ROOM)
                        && best.sqrt() > (self.sites[site].radius - 1.5).max(0.0);
                    let tile = if self.sites[site].node_type == node_type::BLANK || perimeter {
                        world_tiles::IMPASSABLE
                    } else {
                        let ground = self.sites[site].ground_tile;
                        let resolved = if is_noise_tile(ground) { resolve_noise(ground, perlin_3d(x as f64 * 0.08, y as f64 * 0.08, 0.37)) } else { ground };
                        if is_land_tile(resolved) { validate_ground(resolved) } else { resolved }
                    };
                    self.tiles[idx] = tile;
                }
            }
        }
        // Ensure every node satisfies forest_map's area guard, reclaiming cells only from
        // owners that retain more than the 12-cell minimum.
        let mut owned_counts = vec![0usize; self.sites.len()];
        for &owner in &self.site_owner { if owner >= 0 { owned_counts[owner as usize] += 1; } }
        for &site in &leaves {
            if owned_counts[site] >= 12 { continue; }
            let (cx, cy) = self.sites[site].pos;
            let center_x = cx.round().clamp(0.0, self.width.saturating_sub(1) as f64) as i32;
            let center_y = cy.round().clamp(0.0, self.height.saturating_sub(1) as f64) as i32;
            let mut candidates = Vec::new();
            for dy in -16..=16 { for dx in -16..=16 {
                if let Some(idx) = self.idx(center_x + dx, center_y + dy) {
                    let owner = self.site_owner[idx];
                    if owner < 0 || (owner as usize != site && owned_counts[owner as usize] > 12) {
                        candidates.push((dx * dx + dy * dy, idx));
                    }
                }
            }}
            candidates.sort_unstable_by_key(|candidate| candidate.0);
            for (_, idx) in candidates {
                if owned_counts[site] >= 12 { break; }
                let old_owner = self.site_owner[idx];
                if old_owner >= 0 && old_owner as usize != site {
                    if owned_counts[old_owner as usize] <= 12 { continue; }
                    owned_counts[old_owner as usize] -= 1;
                }
                self.site_owner[idx] = site as i32;
                owned_counts[site] += 1;
                let ground = self.sites[site].ground_tile;
                let x = (idx % self.width as usize) as f64;
                let y = (idx / self.width as usize) as f64;
                let distance = ((x - self.sites[site].pos.0).powi(2) + (y - self.sites[site].pos.1).powi(2)).sqrt();
                let perimeter = matches!(self.sites[site].node_type, node_type::ROOM | node_type::SEPARATED_ROOM)
                    && distance > (self.sites[site].radius - 1.5).max(0.0);
                self.tiles[idx] = if self.sites[site].node_type == node_type::BLANK || perimeter { world_tiles::IMPASSABLE }
                    else if is_noise_tile(ground) { validate_ground(resolve_noise(ground, perlin_3d((idx % self.width as usize) as f64 * 0.08, (idx / self.width as usize) as f64 * 0.08, 0.37))) }
                    else if is_land_tile(ground) { validate_ground(ground) } else { ground };
            }
        }
        for idx in 0..len {
            let variation = ((perlin_3d((idx % self.width as usize) as f64 * 0.11, (idx / self.width as usize) as f64 * 0.11, 7.13) * 15.0).floor() as u8) & 0x0F;
            self.tiledata[idx] = [0xFF, 0x80 | variation];
        }
        self.update_site_stats();
    }

    pub fn convert_to_tile_map_default(&mut self, min_size: i32) {
        self.convert_to_tile_map(min_size, &mut |tile, _| tile, &mut |tile| tile);
    }

    pub fn separate_islands(&mut self) {
        let leaves = self.leaf_indices();
        let mut graph_component = vec![-1i32; self.sites.len()];
        let mut next_component = 0;
        for &start in &leaves {
            if self.sites[start].node_type == node_type::BLANK { continue; }
            if graph_component[start] >= 0 { continue; }
            let mut queue = VecDeque::from([start]);
            graph_component[start] = next_component;
            while let Some(site) = queue.pop_front() {
                for link in &self.links {
                    if link.a == site && graph_component[link.b] < 0 && self.sites[link.b].node_type != node_type::BLANK {
                        graph_component[link.b] = next_component; queue.push_back(link.b);
                    }
                    if link.b == site && graph_component[link.a] < 0 && self.sites[link.a].node_type != node_type::BLANK {
                        graph_component[link.a] = next_component; queue.push_back(link.a);
                    }
                }
            }
            next_component += 1;
        }
        let w = self.width as i32;
        let h = self.height as i32;
        if w < 2 || h < 2 { return; }
        let mut counts = vec![0i32; self.sites.len()];
        for (idx, &owner) in self.site_owner.iter().enumerate() {
            if owner >= 0 && is_land_tile(self.tiles[idx]) { counts[owner as usize] += 1; }
        }
        // Only carve ocean margins between graph components that have NO active links between them
        // and where neither component is a single tiny isolated room (preserves dense Caves rooms
        // while keeping Lunar Island / Monkey Island cleanly separated from mainland).
        let mut comp_sizes = vec![0usize; next_component.max(0) as usize];
        for &c in &graph_component {
            if c >= 0 { comp_sizes[c as usize] += 1; }
        }
        let mut remove = Vec::new();
        for idx in 0..self.tiles.len() {
            if !is_land_tile(self.tiles[idx]) || self.safe_from_disconnect.get(idx).copied().unwrap_or(false) { continue; }
            let owner = self.site_owner[idx];
            if owner < 0 { continue; }
            let comp = graph_component[owner as usize];
            if comp < 0 { continue; }
            let x = (idx % w as usize) as i32;
            let y = (idx / w as usize) as i32;
            let mut conflict = false;
            'near: for dy in -3..=3 { for dx in -3..=3 {
                if dx == 0 && dy == 0 { continue; }
                let Some(other_idx) = self.idx(x + dx, y + dy) else { continue; };
                if is_land_tile(self.tiles[other_idx]) {
                    let other = self.site_owner[other_idx];
                    if other >= 0 {
                        let ocomp = graph_component[other as usize];
                        if ocomp >= 0 && ocomp != comp { conflict = true; break 'near; }
                    }
                }
            }}
            if conflict && counts[owner as usize] > 16 {
                remove.push(idx);
                counts[owner as usize] -= 1;
            }
        }
        for idx in remove { self.tiles[idx] = world_tiles::IMPASSABLE; }
        self.update_site_stats();
    }

    fn nearest_site_component(&self, site: usize, labels: &[i32]) -> Option<i32> {
        let mut counts = HashMap::<i32, usize>::default();
        for (idx, &owner) in self.site_owner.iter().enumerate() {
            if owner == site as i32 && labels.get(idx).copied().unwrap_or(-1) >= 0 {
                *counts.entry(labels[idx]).or_default() += 1;
            }
        }
        counts.into_iter().max_by_key(|(_, count)| *count).map(|(label, _)| label)
    }

    fn paint_corridor<VG>(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, tile: u16, width: i32, overwrite: bool, mark_safe: bool, validate: &mut VG)
    where VG: FnMut(u16) -> u16 {
        let (Some((mut x, mut y)), Some((end_x, end_y))) = (Self::floor_xy(x1, y1), Self::floor_xy(x2, y2)) else { return; };
        let dx = (end_x - x).abs();
        let sx = if x < end_x { 1 } else { -1 };
        let dy = -(end_y - y).abs();
        let sy = if y < end_y { 1 } else { -1 };
        let mut error = dx + dy;
        let ground = validate(tile);
        loop {
            let width = width.max(1);
            let low = -((width - 1) / 2);
            let high = width / 2;
            for oy in low..=high { for ox in low..=high {
                if let Some(idx) = self.idx(x + ox, y + oy) {
                    if overwrite || !is_land_tile(self.tiles[idx]) {
                        self.tiles[idx] = ground;
                    }
                    if mark_safe { self.safe_from_disconnect[idx] = true; }
                }
            }}
            if x == end_x && y == end_y { break; }
            let twice = 2 * error;
            if twice >= dy { error += dy; x += sx; }
            if twice <= dx { error += dx; y += sy; }
        }
        self.update_site_stats();
    }

    pub fn force_connectivity<VG>(&mut self, join_islands: bool, _is_cave: bool, bridge_tile: u16, validate_ground: &mut VG)
    where VG: FnMut(u16) -> u16 {
        if self.tiles.is_empty() { return; }
        let (mut labels, mut comps) = self.components(false);
        if comps.len() <= 1 { return; }
        let mut site_edges = Vec::new();
        for link in &self.links {
            if self.sites[link.a].node_type == node_type::BLANK || self.sites[link.b].node_type == node_type::BLANK { continue; }
            if self.sites[link.a].links_cleared || self.sites[link.b].links_cleared { continue; }
            site_edges.push((link.a, link.b));
        }
        site_edges.sort_unstable();
        for (a, b) in site_edges {
            let (Some(ca), Some(cb)) = (self.nearest_site_component(a, &labels), self.nearest_site_component(b, &labels)) else { continue; };
            if ca == cb { continue; }
            let pa = self.sites[a].centroid;
            let pb = self.sites[b].centroid;
            self.paint_corridor(pa.0, pa.1, pb.0, pb.1, bridge_tile, 3, false, false, validate_ground);
            // Ensure bridge connects directly to an existing land tile on both endpoints even if a
            // ROOM perimeter ring or edge carve sat on the raw centroid.
            if let Some(ta) = self.nearest_owned_land(a, pb) {
                self.paint_corridor(pa.0, pa.1, ta.0, ta.1, bridge_tile, 2, false, false, validate_ground);
            }
            if let Some(tb) = self.nearest_owned_land(b, pa) {
                self.paint_corridor(pb.0, pb.1, tb.0, tb.1, bridge_tile, 2, false, false, validate_ground);
            }
            (labels, comps) = self.components(false);
            if comps.len() <= 1 { break; }
        }
        let force_sites: Vec<usize> = self.leaf_indices().into_iter().filter(|&site| self.sites[site].flags & site_flags::FORCE_CONNECTED != 0 && self.sites[site].node_type != node_type::BLANK).collect();
        for site in force_sites {
            let (next_labels, next_comps) = self.components(false);
            if next_comps.is_empty() { break; }
            let target = (0..next_comps.len()).max_by_key(|&i| next_comps[i].len()).unwrap_or(0);
            if let Some(current) = self.nearest_site_component(site, &next_labels) {
                if current != target as i32 {
                    let from = self.sites[site].centroid;
                    let to = self.component_centroid(&next_comps[target]);
                    self.paint_corridor(from.0, from.1, to.0, to.1, bridge_tile, 3, false, false, validate_ground);
                }
            }
        }
        if join_islands {
            let max_iters = self.components(false).1.len().saturating_add(4);
            for _ in 0..max_iters {
                let (next_labels, next_comps) = self.components(false);
                if next_comps.len() <= 1 { break; }
                let target = (0..next_comps.len()).max_by_key(|&i| next_comps[i].len()).unwrap_or(0);
                let mut best: Option<(usize, f64, (f64, f64), (f64, f64))> = None;
                let main_tiles = &next_comps[target];
                let w = self.width as usize;
                for (component, tiles) in next_comps.iter().enumerate() {
                    if component == target { continue; }
                    let has_non_cleared = tiles.iter().any(|&idx| {
                        let owner = self.site_owner[idx];
                        owner < 0 || !self.sites[owner as usize].links_cleared
                    });
                    if !has_non_cleared { continue; }
                    let c_from = self.component_centroid(tiles);
                    // Connect to the nearest tile in the main landmass rather than its far centroid
                    // so Caves bridges are short, organic, and never fail to link adjacent components!
                    let to = main_tiles
                        .iter()
                        .copied()
                        .step_by((main_tiles.len() / 256).max(1))
                        .map(|idx| ((idx % w) as f64, (idx / w) as f64))
                        .min_by(|a, b| {
                            let da = (a.0 - c_from.0).powi(2) + (a.1 - c_from.1).powi(2);
                            let db = (b.0 - c_from.0).powi(2) + (b.1 - c_from.1).powi(2);
                            da.total_cmp(&db)
                        })
                        .unwrap_or_else(|| self.component_centroid(main_tiles));
                    let from = tiles
                        .iter()
                        .copied()
                        .step_by((tiles.len() / 64).max(1))
                        .map(|idx| ((idx % w) as f64, (idx / w) as f64))
                        .min_by(|a, b| {
                            let da = (a.0 - to.0).powi(2) + (a.1 - to.1).powi(2);
                            let db = (b.0 - to.0).powi(2) + (b.1 - to.1).powi(2);
                            da.total_cmp(&db)
                        })
                        .unwrap_or(c_from);
                    let dist2 = (from.0 - to.0).powi(2) + (from.1 - to.1).powi(2);
                    if best.is_none_or(|(_, bd, _, _)| dist2 < bd) {
                        best = Some((component, dist2, from, to));
                    }
                }
                let Some((component, _, from, to)) = best else { break; };
                self.paint_corridor(from.0, from.1, to.0, to.1, bridge_tile, 3, false, false, validate_ground);
                if next_labels.iter().filter(|&&label| label == component as i32).count() == 0 { break; }
            }
        }
        self.update_site_stats();
    }

    fn component_centroid(&self, component: &[usize]) -> (f64, f64) {
        if component.is_empty() { return (0.0, 0.0); }
        let w = self.width as usize;
        let (mut x, mut y) = (0.0, 0.0);
        for &idx in component { x += (idx % w) as f64; y += (idx / w) as f64; }
        (x / component.len() as f64, y / component.len() as f64)
    }

    pub fn force_connectivity_default(&mut self, join_islands: bool, is_cave: bool, bridge_tile: u16) {
        self.force_connectivity(join_islands, is_cave, bridge_tile, &mut |tile| tile);
    }

    pub fn replace_single_non_land_tiles(&mut self) {
        if self.width < 3 || self.height < 3 { return; }
        let old = self.tiles.clone();
        for y in 1..self.height as i32 - 1 { for x in 1..self.width as i32 - 1 {
            let Some(idx) = self.idx(x, y) else { continue; };
            if is_land_tile(old[idx]) { continue; }
            let neighbors = [idx - 1, idx + 1, idx - self.width as usize, idx + self.width as usize];
            if neighbors.iter().all(|&n| is_land_tile(old[n])) {
                let source = neighbors[0];
                self.tiles[idx] = old[source];
                self.site_owner[idx] = self.site_owner[source];
            }
        }}
        self.update_site_stats();
    }

    pub fn detect_disconnect(&mut self) -> i32 {
        let (labels, components) = self.components(true);
        if components.is_empty() { return 0; }
        let largest = (0..components.len()).max_by_key(|&i| components[i].len()).unwrap_or(0);
        let keep: Vec<bool> = components.iter().enumerate().map(|(i, component)| {
            i == largest || component.iter().any(|&idx| self.safe_from_disconnect.get(idx).copied().unwrap_or(false))
        }).collect();
        let mut replaced = 0;
        for idx in 0..self.tiles.len() {
            let tile = self.tiles[idx];
            if tile == world_tiles::FAKE_GROUND {
                self.tiles[idx] = world_tiles::IMPASSABLE;
            } else if is_land_tile(tile) && labels[idx] >= 0 && !keep[labels[idx] as usize] {
                self.tiles[idx] = world_tiles::IMPASSABLE;
                replaced += 1;
            }
        }
        self.update_site_stats();
        replaced
    }

    pub fn make_safe_from_disconnect(&mut self, x: f64, y: f64) {
        if let Some((x, y)) = Self::floor_xy(x, y) { if let Some(idx) = self.idx(x, y) { self.safe_from_disconnect[idx] = true; } }
    }

    pub fn clear_safe_from_disconnect(&mut self) { self.safe_from_disconnect.fill(false); }

    pub fn draw_cell_line(&mut self, node1_id: &str, node2_id: &str, conn_type: i32, ground_tile: u16, width: Option<f64>, safe: bool) {
        let (Some(a), Some(b)) = (self.site_idx(node1_id), self.site_idx(node2_id)) else { return; };
        let p1 = if conn_type == 1 { self.sites[a].centroid } else { self.sites[a].pos };
        let p2 = if conn_type == 1 { self.sites[b].centroid } else { self.sites[b].pos };
        let thickness = width.unwrap_or(2.5).round().clamp(1.0, 9.0) as i32;
        self.paint_corridor(p1.0, p1.1, p2.0, p2.1, ground_tile, thickness, true, safe, &mut |tile| tile);
        if safe {
            // Ensure both endpoint sites have a safe land tile directly touching the bridge, even
            // when a maze layout left a gap around the raw centroid/generator position.
            let target_a = self.nearest_owned_land(a, p2);
            let target_b = self.nearest_owned_land(b, p1);
            if let Some(ta) = target_a {
                self.paint_corridor(p1.0, p1.1, ta.0, ta.1, ground_tile, thickness, true, true, &mut |tile| tile);
            }
            if let Some(tb) = target_b {
                self.paint_corridor(p2.0, p2.1, tb.0, tb.1, ground_tile, thickness, true, true, &mut |tile| tile);
            }
        }
    }

    fn nearest_owned_land(&self, site: usize, toward: (f64, f64)) -> Option<(f64, f64)> {
        if self.width == 0 { return None; }
        let w = self.width as usize;
        let mut best: Option<(f64, (f64, f64))> = None;
        for (idx, &owner) in self.site_owner.iter().enumerate() {
            if owner != site as i32 { continue; }
            let tile = self.tiles[idx];
            if !is_land_tile(tile) && tile != world_tiles::FAKE_GROUND { continue; }
            let x = (idx % w) as f64;
            let y = (idx / w) as f64;
            let d2 = (x - toward.0).powi(2) + (y - toward.1).powi(2);
            if best.is_none_or(|(bd, _)| d2 < bd) {
                best = Some((d2, (x, y)));
            }
        }
        best.map(|(_, p)| p)
    }

    pub fn draw_ground_line(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, ground_tile: u16, overwrite: bool, mark_safe: bool) {
        self.paint_corridor(x1, y1, x2, y2, ground_tile, 2, overwrite, mark_safe, &mut |tile| tile);
    }

    pub fn create_node_id_tile_map(&mut self, ids: &[String]) {
        self.node_id_tile_map.resize(self.tiles.len(), 0);
        self.node_id_tile_map.fill(0);
        let mut id_to_node = HashMap::default();
        for (i, id) in ids.iter().enumerate() { id_to_node.insert(id.as_str(), (i + 1) as u16); }
        for idx in 0..self.tiles.len() {
            if !is_land_tile(self.tiles[idx]) { continue; }
            let owner = self.site_owner[idx];
            if owner >= 0 {
                if let Some(&node) = id_to_node.get(self.sites[owner as usize].id.as_str()) { self.node_id_tile_map[idx] = node; }
            }
        }
    }

    pub fn set_tile_node_id(&mut self, x: f64, y: f64, node_index: u16) {
        if let Some((x, y)) = Self::floor_xy(x, y) { if let Some(idx) = self.idx(x, y) { self.node_id_tile_map[idx] = node_index; } }
    }

    pub fn get_tile_node_id(&self, x: f64, y: f64) -> u16 {
        Self::floor_xy(x, y).and_then(|(x, y)| self.idx(x, y)).and_then(|idx| self.node_id_tile_map.get(idx).copied()).unwrap_or(0)
    }

    pub fn get_tile(&self, x: f64, y: f64) -> u16 {
        Self::floor_xy(x, y).and_then(|(x, y)| self.idx(x, y)).map(|idx| self.tile_value(idx)).unwrap_or(world_tiles::IMPASSABLE)
    }

    fn update_site_land_delta(&mut self, idx: usize, old_tile: u16, new_tile: u16) {
        let was_land = is_land_tile(old_tile);
        let now_land = is_land_tile(new_tile);
        if was_land == now_land { return; }
        let owner = self.site_owner.get(idx).copied().unwrap_or(-1);
        if owner < 0 || owner as usize >= self.sites.len() || self.width == 0 { return; }
        let w = self.width as usize;
        let x = (idx % w) as f64;
        let y = (idx / w) as f64;
        let site = &mut self.sites[owner as usize];
        if now_land {
            site.land_sum.0 += x;
            site.land_sum.1 += y;
            site.land_sum.2 += 1;
        } else if site.land_sum.2 > 0 {
            site.land_sum.0 -= x;
            site.land_sum.1 -= y;
            site.land_sum.2 -= 1;
        }
        site.refresh_centroid();
    }

    pub fn set_tile(&mut self, x: f64, y: f64, tile_id: u16, reserve: bool) {
        if let Some((x, y)) = Self::floor_xy(x, y) {
            if let Some(idx) = self.idx(x, y) {
                let old_tile = self.tiles[idx];
                self.tiles[idx] = tile_id;
                if reserve { self.reserved[idx] = true; }
                self.update_site_land_delta(idx, old_tile, tile_id);
            }
        }
    }

    pub fn clear_tile(&mut self, x: f64, y: f64) { self.set_tile(x, y, world_tiles::IMPASSABLE, false); }

    pub fn is_ground(&self, x: f64, y: f64) -> bool { is_land_tile(self.get_tile(x, y)) }

    pub fn get_visual_tile_at_position(&self, x: f64, y: f64) -> u16 {
        let Some((fx, fy)) = Self::floor_xy(x, y) else { return world_tiles::IMPASSABLE; };
        let primary = self.get_tile(x, y);
        if !is_impassable_tile(primary) && !is_invalid_tile(primary) { return primary; }
        let mut candidates = Vec::new();
        for (cx, cy) in [(fx, fy), (fx + 1, fy), (fx, fy + 1), (fx + 1, fy + 1), (fx - 1, fy - 1), (fx, fy - 1), (fx - 1, fy), (fx, fy)] {
            if let Some(idx) = self.idx(cx, cy) {
                let tile = self.tiles[idx];
                if !is_impassable_tile(tile) && !is_invalid_tile(tile) {
                    let dx = cx as f64 + 0.5 - x;
                    let dy = cy as f64 + 0.5 - y;
                    candidates.push((dx * dx + dy * dy, tile));
                }
            }
        }
        candidates.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, tile)| tile).unwrap_or(world_tiles::IMPASSABLE)
    }

    pub fn reserve_tile(&mut self, x: f64, y: f64) {
        if let Some((x, y)) = Self::floor_xy(x, y) { if let Some(idx) = self.idx(x, y) { self.reserved[idx] = true; } }
    }

    pub fn is_tile_reserved(&self, x: f64, y: f64) -> bool {
        Self::floor_xy(x, y).and_then(|(x, y)| self.idx(x, y)).and_then(|idx| self.reserved.get(idx).copied()).unwrap_or(true)
    }

    fn mask_allows(&self, x: i32, y: i32, mask: i32) -> bool {
        let Some(idx) = self.idx(x, y) else { return false; };
        let tile = self.tiles[idx];
        if is_impassable_tile(tile) && mask & place_mask::IGNORE_IMPASSABLE == 0 { return false; }
        if tile == self.barren_or_reserved_tile && mask & place_mask::IGNORE_BARREN == 0 { return false; }
        if self.reserved[idx] && mask & place_mask::IGNORE_RESERVED == 0 { return false; }
        true
    }

    pub fn reserve_space(&mut self, node_id: &str, size: f64, start_mask: i32, fill_mask: i32, position: i32, tiles: Option<&[u16]>) -> Option<(i32, i32)> {
        let site = self.site_idx(node_id)?;
        if !size.is_finite() || size < 0.0 { return None; }
        let grid_size = (size * 2.0).ceil().max(1.0).min(i32::MAX as f64) as i32;
        let width = self.width as i32;
        let height = self.height as i32;
        if grid_size > width || grid_size > height { return None; }
        let half = grid_size / 2;
        let mut candidates = Vec::new();
        let has_site_tiles = self.site_owner.iter().any(|&owner| owner == site as i32);
        if has_site_tiles {
            for (idx, &owner) in self.site_owner.iter().enumerate() {
                if owner != site as i32 { continue; }
                let anchor_x = (idx % width as usize) as i32;
                let anchor_y = (idx / width as usize) as i32;
                let rx = anchor_x - half;
                let ry = anchor_y - half;
                if rx < 0 || ry < 0 || rx + grid_size > width || ry + grid_size > height { continue; }
                if self.mask_allows(anchor_x, anchor_y, start_mask) {
                    candidates.push((rx, ry));
                }
            }
        } else {
            for ry in 0..=height - grid_size {
                for rx in 0..=width - grid_size {
                    if self.mask_allows(rx + half, ry + half, start_mask) {
                        candidates.push((rx, ry));
                    }
                }
            }
        }
        if candidates.is_empty() { return None; }
        if position == layout_position::CENTER {
            let centroid = self.get_site_centroid(node_id);
            candidates.sort_by(|a, b| {
                let da = (a.0 as f64 + grid_size as f64 * 0.5 - centroid.0).powi(2) + (a.1 as f64 + grid_size as f64 * 0.5 - centroid.1).powi(2);
                let db = (b.0 as f64 + grid_size as f64 * 0.5 - centroid.0).powi(2) + (b.1 as f64 + grid_size as f64 * 0.5 - centroid.1).powi(2);
                da.total_cmp(&db).then(a.1.cmp(&b.1)).then(a.0.cmp(&b.0))
            });
        } else {
            self.shuffle(&mut candidates);
        }
        let (rx, ry) = candidates.into_iter().find(|&(rx, ry)| {
            for cy in 0..grid_size {
                for cx in 0..grid_size {
                    if !self.mask_allows(rx + cx, ry + cy, fill_mask) { return false; }
                }
            }
            true
        })?;
        if let Some(paint) = tiles {
            for col in 0..grid_size as usize { for row in 0..grid_size as usize {
                let idx = col * grid_size as usize + row;
                if let Some(&tile) = paint.get(idx) {
                    let Some(grid_idx) = self.idx(rx + col as i32, ry + row as i32) else { continue; };
                    if tile != 0 {
                        let old_tile = self.tiles[grid_idx];
                        self.tiles[grid_idx] = tile;
                        self.update_site_land_delta(grid_idx, old_tile, tile);
                    }
                    self.reserved[grid_idx] = true;
                }
            }}
        } else {
            for col in 0..grid_size { for row in 0..grid_size { if let Some(idx) = self.idx(rx + col, ry + row) { self.reserved[idx] = true; } }}
        }
        Some((rx, ry))
    }

    fn aggregate_site_position(&self, site: usize, centroid: bool) -> (f64, f64) {
        if self.sites[site].children.is_empty() {
            return if centroid { self.sites[site].centroid } else { self.sites[site].pos };
        }
        let children = &self.sites[site].children;
        let mut x = 0.0; let mut y = 0.0; let mut n = 0.0;
        for &child in children {
            let (cx, cy) = self.aggregate_site_position(child, centroid);
            x += cx; y += cy; n += 1.0;
        }
        if n > 0.0 { (x / n, y / n) } else { self.sites[site].pos }
    }

    fn convex_hull(points: &mut Vec<(f64, f64)>) -> Vec<(f64, f64)> {
        points.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        points.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9);
        if points.len() <= 2 { return points.clone(); }
        let cross = |o: (f64, f64), a: (f64, f64), b: (f64, f64)| (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0);
        let mut lower = Vec::new();
        for &point in points.iter() { while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], point) <= 0.0 { lower.pop(); } lower.push(point); }
        let mut upper = Vec::new();
        for &point in points.iter().rev() { while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], point) <= 0.0 { upper.pop(); } upper.push(point); }
        lower.pop(); upper.pop(); lower.extend(upper); lower
    }

    pub fn get_site(&self, site_id: &str) -> (f64, f64) {
        self.site_idx(site_id).map(|site| self.aggregate_site_position(site, false)).unwrap_or((0.0, 0.0))
    }

    pub fn get_site_centroid(&self, site_id: &str) -> (f64, f64) {
        self.site_idx(site_id).map(|site| self.aggregate_site_position(site, true)).unwrap_or((0.0, 0.0))
    }

    pub fn get_site_area(&self, site_id: &str) -> i32 {
        self.site_idx(site_id).map(|site| {
            if self.sites[site].children.is_empty() { self.sites[site].area }
            else { self.sites[site].children.iter().map(|&child| self.get_site_area(&self.sites[child].id)).sum() }
        }).unwrap_or(0)
    }

    pub fn get_site_polygon(&self, site_id: &str) -> (Vec<f64>, Vec<f64>) {
        let Some(site) = self.site_idx(site_id) else { return (Vec::new(), Vec::new()); };
        let mut polygon = if self.sites[site].children.is_empty() { self.sites[site].polygon.clone() } else {
            let mut points = Vec::new();
            for &child in &self.sites[site].children { points.extend(self.sites[child].polygon.iter().copied()); }
            Self::convex_hull(&mut points)
        };
        if polygon.len() < 3 && self.sites[site].children.is_empty() { polygon = self.sites[site].polygon.clone(); }
        (polygon.iter().map(|p| p.0).collect(), polygon.iter().map(|p| p.1).collect())
    }

    pub fn point_in_site(&self, site_id: &str, x: f64, y: f64) -> bool {
        let Some(site) = self.site_idx(site_id) else { return false; };
        if self.sites[site].children.is_empty() {
            if point_in_polygon(x, y, &self.sites[site].polygon) { return true; }
            if let Some((tx, ty)) = Self::floor_xy(x, y) { return self.idx(tx, ty).and_then(|idx| self.site_owner.get(idx)).copied() == Some(site as i32); }
            return false;
        }
        self.sites[site].children.iter().any(|&child| self.point_in_site(&self.sites[child].id, x, y))
    }

    pub fn get_points_for_site(&mut self, site_id: &str) -> SitePoints {
        let Some(site) = self.site_idx(site_id) else { return SitePoints::default(); };
        let ca = self.ca_layers.remove(&site);
        let mut points = Vec::new();
        if let Some(layer) = ca {
            for (idx, age) in layer {
                if idx >= self.tiles.len() || self.reserved.get(idx).copied().unwrap_or(false) { continue; }
                let tile = self.tiles[idx];
                if is_impassable_tile(tile) || tile == self.barren_or_reserved_tile { continue; }
                points.push((idx, age));
            }
        } else {
            for idx in 0..self.tiles.len() {
                let tile = self.tiles[idx];
                if self.site_owner[idx] == site as i32 && !self.reserved[idx] && !is_impassable_tile(tile) && tile != self.barren_or_reserved_tile {
                    points.push((idx, tile));
                }
            }
        }
        self.shuffle(&mut points);
        let w = self.width as usize;
        let mut result = SitePoints::default();
        for (idx, tile) in points {
            result.xs.push((idx % w) as i32);
            result.ys.push((idx / w) as i32);
            result.types.push(tile);
        }
        result
    }

    pub fn run_ca(&mut self, site_id: &str, iterations: i32, seed_mode: i32, num_random_points: i32) {
        let Some(site) = self.site_idx(site_id) else { return; };
        let mut cells: Vec<usize> = (0..self.tiles.len()).filter(|&idx| self.site_owner[idx] == site as i32 && !self.reserved[idx]
            && !is_impassable_tile(self.tiles[idx]) && self.tiles[idx] != self.barren_or_reserved_tile).collect();
        if cells.is_empty() { self.ca_layers.insert(site, Vec::new()); return; }
        cells.sort_unstable();
        let mut selected = Vec::<usize>::new();
        match seed_mode {
            ca_seed_mode::SEED_CENTROID => {
                let c = self.sites[site].centroid;
                if let Some(&idx) = cells.iter().min_by(|&&a, &&b| {
                    let w = self.width as usize;
                    let da = ((a % w) as f64 - c.0).powi(2) + ((a / w) as f64 - c.1).powi(2);
                    let db = ((b % w) as f64 - c.0).powi(2) + ((b / w) as f64 - c.1).powi(2);
                    da.total_cmp(&db)
                }) { selected.push(idx); }
            }
            ca_seed_mode::SEED_SITE => {
                let p = self.sites[site].pos;
                if let Some(&idx) = cells.iter().min_by(|&&a, &&b| {
                    let w = self.width as usize;
                    let da = ((a % w) as f64 - p.0).powi(2) + ((a / w) as f64 - p.1).powi(2);
                    let db = ((b % w) as f64 - p.0).powi(2) + ((b / w) as f64 - p.1).powi(2);
                    da.total_cmp(&db)
                }) { selected.push(idx); }
            }
            ca_seed_mode::SEED_WALLS => {
                let cell_set: HashSet<usize> = cells.iter().copied().collect();
                for &idx in &cells { if self.neighbors4(idx).into_iter().flatten().any(|neighbor| !cell_set.contains(&neighbor)) { selected.push(idx); } }
                if selected.is_empty() { selected.push(cells[0]); }
            }
            _ => {
                let mut candidates = cells.clone();
                self.shuffle(&mut candidates);
                selected.extend(candidates.into_iter().take(num_random_points.max(1) as usize));
            }
        }
        let mut ages = vec![0u16; self.tiles.len()];
        for idx in selected { ages[idx] = 2; }
        let passes = iterations.max(1).min(u16::MAX as i32 - 1) as u16;
        for age in 3..=passes.saturating_add(1) {
            let mut grew = false;
            for &idx in &cells {
                if ages[idx] != 0 { continue; }
                let occupied = self.neighbors4(idx).into_iter().flatten().any(|neighbor| ages[neighbor] > 0 && ages[neighbor] < age);
                if occupied && (self.rand_u64() & 3 != 0 || age == passes + 1) { ages[idx] = age; grew = true; }
            }
            if !grew { continue; }
        }
        let max_age = passes.saturating_add(1).max(2);
        for &idx in &cells { if ages[idx] == 0 { ages[idx] = max_age; } }
        self.ca_layers.insert(site, cells.into_iter().map(|idx| (idx, ages[idx])).collect());
    }

    pub fn run_maze(&mut self, maze_type_id: i32, num_loops: i32, wall_tile: u16, floor_tile: u16, node_ids: &[String]) -> MazePoints {
        let allowed_sites: HashSet<usize> = node_ids.iter().filter_map(|id| self.site_idx(id)).collect();
        if allowed_sites.is_empty() { return MazePoints::default(); }
        let domain: HashSet<usize> = (0..self.tiles.len()).filter(|&idx| self.site_owner[idx] >= 0
            && allowed_sites.contains(&(self.site_owner[idx] as usize)) && is_land_tile(self.tiles[idx])).collect();
        if domain.is_empty() { return MazePoints::default(); }
        let w = self.width as usize;
        let mut cells = Vec::new();
        for y in (0..self.height as usize).step_by(2) { for x in (0..w).step_by(2) {
            if domain.contains(&(y * w + x)) { cells.push((x as i32, y as i32)); }
        }}
        if cells.is_empty() {
            let idx = *domain.iter().next().unwrap_or(&0);
            cells.push(((idx % w) as i32, (idx / w) as i32));
        }
        let cell_map: HashMap<(i32, i32), usize> = cells.iter().enumerate().map(|(i, &p)| (p, i)).collect();
        let diagonal = matches!(maze_type_id, maze_type::DFS_8WAY | maze_type::GROWINGTREE_8WAY);
        let dirs: &[(i32, i32)] = if diagonal { &[(0,-2),(2,0),(0,2),(-2,0),(2,-2),(2,2),(-2,2),(-2,-2)] } else { &[(0,-2),(2,0),(0,2),(-2,0)] };
        let mut visited = vec![false; cells.len()];
        let mut edges = Vec::<(usize, usize)>::new();
        for start in 0..cells.len() {
            if visited[start] { continue; }
            visited[start] = true;
            let mut stack = vec![start];
            while let Some(&current) = stack.last() {
                let (x, y) = cells[current];
                let options: Vec<usize> = dirs.iter().filter_map(|&(dx, dy)| cell_map.get(&(x + dx, y + dy)).copied())
                    .filter(|&next| !visited[next]).collect();
                if options.is_empty() { stack.pop(); continue; }
                let pick = self.rand_index(options.len());
                let next = if matches!(maze_type_id, maze_type::GROWINGTREE_4WAY_INV | maze_type::GROWINGTREE_8WAY) { options[options.len() - 1 - pick] } else { options[pick] };
                visited[next] = true;
                edges.push((current, next));
                stack.push(next);
            }
        }
        for _ in 0..num_loops.max(0).min(cells.len() as i32) {
            if cells.len() < 2 { break; }
            let a = self.rand_index(cells.len());
            let (x, y) = cells[a];
            let options: Vec<usize> = dirs.iter().filter_map(|&(dx, dy)| cell_map.get(&(x + dx, y + dy)).copied())
                .filter(|&b| a != b && !edges.iter().any(|&(u, v)| (u == a && v == b) || (u == b && v == a))).collect();
            if !options.is_empty() { let b = options[self.rand_index(options.len())]; edges.push((a, b)); }
        }
        for &idx in &domain { self.tiles[idx] = wall_tile; }
        let mut degree = vec![0i32; cells.len()];
        for &(a, b) in &edges {
            degree[a] += 1; degree[b] += 1;
            let (ax, ay) = cells[a]; let (bx, by) = cells[b];
            for (x, y) in [(ax, ay), (bx, by), ((ax + bx) / 2, (ay + by) / 2)] {
                if let Some(idx) = self.idx(x, y) { if domain.contains(&idx) { self.tiles[idx] = floor_tile; } }
            }
        }
        if edges.is_empty() { let (x, y) = cells[0]; if let Some(idx) = self.idx(x, y) { self.tiles[idx] = floor_tile; } }
        let mut result = MazePoints::default();
        for (i, &(x, y)) in cells.iter().enumerate() {
            if self.idx(x, y).is_some_and(|idx| self.tiles[idx] == floor_tile) {
                result.xs.push(x); result.ys.push(y); result.types.push(if degree[i] <= 1 { 0 } else { degree[i] });
            }
        }
        self.update_site_stats();
        result
    }

    pub fn get_points_for_meta_maze(&mut self, maze_tile_size: i32, node_ids: &[String]) -> MazePoints {
        if self.width == 0 || self.height == 0 { return MazePoints::default(); }
        let requested_size = maze_tile_size.max(1);
        let minimum_dimension = self.width.min(self.height) as i32;
        let size = requested_size.min((minimum_dimension / 3).max(1));
        let sites: HashSet<usize> = node_ids.iter().filter_map(|id| self.site_idx(id)).collect();
        let max_x = ((self.width as i32 - size).max(0) / size) * size;
        let max_y = ((self.height as i32 - size).max(0) / size) * size;
        let mut cells = std::collections::BTreeSet::<(i32, i32)>::new();
        for idx in 0..self.site_owner.len() {
            let owner = self.site_owner[idx];
            if owner >= 0 && sites.contains(&(owner as usize)) && is_land_tile(self.tiles[idx]) {
                let cx = ((idx % self.width as usize) as i32 / size * size).clamp(0, max_x);
                let cy = ((idx / self.width as usize) as i32 / size * size).clamp(0, max_y);
                cells.insert((cx, cy));
            }
        }
        if cells.is_empty() {
            let pos = sites.iter().next().map(|&s| self.sites[s].centroid).unwrap_or((self.width as f64 * 0.5, self.height as f64 * 0.5));
            cells.insert(((pos.0 as i32 / size * size).clamp(0, max_x), (pos.1 as i32 / size * size).clamp(0, max_y)));
        }
        let first = *cells.iter().next().unwrap_or(&(0, 0));
        for candidate in [(first.0 + size, first.1), (first.0, first.1 + size), (first.0 - size, first.1)] {
            if cells.len() >= 3 { break; }
            if candidate.0 >= 0 && candidate.1 >= 0 && candidate.0 <= max_x && candidate.1 <= max_y { cells.insert(candidate); }
        }
        // Make each occupied cell reachable from the first one with a Manhattan path.
        let original: Vec<(i32, i32)> = cells.iter().copied().collect();
        for target in original {
            let mut x = first.0;
            let mut y = first.1;
            while x != target.0 { x += if target.0 > x { size } else { -size }; cells.insert((x.clamp(0, max_x), y)); }
            while y != target.1 { y += if target.1 > y { size } else { -size }; cells.insert((x, y.clamp(0, max_y))); }
        }
        while cells.len() < 3 {
            let next = cells.iter().flat_map(|&(x, y)| [(x, y - size), (x + size, y), (x, y + size), (x - size, y)])
                .find(|&(x, y)| x >= 0 && y >= 0 && x <= max_x && y <= max_y && !cells.contains(&(x, y)));
            let Some(next) = next else { break; };
            cells.insert(next);
        }
        let mut all: Vec<(i32, i32)> = cells.iter().copied().collect();
        let mut cell_set: HashSet<(i32, i32)> = all.iter().copied().collect();
        let start = all[0];
        let mut visited = HashSet::from_iter([start]);
        let mut queue = VecDeque::from([start]);
        let mut exits = HashMap::<(i32, i32), i32>::default();
        // Verified against canonical DST layout orientation rules (explicit position negates flip_x/flip_y):
        //   NORTH(1) doorway faces +y (row = size)   <-> SOUTH(4) doorway faces -y (row = 1)
        //   EAST(2)  doorway faces +x (col = size)   <-> WEST(8)  doorway faces -x (col = 1)
        let dirs = [
            (0, size, maze_exits::NORTH, maze_exits::SOUTH),
            (size, 0, maze_exits::EAST, maze_exits::WEST),
            (0, -size, maze_exits::SOUTH, maze_exits::NORTH),
            (-size, 0, maze_exits::WEST, maze_exits::EAST),
        ];
        while let Some((x, y)) = queue.pop_front() {
            for (dx, dy, bit, reverse) in dirs {
                let next = (x + dx, y + dy);
                if cell_set.contains(&next) && visited.insert(next) {
                    *exits.entry((x,y)).or_default() |= bit;
                    *exits.entry(next).or_default() |= reverse;
                    queue.push_back(next);
                }
            }
        }
        // Guarantee >= 4 dead-ends (single-exit rooms) when space allows: ArchiveMaze consumes
        // 2 dead-ends for start/finish + 1 arbitrary cell for keyroom, and still needs >= 1
        // remaining dead-end for archive hallway to spawn archive_lockbox_dispencer!
        // Skip forced branching on tiny 3-cell test strips (width/height < 4*size).
        if self.width as i32 >= size * 4 && self.height as i32 >= size * 4 {
            let count_leaves = |all: &[(i32, i32)], exits: &HashMap<(i32, i32), i32>| -> usize {
                all.iter().filter(|p| exits.get(*p).copied().unwrap_or(0).count_ones() <= 1).count()
            };
            while count_leaves(&all, &exits) < 4 {
                // Prefer attaching a new leaf onto an interior node (degree >= 2) so leaf count
                // strictly increases; if no interior node has a free neighbor, attach onto any node.
                let mut attached = false;
                for require_interior in [true, false] {
                    if attached { break; }
                    let snapshot = all.clone();
                    for (x, y) in snapshot {
                        let deg = exits.get(&(x, y)).copied().unwrap_or(0).count_ones();
                        if require_interior && deg < 2 { continue; }
                        for (dx, dy, bit, reverse) in dirs {
                            let next = (x + dx, y + dy);
                            if next.0 < 0 || next.1 < 0 || next.0 > max_x || next.1 > max_y { continue; }
                            if cell_set.contains(&next) { continue; }
                            cell_set.insert(next);
                            all.push(next);
                            *exits.entry((x, y)).or_default() |= bit;
                            *exits.entry(next).or_default() |= reverse;
                            attached = true;
                            break;
                        }
                        if attached { break; }
                    }
                }
                if !attached { break; }
            }
            all.sort_unstable();
        }
        let leaves: Vec<(i32, i32)> = all.iter().copied().filter(|p| exits.get(p).copied().unwrap_or(0).count_ones() <= 1).collect();
        let boss = leaves.last().copied().unwrap_or(start);
        let mut result = MazePoints::default();
        for (x, y) in all {
            let mut mask = exits.get(&(x, y)).copied().unwrap_or(0);
            if mask == 0 { mask = maze_exits::EAST; }
            if (x, y) == boss { mask = -mask; }
            result.xs.push(x); result.ys.push(y); result.types.push(mask);
        }
        result
    }

    pub fn set_road_parameters(&mut self, subdivs: i32, min_w: f64, max_w: f64, min_edge_w: f64, max_edge_w: f64, jitter_scale: f64) {
        self.road_params = (subdivs.max(1), min_w, max_w, min_edge_w, max_edge_w, jitter_scale);
    }

    fn paint_road_segment(&mut self, a: (f64, f64), b: (f64, f64), tile: u16, points: &mut Vec<(f64, f64)>) {
        let count = self.road_params.0.clamp(4, 64);
        for step in 0..=count {
            let t = step as f64 / count as f64;
            let x = (a.0 + (b.0 - a.0) * t).round() as i32;
            let y = (a.1 + (b.1 - a.1) * t).round() as i32;
            let mut selected = None;
            'search: for radius in 0..=2 { for oy in -radius..=radius { for ox in -radius..=radius {
                if let Some(idx) = self.idx(x + ox, y + oy) {
                    if is_land_tile(self.tiles[idx]) && !self.reserved[idx] {
                        let owner = self.site_owner[idx];
                        let poisoned = owner >= 0 && (self.sites[owner as usize].flags & site_flags::ROAD_POISON != 0);
                        if !poisoned {
                            selected = Some((idx, x + ox, y + oy));
                            break 'search;
                        }
                    }
                }
            }}}
            if let Some((idx, px, py)) = selected {
                self.tiles[idx] = tile;
                let p = (px as f64, py as f64);
                if points.last().copied() != Some(p) { points.push(p); }
            }
        }
    }

    fn bfs_farthest(start: usize, adj: &HashMap<usize, Vec<usize>>) -> (usize, HashMap<usize, usize>) {
        let mut parent = HashMap::default();
        let mut visited = HashSet::from_iter([start]);
        let mut queue = VecDeque::from([start]);
        let mut last = start;
        while let Some(cur) = queue.pop_front() {
            last = cur;
            if let Some(neighbors) = adj.get(&cur) {
                for &next in neighbors {
                    if visited.insert(next) {
                        parent.insert(next, cur);
                        queue.push_back(next);
                    }
                }
            }
        }
        (last, parent)
    }

    pub fn draw_roads(&mut self, _join_islands: bool, road_tile: u16) {
        self.roads.clear();
        let mut adj: HashMap<usize, Vec<usize>> = HashMap::default();
        for link in &self.links {
            if self.sites[link.a].node_type == node_type::BLANK || self.sites[link.b].node_type == node_type::BLANK { continue; }
            if self.sites[link.a].flags & site_flags::ROAD_POISON != 0 || self.sites[link.b].flags & site_flags::ROAD_POISON != 0 { continue; }
            if self.sites[link.a].area <= 0 || self.sites[link.b].area <= 0 { continue; }
            adj.entry(link.a).or_default().push(link.b);
            adj.entry(link.b).or_default().push(link.a);
        }
        if adj.is_empty() { return; }
        for neighbors in adj.values_mut() {
            neighbors.sort_unstable();
            neighbors.dedup();
        }
        let mut nodes: Vec<usize> = adj.keys().copied().collect();
        nodes.sort_unstable();
        let mut visited_all = HashSet::default();
        let mut best_component = Vec::new();
        for &seed in &nodes {
            if visited_all.contains(&seed) { continue; }
            let mut comp = Vec::new();
            let mut q = VecDeque::from([seed]);
            visited_all.insert(seed);
            while let Some(u) = q.pop_front() {
                comp.push(u);
                if let Some(ns) = adj.get(&u) {
                    for &v in ns { if visited_all.insert(v) { q.push_back(v); } }
                }
            }
            if comp.len() > best_component.len() { best_component = comp; }
        }
        if best_component.len() < 2 { return; }
        let (end_a, _) = Self::bfs_farthest(best_component[0], &adj);
        let (end_b, parent) = Self::bfs_farthest(end_a, &adj);
        let mut main_path = vec![end_b];
        let mut cur = end_b;
        while let Some(&prev) = parent.get(&cur) {
            main_path.push(prev);
            cur = prev;
        }
        main_path.reverse();
        let mut main_points = Vec::new();
        for pair in main_path.windows(2) {
            self.paint_road_segment(self.sites[pair[0]].centroid, self.sites[pair[1]].centroid, world_tiles::ROAD, &mut main_points);
        }
        if main_points.len() >= 2 {
            self.roads.push(GeneratedRoad { weight: 3, points: main_points });
        }
        let main_set: HashSet<usize> = main_path.iter().copied().collect();
        let mut used_branch_nodes = main_set.clone();
        let mut branch_count = 0usize;
        for &anchor in &main_path {
            if branch_count >= 12 { break; }
            let Some(neighbors) = adj.get(&anchor).cloned() else { continue; };
            for next in neighbors {
                if branch_count >= 12 { break; }
                if used_branch_nodes.contains(&next) { continue; }
                let mut branch = vec![anchor, next];
                used_branch_nodes.insert(next);
                let mut tail = next;
                while branch.len() < 6 {
                    let candidate = adj.get(&tail).and_then(|ns| ns.iter().copied().find(|n| !used_branch_nodes.contains(n)));
                    let Some(step) = candidate else { break; };
                    branch.push(step);
                    used_branch_nodes.insert(step);
                    tail = step;
                }
                let mut points = Vec::new();
                for pair in branch.windows(2) {
                    self.paint_road_segment(self.sites[pair[0]].centroid, self.sites[pair[1]].centroid, road_tile, &mut points);
                }
                if points.len() >= 2 {
                    self.roads.push(GeneratedRoad { weight: 1 + (branch_count % 2) as i32, points });
                    branch_count += 1;
                }
            }
        }
        self.update_site_stats();
    }

    pub fn get_road(&self, road_idx: i32, _join_islands: bool) -> RoadResult {
        let count = self.roads.len() as i32;
        if road_idx < 0 { return RoadResult { num_roads: count, ..RoadResult::default() }; }
        let Some(road) = self.roads.get(road_idx as usize) else { return RoadResult { num_roads: count, ..RoadResult::default() }; };
        RoadResult { num_roads: count, weight: road.weight, xs: road.points.iter().map(|p| p.0).collect(), ys: road.points.iter().map(|p| p.1).collect() }
    }

    pub fn get_num_roads(&self) -> usize { self.roads.len() }

    pub fn get_wormholes(&mut self, node1_id: &str, node2_id: &str) -> Option<(f64, f64, f64, f64)> {
        let a = self.site_idx(node1_id)?;
        let b = self.site_idx(node2_id)?;
        let mut first: Vec<usize> = (0..self.tiles.len()).filter(|&idx| self.site_owner[idx] == a as i32 && is_land_tile(self.tiles[idx]) && !self.reserved[idx]).collect();
        self.shuffle(&mut first);
        if first.is_empty() { return None; }
        let i1 = first[0];
        let i2 = if a == b {
            *first.get(1)?
        } else {
            let mut second: Vec<usize> = (0..self.tiles.len()).filter(|&idx| self.site_owner[idx] == b as i32 && is_land_tile(self.tiles[idx]) && !self.reserved[idx]).collect();
            if second.is_empty() { return None; }
            self.shuffle(&mut second);
            second[0]
        };
        self.reserved[i1] = true;
        self.reserved[i2] = true;
        Some(((i1 % self.width as usize) as f64, (i1 / self.width as usize) as f64,
            (i2 % self.width as usize) as f64, (i2 / self.width as usize) as f64))
    }

    pub fn get_wormholes_extra(&self) -> WormholeExtra { self.extra_wormholes.clone() }

    pub fn generate_blended_map(&self, kernel_size: i32, sigma: f64, levels: &[(u16, f64)], default_val: f64) -> (Vec<f64>, u32, u32) {
        let width = self.width as usize;
        let height = self.height as usize;
        let len = width.saturating_mul(height);
        if len == 0 { return (Vec::new(), self.width, self.height); }
        let mut values = vec![default_val; len];
        for (idx, &tile) in self.tiles.iter().enumerate() {
            if let Some((_, value)) = levels.iter().find(|(candidate, _)| *candidate == tile) { values[idx] = *value; }
        }
        let radius = (kernel_size.max(1) / 2).min(64) as usize;
        if radius == 0 || !sigma.is_finite() || sigma <= 0.0 { return (values, self.width, self.height); }
        let mut kernel = Vec::with_capacity(radius * 2 + 1);
        let mut sum = 0.0;
        for offset in -(radius as i32)..=radius as i32 {
            let value = (-(offset as f64).powi(2) / (2.0 * sigma * sigma)).exp();
            kernel.push(value); sum += value;
        }
        for value in &mut kernel { *value /= sum; }
        let mut horizontal = vec![0.0; len];
        for y in 0..height { for x in 0..width {
            let mut value = 0.0;
            for (k, weight) in kernel.iter().enumerate() {
                let source_x = (x as i32 + k as i32 - radius as i32).clamp(0, width as i32 - 1) as usize;
                value += values[y * width + source_x] * weight;
            }
            horizontal[y * width + x] = value;
        }}
        let mut blurred = vec![0.0; len];
        for y in 0..height { for x in 0..width {
            let mut value = 0.0;
            for (k, weight) in kernel.iter().enumerate() {
                let source_y = (y as i32 + k as i32 - radius as i32).clamp(0, height as i32 - 1) as usize;
                value += horizontal[source_y * width + x] * weight;
            }
            blurred[y * width + x] = value;
        }}
        (blurred, self.width, self.height)
    }

    pub fn init_save_string(&mut self) { self.save_buffer.clear(); }
    pub fn append_save_string(&mut self, chunk: &str) { self.save_buffer.push_str(chunk); }
    pub fn remove_last_comma_save_string(&mut self) { if self.save_buffer.ends_with(',') { self.save_buffer.pop(); } }
    pub fn get_save_string(&mut self) -> String { std::mem::take(&mut self.save_buffer) }

    pub fn get_encoded_map(&self, _join_islands: bool) -> EncodedWorldMap {
        if self.width == 0 || self.height == 0 { return EncodedWorldMap::default(); }
        let tiledata: Vec<u16> = self.tiledata.iter().map(|bytes| u16::from_le_bytes(*bytes)).collect();
        let nav: Vec<u16> = self.tiles.iter().map(|&tile| if is_impassable_tile(tile) || is_invalid_tile(tile) { 0x7FFF } else { 0xFFFF }).collect();
        let encode = |grid: &[u16]| opendst_formats::save::encode_vrsn_tiles(self.width, self.height, grid).unwrap_or_default();
        EncodedWorldMap { tiles: encode(&self.tiles), tiledata: encode(&tiledata), nav: encode(&nav), adj: String::new(), nodeidtilemap: encode(&self.node_id_tile_map) }
    }

    pub fn generate_session_identifier(&mut self) -> String { format!("{:016X}", self.rand_u64()) }
    pub fn debug_log(&self, _msg: &str) {}
    pub fn show_debug_items(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use opendst_formats::save::decode_vrsn_tiles;

    fn add_leaf(world: &mut WorldSimState, id: &str, tile: u16) {
        world.add_child("root", id, tile, 1.0, 1.0, 1.0, 1.0, node_type::DEFAULT, 0);
    }

    fn small_world(seed: u64) -> WorldSimState {
        let mut world = WorldSimState::new(seed);
        world.set_world_size(64, 64);
        add_leaf(&mut world, "site", 6);
        world.world_gen_initialize_node_points();
        assert!(world.world_gen_commit());
        world.convert_to_tile_map_default(1);
        world
    }

    fn land_metrics(world: &WorldSimState) -> (f64, f64, f64) {
        let land = world.tiles.iter().filter(|&&tile| is_land_tile(tile)).count();
        let total = world.tiles.len();
        let mut perimeter = 0usize;
        let mut pairs = 0usize;
        let mut same = 0usize;
        for y in 0..world.height as usize { for x in 0..world.width as usize {
            let idx = y * world.width as usize + x;
            if !is_land_tile(world.tiles[idx]) { continue; }
            if x + 1 < world.width as usize && is_land_tile(world.tiles[idx + 1]) {
                pairs += 1;
                if world.tiles[idx] == world.tiles[idx + 1] { same += 1; }
            } else { perimeter += 1; }
            if y + 1 < world.height as usize && is_land_tile(world.tiles[idx + world.width as usize]) {
                pairs += 1;
                if world.tiles[idx] == world.tiles[idx + world.width as usize] { same += 1; }
            } else { perimeter += 1; }
            if x == 0 { perimeter += 1; }
            if y == 0 { perimeter += 1; }
        }}
        let ratio = if total == 0 { 0.0 } else { land as f64 / total as f64 };
        let complexity = if land == 0 { 0.0 } else { perimeter as f64 / (4.0 * (land as f64).sqrt()) };
        let coherence = if pairs == 0 { 0.0 } else { same as f64 / pairs as f64 };
        (ratio, complexity, coherence)
    }

    #[test]
    fn perlin_is_deterministic_bounded_continuous_and_varied() {
        assert_eq!(perlin_3d(1.25, -2.0, 9.5), perlin_3d(1.25, -2.0, 9.5));
        assert_eq!(perlin_3d(f64::NAN, 0.0, 0.0), 0.5);
        assert_eq!(perlin_3d(f64::INFINITY, 1.0, 0.0), 0.5);
        let mut min: f64 = 1.0;
        let mut max: f64 = 0.0;
        for i in -40..=40 {
            let value = perlin_3d(i as f64 * 7.71, i as f64 * -3.17, i as f64 * 0.19);
            assert!((0.0..=1.0).contains(&value));
            min = min.min(value); max = max.max(value);
        }
        assert!(max - min > 0.2, "noise should have useful variance: {min}..{max}");
        assert!((perlin_3d(0.32, 0.41, 0.27) - perlin_3d(0.32001, 0.41, 0.27)).abs() < 0.001);
    }

    #[test]
    fn tile_ranges_and_polygon_helpers_match_contract() {
        assert!(is_land_tile(2) && is_land_tile(127) && is_land_tile(256) && is_land_tile(10_496));
        assert!(is_ocean_tile(201) && is_ocean_tile(14_593));
        assert!(is_impassable_tile(1) && is_impassable_tile(128) && is_impassable_tile(18_690));
        assert!(is_invalid_tile(0) && is_invalid_tile(65_535));
        assert!(is_noise_tile(110) && is_noise_tile(10_496));
        assert_eq!(parse_node_type_str("Blank"), node_type::BLANK);
        assert_eq!(parse_node_type_str("room"), node_type::ROOM);
        assert_eq!(parse_node_type_str("other"), node_type::DEFAULT);
        assert!(point_in_polygon(0.5, 0.5, &[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]));
        assert!(!point_in_polygon(2.0, 2.0, &[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)]));
    }

    #[test]
    fn room_perimeters_and_tiny_commit_are_safe() {
        for kind in [node_type::ROOM, node_type::SEPARATED_ROOM] {
            let mut world = WorldSimState::new(31 + kind as u64);
            world.set_world_size(64, 64);
            world.add_child("root", "room", 6, 1.0, 1.0, 1.0, 1.0, kind, 0);
            world.world_gen_initialize_node_points();
            assert!(world.world_gen_commit());
            world.convert_to_tile_map_default(1);
            let site = world.site_idx("room").unwrap();
            let owned: Vec<usize> = world.site_owner.iter().enumerate().filter_map(|(idx, &owner)| (owner == site as i32).then_some(idx)).collect();
            assert!(owned.iter().any(|&idx| is_land_tile(world.tiles[idx])));
            assert!(owned.iter().any(|&idx| world.tiles[idx] == world_tiles::IMPASSABLE), "room perimeter missing for type {kind}");
        }
        let mut tiny = WorldSimState::new(32);
        tiny.set_world_size(1, 1);
        add_leaf(&mut tiny, "tiny", 6);
        tiny.world_gen_initialize_node_points();
        assert!(!tiny.world_gen_commit());
    }

    #[test]
    fn new_island_uses_external_anchor_and_small_meta_maze_terminates() {
        let mut world = WorldSimState::new(77);
        world.set_world_size(100, 100);
        for i in 0..6 {
            let id = format!("Main{i}");
            add_leaf(&mut world, &id, 6);
        }
        world.world_gen_initialize_node_points();
        let (cx, cy) = world.leaf_indices().iter().fold((0.0, 0.0), |(x, y), &site| (x + world.sites[site].pos.0 / 6.0, y + world.sites[site].pos.1 / 6.0));
        let anchor = world.leaf_indices().into_iter().max_by(|&a, &b| {
            let da = (world.sites[a].pos.0 - cx).powi(2) + (world.sites[a].pos.1 - cy).powi(2);
            let db = (world.sites[b].pos.0 - cx).powi(2) + (world.sites[b].pos.1 - cy).powi(2);
            da.total_cmp(&db)
        }).unwrap();
        let anchor_id = world.sites[anchor].id.clone();
        let anchor_pos = world.sites[anchor].pos;
        world.add_child("root", "IslandTask", 6, 1.0, 1.0, 1.0, 1.0, node_type::DEFAULT, 0);
        world.add_child("IslandTask", "IslandRoom", 6, 1.0, 1.0, 1.0, 1.0, node_type::DEFAULT, 0);
        world.add_external_link("IslandTask", &anchor_id);
        world.world_gen_add_new_positions();
        let island = world.get_site("IslandRoom");
        let distance = ((island.0 - anchor_pos.0).powi(2) + (island.1 - anchor_pos.1).powi(2)).sqrt();
        assert!((60.0..=100.0).contains(&distance), "island is not near its external anchor: {distance}");

        let mut small = WorldSimState::new(9);
        small.set_world_size(9, 8);
        add_leaf(&mut small, "compact", 6);
        let site = small.site_idx("compact").unwrap();
        small.site_owner[0] = site as i32;
        small.site_owner[8] = site as i32;
        small.tiles[0] = 6;
        small.tiles[8] = 6;
        let points = small.get_points_for_meta_maze(8, &["compact".to_owned()]);
        assert!(points.xs.len() >= 3);
        assert!(points.types.iter().filter(|&&value| matches!(value.abs(), 1 | 2 | 4 | 8)).count() >= 2);
        assert_eq!(points.types.iter().filter(|&&value| value < 0).count(), 1);
    }

    #[test]
    fn reserve_space_scales_to_production_grid() {
        let mut world = WorldSimState::new(61);
        world.set_world_size(425, 425);
        add_leaf(&mut world, "large", 6);
        let site = world.site_idx("large").unwrap();
        world.site_owner.fill(site as i32);
        world.tiles.fill(6);
        world.sites[site].centroid = (212.0, 212.0);
        assert!(world.reserve_space("large", 2.0, 0, 0, layout_position::CENTER, None).is_some());
    }

    #[test]
    fn realistic_forest_graph_layout_raster_and_encoded_streams() {
        let mut world = WorldSimState::new(0x1234_5678);
        world.set_world_size(425, 425);
        let biomes = [4, 6, 8, 9, 10, 11, 12];
        let mut task_endpoints = Vec::new();
        let mut all_leaf_ids = Vec::new();
        for task in 0..14 {
            let task_id = format!("Task{task}");
            world.add_child("root", &task_id, biomes[task % biomes.len()], 1.0, 1.0, 1.0, 1.0, node_type::DEFAULT, 0);
            let mut task_ids: Vec<String> = Vec::new();
            for room in 0..10 {
                let id = format!("{task_id}:{room}:Room");
                let kind = if room == 8 { node_type::BLANK } else { node_type::DEFAULT };
                world.add_child(&task_id, &id, biomes[task % biomes.len()], 0.8, 0.8, 0.8, 1.0, kind, 0);
                if let Some(previous) = task_ids.last() { world.add_link(previous, &id); }
                task_ids.push(id.clone());
                all_leaf_ids.push(id);
            }
            task_endpoints.push((task_ids[0].clone(), task_ids[9].clone()));
        }
        for i in 0..13 { world.add_external_link(&task_endpoints[i].1, &task_endpoints[i + 1].0); }
        world.add_external_link(&task_endpoints[2].1, &task_endpoints[8].0);
        world.add_external_link(&task_endpoints[5].1, &task_endpoints[11].0);
        world.world_gen_initialize_node_points();
        world.world_gen_voronoi_pass(100);
        world.add_child("root", "LunarIsland", 4, 1.0, 1.0, 1.0, 1.0, node_type::DEFAULT, 0);
        world.add_child("LunarIsland", "LunarIsland:region_blank", 4, 0.0, 0.0, 0.0, 1.0, node_type::BLANK, 0);
        world.add_child("LunarIsland", "LunarIsland:room_a", 6, 1.0, 1.0, 1.0, 1.0, node_type::DEFAULT, 0);
        world.add_child("LunarIsland", "LunarIsland:room_b", 12, 1.0, 1.0, 1.0, 1.0, node_type::DEFAULT, 0);
        world.add_link("LunarIsland:room_a", "LunarIsland:room_b");
        world.world_gen_add_new_positions();
        world.world_gen_voronoi_pass(50);
        assert!(world.world_gen_commit());
        world.convert_to_tile_map(425, &mut |tile, noise| if noise > 0.5 { tile } else { tile.saturating_sub(1) }, &mut |tile| tile);
        for id in &all_leaf_ids {
            assert!(world.get_site_area(id) >= 12, "{id} area {}", world.get_site_area(id));
            if world.site_idx(id).is_some_and(|site| world.sites[site].node_type != node_type::BLANK) {
                let (px, py) = world.get_site_polygon(id);
                assert!(px.len() >= 3 && py.len() >= 3, "{id} polygon is empty");
                let (cx, cy) = world.get_site_centroid(id);
                assert!(cx.is_finite() && cy.is_finite());
                assert!(world.point_in_site(id, cx, cy), "{id} centroid outside site");
            }
        }
        world.separate_islands();
        world.force_connectivity_default(false, false, world_tiles::ROCKY);
        world.replace_single_non_land_tiles();
        world.set_road_parameters(12, 2.0, 3.0, 0.5, 1.0, 1.0);
        world.draw_roads(false, world_tiles::DIRT);
        assert!(world.get_num_roads() >= 1);
        assert_eq!(world.get_road(0, false).weight, 3);
        assert!(world.get_site_area("LunarIsland:room_a") >= 12);
        assert!(world.get_site_area("LunarIsland:room_b") >= 12);
        let (ratio, complexity, coherence) = land_metrics(&world);
        assert!((0.25..=0.45).contains(&ratio), "land ratio {ratio:.3}");
        assert!(complexity >= 3.0, "coastline complexity {complexity:.3}");
        assert!(coherence >= 0.65, "biome coherence {coherence:.3}");
        let (blur, bw, bh) = world.generate_blended_map(15, 3.0, &[(4, 0.2), (6, 0.7), (12, 1.0)], 0.0);
        assert_eq!((bw, bh, blur.len()), (425, 425, 425 * 425));
        assert!(blur.iter().all(|value| value.is_finite()));
        world.create_node_id_tile_map(&all_leaf_ids);
        let encoded = world.get_encoded_map(false);
        for stream in [&encoded.tiles, &encoded.tiledata, &encoded.nav, &encoded.nodeidtilemap] {
            assert!(stream.starts_with("VlJTTgABAAAA"));
        }
        assert_eq!(decode_vrsn_tiles(&encoded.tiles, 425, 425).unwrap(), world.tiles);
        assert_eq!(decode_vrsn_tiles(&encoded.tiledata, 425, 425).unwrap(), world.tiledata.iter().map(|b| u16::from_le_bytes(*b)).collect::<Vec<_>>());
        assert_eq!(decode_vrsn_tiles(&encoded.nav, 425, 425).unwrap(), world.tiles.iter().map(|&tile| {
            if is_impassable_tile(tile) || is_invalid_tile(tile) { 0x7FFF } else { 0xFFFF }
        }).collect::<Vec<_>>());
        assert_eq!(decode_vrsn_tiles(&encoded.nodeidtilemap, 425, 425).unwrap(), world.node_id_tile_map);
        let mainland = world.site_idx(&all_leaf_ids[0]).unwrap();
        let island = world.site_idx("LunarIsland:room_a").unwrap();
        let (labels, _) = world.components(false);
        let main_component = world.nearest_site_component(mainland, &labels).unwrap();
        let island_component = world.nearest_site_component(island, &labels).unwrap();
        assert_ne!(main_component, island_component, "Lunar island connected to mainland");
    }

    #[test]
    fn caves_meta_maze_dead_ends_and_disconnect_safety() {
        let mut world = WorldSimState::new(8);
        world.set_world_size(96, 96);
        world.add_child("root", "Caves", 6, 1.0, 1.0, 1.0, 1.0, node_type::DEFAULT, 0);
        let mut ids: Vec<String> = Vec::new();
        for i in 0..8 {
            let id = format!("Caves:room{i}");
            world.add_child("Caves", &id, if i % 2 == 0 { 6 } else { 9 }, 1.0, 1.0, 1.0, 1.0, node_type::DEFAULT, 0);
            if let Some(previous) = ids.last() { world.add_link(previous, &id); }
            ids.push(id);
        }
        world.world_gen_initialize_node_points();
        world.world_gen_voronoi_pass(20);
        assert!(world.world_gen_commit());
        world.convert_to_tile_map_default(1);
        let macro_maze = world.get_points_for_meta_maze(8, &ids);
        assert!(macro_maze.xs.len() >= 3);
        assert_eq!(macro_maze.xs.len(), macro_maze.ys.len());
        assert_eq!(macro_maze.xs.len(), macro_maze.types.len());
        assert!(macro_maze.types.iter().filter(|&&ty| matches!(ty.abs(), 1 | 2 | 4 | 8)).count() >= 2);
        assert_eq!(macro_maze.types.iter().filter(|&&ty| ty < 0).count(), 1);
        let maze = world.run_maze(maze_type::DFS_4WAY, 2, world_tiles::IMPASSABLE, world_tiles::BRICK, &ids);
        assert!(!maze.xs.is_empty());
        assert!(maze.types.contains(&0));
        assert!(world.tiles.iter().any(|&tile| tile == world_tiles::BRICK));

        let mut disconnect = WorldSimState::new(2);
        disconnect.set_world_size(20, 20);
        add_leaf(&mut disconnect, "A", 6);
        add_leaf(&mut disconnect, "B", 6);
        let site_a = disconnect.site_idx("A").unwrap();
        let site_b = disconnect.site_idx("B").unwrap();
        disconnect.sites[site_a].pos = (2.0, 2.0);
        disconnect.sites[site_b].pos = (8.0, 2.0);
        for (x, y) in [(10,10),(11,10),(12,10),(10,11),(11,11),(12,11),(10,12),(11,12),(12,12)] { disconnect.set_tile(x as f64, y as f64, 6, false); }
        for (x, y) in [(2,2),(3,2),(2,3),(3,3)] { disconnect.set_tile(x as f64, y as f64, 6, false); }
        for (x, y) in [(17,2),(18,2),(17,3),(18,3)] { disconnect.set_tile(x as f64, y as f64, 6, false); }
        disconnect.set_tile(15.0, 15.0, world_tiles::FAKE_GROUND, false);
        disconnect.draw_cell_line("A", "B", 1, world_tiles::BRICK, Some(3.0), true);
        disconnect.draw_ground_line(2.0, 2.0, 3.0, 2.0, 6, true, true);
        disconnect.clear_tile(2.0, 2.0);
        disconnect.set_tile(2.0, 2.0, 6, false);
        disconnect.make_safe_from_disconnect(2.0, 2.0);
        let removed = disconnect.detect_disconnect();
        assert!(removed >= 4, "disconnected island was not removed: {removed}");
        assert_eq!(disconnect.get_tile(2.0, 2.0), 6);
        assert_eq!(disconnect.get_tile(17.0, 2.0), world_tiles::IMPASSABLE);
        assert_eq!(disconnect.get_tile(15.0, 15.0), world_tiles::IMPASSABLE);
    }

    #[test]
    fn reserve_space_masks_column_major_and_centering() {
        fn prepared() -> WorldSimState {
            let mut world = WorldSimState::new(15);
            world.set_world_size(12, 12);
            add_leaf(&mut world, "site", 6);
            let site = world.site_idx("site").unwrap();
            world.site_owner.fill(site as i32);
            world.tiles.fill(6);
            world.sites[site].centroid = (6.0, 6.0);
            world
        }
        let mut center = prepared();
        let origin = center.reserve_space("site", 1.5, place_mask::NORMAL, place_mask::NORMAL, layout_position::CENTER,
            Some(&[10, 0, 11, 12, 13, 14, 15, 16, 17])).unwrap();
        assert_eq!(origin, (4, 4));
        assert_eq!(center.get_tile(4.0, 4.0), 10);
        assert_eq!(center.get_tile(4.0, 5.0), 6, "zero entry must preserve existing tile");
        assert_eq!(center.get_tile(4.0, 6.0), 11);
        assert_eq!(center.get_tile(5.0, 4.0), 12, "tiles use column-major layout");
        assert!(center.is_tile_reserved(6.0, 6.0));

        let mut random_a = prepared();
        let mut random_b = prepared();
        assert_eq!(random_a.reserve_space("site", 1.0, 0, 0, layout_position::RANDOM, None), random_b.reserve_space("site", 1.0, 0, 0, layout_position::RANDOM, None));
        let mut blocked = prepared(); blocked.tiles.fill(world_tiles::IMPASSABLE);
        assert!(blocked.reserve_space("site", 1.0, 0, 0, layout_position::CENTER, None).is_none());
        assert!(blocked.reserve_space("site", 1.0, place_mask::IGNORE_IMPASSABLE, place_mask::IGNORE_IMPASSABLE, layout_position::CENTER, None).is_some());
        let mut barren = prepared(); barren.tiles.fill(world_tiles::ROAD); barren.set_points_barren_or_reserved_tile(world_tiles::ROAD);
        assert!(barren.reserve_space("site", 1.0, 0, 0, layout_position::CENTER, None).is_none());
        assert!(barren.reserve_space("site", 1.0, place_mask::IGNORE_BARREN, place_mask::IGNORE_BARREN, layout_position::CENTER, None).is_some());
        let mut reserved = prepared(); reserved.reserved.fill(true);
        assert!(reserved.reserve_space("site", 1.0, 0, 0, layout_position::CENTER, None).is_none());
        assert!(reserved.reserve_space("site", 1.0, place_mask::IGNORE_RESERVED, place_mask::IGNORE_RESERVED, layout_position::CENTER, None).is_some());
        let mut combo = prepared(); combo.tiles.fill(world_tiles::IMPASSABLE); combo.reserved.fill(true); combo.set_points_barren_or_reserved_tile(world_tiles::IMPASSABLE);
        assert!(combo.reserve_space("site", 1.0, 7, 7, layout_position::CENTER, None).is_some());
        assert!(combo.is_tile_reserved(-1.0, 0.0));
    }

    #[test]
    fn ca_seed_modes_consume_layer_then_return_world_tiles() {
        for mode in ca_seed_mode::SEED_RANDOM..=ca_seed_mode::SEED_WALLS {
            let mut world = WorldSimState::new(100 + mode as u64);
            world.set_world_size(24, 24);
            add_leaf(&mut world, "site", 6);
            let site = world.site_idx("site").unwrap();
            for y in 3..21 { for x in 3..21 { let idx = y * 24 + x; world.site_owner[idx] = site as i32; world.tiles[idx] = 6; } }
            world.sites[site].pos = (12.0, 12.0);
            world.sites[site].centroid = (12.0, 12.0);
            world.run_ca("site", 4, mode, 5);
            let layer = world.get_points_for_site("site");
            assert!(!layer.types.is_empty());
            assert!(layer.types.iter().all(|&age| (2..=5).contains(&age)), "mode {mode}: {:#?}", layer.types);
            let real = world.get_points_for_site("site");
            assert!(!real.types.is_empty());
            assert!(real.types.iter().all(|&tile| tile == 6));
        }
    }

    #[test]
    fn save_buffer_drains_and_comma_removal_is_conditional() {
        let mut world = WorldSimState::new(1);
        world.init_save_string();
        world.append_save_string("alpha,");
        world.remove_last_comma_save_string();
        assert_eq!(world.get_save_string(), "alpha");
        assert_eq!(world.get_save_string(), "");
        world.append_save_string("beta");
        world.remove_last_comma_save_string();
        assert_eq!(world.get_save_string(), "beta");
    }

    #[test]
    fn deterministic_reset_clears_state_and_types_are_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<WorldSimState>();
        let a = small_world(42);
        let b = small_world(42);
        assert_eq!(a.get_encoded_map(false), b.get_encoded_map(false));
        let mut reset = a.clone();
        reset.reset_all();
        assert_eq!(reset.get_world_size(), (0, 0));
        assert!(reset.sites.is_empty() && reset.links.is_empty() && reset.tiles.is_empty());
        assert!(reset.get_encoded_map(false).tiles.is_empty());
        assert_ne!(reset.generate_session_identifier(), b.clone().generate_session_identifier());
    }

    #[test]
    fn tile_primitives_and_empty_encoded_map_are_safe() {
        let mut world = WorldSimState::new(0);
        assert_eq!(world.get_tile(0.0, 0.0), world_tiles::IMPASSABLE);
        assert_eq!(world.get_encoded_map(false), EncodedWorldMap::default());
        world.set_world_size(4, 4);
        world.set_tile(1.9, 1.1, 6, true);
        assert_eq!(world.get_tile(1.0, 1.0), 6);
        assert!(world.is_ground(1.0, 1.0));
        assert!(world.is_tile_reserved(1.0, 1.0));
        assert_eq!(world.get_tile(-1.0, 0.0), world_tiles::IMPASSABLE);
        assert_eq!(world.get_visual_tile_at_position(0.0, 0.0), 6);
    }

    #[test]
    fn audit_regressions_set_tile_speed_roads_barren_meta_maze_bounds_and_overwrite() {
        // 1. O(1) set_tile handles 120,000 ocean writes cleanly without hanging and preserves centroid math
        let mut ocean = WorldSimState::new(901);
        ocean.set_world_size(425, 425);
        add_leaf(&mut ocean, "land", 6);
        let site = ocean.site_idx("land").unwrap();
        for y in 200..210 {
            for x in 200..210 {
                let idx = y * 425 + x;
                ocean.site_owner[idx] = site as i32;
                ocean.tiles[idx] = 6;
            }
        }
        ocean.update_site_stats();
        for y in 0..300 {
            for x in 0..400 {
                if !(200..210).contains(&x) || !(200..210).contains(&y) {
                    ocean.set_tile(x as f64, y as f64, world_tiles::OCEAN_COASTAL, false);
                }
            }
        }
        assert_eq!(ocean.get_tile(10.0, 10.0), world_tiles::OCEAN_COASTAL);
        let (cx, cy) = ocean.get_site_centroid("land");
        assert!((cx - 204.5).abs() < 1e-6 && (cy - 204.5).abs() < 1e-6);

        // 2. draw_roads does NOT overwrite barren_or_reserved_tile (forest_map passes DIRT after setting ROAD)
        //    and respects RoadPoison while generating a main road + branch
        let mut roads = WorldSimState::new(902);
        roads.set_world_size(80, 80);
        add_leaf(&mut roads, "r0", 6);
        add_leaf(&mut roads, "r1", 6);
        add_leaf(&mut roads, "r2", 6);
        add_leaf(&mut roads, "poison", 7);
        roads.add_link("r0", "r1");
        roads.add_link("r1", "r2");
        roads.add_link("r1", "poison");
        roads.set_site_flags("poison", site_flags::ROAD_POISON);
        roads.world_gen_initialize_node_points();
        assert!(roads.world_gen_commit());
        roads.convert_to_tile_map_default(1);
        roads.set_points_barren_or_reserved_tile(world_tiles::ROAD);
        roads.draw_roads(false, world_tiles::DIRT);
        assert_eq!(roads.barren_or_reserved_tile, world_tiles::ROAD);
        assert!(roads.get_num_roads() >= 1);
        assert_eq!(roads.get_road(0, false).weight, 3);
        let poison_idx = roads.site_idx("poison").unwrap();
        assert!(roads.site_owner.iter().enumerate().all(|(idx, &owner)| {
            owner != poison_idx as i32 || (roads.tiles[idx] != world_tiles::ROAD && roads.tiles[idx] != world_tiles::DIRT)
        }));

        // 3. get_points_for_meta_maze never emits x + size > width or y + size > height (e.g. 425 % 8 != 0)
        let mut maze = WorldSimState::new(903);
        maze.set_world_size(425, 425);
        add_leaf(&mut maze, "edge_maze", 13);
        let msite = maze.site_idx("edge_maze").unwrap();
        for y in 420..425 {
            for x in 420..425 {
                let idx = y * 425 + x;
                maze.site_owner[idx] = msite as i32;
                maze.tiles[idx] = 13;
            }
        }
        let mp = maze.get_points_for_meta_maze(8, &["edge_maze".to_owned()]);
        assert!(mp.xs.len() >= 3);
        for (&x, &y) in mp.xs.iter().zip(mp.ys.iter()) {
            assert!(x >= 0 && x + 8 <= 425, "meta maze x OOB: {x}");
            assert!(y >= 0 && y + 8 <= 425, "meta maze y OOB: {y}");
        }

        // 4. draw_ground_line respects overwrite=false
        let mut line = WorldSimState::new(904);
        line.set_world_size(20, 20);
        line.set_tile(5.0, 5.0, 6, false);
        line.draw_ground_line(2.0, 5.0, 10.0, 5.0, world_tiles::DIRT, false, true);
        assert_eq!(line.get_tile(5.0, 5.0), 6);
        assert_eq!(line.get_tile(2.0, 5.0), world_tiles::DIRT);

        // 5. MetaMaze NORTH/SOUTH exits match canonical orientation rules (+y = NORTH, -y = SOUTH)
        let mut ns = WorldSimState::new(905);
        ns.set_world_size(32, 32);
        add_leaf(&mut ns, "col_maze", 13);
        let csite = ns.site_idx("col_maze").unwrap();
        for y in 0..24 {
            let idx = y * 32 + 8;
            ns.site_owner[idx] = csite as i32;
            ns.tiles[idx] = 13;
        }
        let nsp = ns.get_points_for_meta_maze(8, &["col_maze".to_owned()]);
        assert!(nsp.xs.len() >= 3);
        let ns_leaves = nsp.types.iter().filter(|&&t| t.abs().count_ones() == 1).count();
        assert!(ns_leaves >= 4, "production-sized meta maze must yield >= 4 dead-ends for ArchiveMaze, got {ns_leaves}");
        // Also verify exact N/S symmetry: every NORTH(+y) exit pairs with a SOUTH(-y) exit on the neighbor cell
        let ns_map: HashMap<(i32, i32), i32> = (0..nsp.xs.len()).map(|i| ((nsp.xs[i], nsp.ys[i]), nsp.types[i].abs())).collect();
        for (&(x, y), &mask) in &ns_map {
            if mask & maze_exits::NORTH != 0 {
                assert_ne!(ns_map.get(&(x, y + 8)).copied().unwrap_or(0) & maze_exits::SOUTH, 0, "NORTH at ({x},{y}) must connect to SOUTH at ({x},{})", y + 8);
            }
            if mask & maze_exits::SOUTH != 0 {
                assert_ne!(ns_map.get(&(x, y - 8)).copied().unwrap_or(0) & maze_exits::NORTH, 0, "SOUTH at ({x},{y}) must connect to NORTH at ({x},{})", y - 8);
            }
            if mask & maze_exits::EAST != 0 {
                assert_ne!(ns_map.get(&(x + 8, y)).copied().unwrap_or(0) & maze_exits::WEST, 0, "EAST at ({x},{y}) must connect to WEST at ({},{y})", x + 8);
            }
            if mask & maze_exits::WEST != 0 {
                assert_ne!(ns_map.get(&(x - 8, y)).copied().unwrap_or(0) & maze_exits::EAST, 0, "WEST at ({x},{y}) must connect to EAST at ({},{y})", x - 8);
            }
        }
    }

    #[test]
    fn world_tile_entries_expose_all_76_official_ground_tiles() {
        let entries = world_tiles::world_tile_entries();
        assert_eq!(entries.len(), 76);
        let gen_entries = crate::worldgen::official_tile_entries();
        assert_eq!(gen_entries.len(), 76);
        assert_eq!(entries.as_slice(), gen_entries.as_slice());
        assert!(entries.contains(&("GRASS", 6)));
        assert!(entries.contains(&("ROAD", 2)));
        assert!(entries.contains(&("OCEAN_COASTAL", 201)));
        assert!(entries.contains(&("OCEAN_START", 201)));
        assert!(entries.contains(&("OCEAN_END", 247)));
        assert!(entries.contains(&("INVALID", 65_535)));
    }
}
