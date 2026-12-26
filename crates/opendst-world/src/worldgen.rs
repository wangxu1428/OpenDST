//! Pure-Rust, zero-Lua, deterministic multi-biome DST continent & caves generator.
//!
//! Generates complete, seed-deterministic Don't Starve Together surface continents
//! (`ForestContinent`) and underground cavern networks (`CavesUnderground`) populated
//! directly into [`ServerMap`], ready for [`crate::map_grid::Pathfinder`] and server
//! entity bootstrapping.
//!
//! All randomness is derived strictly from [`WorldGenConfig::seed`] via an internal
//! SplitMix64 + Xoshiro256++ PRNG and deterministic coordinate-based Perlin FBM. No
//! scripting runtime, platform entropy, or unordered map iteration affects output.

use crate::map_grid::{ServerMap, DEFAULT_TILE_SCALE};
use crate::worldsim::{is_land_tile, perlin_3d};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, VecDeque};

/// Official Klei DST `GROUND` / `WORLD_TILES` numeric tile IDs (`scripts/constants.lua`).
///
/// Re-exports shared tile IDs from [`crate::worldsim::world_tiles`] as the single source of truth
/// and completes the full 76-entry official table matching `.cache/dst_oracle/world_tiles.json` 1:1.
pub mod ground {
    pub use crate::worldsim::world_tiles::{
        BRICK, DIRT, FAKE_GROUND, IMPASSABLE, INVALID, OCEAN_BRINEPOOL, OCEAN_BRINEPOOL_SHORE,
        OCEAN_COASTAL, OCEAN_COASTAL_SHORE, OCEAN_HAZARDOUS, OCEAN_ROUGH, OCEAN_SWELL,
        OCEAN_WATERLOG, ROAD, ROCKY,
    };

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
    pub const OCEAN_START: u16 = OCEAN_COASTAL;
    pub const OCEAN_END: u16 = 247;
}

/// Minimum world-unit exclusion radius around spawn for hostile landmarks (`spiderden`, etc.).
const HOSTILE_SPAWN_EXCLUSION_WORLD: f32 = 12.0;

#[inline]
fn is_hostile_prefab(prefab: &str) -> bool {
    matches!(
        prefab,
        "spiderden" | "houndmound" | "mermhouse" | "tallbirdnest" | "tentacle"
    )
}

/// Guaranteed Grasslands spawn clearing radius in tiles (`>= 6` on standard `>= 48` grids).
#[inline]
fn spawn_clearing_radius(min_dim: u32) -> i32 {
    if min_dim >= 48 {
        6
    } else {
        ((min_dim as i32) / 8).clamp(2, 5)
    }
}

/// Upgrade-only road tile merge: cobblestone `ROAD (2)` can never be downgraded by `DIRT (4)`.
#[inline]
fn merge_road_tile(existing: u16, incoming: u16) -> u16 {
    if existing == ground::ROAD || incoming == ground::ROAD {
        ground::ROAD
    } else {
        incoming
    }
}

/// Cross-platform bit-exact pure-Rust sine polynomial (zero host `libm` dependency).
#[inline]
fn det_sin_poly(r: f64) -> f64 {
    let r2 = r * r;
    let p = ((((((-1.0 / 1_307_674_368_000.0) * r2 + 1.0 / 6_227_020_800.0) * r2
        - 1.0 / 39_916_800.0)
        * r2
        + 1.0 / 362_880.0)
        * r2
        - 1.0 / 5_040.0)
        * r2
        + 1.0 / 120.0)
        * r2
        - 1.0 / 6.0;
    r * (1.0 + r2 * p)
}

/// Cross-platform bit-exact pure-Rust cosine polynomial on `[-PI/4, PI/4]`.
#[inline]
fn det_cos_poly(r: f64) -> f64 {
    let r2 = r * r;
    let p = (((((((1.0 / 20_922_789_888_000.0) * r2 - 1.0 / 87_178_291_200.0) * r2
        + 1.0 / 479_001_600.0)
        * r2
        - 1.0 / 3_628_800.0)
        * r2
        + 1.0 / 40_320.0)
        * r2
        - 1.0 / 720.0)
        * r2
        + 1.0 / 24.0)
        * r2
        - 0.5;
    1.0 + r2 * p
}

/// Cross-platform bit-exact `sin(x)` using IEEE-754 quadrant reduction + Taylor polynomial.
#[inline]
fn det_sin(x: f64) -> f64 {
    if !x.is_finite() {
        return 0.0;
    }
    let k = (x / std::f64::consts::FRAC_PI_2 + 0.5).floor() as i64;
    let r = x - (k as f64) * std::f64::consts::FRAC_PI_2;
    match k.rem_euclid(4) {
        0 => det_sin_poly(r),
        1 => det_cos_poly(r),
        2 => -det_sin_poly(r),
        _ => -det_cos_poly(r),
    }
}

/// Cross-platform bit-exact `cos(x)` using IEEE-754 quadrant reduction + Taylor polynomial.
#[inline]
fn det_cos(x: f64) -> f64 {
    if !x.is_finite() {
        return 1.0;
    }
    let k = (x / std::f64::consts::FRAC_PI_2 + 0.5).floor() as i64;
    let r = x - (k as f64) * std::f64::consts::FRAC_PI_2;
    match k.rem_euclid(4) {
        0 => det_cos_poly(r),
        1 => -det_sin_poly(r),
        2 => -det_cos_poly(r),
        _ => det_sin_poly(r),
    }
}

/// Pure-Rust `atan(u)` for `|u| <= tan(PI/8) = sqrt(2) - 1`.
#[inline]
fn det_atan_reduced(u: f64) -> f64 {
    let u2 = u * u;
    let mut acc = 1.0 / 37.0;
    acc = -1.0 / 35.0 + u2 * acc;
    acc = 1.0 / 33.0 + u2 * acc;
    acc = -1.0 / 31.0 + u2 * acc;
    acc = 1.0 / 29.0 + u2 * acc;
    acc = -1.0 / 27.0 + u2 * acc;
    acc = 1.0 / 25.0 + u2 * acc;
    acc = -1.0 / 23.0 + u2 * acc;
    acc = 1.0 / 21.0 + u2 * acc;
    acc = -1.0 / 19.0 + u2 * acc;
    acc = 1.0 / 17.0 + u2 * acc;
    acc = -1.0 / 15.0 + u2 * acc;
    acc = 1.0 / 13.0 + u2 * acc;
    acc = -1.0 / 11.0 + u2 * acc;
    acc = 1.0 / 9.0 + u2 * acc;
    acc = -1.0 / 7.0 + u2 * acc;
    acc = 1.0 / 5.0 + u2 * acc;
    acc = -1.0 / 3.0 + u2 * acc;
    acc = 1.0 + u2 * acc;
    u * acc
}

/// Cross-platform bit-exact `atan(z)` via exact 3-segment identity reduction.
#[inline]
fn det_atan(z: f64) -> f64 {
    if !z.is_finite() {
        return if z.is_sign_negative() {
            -std::f64::consts::FRAC_PI_2
        } else {
            std::f64::consts::FRAC_PI_2
        };
    }
    let sign = if z < 0.0 { -1.0 } else { 1.0 };
    let a = z.abs();
    // tan(PI/8) = sqrt(2) - 1, tan(3*PI/8) = sqrt(2) + 1
    const TAN_PI_8: f64 = 0.414_213_562_373_095_03;
    const TAN_3PI_8: f64 = 2.414_213_562_373_095;
    let res = if a > TAN_3PI_8 {
        std::f64::consts::FRAC_PI_2 - det_atan_reduced(1.0 / a)
    } else if a > TAN_PI_8 {
        std::f64::consts::FRAC_PI_4 + det_atan_reduced((a - 1.0) / (a + 1.0))
    } else {
        det_atan_reduced(a)
    };
    sign * res
}

/// Cross-platform bit-exact `atan2(y, x)` (zero host `libm` dependency).
#[inline]
fn det_atan2(y: f64, x: f64) -> f64 {
    if !y.is_finite() || !x.is_finite() {
        return 0.0;
    }
    if x > 0.0 {
        det_atan(y / x)
    } else if x < 0.0 {
        if y >= 0.0 {
            det_atan(y / x) + std::f64::consts::PI
        } else {
            det_atan(y / x) - std::f64::consts::PI
        }
    } else if y > 0.0 {
        std::f64::consts::FRAC_PI_2
    } else if y < 0.0 {
        -std::f64::consts::FRAC_PI_2
    } else {
        0.0
    }
}

/// Alias matching Klei DST's uppercase `GROUND` namespace.
#[allow(non_snake_case)]
pub use ground as GROUND;

/// Returns all 76 official Klei DST `GROUND` / `WORLD_TILES` name-to-ID pairs
/// for automated oracle parity verification against `world_tiles.json`.
pub fn official_tile_entries() -> Vec<(&'static str, u16)> {
    vec![
        ("IMPASSABLE", ground::IMPASSABLE),
        ("ROAD", ground::ROAD),
        ("ROCKY", ground::ROCKY),
        ("DIRT", ground::DIRT),
        ("SAVANNA", ground::SAVANNA),
        ("GRASS", ground::GRASS),
        ("FOREST", ground::FOREST),
        ("MARSH", ground::MARSH),
        ("WEB", ground::WEB),
        ("WOODFLOOR", ground::WOODFLOOR),
        ("CARPET", ground::CARPET),
        ("CHECKER", ground::CHECKER),
        ("CAVE", ground::CAVE),
        ("FUNGUS", ground::FUNGUS),
        ("SINKHOLE", ground::SINKHOLE),
        ("UNDERROCK", ground::UNDERROCK),
        ("MUD", ground::MUD),
        ("BRICK", ground::BRICK),
        ("BRICK_GLOW", ground::BRICK_GLOW),
        ("TILES", ground::TILES),
        ("TILES_GLOW", ground::TILES_GLOW),
        ("TRIM", ground::TRIM),
        ("TRIM_GLOW", ground::TRIM_GLOW),
        ("FUNGUSRED", ground::FUNGUSRED),
        ("FUNGUSGREEN", ground::FUNGUSGREEN),
        ("DECIDUOUS", ground::DECIDUOUS),
        ("DESERT_DIRT", ground::DESERT_DIRT),
        ("SCALE", ground::SCALE),
        ("LAVAARENA_FLOOR", ground::LAVAARENA_FLOOR),
        ("LAVAARENA_TRIM", ground::LAVAARENA_TRIM),
        ("QUAGMIRE_PEATFOREST", ground::QUAGMIRE_PEATFOREST),
        ("QUAGMIRE_PARKFIELD", ground::QUAGMIRE_PARKFIELD),
        ("QUAGMIRE_PARKSTONE", ground::QUAGMIRE_PARKSTONE),
        ("QUAGMIRE_GATEWAY", ground::QUAGMIRE_GATEWAY),
        ("QUAGMIRE_SOIL", ground::QUAGMIRE_SOIL),
        ("QUAGMIRE_CITYSTONE", ground::QUAGMIRE_CITYSTONE),
        ("PEBBLEBEACH", ground::PEBBLEBEACH),
        ("METEOR", ground::METEOR),
        ("SHELLBEACH", ground::SHELLBEACH),
        ("ARCHIVE", ground::ARCHIVE),
        ("FUNGUSMOON", ground::FUNGUSMOON),
        ("FARMING_SOIL", ground::FARMING_SOIL),
        ("FUNGUSMOON_NOISE", ground::FUNGUSMOON_NOISE),
        ("METEORMINE_NOISE", ground::METEORMINE_NOISE),
        ("METEORCOAST_NOISE", ground::METEORCOAST_NOISE),
        ("DIRT_NOISE", ground::DIRT_NOISE),
        ("ABYSS_NOISE", ground::ABYSS_NOISE),
        ("GROUND_NOISE", ground::GROUND_NOISE),
        ("CAVE_NOISE", ground::CAVE_NOISE),
        ("FUNGUS_NOISE", ground::FUNGUS_NOISE),
        ("UNDERGROUND", ground::UNDERGROUND),
        ("WALL_ROCKY", ground::WALL_ROCKY),
        ("WALL_DIRT", ground::WALL_DIRT),
        ("WALL_MARSH", ground::WALL_MARSH),
        ("WALL_CAVE", ground::WALL_CAVE),
        ("WALL_FUNGUS", ground::WALL_FUNGUS),
        ("WALL_SINKHOLE", ground::WALL_SINKHOLE),
        ("WALL_MUD", ground::WALL_MUD),
        ("WALL_TOP", ground::WALL_TOP),
        ("WALL_WOOD", ground::WALL_WOOD),
        ("WALL_HUNESTONE", ground::WALL_HUNESTONE),
        ("WALL_HUNESTONE_GLOW", ground::WALL_HUNESTONE_GLOW),
        ("WALL_STONEEYE", ground::WALL_STONEEYE),
        ("WALL_STONEEYE_GLOW", ground::WALL_STONEEYE_GLOW),
        ("FAKE_GROUND", ground::FAKE_GROUND),
        ("OCEAN_COASTAL", ground::OCEAN_COASTAL),
        ("OCEAN_START", ground::OCEAN_START),
        ("OCEAN_COASTAL_SHORE", ground::OCEAN_COASTAL_SHORE),
        ("OCEAN_SWELL", ground::OCEAN_SWELL),
        ("OCEAN_ROUGH", ground::OCEAN_ROUGH),
        ("OCEAN_BRINEPOOL", ground::OCEAN_BRINEPOOL),
        ("OCEAN_BRINEPOOL_SHORE", ground::OCEAN_BRINEPOOL_SHORE),
        ("OCEAN_HAZARDOUS", ground::OCEAN_HAZARDOUS),
        ("OCEAN_WATERLOG", ground::OCEAN_WATERLOG),
        ("OCEAN_END", ground::OCEAN_END),
        ("INVALID", ground::INVALID),
    ]
}

/// Supported top-level world generation presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WorldGenPreset {
    /// Classic DST overworld continent surrounded by coastal & swell ocean.
    ForestContinent,
    /// Underground interconnected DST cavern chambers surrounded by impassable rock void.
    CavesUnderground,
    /// Full DST archipelago: mainland continent with cave sinkholes, 4-tier ocean bathymetry,
    /// and a boat-reachable Lunar Island across navigable ocean waters.
    FullDstArchipelago,
}

impl Default for WorldGenPreset {
    fn default() -> Self {
        Self::ForestContinent
    }
}

/// Configuration for deterministic pure-Rust world generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WorldGenConfig {
    pub seed: u64,
    pub width: u32,
    pub height: u32,
    pub preset: WorldGenPreset,
}

impl Default for WorldGenConfig {
    fn default() -> Self {
        Self {
            seed: 1,
            width: 128,
            height: 128,
            preset: WorldGenPreset::ForestContinent,
        }
    }
}

impl WorldGenConfig {
    /// Create a new world generation configuration.
    pub const fn new(seed: u64, width: u32, height: u32, preset: WorldGenPreset) -> Self {
        Self { seed, width, height, preset }
    }

    /// Convenience builder for a surface [`WorldGenPreset::ForestContinent`] world.
    pub const fn forest(seed: u64, width: u32, height: u32) -> Self {
        Self { seed, width, height, preset: WorldGenPreset::ForestContinent }
    }

    /// Convenience builder for an underground [`WorldGenPreset::CavesUnderground`] world.
    pub const fn caves(seed: u64, width: u32, height: u32) -> Self {
        Self { seed, width, height, preset: WorldGenPreset::CavesUnderground }
    }

    /// Convenience builder for a full [`WorldGenPreset::FullDstArchipelago`] world.
    pub const fn archipelago(seed: u64, width: u32, height: u32) -> Self {
        Self { seed, width, height, preset: WorldGenPreset::FullDstArchipelago }
    }

    /// Generate a deterministic world from this configuration.
    pub fn generate(&self) -> GeneratedWorld {
        generate_world(self)
    }
}

/// Biome classification for both surface continents and underground cave worlds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BiomeKind {
    Forest,
    Grasslands,
    Savanna,
    Rocky,
    Marsh,
    Deciduous,
    Mosaic,
    Ocean,
    Sinkhole,
    Mud,
    Fungal,
    Ruins,
    LunarIsland,
    OceanSwell,
    OceanRough,
    OceanHazardous,
}

impl BiomeKind {
    /// Canonical primary DST ground tile ID associated with this biome.
    pub const fn primary_tile(self) -> u16 {
        match self {
            Self::Forest => ground::FOREST,
            Self::Grasslands => ground::GRASS,
            Self::Savanna => ground::SAVANNA,
            Self::Rocky => ground::ROCKY,
            Self::Marsh => ground::MARSH,
            Self::Deciduous => ground::DECIDUOUS,
            Self::Mosaic => ground::GRASS,
            Self::Ocean => ground::OCEAN_COASTAL,
            Self::Sinkhole => ground::SINKHOLE,
            Self::Mud => ground::MUD,
            Self::Fungal => ground::FUNGUS,
            Self::Ruins => ground::TILES,
            Self::LunarIsland => ground::METEOR,
            Self::OceanSwell => ground::OCEAN_SWELL,
            Self::OceanRough => ground::OCEAN_ROUGH,
            Self::OceanHazardous => ground::OCEAN_HAZARDOUS,
        }
    }

    /// Whether this biome represents walkable land (surface, lunar island, or cave floor).
    pub const fn is_land(self) -> bool {
        !self.is_ocean()
    }

    /// Whether this biome represents ocean water (any bathymetry tier).
    pub const fn is_ocean(self) -> bool {
        matches!(
            self,
            Self::Ocean | Self::OceanSwell | Self::OceanRough | Self::OceanHazardous
        )
    }

    /// Whether this biome is an underground cave biome.
    pub const fn is_cave(self) -> bool {
        matches!(self, Self::Sinkhole | Self::Mud | Self::Fungal | Self::Ruins)
    }

    /// Stable string identifier for serialization and diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Forest => "forest",
            Self::Grasslands => "grasslands",
            Self::Savanna => "savanna",
            Self::Rocky => "rocky",
            Self::Marsh => "marsh",
            Self::Deciduous => "deciduous",
            Self::Mosaic => "mosaic",
            Self::Ocean => "ocean",
            Self::Sinkhole => "sinkhole",
            Self::Mud => "mud",
            Self::Fungal => "fungal",
            Self::Ruins => "ruins",
            Self::LunarIsland => "lunar_island",
            Self::OceanSwell => "ocean_swell",
            Self::OceanRough => "ocean_rough",
            Self::OceanHazardous => "ocean_hazardous",
        }
    }

    /// All 7 land biomes present in [`WorldGenPreset::ForestContinent`].
    pub const fn surface_land_biomes() -> &'static [BiomeKind] {
        &[
            Self::Grasslands,
            Self::Forest,
            Self::Savanna,
            Self::Rocky,
            Self::Marsh,
            Self::Deciduous,
            Self::Mosaic,
        ]
    }

    /// All 4 walkable cavern biomes present in [`WorldGenPreset::CavesUnderground`].
    pub const fn cave_land_biomes() -> &'static [BiomeKind] {
        &[Self::Sinkhole, Self::Mud, Self::Fungal, Self::Ruins]
    }

    /// All 4 ocean bathymetry biome buckets used in [`WorldGenPreset::FullDstArchipelago`].
    pub const fn ocean_biomes() -> &'static [BiomeKind] {
        &[Self::Ocean, Self::OceanSwell, Self::OceanRough, Self::OceanHazardous]
    }

    const fn discriminant_u8(self) -> u8 {
        match self {
            Self::Forest => 1,
            Self::Grasslands => 2,
            Self::Savanna => 3,
            Self::Rocky => 4,
            Self::Marsh => 5,
            Self::Deciduous => 6,
            Self::Mosaic => 7,
            Self::Ocean => 8,
            Self::Sinkhole => 9,
            Self::Mud => 10,
            Self::Fungal => 11,
            Self::Ruins => 12,
            Self::LunarIsland => 13,
            Self::OceanSwell => 14,
            Self::OceanRough => 15,
            Self::OceanHazardous => 16,
        }
    }
}

/// Paired cave sinkhole metadata on the mainland continent of an archipelago world.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaveSinkholeMeta {
    pub id: u8,
    pub tile: (u32, u32),
    pub x: f32,
    pub z: f32,
    pub biome: BiomeKind,
    pub target_shard_id: u32,
}

/// Metadata describing the separate boat-reachable Lunar Island landmass.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LunarIslandMeta {
    pub center_tile: (u32, u32),
    pub center: (f32, f32),
    pub landing_shore_tile: (u32, u32),
    pub landing_shore: (f32, f32),
    pub celestial_altar_tile: (u32, u32),
    pub celestial_altar: (f32, f32),
    pub land_tile_count: usize,
}

/// Spawn coordinate metadata for Lunar Island and ocean points of interest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct OceanPoiMeta {
    pub moon_glass: Vec<(f32, f32)>,
    pub lunar_fissures: Vec<(f32, f32)>,
    pub bullkelp_beds: Vec<(f32, f32)>,
    pub salt_formations: Vec<(f32, f32)>,
    pub sea_stacks: Vec<(f32, f32)>,
    pub driftwood: Vec<(f32, f32)>,
}

/// Deterministic resource or structural landmark placement in world coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldLandmark {
    pub prefab: String,
    pub x: f32,
    pub z: f32,
    pub tile: (u32, u32),
    pub biome: BiomeKind,
}

/// A cobblestone (`ground::ROAD`) or dirt (`ground::DIRT`) road segment connecting two biome hubs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoadSegment {
    pub from_biome: BiomeKind,
    pub to_biome: BiomeKind,
    pub from_tile: (u32, u32),
    pub to_tile: (u32, u32),
    pub tile_id: u16,
    pub tiles: Vec<(u32, u32)>,
    pub waypoints: Vec<(f32, f32)>,
}

/// Complete deterministic output of [`generate_world`].
///
/// For [`WorldGenPreset::ForestContinent`], `biome_counts` covers every tile on the grid
/// (land biomes + `BiomeKind::Ocean`). For [`WorldGenPreset::CavesUnderground`], `biome_counts`
/// covers every walkable cavern biome tile (`Sinkhole`, `Mud`, `Fungal`, `Ruins`), while
/// surrounding cavern walls remain `ground::IMPASSABLE`.
#[derive(Debug, Clone)]
pub struct GeneratedWorld {
    pub map: ServerMap,
    pub spawn: (f32, f32),
    pub biome_counts: BTreeMap<BiomeKind, usize>,
    pub landmarks: Vec<WorldLandmark>,
    pub roads: Vec<RoadSegment>,
    pub sinkholes: Vec<CaveSinkholeMeta>,
    pub lunar_island: Option<LunarIslandMeta>,
    pub ocean_pois: OceanPoiMeta,
    pub digest_128: u128,
}

impl GeneratedWorld {
    /// Deterministic list of major biome hub world positions `(BiomeKind, (x, z))`
    /// derived from `spawn` and the road network endpoints.
    pub fn biome_hubs(&self) -> Vec<(BiomeKind, (f32, f32))> {
        let mut hubs: Vec<(BiomeKind, (u32, u32), (f32, f32))> = Vec::new();
        let mut push_unique = |biome: BiomeKind, tile: (u32, u32), world_pos: (f32, f32)| {
            if !hubs.iter().any(|(b, t, _)| *b == biome && *t == tile) {
                hubs.push((biome, tile, world_pos));
            }
        };
        for road in &self.roads {
            if let Some(&first) = road.waypoints.first() {
                push_unique(road.from_biome, road.from_tile, first);
            }
            if let Some(&last) = road.waypoints.last() {
                push_unique(road.to_biome, road.to_tile, last);
            }
        }
        hubs.into_iter().map(|(b, _, pos)| (b, pos)).collect()
    }

    /// Count landmarks matching an exact prefab name.
    pub fn landmark_count(&self, prefab: &str) -> usize {
        self.landmarks.iter().filter(|l| l.prefab == prefab).count()
    }
}

/// Deterministic Xoshiro256++ PRNG seeded via SplitMix64.
#[derive(Debug, Clone)]
struct DeterministicRng {
    state: [u64; 4],
}

impl DeterministicRng {
    fn from_seed(seed: u64) -> Self {
        let mut sm = seed ^ 0x9E37_79B9_7F4A_7C15;
        let mut next_sm = || {
            sm = sm.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = sm;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        let mut s = [next_sm(), next_sm(), next_sm(), next_sm()];
        if s == [0, 0, 0, 0] {
            s[0] = 0xD1B5_4A32_D192_ED03;
        }
        Self { state: s }
    }

    fn fork(&self, salt: u64) -> Self {
        let mixed = self.state[0]
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ self.state[1].rotate_left(17)
            ^ salt.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        Self::from_seed(mixed)
    }

    #[inline]
    fn next_u64(&mut self) -> u64 {
        let result = self.state[0]
            .wrapping_add(self.state[3])
            .rotate_left(23)
            .wrapping_add(self.state[0]);
        let t = self.state[1] << 17;
        self.state[2] ^= self.state[0];
        self.state[3] ^= self.state[1];
        self.state[1] ^= self.state[2];
        self.state[0] ^= self.state[3];
        self.state[2] ^= t;
        self.state[3] = self.state[3].rotate_left(45);
        result
    }

    /// Uniform `f64` in `[0.0, 1.0)`.
    #[inline]
    fn next_f64(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    }

    /// Uniform `f64` in `[lo, hi)`.
    #[inline]
    fn range_f64(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next_f64()
    }

    /// Uniform `usize` in `0..bound` (returns 0 if `bound == 0`).
    #[inline]
    fn range_usize(&mut self, bound: usize) -> usize {
        if bound <= 1 {
            return 0;
        }
        // Rejection sampling for unbiased bounded integers.
        let b = bound as u64;
        let threshold = b.wrapping_neg() % b;
        loop {
            let v = self.next_u64();
            if v >= threshold {
                return (v % b) as usize;
            }
        }
    }

    fn shuffle<T>(&mut self, slice: &mut [T]) {
        for i in (1..slice.len()).rev() {
            let j = self.range_usize(i + 1);
            slice.swap(i, j);
        }
    }
}

/// Seeded 2D Fractal Brownian Motion over `worldsim::perlin_3d`.
#[derive(Debug, Clone, Copy)]
struct NoiseLayer {
    ox: f64,
    oy: f64,
    oz: f64,
}

impl NoiseLayer {
    fn from_rng(rng: &mut DeterministicRng) -> Self {
        Self {
            ox: rng.range_f64(0.0, 256.0),
            oy: rng.range_f64(0.0, 256.0),
            oz: rng.range_f64(0.0, 256.0),
        }
    }

    /// Multi-octave FBM returning a value strictly in `[0.0, 1.0]`.
    fn fbm(&self, x: f64, y: f64, base_freq: f64, octaves: u32) -> f64 {
        let mut sum = 0.0;
        let mut amp = 1.0;
        let mut norm = 0.0;
        let mut freq = base_freq;
        for oct in 0..octaves {
            let n = perlin_3d(
                x * freq + self.ox + (oct as f64) * 19.31,
                y * freq + self.oy + (oct as f64) * 37.17,
                self.oz + (oct as f64) * 11.73,
            );
            sum += n * amp;
            norm += amp;
            amp *= 0.5;
            freq *= 2.0;
        }
        if norm > 0.0 {
            (sum / norm).clamp(0.0, 1.0)
        } else {
            0.5
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct BiomeSite {
    biome: BiomeKind,
    tx: u32,
    ty: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RoadAStarNode {
    f_cost: u64,
    g_cost: u64,
    idx: usize,
}

impl Ord for RoadAStarNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .f_cost
            .cmp(&self.f_cost)
            .then_with(|| other.g_cost.cmp(&self.g_cost))
            .then_with(|| other.idx.cmp(&self.idx))
    }
}

impl PartialOrd for RoadAStarNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Deterministic 128-bit digest accumulator (dual-lane SplitMix/FNV avalanche sponge).
#[derive(Debug, Clone, Copy)]
struct Digest128 {
    lo: u64,
    hi: u64,
}

impl Digest128 {
    const fn new() -> Self {
        Self {
            lo: 0x6C62_272E_07BB_0142,
            hi: 0x62B8_2175_6295_C58D,
        }
    }

    #[inline]
    fn mix_u64(&mut self, v: u64) {
        self.lo ^= v;
        self.lo = self.lo.wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(27);
        self.lo = self.lo.wrapping_add(self.hi);
        self.hi ^= v.rotate_left(31).wrapping_add(0xBF58_476D_1CE4_E5B9);
        self.hi = self.hi.wrapping_mul(0x94D0_49BB_1331_11EB).rotate_left(33);
        self.hi = self.hi.wrapping_add(self.lo ^ 0xD1B5_4A32_D192_ED03);
    }

    #[inline]
    fn mix_u32(&mut self, v: u32) {
        self.mix_u64(v as u64);
    }

    #[inline]
    fn mix_u16(&mut self, v: u16) {
        self.mix_u64(v as u64);
    }

    #[inline]
    fn mix_f32(&mut self, v: f32) {
        // Normalize -0.0 to +0.0 for canonical bit representation.
        let canonical = if v == 0.0 { 0.0f32 } else { v };
        self.mix_u32(canonical.to_bits());
    }

    fn mix_bytes(&mut self, bytes: &[u8]) {
        self.mix_u64(bytes.len() as u64);
        let mut chunks = bytes.chunks_exact(8);
        for chunk in &mut chunks {
            let mut arr = [0u8; 8];
            arr.copy_from_slice(chunk);
            self.mix_u64(u64::from_le_bytes(arr));
        }
        let rem = chunks.remainder();
        if !rem.is_empty() {
            let mut arr = [0u8; 8];
            arr[..rem.len()].copy_from_slice(rem);
            self.mix_u64(u64::from_le_bytes(arr));
        }
    }

    fn finish(mut self) -> u128 {
        self.mix_u64(0xA076_1D64_78BD_642F);
        self.mix_u64(0xE703_7ED1_A0B4_28DB);
        ((self.hi as u128) << 64) | (self.lo as u128)
    }
}

/// Generate a complete, deterministic DST world from `config`.
pub fn generate_world(config: &WorldGenConfig) -> GeneratedWorld {
    let width = config.width.max(16);
    let height = config.height.max(16);
    let effective_config = WorldGenConfig {
        seed: config.seed,
        width,
        height,
        preset: config.preset,
    };

    match effective_config.preset {
        WorldGenPreset::ForestContinent => generate_forest_continent(&effective_config),
        WorldGenPreset::CavesUnderground => generate_caves_underground(&effective_config),
        WorldGenPreset::FullDstArchipelago => generate_full_dst_archipelago(&effective_config),
    }
}

#[inline]
fn tile_idx(tx: u32, ty: u32, w: u32) -> usize {
    ty as usize * w as usize + tx as usize
}

/// Keep only the largest 4-connected component (or the one containing `anchor`, if given).
fn retain_connected_land(
    land: &mut [bool],
    w: u32,
    h: u32,
    anchor: Option<(u32, u32)>,
) {
    let len = (w as usize) * (h as usize);
    let mut comp_id = vec![0u32; len];
    let mut comp_sizes: Vec<usize> = vec![0];
    let mut queue = VecDeque::new();
    let mut current_id = 0u32;

    for ty in 0..h {
        for tx in 0..w {
            let idx = tile_idx(tx, ty, w);
            if !land[idx] || comp_id[idx] != 0 {
                continue;
            }
            current_id += 1;
            let mut size = 0usize;
            comp_id[idx] = current_id;
            queue.push_back((tx, ty));
            while let Some((cx, cy)) = queue.pop_front() {
                size += 1;
                let neighbors = [
                    (cx.wrapping_sub(1), cy),
                    (cx + 1, cy),
                    (cx, cy.wrapping_sub(1)),
                    (cx, cy + 1),
                ];
                for (nx, ny) in neighbors {
                    if nx < w && ny < h {
                        let nidx = tile_idx(nx, ny, w);
                        if land[nidx] && comp_id[nidx] == 0 {
                            comp_id[nidx] = current_id;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }
            comp_sizes.push(size);
        }
    }

    let keep_id = if let Some((ax, ay)) = anchor {
        let aidx = tile_idx(ax, ay, w);
        if comp_id[aidx] != 0 {
            comp_id[aidx]
        } else {
            comp_sizes
                .iter()
                .enumerate()
                .skip(1)
                .max_by_key(|&(_, sz)| sz)
                .map(|(id, _)| id as u32)
                .unwrap_or(0)
        }
    } else {
        comp_sizes
            .iter()
            .enumerate()
            .skip(1)
            .max_by_key(|&(_, sz)| sz)
            .map(|(id, _)| id as u32)
            .unwrap_or(0)
    };

    for idx in 0..len {
        if comp_id[idx] != keep_id {
            land[idx] = false;
        }
    }
}

/// Fill 1-tile non-land pinholes whose 4 orthogonal neighbors are all land.
fn fill_pinholes(land: &mut [bool], w: u32, h: u32) {
    let mut to_fill = Vec::new();
    for ty in 1..h.saturating_sub(1) {
        for tx in 1..w.saturating_sub(1) {
            let idx = tile_idx(tx, ty, w);
            if !land[idx]
                && land[tile_idx(tx - 1, ty, w)]
                && land[tile_idx(tx + 1, ty, w)]
                && land[tile_idx(tx, ty - 1, w)]
                && land[tile_idx(tx, ty + 1, w)]
            {
                to_fill.push(idx);
            }
        }
    }
    for idx in to_fill {
        land[idx] = true;
    }
}

/// Multi-source 4-connected BFS distance from all tiles matching `target_value`.
fn bfs_distance_from_mask(land: &[bool], w: u32, h: u32, source_is_land: bool) -> Vec<u32> {
    let len = (w as usize) * (h as usize);
    let mut dist = vec![u32::MAX; len];
    let mut queue = VecDeque::new();
    for ty in 0..h {
        for tx in 0..w {
            let idx = tile_idx(tx, ty, w);
            if land[idx] == source_is_land {
                dist[idx] = 0;
                queue.push_back((tx, ty));
            }
        }
    }
    while let Some((cx, cy)) = queue.pop_front() {
        let next_d = dist[tile_idx(cx, cy, w)].saturating_add(1);
        let neighbors = [
            (cx.wrapping_sub(1), cy),
            (cx + 1, cy),
            (cx, cy.wrapping_sub(1)),
            (cx, cy + 1),
        ];
        for (nx, ny) in neighbors {
            if nx < w && ny < h {
                let nidx = tile_idx(nx, ny, w);
                if dist[nidx] == u32::MAX {
                    dist[nidx] = next_d;
                    queue.push_back((nx, ny));
                }
            }
        }
    }
    dist
}

/// Deterministic coordinate hash in `[0.0, 1.0)`.
#[inline]
fn coord_hash_unit(seed: u64, x: u32, y: u32, salt: u64) -> f64 {
    let mut z = seed
        ^ (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ salt.wrapping_mul(0x94D0_49BB_1331_11EB);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    ((z >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
}

/// Pick the best interior land tile for spawn.
fn select_spawn_tile(
    land: &[bool],
    inland_dist: &[u32],
    w: u32,
    h: u32,
    rng: &mut DeterministicRng,
) -> (u32, u32) {
    let mut max_inland = 0u32;
    for (idx, &is_land) in land.iter().enumerate() {
        if is_land && inland_dist[idx] != u32::MAX {
            max_inland = max_inland.max(inland_dist[idx]);
        }
    }
    let min_req = ((max_inland as f64) * 0.65).floor() as u32;
    let target_x = (w as f64 - 1.0) * 0.5 + rng.range_f64(-(w as f64) * 0.08, (w as f64) * 0.08);
    let target_y = (h as f64 - 1.0) * 0.5 + rng.range_f64(-(h as f64) * 0.08, (h as f64) * 0.08);

    let mut best = (w / 2, h / 2);
    let mut best_score = f64::NEG_INFINITY;
    let noise_seed = rng.next_u64();

    for ty in 0..h {
        for tx in 0..w {
            let idx = tile_idx(tx, ty, w);
            if !land[idx] {
                continue;
            }
            let d_in = inland_dist[idx];
            if d_in < min_req.max(1) {
                continue;
            }
            let dx = tx as f64 - target_x;
            let dy = ty as f64 - target_y;
            let dist_center = (dx * dx + dy * dy).sqrt();
            let jitter = coord_hash_unit(noise_seed, tx, ty, 0x51A0) * 2.5;
            let score = (d_in as f64) * 1.4 - dist_center * 0.45 + jitter;
            if score > best_score {
                best_score = score;
                best = (tx, ty);
            }
        }
    }

    // Absolute safety fallback: pick the deepest land tile if threshold filtered everything.
    if !land[tile_idx(best.0, best.1, w)] {
        let mut fallback_d = 0u32;
        for ty in 0..h {
            for tx in 0..w {
                let idx = tile_idx(tx, ty, w);
                if land[idx] && inland_dist[idx] >= fallback_d {
                    fallback_d = inland_dist[idx];
                    best = (tx, ty);
                }
            }
        }
    }
    best
}

/// Farthest-point seeded sampling over interior land tiles for biome sites.
fn sample_biome_sites(
    land: &[bool],
    inland_dist: &[u32],
    w: u32,
    h: u32,
    spawn: (u32, u32),
    spawn_biome: BiomeKind,
    other_primary: &[BiomeKind],
    satellite_biomes: &[BiomeKind],
    rng: &mut DeterministicRng,
) -> (Vec<BiomeSite>, usize) {
    let mut candidates: Vec<(u32, u32)> = Vec::new();
    let min_inland = if w.min(h) >= 40 { 2 } else { 1 };
    for ty in 0..h {
        for tx in 0..w {
            let idx = tile_idx(tx, ty, w);
            if land[idx] && inland_dist[idx] >= min_inland {
                candidates.push((tx, ty));
            }
        }
    }
    if candidates.len() < other_primary.len() + 2 {
        candidates.clear();
        for ty in 0..h {
            for tx in 0..w {
                if land[tile_idx(tx, ty, w)] {
                    candidates.push((tx, ty));
                }
            }
        }
    }

    let mut sites = Vec::with_capacity(1 + other_primary.len() + satellite_biomes.len());
    sites.push(BiomeSite {
        biome: spawn_biome,
        tx: spawn.0,
        ty: spawn.1,
    });

    let mut pick_farthest = |biome: BiomeKind, salt: u64, sites_acc: &mut Vec<BiomeSite>| {
        let noise_seed = rng.next_u64();
        let mut best_pos = spawn;
        let mut best_score = f64::NEG_INFINITY;
        for &(cx, cy) in &candidates {
            if sites_acc.iter().any(|s| s.tx == cx && s.ty == cy) {
                continue;
            }
            let mut min_d2 = f64::INFINITY;
            for s in sites_acc.iter() {
                let dx = cx as f64 - s.tx as f64;
                let dy = cy as f64 - s.ty as f64;
                let d2 = dx * dx + dy * dy;
                if d2 < min_d2 {
                    min_d2 = d2;
                }
            }
            let perturb = 0.84 + 0.32 * coord_hash_unit(noise_seed, cx, cy, salt);
            let score = min_d2.sqrt() * perturb;
            if score > best_score {
                best_score = score;
                best_pos = (cx, cy);
            }
        }
        sites_acc.push(BiomeSite {
            biome,
            tx: best_pos.0,
            ty: best_pos.1,
        });
    };

    for (i, &biome) in other_primary.iter().enumerate() {
        pick_farthest(biome, 0x1000 + i as u64, &mut sites);
    }
    let primary_count = sites.len();
    for (i, &biome) in satellite_biomes.iter().enumerate() {
        pick_farthest(biome, 0x2000 + i as u64, &mut sites);
    }
    (sites, primary_count)
}

/// Assign each land tile to its domain-warped nearest Voronoi site and anchor primary hubs.
fn assign_warped_voronoi(
    land: &[bool],
    w: u32,
    h: u32,
    sites: &[BiomeSite],
    primary_count: usize,
    warp_x: &NoiseLayer,
    warp_y: &NoiseLayer,
    default_non_land: Option<BiomeKind>,
) -> (Vec<Option<BiomeKind>>, Vec<u16>) {
    let len = (w as usize) * (h as usize);
    let mut biome_grid = vec![default_non_land; len];
    let mut node_id_map = vec![0u16; len];

    let min_dim = w.min(h) as f64;
    let warp_amp = (min_dim * 0.075).clamp(1.8, 9.5);
    let warp_freq = (3.2 / min_dim).clamp(0.015, 0.14);

    for ty in 0..h {
        for tx in 0..w {
            let idx = tile_idx(tx, ty, w);
            if !land[idx] {
                continue;
            }
            let wx = tx as f64 + (warp_x.fbm(tx as f64, ty as f64, warp_freq, 3) - 0.5) * 2.0 * warp_amp;
            let wy = ty as f64 + (warp_y.fbm(tx as f64, ty as f64, warp_freq, 3) - 0.5) * 2.0 * warp_amp;

            let mut best_idx = 0usize;
            let mut best_d2 = f64::INFINITY;
            for (si, site) in sites.iter().enumerate() {
                let dx = wx - site.tx as f64;
                let dy = wy - site.ty as f64;
                let d2 = dx * dx + dy * dy;
                if d2 < best_d2 {
                    best_d2 = d2;
                    best_idx = si;
                }
            }
            biome_grid[idx] = Some(sites[best_idx].biome);
            node_id_map[idx] = (best_idx + 1) as u16;
        }
    }

    // Stamp guaranteed anchor disks around primary hubs so every biome is non-empty and cleanly
    // represented at its hub coordinate. Stamp non-spawn hubs first, then stamp the Grasslands
    // spawn clearing (`radius >= 6` on standard `>= 48` maps) so it is never eroded by neighbors.
    let stamp_disk = |biome_grid: &mut [Option<BiomeKind>],
                      node_id_map: &mut [u16],
                      si: usize,
                      site: &BiomeSite,
                      r: i32| {
        let r2 = r * r;
        let sx = site.tx as i32;
        let sy = site.ty as i32;
        for dy in -r..=r {
            for dx in -r..=r {
                if dx * dx + dy * dy > r2 {
                    continue;
                }
                let nx = sx + dx;
                let ny = sy + dy;
                if nx >= 0 && ny >= 0 && (nx as u32) < w && (ny as u32) < h {
                    let nidx = tile_idx(nx as u32, ny as u32, w);
                    if land[nidx] {
                        biome_grid[nidx] = Some(site.biome);
                        node_id_map[nidx] = (si + 1) as u16;
                    }
                }
            }
        }
    };
    let non_spawn_r: i32 = if w.min(h) >= 48 { 2 } else { 1 };
    for (si, site) in sites.iter().take(primary_count).enumerate().skip(1) {
        stamp_disk(&mut biome_grid, &mut node_id_map, si, site, non_spawn_r);
    }
    if let Some(spawn_site) = sites.first() {
        let spawn_r = if spawn_site.biome == BiomeKind::Grasslands {
            spawn_clearing_radius(w.min(h))
        } else if w.min(h) >= 48 {
            3
        } else {
            2
        };
        stamp_disk(&mut biome_grid, &mut node_id_map, 0, spawn_site, spawn_r);
    }

    // Re-assert each primary hub's exact center tile so neighboring anchor disks cannot mask it.
    for (si, site) in sites.iter().take(primary_count).enumerate() {
        let idx = tile_idx(site.tx, site.ty, w);
        if land[idx] {
            biome_grid[idx] = Some(site.biome);
            node_id_map[idx] = (si + 1) as u16;
        }
    }

    (biome_grid, node_id_map)
}

/// Build MST + loop road pairs over primary hubs and route organic land-only A* roads.
fn build_road_network(
    land: &[bool],
    inland_dist: &[u32],
    w: u32,
    h: u32,
    primary_sites: &[BiomeSite],
    road_noise: &NoiseLayer,
    map: &ServerMap,
    is_caves: bool,
) -> (Vec<RoadSegment>, Vec<bool>, Vec<(usize, u16)>) {
    let n = primary_sites.len();
    if n < 2 {
        return (Vec::new(), vec![false; (w as usize) * (h as usize)], Vec::new());
    }

    // Prim's MST rooted at site 0 (spawn hub) for deterministic connected hub graph.
    let mut in_tree = vec![false; n];
    in_tree[0] = true;
    let mut edges: Vec<(usize, usize, bool)> = Vec::with_capacity(n + 2);

    for _ in 1..n {
        let mut best_u = 0usize;
        let mut best_v = 0usize;
        let mut best_d2 = u64::MAX;
        for u in 0..n {
            if !in_tree[u] {
                continue;
            }
            for v in 0..n {
                if in_tree[v] {
                    continue;
                }
                let dx = primary_sites[u].tx.abs_diff(primary_sites[v].tx) as u64;
                let dy = primary_sites[u].ty.abs_diff(primary_sites[v].ty) as u64;
                let d2 = dx * dx + dy * dy;
                if d2 < best_d2 {
                    best_d2 = d2;
                    best_u = u;
                    best_v = v;
                }
            }
        }
        in_tree[best_v] = true;
        // Trunk edges from spawn or early hops use cobblestone ROAD; deeper branches mix DIRT.
        let is_cobble = best_u == 0 || edges.len() % 2 == 0;
        edges.push((best_u, best_v, is_cobble));
    }

    // Add up to 2 short loop edges between non-adjacent hubs for natural DST road loops.
    let mut non_tree_pairs: Vec<(u64, usize, usize)> = Vec::new();
    for u in 0..n {
        for v in (u + 1)..n {
            let exists = edges
                .iter()
                .any(|&(a, b, _)| (a == u && b == v) || (a == v && b == u));
            if !exists {
                let dx = primary_sites[u].tx.abs_diff(primary_sites[v].tx) as u64;
                let dy = primary_sites[u].ty.abs_diff(primary_sites[v].ty) as u64;
                non_tree_pairs.push((dx * dx + dy * dy, u, v));
            }
        }
    }
    non_tree_pairs.sort_unstable();
    let max_loops = if n >= 6 { 2 } else { 1 };
    for &(_, u, v) in non_tree_pairs.iter().take(max_loops) {
        edges.push((u, v, false));
    }

    let len = (w as usize) * (h as usize);
    let mut is_road_tile = vec![false; len];
    let mut merged_road_tiles = vec![0u16; len];
    let mut segments = Vec::with_capacity(edges.len());
    let noise_freq = (6.0 / (w.min(h) as f64)).clamp(0.03, 0.2);
    let spawn_hub = (primary_sites[0].tx, primary_sites[0].ty);

    for (edge_idx, (u, v, is_cobble)) in edges.into_iter().enumerate() {
        let su = primary_sites[u];
        let sv = primary_sites[v];
        let tile_id = if is_caves {
            if su.biome == BiomeKind::Ruins || sv.biome == BiomeKind::Ruins {
                ground::ROAD
            } else if is_cobble && edge_idx == 0 {
                ground::ROAD
            } else {
                ground::DIRT
            }
        } else if is_cobble {
            ground::ROAD
        } else {
            ground::DIRT
        };

        if let Some(path) = route_organic_road(
            land,
            inland_dist,
            &is_road_tile,
            w,
            h,
            (su.tx, su.ty),
            (sv.tx, sv.ty),
            road_noise,
            noise_freq,
        ) {
            let mut waypoints = Vec::with_capacity(path.len());
            let widen_trunk = !is_caves && tile_id == ground::ROAD && w.min(h) >= 32;
            for (step_i, &(tx, ty)) in path.iter().enumerate() {
                let idx = tile_idx(tx, ty, w);
                is_road_tile[idx] = true;
                merged_road_tiles[idx] = merge_road_tile(merged_road_tiles[idx], tile_id);
                waypoints.push(map.tile_to_world_center(tx, ty));

                // Rasterize main cobblestone trunks at 1-2 tiles wide per V07_SPEC.md.
                if widen_trunk && step_i > 0 && step_i + 1 < path.len() {
                    let prev = path[step_i - 1];
                    let horizontal = prev.1 == ty;
                    let width_noise = road_noise.fbm(tx as f64, ty as f64, noise_freq * 1.5, 1);
                    if u == 0 || width_noise >= 0.35 {
                        let candidates: [(i32, i32); 2] = if horizontal {
                            [(tx as i32, ty as i32 + 1), (tx as i32, ty as i32 - 1)]
                        } else {
                            [(tx as i32 + 1, ty as i32), (tx as i32 - 1, ty as i32)]
                        };
                        for (nx, ny) in candidates {
                            if nx >= 0 && ny >= 0 && (nx as u32) < w && (ny as u32) < h {
                                let ntx = nx as u32;
                                let nty = ny as u32;
                                if (ntx, nty) == spawn_hub {
                                    continue;
                                }
                                let nidx = tile_idx(ntx, nty, w);
                                if land[nidx] && inland_dist[nidx] >= 2 {
                                    is_road_tile[nidx] = true;
                                    merged_road_tiles[nidx] =
                                        merge_road_tile(merged_road_tiles[nidx], ground::ROAD);
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            segments.push(RoadSegment {
                from_biome: su.biome,
                to_biome: sv.biome,
                from_tile: (su.tx, su.ty),
                to_tile: (sv.tx, sv.ty),
                tile_id,
                tiles: path,
                waypoints,
            });
        }
    }

    let mut road_tile_writes = Vec::new();
    for (idx, &tile_id) in merged_road_tiles.iter().enumerate() {
        if tile_id != 0 {
            road_tile_writes.push((idx, tile_id));
        }
    }

    (segments, is_road_tile, road_tile_writes)
}

/// Deterministic 4-connected organic A* over walkable land tiles.
#[allow(clippy::too_many_arguments)]
fn route_organic_road(
    land: &[bool],
    inland_dist: &[u32],
    existing_roads: &[bool],
    w: u32,
    h: u32,
    start: (u32, u32),
    goal: (u32, u32),
    road_noise: &NoiseLayer,
    noise_freq: f64,
) -> Option<Vec<(u32, u32)>> {
    let len = (w as usize) * (h as usize);
    let start_idx = tile_idx(start.0, start.1, w);
    let goal_idx = tile_idx(goal.0, goal.1, w);
    if !land[start_idx] || !land[goal_idx] {
        return None;
    }
    if start_idx == goal_idx {
        return Some(vec![start]);
    }

    let mut g_score = vec![u64::MAX; len];
    let mut came_from = vec![usize::MAX; len];
    let mut open = BinaryHeap::new();

    let heuristic = |tx: u32, ty: u32| -> u64 {
        (tx.abs_diff(goal.0) as u64 + ty.abs_diff(goal.1) as u64) * 700
    };

    g_score[start_idx] = 0;
    open.push(RoadAStarNode {
        f_cost: heuristic(start.0, start.1),
        g_cost: 0,
        idx: start_idx,
    });

    while let Some(cur) = open.pop() {
        if cur.idx == goal_idx {
            let mut path = Vec::new();
            let mut cursor = goal_idx;
            while cursor != usize::MAX {
                let tx = (cursor % w as usize) as u32;
                let ty = (cursor / w as usize) as u32;
                path.push((tx, ty));
                if cursor == start_idx {
                    break;
                }
                cursor = came_from[cursor];
            }
            path.reverse();
            return Some(path);
        }
        if cur.g_cost > g_score[cur.idx] {
            continue;
        }
        let cx = (cur.idx % w as usize) as u32;
        let cy = (cur.idx / w as usize) as u32;
        let neighbors = [
            (cx.wrapping_sub(1), cy),
            (cx + 1, cy),
            (cx, cy.wrapping_sub(1)),
            (cx, cy + 1),
        ];
        for (nx, ny) in neighbors {
            if nx >= w || ny >= h {
                continue;
            }
            let nidx = tile_idx(nx, ny, w);
            if !land[nidx] {
                continue;
            }
            let n_val = road_noise.fbm(nx as f64, ny as f64, noise_freq, 2);
            let mut step_cost = 900u64 + (n_val * 550.0) as u64;
            if existing_roads[nidx] {
                step_cost = step_cost.saturating_sub(260).max(700);
            }
            if inland_dist[nidx] <= 1 {
                step_cost += 420;
            }
            let tentative = cur.g_cost.saturating_add(step_cost);
            if tentative < g_score[nidx] {
                g_score[nidx] = tentative;
                came_from[nidx] = cur.idx;
                open.push(RoadAStarNode {
                    f_cost: tentative.saturating_add(heuristic(nx, ny)),
                    g_cost: tentative,
                    idx: nidx,
                });
            }
        }
    }
    None
}

/// Register all official DST tile ID names on `ServerMap`.
fn populate_tile_names(map: &mut ServerMap) {
    for (name, id) in official_tile_entries() {
        // Prefer canonical OCEAN_COASTAL over alias OCEAN_START for ID 201.
        if name == "OCEAN_START" {
            continue;
        }
        map.set_tile_name(id, name.to_string());
    }
}

/// Compute turf tile ID for a surface biome tile with authentic DST micro-variation.
fn surface_biome_tile(
    biome: BiomeKind,
    tx: u32,
    ty: u32,
    detail_a: &NoiseLayer,
    detail_b: &NoiseLayer,
    freq: f64,
) -> u16 {
    let n1 = detail_a.fbm(tx as f64, ty as f64, freq, 2);
    let n2 = detail_b.fbm(tx as f64, ty as f64, freq * 1.7, 2);
    match biome {
        BiomeKind::Grasslands => {
            if n1 > 0.78 {
                ground::FOREST
            } else if n2 < 0.16 {
                ground::DIRT
            } else {
                ground::GRASS
            }
        }
        BiomeKind::Forest => {
            if n1 < 0.18 {
                ground::GRASS
            } else {
                ground::FOREST
            }
        }
        BiomeKind::Savanna => ground::SAVANNA,
        BiomeKind::Rocky => {
            if n1 > 0.77 {
                ground::METEOR
            } else if n2 < 0.22 {
                ground::DIRT
            } else {
                ground::ROCKY
            }
        }
        BiomeKind::Marsh => ground::MARSH,
        BiomeKind::Deciduous => {
            if n1 < 0.15 {
                ground::GRASS
            } else {
                ground::DECIDUOUS
            }
        }
        BiomeKind::Mosaic => {
            if n1 < 0.24 {
                ground::ROCKY
            } else if n1 < 0.48 {
                ground::FOREST
            } else if n1 < 0.68 {
                ground::GRASS
            } else if n2 > 0.62 {
                ground::CHECKER
            } else {
                ground::SAVANNA
            }
        }
        BiomeKind::Ocean => ground::OCEAN_COASTAL,
        other => other.primary_tile(),
    }
}

/// Compute turf tile ID for a cave biome tile with authentic DST cavern variation.
fn cave_biome_tile(
    biome: BiomeKind,
    tx: u32,
    ty: u32,
    detail_a: &NoiseLayer,
    detail_b: &NoiseLayer,
    freq: f64,
) -> u16 {
    let n1 = detail_a.fbm(tx as f64, ty as f64, freq, 2);
    let n2 = detail_b.fbm(tx as f64, ty as f64, freq * 1.6, 2);
    match biome {
        BiomeKind::Sinkhole => {
            if n1 < 0.20 {
                ground::GRASS
            } else if n2 > 0.78 {
                ground::CAVE
            } else {
                ground::SINKHOLE
            }
        }
        BiomeKind::Mud => {
            if n1 > 0.76 {
                ground::UNDERROCK
            } else if n2 < 0.22 {
                ground::CAVE
            } else {
                ground::MUD
            }
        }
        BiomeKind::Fungal => {
            if n1 < 0.34 {
                ground::FUNGUS
            } else if n1 < 0.67 {
                ground::FUNGUSRED
            } else {
                ground::FUNGUSGREEN
            }
        }
        BiomeKind::Ruins => {
            if n1 < 0.45 {
                ground::TILES
            } else if n1 < 0.72 {
                ground::BRICK
            } else if n2 > 0.55 {
                ground::TRIM
            } else {
                ground::MUD
            }
        }
        other => other.primary_tile(),
    }
}

/// Spatial helper enforcing minimum world-space clearance and spawn hostile exclusion.
struct LandmarkPlacer {
    landmarks: Vec<WorldLandmark>,
    occupied_tiles: Vec<u16>,
    w: u32,
    h: u32,
    spawn_world: Option<(f32, f32)>,
    hostile_exclusion_radius: f32,
}

impl LandmarkPlacer {
    fn new(w: u32, h: u32) -> Self {
        Self {
            landmarks: Vec::new(),
            occupied_tiles: vec![0; (w as usize) * (h as usize)],
            w,
            h,
            spawn_world: None,
            hostile_exclusion_radius: 0.0,
        }
    }

    fn with_hostile_exclusion(mut self, spawn_world: (f32, f32), radius: f32) -> Self {
        self.spawn_world = Some(spawn_world);
        self.hostile_exclusion_radius = radius.max(0.0);
        self
    }

    fn try_place(
        &mut self,
        map: &ServerMap,
        land: &[bool],
        prefab: &str,
        tile: (u32, u32),
        x: f32,
        z: f32,
        biome: BiomeKind,
        min_spacing: f32,
        max_per_tile: u16,
    ) -> bool {
        if tile.0 >= self.w || tile.1 >= self.h {
            return false;
        }
        let idx = tile_idx(tile.0, tile.1, self.w);
        if !land[idx] || self.occupied_tiles[idx] >= max_per_tile {
            return false;
        }
        if !map.is_passable_at_point(x, 0.0, z, false, true) {
            return false;
        }
        // Enforce zero hostile structures (e.g. spiderden) within `12.0` world units of spawn
        // across ALL landmark, scatter, and fallback placement paths.
        if let Some((sx, sz)) = self.spawn_world {
            if is_hostile_prefab(prefab) && self.hostile_exclusion_radius > 0.0 {
                let dx = x - sx;
                let dz = z - sz;
                let min_d = self.hostile_exclusion_radius;
                if dx * dx + dz * dz < min_d * min_d {
                    return false;
                }
            }
        }
        if min_spacing > 0.0 {
            let min_d2 = min_spacing * min_spacing;
            for lm in &self.landmarks {
                let dx = lm.x - x;
                let dz = lm.z - z;
                if dx * dx + dz * dz < min_d2 {
                    return false;
                }
            }
        }
        self.occupied_tiles[idx] = self.occupied_tiles[idx].saturating_add(1);
        self.landmarks.push(WorldLandmark {
            prefab: prefab.to_string(),
            x,
            z,
            tile,
            biome,
        });
        true
    }
}

/// Place deterministic DST resources and landmarks across a surface continent.
#[allow(clippy::too_many_arguments)]
fn place_surface_landmarks(
    map: &ServerMap,
    land: &[bool],
    biome_grid: &[Option<BiomeKind>],
    is_road_tile: &[bool],
    w: u32,
    h: u32,
    spawn_tile: (u32, u32),
    spawn_world: (f32, f32),
    primary_sites: &[BiomeSite],
    rng: &mut DeterministicRng,
) -> Vec<WorldLandmark> {
    let mut placer = LandmarkPlacer::new(w, h)
        .with_hostile_exclusion(spawn_world, HOSTILE_SPAWN_EXCLUSION_WORLD);
    let scale = map.tile_scale();

    // 1. Florid Postern (multiplayer_portal) strictly at spawn center.
    let spawn_biome = biome_grid[tile_idx(spawn_tile.0, spawn_tile.1, w)]
        .unwrap_or(BiomeKind::Grasslands);
    let _ = placer.try_place(
        map,
        land,
        "multiplayer_portal",
        spawn_tile,
        spawn_world.0,
        spawn_world.1,
        spawn_biome,
        0.0,
        1,
    );

    // Helper: deterministic ring placement near a hub tile.
    let place_near_hub = |placer: &mut LandmarkPlacer,
                          hub: (u32, u32),
                          prefab: &str,
                          min_r: i32,
                          max_r: i32,
                          min_spacing: f32,
                          rng: &mut DeterministicRng|
     -> bool {
        let mut candidates: Vec<(u32, u32)> = Vec::new();
        for dy in -max_r..=max_r {
            for dx in -max_r..=max_r {
                let d2 = dx * dx + dy * dy;
                if d2 < min_r * min_r || d2 > max_r * max_r {
                    continue;
                }
                let nx = hub.0 as i32 + dx;
                let ny = hub.1 as i32 + dy;
                if nx >= 0 && ny >= 0 && (nx as u32) < w && (ny as u32) < h {
                    let tx = nx as u32;
                    let ty = ny as u32;
                    let idx = tile_idx(tx, ty, w);
                    if land[idx] && !is_road_tile[idx] && (tx, ty) != spawn_tile {
                        candidates.push((tx, ty));
                    }
                }
            }
        }
        rng.shuffle(&mut candidates);
        for (tx, ty) in candidates {
            let (cx, cz) = map.tile_to_world_center(tx, ty);
            let b = biome_grid[tile_idx(tx, ty, w)].unwrap_or(BiomeKind::Grasslands);
            if placer.try_place(map, land, prefab, (tx, ty), cx, cz, b, min_spacing, 1) {
                return true;
            }
        }
        false
    };

    // 2. Guaranteed starter resources around the spawn clearing.
    for prefab in ["sapling", "grass", "berrybush", "flint"] {
        let _ = place_near_hub(&mut placer, spawn_tile, prefab, 2, 5, scale * 0.75, rng);
    }

    // 3. Guaranteed iconic biome landmarks (pighouse village, cave entrances, spider dens, rocks).
    for site in primary_sites {
        let hub = (site.tx, site.ty);
        match site.biome {
            BiomeKind::Grasslands | BiomeKind::Deciduous => {
                for _ in 0..2 {
                    let _ = place_near_hub(&mut placer, hub, "pighouse", 2, 6, scale * 1.4, rng);
                }
                let _ = place_near_hub(&mut placer, hub, "berrybush", 1, 5, scale * 0.8, rng);
            }
            BiomeKind::Forest => {
                let _ = place_near_hub(&mut placer, hub, "evergreen", 1, 4, scale * 0.8, rng);
                let _ = place_near_hub(&mut placer, hub, "spiderden", 2, 6, scale * 1.5, rng);
                let _ = place_near_hub(&mut placer, hub, "cave_entrance", 2, 7, scale * 2.0, rng);
            }
            BiomeKind::Rocky => {
                let _ = place_near_hub(&mut placer, hub, "rock1", 1, 5, scale * 0.9, rng);
                let _ = place_near_hub(&mut placer, hub, "rock2", 1, 5, scale * 0.9, rng);
                let _ = place_near_hub(&mut placer, hub, "flint", 1, 5, scale * 0.7, rng);
                let _ = place_near_hub(&mut placer, hub, "cave_entrance", 2, 7, scale * 2.0, rng);
            }
            BiomeKind::Savanna => {
                for _ in 0..2 {
                    let _ = place_near_hub(&mut placer, hub, "grass", 1, 5, scale * 0.75, rng);
                }
            }
            BiomeKind::Marsh => {
                let _ = place_near_hub(&mut placer, hub, "spiderden", 2, 6, scale * 1.5, rng);
            }
            BiomeKind::Mosaic => {
                let _ = place_near_hub(&mut placer, hub, "rock1", 1, 5, scale * 0.9, rng);
                let _ = place_near_hub(&mut placer, hub, "rock2", 1, 5, scale * 0.9, rng);
                let _ = place_near_hub(&mut placer, hub, "cave_entrance", 2, 7, scale * 2.0, rng);
            }
            _ => {}
        }
    }

    // 4. Biome-driven deterministic scatter pass over all non-road interior land tiles.
    let mut scatter_budget = ((w as usize * h as usize) / 20).clamp(48, 900);
    for ty in 0..h {
        if scatter_budget == 0 {
            break;
        }
        for tx in 0..w {
            if scatter_budget == 0 {
                break;
            }
            let idx = tile_idx(tx, ty, w);
            if !land[idx] || is_road_tile[idx] {
                continue;
            }
            // Keep immediate spawn pad open around multiplayer_portal.
            let sdx = tx.abs_diff(spawn_tile.0);
            let sdy = ty.abs_diff(spawn_tile.1);
            if sdx * sdx + sdy * sdy <= 3 {
                continue;
            }
            let Some(biome) = biome_grid[idx] else {
                continue;
            };
            if !biome.is_land() {
                continue;
            }

            let density = match biome {
                BiomeKind::Forest => 0.14,
                BiomeKind::Deciduous => 0.11,
                BiomeKind::Grasslands => 0.09,
                BiomeKind::Savanna => 0.11,
                BiomeKind::Rocky => 0.10,
                BiomeKind::Marsh => 0.07,
                BiomeKind::Mosaic => 0.10,
                _ => 0.05,
            };
            if rng.next_f64() >= density {
                continue;
            }

            let roll = rng.next_f64();
            let (prefab, spacing) = match biome {
                BiomeKind::Forest => {
                    if roll < 0.50 {
                        ("evergreen", scale * 0.85)
                    } else if roll < 0.70 {
                        ("sapling", scale * 0.70)
                    } else if roll < 0.83 {
                        ("berrybush", scale * 0.80)
                    } else if roll < 0.92 {
                        ("spiderden", scale * 2.20)
                    } else if roll < 0.97 {
                        ("flint", scale * 0.65)
                    } else {
                        ("pighouse", scale * 2.50)
                    }
                }
                BiomeKind::Grasslands => {
                    if roll < 0.30 {
                        ("grass", scale * 0.70)
                    } else if roll < 0.56 {
                        ("sapling", scale * 0.70)
                    } else if roll < 0.76 {
                        ("berrybush", scale * 0.80)
                    } else if roll < 0.89 {
                        ("evergreen", scale * 0.90)
                    } else if roll < 0.96 {
                        ("flint", scale * 0.65)
                    } else {
                        ("pighouse", scale * 2.40)
                    }
                }
                BiomeKind::Savanna => {
                    if roll < 0.68 {
                        ("grass", scale * 0.70)
                    } else if roll < 0.82 {
                        ("sapling", scale * 0.75)
                    } else if roll < 0.92 {
                        ("flint", scale * 0.65)
                    } else {
                        ("rock1", scale * 1.00)
                    }
                }
                BiomeKind::Rocky => {
                    if roll < 0.38 {
                        ("rock1", scale * 0.95)
                    } else if roll < 0.70 {
                        ("rock2", scale * 0.95)
                    } else if roll < 0.88 {
                        ("flint", scale * 0.65)
                    } else if roll < 0.95 {
                        ("spiderden", scale * 2.20)
                    } else {
                        ("cave_entrance", scale * 3.50)
                    }
                }
                BiomeKind::Marsh => {
                    if roll < 0.42 {
                        ("grass", scale * 0.75)
                    } else if roll < 0.72 {
                        ("spiderden", scale * 2.10)
                    } else if roll < 0.88 {
                        ("flint", scale * 0.70)
                    } else {
                        ("rock1", scale * 1.00)
                    }
                }
                BiomeKind::Deciduous => {
                    if roll < 0.35 {
                        ("evergreen", scale * 0.90)
                    } else if roll < 0.58 {
                        ("berrybush", scale * 0.80)
                    } else if roll < 0.76 {
                        ("sapling", scale * 0.75)
                    } else if roll < 0.88 {
                        ("grass", scale * 0.70)
                    } else {
                        ("pighouse", scale * 2.40)
                    }
                }
                BiomeKind::Mosaic => {
                    if roll < 0.22 {
                        ("rock1", scale * 0.95)
                    } else if roll < 0.40 {
                        ("rock2", scale * 0.95)
                    } else if roll < 0.58 {
                        ("evergreen", scale * 0.85)
                    } else if roll < 0.72 {
                        ("berrybush", scale * 0.80)
                    } else if roll < 0.86 {
                        ("flint", scale * 0.65)
                    } else if roll < 0.95 {
                        ("spiderden", scale * 2.20)
                    } else {
                        ("cave_entrance", scale * 3.50)
                    }
                }
                _ => ("flint", scale * 0.75),
            };

            let (cx, cz) = map.tile_to_world_center(tx, ty);
            let jx = rng.range_f64(-0.32, 0.32) as f32 * scale;
            let jz = rng.range_f64(-0.32, 0.32) as f32 * scale;
            let wx = cx + jx;
            let wz = cz + jz;
            if placer.try_place(map, land, prefab, (tx, ty), wx, wz, biome, spacing, 1) {
                scatter_budget -= 1;
            }
        }
    }

    // 5. Guarantee every canonical DST surface prefab is represented on any valid continent.
    const REQUIRED_SURFACE_PREFABS: &[&str] = &[
        "evergreen",
        "sapling",
        "grass",
        "berrybush",
        "flint",
        "rock1",
        "rock2",
        "spiderden",
        "pighouse",
        "cave_entrance",
        "multiplayer_portal",
    ];
    for &req in REQUIRED_SURFACE_PREFABS {
        if placer.landmarks.iter().any(|l| l.prefab == req) {
            continue;
        }
        'fallback: for ty in 0..h {
            for tx in 0..w {
                let idx = tile_idx(tx, ty, w);
                if !land[idx] || (tx, ty) == spawn_tile {
                    continue;
                }
                let (cx, cz) = map.tile_to_world_center(tx, ty);
                let b = biome_grid[idx].unwrap_or(BiomeKind::Grasslands);
                if placer.try_place(map, land, req, (tx, ty), cx, cz, b, scale * 0.5, 1) {
                    break 'fallback;
                }
            }
        }
    }

    placer.landmarks
}

/// Place deterministic underground landmarks and resources across a cave world.
#[allow(clippy::too_many_arguments)]
fn place_cave_landmarks(
    map: &ServerMap,
    land: &[bool],
    biome_grid: &[Option<BiomeKind>],
    is_road_tile: &[bool],
    w: u32,
    h: u32,
    spawn_tile: (u32, u32),
    spawn_world: (f32, f32),
    primary_sites: &[BiomeSite],
    rng: &mut DeterministicRng,
) -> Vec<WorldLandmark> {
    let mut placer = LandmarkPlacer::new(w, h)
        .with_hostile_exclusion(spawn_world, HOSTILE_SPAWN_EXCLUSION_WORLD);
    let scale = map.tile_scale();

    let spawn_biome = biome_grid[tile_idx(spawn_tile.0, spawn_tile.1, w)]
        .unwrap_or(BiomeKind::Sinkhole);
    let _ = placer.try_place(
        map,
        land,
        "cave_entrance",
        spawn_tile,
        spawn_world.0,
        spawn_world.1,
        spawn_biome,
        0.0,
        1,
    );

    for site in primary_sites {
        let hub = (site.tx, site.ty);
        let prefabs: &[&str] = match site.biome {
            BiomeKind::Sinkhole => &["evergreen", "sapling", "grass", "berrybush"],
            BiomeKind::Mud => &["flint", "rock1", "spiderden"],
            BiomeKind::Fungal => &["sapling", "spiderden", "rock2"],
            BiomeKind::Ruins => &["rock1", "rock2", "flint"],
            _ => &["flint"],
        };
        for &prefab in prefabs {
            'hub_search: for r in 2..=6i32 {
                for dy in -r..=r {
                    for dx in -r..=r {
                        let nx = hub.0 as i32 + dx;
                        let ny = hub.1 as i32 + dy;
                        if nx < 0 || ny < 0 || (nx as u32) >= w || (ny as u32) >= h {
                            continue;
                        }
                        let tx = nx as u32;
                        let ty = ny as u32;
                        let idx = tile_idx(tx, ty, w);
                        if !land[idx] || is_road_tile[idx] || (tx, ty) == spawn_tile {
                            continue;
                        }
                        let (cx, cz) = map.tile_to_world_center(tx, ty);
                        let b = biome_grid[idx].unwrap_or(site.biome);
                        if placer.try_place(
                            map,
                            land,
                            prefab,
                            (tx, ty),
                            cx,
                            cz,
                            b,
                            scale * 0.85,
                            1,
                        ) {
                            break 'hub_search;
                        }
                    }
                }
            }
        }
    }

    let mut scatter_budget = ((w as usize * h as usize) / 26).clamp(32, 650);
    for ty in 0..h {
        if scatter_budget == 0 {
            break;
        }
        for tx in 0..w {
            if scatter_budget == 0 {
                break;
            }
            let idx = tile_idx(tx, ty, w);
            if !land[idx] || is_road_tile[idx] {
                continue;
            }
            let sdx = tx.abs_diff(spawn_tile.0);
            let sdy = ty.abs_diff(spawn_tile.1);
            if sdx * sdx + sdy * sdy <= 3 {
                continue;
            }
            let Some(biome) = biome_grid[idx] else {
                continue;
            };
            if rng.next_f64() >= 0.09 {
                continue;
            }
            let roll = rng.next_f64();
            let (prefab, spacing) = match biome {
                BiomeKind::Sinkhole => {
                    if roll < 0.35 {
                        ("evergreen", scale * 0.90)
                    } else if roll < 0.62 {
                        ("grass", scale * 0.70)
                    } else if roll < 0.84 {
                        ("sapling", scale * 0.70)
                    } else {
                        ("berrybush", scale * 0.80)
                    }
                }
                BiomeKind::Mud => {
                    if roll < 0.38 {
                        ("flint", scale * 0.70)
                    } else if roll < 0.72 {
                        ("rock1", scale * 0.95)
                    } else {
                        ("spiderden", scale * 2.10)
                    }
                }
                BiomeKind::Fungal => {
                    if roll < 0.38 {
                        ("sapling", scale * 0.75)
                    } else if roll < 0.70 {
                        ("rock2", scale * 0.95)
                    } else {
                        ("spiderden", scale * 2.10)
                    }
                }
                BiomeKind::Ruins => {
                    if roll < 0.42 {
                        ("rock2", scale * 0.95)
                    } else if roll < 0.75 {
                        ("rock1", scale * 0.95)
                    } else {
                        ("flint", scale * 0.70)
                    }
                }
                _ => ("flint", scale * 0.75),
            };

            let (cx, cz) = map.tile_to_world_center(tx, ty);
            let jx = rng.range_f64(-0.30, 0.30) as f32 * scale;
            let jz = rng.range_f64(-0.30, 0.30) as f32 * scale;
            if placer.try_place(map, land, prefab, (tx, ty), cx + jx, cz + jz, biome, spacing, 1) {
                scatter_budget -= 1;
            }
        }
    }

    placer.landmarks
}

/// Compute a canonical 128-bit digest over all generated world artifacts.
fn compute_world_digest(
    config: &WorldGenConfig,
    map: &ServerMap,
    spawn: (f32, f32),
    biome_counts: &BTreeMap<BiomeKind, usize>,
    landmarks: &[WorldLandmark],
    roads: &[RoadSegment],
) -> u128 {
    let mut h = Digest128::new();
    h.mix_u64(config.seed);
    h.mix_u32(config.width);
    h.mix_u32(config.height);
    h.mix_u32(match config.preset {
        WorldGenPreset::ForestContinent => 1,
        WorldGenPreset::CavesUnderground => 2,
        WorldGenPreset::FullDstArchipelago => 3,
    });
    h.mix_f32(spawn.0);
    h.mix_f32(spawn.1);

    let tiles = map.tiles();
    h.mix_u64(tiles.len() as u64);
    for &t in tiles {
        h.mix_u16(t);
    }

    h.mix_u64(biome_counts.len() as u64);
    for (&biome, &count) in biome_counts {
        h.mix_u32(biome.discriminant_u8() as u32);
        h.mix_u64(count as u64);
    }

    h.mix_u64(roads.len() as u64);
    for road in roads {
        h.mix_u32(road.from_biome.discriminant_u8() as u32);
        h.mix_u32(road.to_biome.discriminant_u8() as u32);
        h.mix_u16(road.tile_id);
        h.mix_u64(road.tiles.len() as u64);
        for &(tx, ty) in &road.tiles {
            h.mix_u32(tx);
            h.mix_u32(ty);
        }
    }

    h.mix_u64(landmarks.len() as u64);
    for lm in landmarks {
        h.mix_bytes(lm.prefab.as_bytes());
        h.mix_f32(lm.x);
        h.mix_f32(lm.z);
        h.mix_u32(lm.tile.0);
        h.mix_u32(lm.tile.1);
        h.mix_u32(lm.biome.discriminant_u8() as u32);
    }

    h.finish()
}

/// Surface overworld generator: organic Voronoi + coastline noise continent surrounded by ocean.
fn generate_forest_continent(config: &WorldGenConfig) -> GeneratedWorld {
    let w = config.width;
    let h = config.height;
    let len = (w as usize) * (h as usize);
    let min_dim = w.min(h);
    let border: u32 = if min_dim >= 28 {
        (min_dim / 14).clamp(2, 5)
    } else {
        1
    };

    let mut rng = DeterministicRng::from_seed(config.seed ^ 0xF0FE_57C0_117E_0001);
    let coast_noise = NoiseLayer::from_rng(&mut rng);
    let fine_noise = NoiseLayer::from_rng(&mut rng);
    let warp_x = NoiseLayer::from_rng(&mut rng);
    let warp_y = NoiseLayer::from_rng(&mut rng);
    let detail_a = NoiseLayer::from_rng(&mut rng);
    let detail_b = NoiseLayer::from_rng(&mut rng);
    let road_noise = NoiseLayer::from_rng(&mut rng);

    // 1. Organic continent mask via multi-harmonic radial envelope + coastline FBM.
    let cx = (w as f64 - 1.0) * 0.5;
    let cy = (h as f64 - 1.0) * 0.5;
    let rx = (w as f64 * 0.5 - border as f64).max(2.0);
    let ry = (h as f64 * 0.5 - border as f64).max(2.0);

    let ox = rng.range_f64(-0.07, 0.07);
    let oy = rng.range_f64(-0.07, 0.07);
    let p2 = rng.range_f64(0.0, std::f64::consts::TAU);
    let p3 = rng.range_f64(0.0, std::f64::consts::TAU);
    let p5 = rng.range_f64(0.0, std::f64::consts::TAU);
    let a2 = rng.range_f64(0.04, 0.10);
    let a3 = rng.range_f64(0.03, 0.08);
    let a5 = rng.range_f64(0.02, 0.05);

    let coast_freq = (3.4 / (min_dim as f64)).clamp(0.015, 0.14);
    let fine_freq = coast_freq * 2.4;

    let mut land = vec![false; len];
    for ty in border..h.saturating_sub(border) {
        for tx in border..w.saturating_sub(border) {
            let nx = (tx as f64 - cx) / rx - ox;
            let ny = (ty as f64 - cy) / ry - oy;
            let r = (nx * nx + ny * ny).sqrt();
            let theta = det_atan2(ny, nx);
            let lobe = 0.78
                + a2 * det_cos(2.0 * theta + p2)
                + a3 * det_cos(3.0 * theta + p3)
                + a5 * det_cos(5.0 * theta + p5);
            let c_n = (coast_noise.fbm(tx as f64, ty as f64, coast_freq, 3) - 0.5) * 0.34;
            let f_n = (fine_noise.fbm(tx as f64, ty as f64, fine_freq, 2) - 0.5) * 0.14;
            let radius = (lobe + c_n + f_n).clamp(0.32, 0.96);
            if r <= radius || r <= 0.28 {
                land[tile_idx(tx, ty, w)] = true;
            }
        }
    }

    retain_connected_land(&mut land, w, h, None);
    fill_pinholes(&mut land, w, h);

    // 2. Distance fields for ocean bathymetry and inland spawn/hub placement.
    let ocean_dist = bfs_distance_from_mask(&land, w, h, true);
    let inland_dist = bfs_distance_from_mask(&land, w, h, false);

    // 3. Guaranteed inland spawn + primary & satellite Voronoi sites.
    let mut site_rng = rng.fork(0x517E_0001);
    let spawn_tile = select_spawn_tile(&land, &inland_dist, w, h, &mut site_rng);

    let mut other_primary = [
        BiomeKind::Forest,
        BiomeKind::Savanna,
        BiomeKind::Rocky,
        BiomeKind::Marsh,
        BiomeKind::Deciduous,
        BiomeKind::Mosaic,
    ];
    site_rng.shuffle(&mut other_primary);

    let land_count = land.iter().filter(|&&b| b).count();
    let satellite_count = (land_count / 1_100).min(12);
    let surface_pool = BiomeKind::surface_land_biomes();
    let mut satellites = Vec::with_capacity(satellite_count);
    for _ in 0..satellite_count {
        let pick = surface_pool[site_rng.range_usize(surface_pool.len())];
        satellites.push(pick);
    }

    let (sites, primary_count) = sample_biome_sites(
        &land,
        &inland_dist,
        w,
        h,
        spawn_tile,
        BiomeKind::Grasslands,
        &other_primary,
        &satellites,
        &mut site_rng,
    );

    // 4. Domain-warped Voronoi assignment.
    let (biome_grid, node_id_map) = assign_warped_voronoi(
        &land,
        w,
        h,
        &sites,
        primary_count,
        &warp_x,
        &warp_y,
        Some(BiomeKind::Ocean),
    );

    // 5. Rasterize tiles (5-ring ocean bathymetry + surface biome turf).
    let detail_freq = (7.0 / (min_dim as f64)).clamp(0.03, 0.22);
    let mut tiles = vec![ground::IMPASSABLE; len];
    let mut nav_map = vec![0u16; len];
    let mut biome_counts: BTreeMap<BiomeKind, usize> = BTreeMap::new();

    // Compute maximum non-rim ocean distance so all 5 official ocean rings scale cleanly
    // outward from land to the map edge:
    // OCEAN_COASTAL_SHORE (202) -> OCEAN_COASTAL (201) -> OCEAN_SWELL (203) ->
    // OCEAN_ROUGH (204) -> OCEAN_HAZARDOUS (207), bounded by an outer IMPASSABLE (1) rim.
    let mut max_od = 0u32;
    for ty in 1..h.saturating_sub(1) {
        for tx in 1..w.saturating_sub(1) {
            let idx = tile_idx(tx, ty, w);
            if !land[idx] && ocean_dist[idx] != u32::MAX {
                max_od = max_od.max(ocean_dist[idx]);
            }
        }
    }
    let (coastal_end, swell_end, rough_end) = if max_od >= 5 {
        let coastal = (max_od / 5).clamp(2, 5).min(max_od - 3);
        let swell = (max_od * 2 / 5).max(coastal + 1).min(max_od - 2);
        let rough = (max_od * 7 / 10).max(swell + 1).min(max_od - 1);
        (coastal, swell, rough)
    } else {
        (2, 3, 4)
    };

    for ty in 0..h {
        for tx in 0..w {
            let idx = tile_idx(tx, ty, w);
            if land[idx] {
                let biome = biome_grid[idx].unwrap_or(BiomeKind::Grasslands);
                tiles[idx] = surface_biome_tile(biome, tx, ty, &detail_a, &detail_b, detail_freq);
                nav_map[idx] = 1;
                *biome_counts.entry(biome).or_insert(0) += 1;
            } else {
                let is_rim = tx == 0 || ty == 0 || tx + 1 == w || ty + 1 == h;
                let od = ocean_dist[idx];
                tiles[idx] = if is_rim {
                    ground::IMPASSABLE
                } else if od <= 1 {
                    ground::OCEAN_COASTAL_SHORE
                } else if od <= coastal_end {
                    ground::OCEAN_COASTAL
                } else if od <= swell_end {
                    ground::OCEAN_SWELL
                } else if od <= rough_end {
                    ground::OCEAN_ROUGH
                } else {
                    ground::OCEAN_HAZARDOUS
                };
                *biome_counts.entry(BiomeKind::Ocean).or_insert(0) += 1;
            }
        }
    }

    // Ensure clean Grasslands spawn clearing (`radius >= 6` on standard `>= 48` maps).
    let clear_r = spawn_clearing_radius(min_dim);
    for dy in -clear_r..=clear_r {
        for dx in -clear_r..=clear_r {
            if dx * dx + dy * dy > clear_r * clear_r {
                continue;
            }
            let nx = spawn_tile.0 as i32 + dx;
            let ny = spawn_tile.1 as i32 + dy;
            if nx >= 0 && ny >= 0 && (nx as u32) < w && (ny as u32) < h {
                let nidx = tile_idx(nx as u32, ny as u32, w);
                if land[nidx] {
                    tiles[nidx] = ground::GRASS;
                }
            }
        }
    }

    // 6. Construct temporary ServerMap for coordinate conversion, build organic roads, commit tiles.
    let mut map = ServerMap::from_raw(w, h, tiles).with_tile_scale(DEFAULT_TILE_SCALE);
    let (roads, is_road_tile, road_writes) = build_road_network(
        &land,
        &inland_dist,
        w,
        h,
        &sites[..primary_count],
        &road_noise,
        &map,
        false,
    );
    let spawn_idx = tile_idx(spawn_tile.0, spawn_tile.1, w);
    for (idx, tile_id) in road_writes {
        if idx == spawn_idx {
            // Preserve native Grass turf directly beneath the Florid Postern.
            continue;
        }
        let tx = (idx % w as usize) as i32;
        let ty = (idx / w as usize) as i32;
        if tile_id == ground::DIRT && map.get_tile(tx, ty) == ground::ROAD {
            continue;
        }
        map.set_tile(tx, ty, tile_id);
    }
    map.set_node_id_map(node_id_map);
    map.set_nav_map(nav_map);
    populate_tile_names(&mut map);

    let spawn = map.tile_to_world_center(spawn_tile.0, spawn_tile.1);
    debug_assert!(is_land_tile(map.get_tile(spawn_tile.0 as i32, spawn_tile.1 as i32)));

    // 7. Deterministic resource and landmark placements.
    let mut lm_rng = rng.fork(0x1A1D_0001);
    let landmarks = place_surface_landmarks(
        &map,
        &land,
        &biome_grid,
        &is_road_tile,
        w,
        h,
        spawn_tile,
        spawn,
        &sites[..primary_count],
        &mut lm_rng,
    );

    let digest_128 = compute_world_digest(config, &map, spawn, &biome_counts, &landmarks, &roads);

    GeneratedWorld {
        map,
        spawn,
        biome_counts,
        landmarks,
        roads,
        sinkholes: Vec::new(),
        lunar_island: None,
        ocean_pois: OceanPoiMeta::default(),
        digest_128,
    }
}

/// Carve an organic cave chamber blob around `(cx, cy)` inside `[border, dim - border)`.
#[allow(clippy::too_many_arguments)]
fn carve_cave_chamber(
    land: &mut [bool],
    w: u32,
    h: u32,
    border: u32,
    cx: u32,
    cy: u32,
    base_radius: f64,
    noise: &NoiseLayer,
    freq: f64,
    phase: f64,
) {
    let max_r = (base_radius * 1.45).ceil() as i32;
    let x0 = (cx as i32 - max_r).max(border as i32);
    let x1 = (cx as i32 + max_r).min((w - border - 1) as i32);
    let y0 = (cy as i32 - max_r).max(border as i32);
    let y1 = (cy as i32 + max_r).min((h - border - 1) as i32);

    for ny in y0..=y1 {
        for nx in x0..=x1 {
            let dx = nx as f64 - cx as f64;
            let dy = ny as f64 - cy as f64;
            let dist = (dx * dx + dy * dy).sqrt();
            let theta = det_atan2(dy, dx);
            let lobe = 1.0
                + 0.18 * det_cos(2.0 * theta + phase)
                + 0.12 * det_sin(3.0 * theta - phase);
            let n = (noise.fbm(nx as f64, ny as f64, freq, 2) - 0.5) * 0.45;
            let effective_r = (base_radius * (lobe + n)).max(2.2);
            if dist <= effective_r {
                land[tile_idx(nx as u32, ny as u32, w)] = true;
            }
        }
    }
}

/// Carve a meandering cavern corridor connecting `a` and `b` within `[border, dim - border)`.
#[allow(clippy::too_many_arguments)]
fn carve_cave_corridor(
    land: &mut [bool],
    w: u32,
    h: u32,
    border: u32,
    a: (u32, u32),
    b: (u32, u32),
    half_width: f64,
    bow: f64,
) {
    let ax = a.0 as f64;
    let ay = a.1 as f64;
    let bx = b.0 as f64;
    let by = b.1 as f64;
    let dx = bx - ax;
    let dy = by - ay;
    let dist = (dx * dx + dy * dy).sqrt().max(1.0);
    // Midpoint offset perpendicular to segment for natural curved cave tunnels.
    let perp_x = -dy / dist;
    let perp_y = dx / dist;
    let mx = (ax + bx) * 0.5 + perp_x * bow;
    let my = (ay + by) * 0.5 + perp_y * bow;

    let steps = (dist * 2.5).ceil() as usize;
    let min_x = border as i32;
    let max_x = (w - border - 1) as i32;
    let min_y = border as i32;
    let max_y = (h - border - 1) as i32;
    let r_ceil = half_width.ceil() as i32;

    for s in 0..=steps {
        let t = (s as f64) / (steps.max(1) as f64);
        let omt = 1.0 - t;
        // Quadratic Bezier point.
        let px = omt * omt * ax + 2.0 * omt * t * mx + t * t * bx;
        let py = omt * omt * ay + 2.0 * omt * t * my + t * t * by;
        let ix = px.round() as i32;
        let iy = py.round() as i32;
        for oy in -r_ceil..=r_ceil {
            for ox in -r_ceil..=r_ceil {
                if (ox * ox + oy * oy) as f64 <= half_width * half_width + 0.35 {
                    let tx = (ix + ox).clamp(min_x, max_x) as u32;
                    let ty = (iy + oy).clamp(min_y, max_y) as u32;
                    land[tile_idx(tx, ty, w)] = true;
                }
            }
        }
    }
}

/// Underground cavern generator: connected Sinkhole/Mud/Fungal/Ruins chambers in impassable void.
fn generate_caves_underground(config: &WorldGenConfig) -> GeneratedWorld {
    let w = config.width;
    let h = config.height;
    let len = (w as usize) * (h as usize);
    let min_dim = w.min(h);
    let border: u32 = if min_dim >= 28 {
        (min_dim / 14).clamp(2, 5)
    } else {
        1
    };

    let mut rng = DeterministicRng::from_seed(config.seed ^ 0xCA7E_501D_EA77_0002);
    let cave_noise = NoiseLayer::from_rng(&mut rng);
    let warp_x = NoiseLayer::from_rng(&mut rng);
    let warp_y = NoiseLayer::from_rng(&mut rng);
    let detail_a = NoiseLayer::from_rng(&mut rng);
    let detail_b = NoiseLayer::from_rng(&mut rng);
    let road_noise = NoiseLayer::from_rng(&mut rng);

    let cx = (w as f64 - 1.0) * 0.5;
    let cy = (h as f64 - 1.0) * 0.5;
    let span_x = (w as f64 * 0.5 - border as f64 - 3.0).max(2.0);
    let span_y = (h as f64 * 0.5 - border as f64 - 3.0).max(2.0);

    // 1. Place primary cavern hubs: Sinkhole near center + Mud/Fungal/Ruins around sectors.
    let spawn_tx = (cx + rng.range_f64(-span_x * 0.16, span_x * 0.16))
        .round()
        .clamp((border + 2) as f64, (w - border - 3) as f64) as u32;
    let spawn_ty = (cy + rng.range_f64(-span_y * 0.16, span_y * 0.16))
        .round()
        .clamp((border + 2) as f64, (h - border - 3) as f64) as u32;
    let spawn_tile = (spawn_tx, spawn_ty);

    let mut cave_other = [BiomeKind::Mud, BiomeKind::Fungal, BiomeKind::Ruins];
    rng.shuffle(&mut cave_other);

    let base_angle = rng.range_f64(0.0, std::f64::consts::TAU);
    let mut sites = Vec::with_capacity(12);
    sites.push(BiomeSite {
        biome: BiomeKind::Sinkhole,
        tx: spawn_tx,
        ty: spawn_ty,
    });
    for (i, &biome) in cave_other.iter().enumerate() {
        let ang = base_angle
            + (i as f64) * (std::f64::consts::TAU / 3.0)
            + rng.range_f64(-0.35, 0.35);
        // Ruins sit slightly deeper toward outer edge when space permits.
        let r_frac = if biome == BiomeKind::Ruins {
            rng.range_f64(0.62, 0.78)
        } else {
            rng.range_f64(0.50, 0.70)
        };
        let tx = (cx + det_cos(ang) * span_x * r_frac)
            .round()
            .clamp((border + 2) as f64, (w - border - 3) as f64) as u32;
        let ty = (cy + det_sin(ang) * span_y * r_frac)
            .round()
            .clamp((border + 2) as f64, (h - border - 3) as f64) as u32;
        sites.push(BiomeSite { biome, tx, ty });
    }
    let primary_count = sites.len();

    // Add satellite chambers for richer cavern topology.
    let sat_count = ((min_dim as usize) / 20).clamp(2, 6);
    let cave_pool = BiomeKind::cave_land_biomes();
    for i in 0..sat_count {
        let ang = base_angle
            + 0.52
            + (i as f64) * (std::f64::consts::TAU / (sat_count as f64))
            + rng.range_f64(-0.28, 0.28);
        let r_frac = rng.range_f64(0.38, 0.78);
        let tx = (cx + det_cos(ang) * span_x * r_frac)
            .round()
            .clamp((border + 2) as f64, (w - border - 3) as f64) as u32;
        let ty = (cy + det_sin(ang) * span_y * r_frac)
            .round()
            .clamp((border + 2) as f64, (h - border - 3) as f64) as u32;
        let biome = cave_pool[rng.range_usize(cave_pool.len())];
        sites.push(BiomeSite { biome, tx, ty });
    }

    // 2. Carve organic chambers and connecting corridors (MST + loop tunnels).
    let mut land = vec![false; len];
    let cave_freq = (5.0 / (min_dim as f64)).clamp(0.025, 0.18);
    let primary_r = (min_dim as f64 * 0.165).clamp(3.6, 18.0);
    let sat_r = (min_dim as f64 * 0.115).clamp(2.8, 12.0);
    let tunnel_hw = (min_dim as f64 * 0.032).clamp(1.8, 4.0);

    for (idx, site) in sites.iter().enumerate() {
        let r = if idx < primary_count {
            primary_r * rng.range_f64(0.88, 1.12)
        } else {
            sat_r * rng.range_f64(0.85, 1.15)
        };
        let phase = rng.range_f64(0.0, std::f64::consts::TAU);
        carve_cave_chamber(
            &mut land,
            w,
            h,
            border,
            site.tx,
            site.ty,
            r,
            &cave_noise,
            cave_freq,
            phase,
        );
    }

    // Connect all cavern sites via Prim's MST + 2 loop tunnels so every cavern is reachable.
    let n_sites = sites.len();
    let mut connected = vec![false; n_sites];
    connected[0] = true;
    let mut tunnel_edges: Vec<(usize, usize)> = Vec::with_capacity(n_sites + 2);
    for _ in 1..n_sites {
        let mut best_u = 0;
        let mut best_v = 0;
        let mut best_d2 = u64::MAX;
        for u in 0..n_sites {
            if !connected[u] {
                continue;
            }
            for v in 0..n_sites {
                if connected[v] {
                    continue;
                }
                let dx = sites[u].tx.abs_diff(sites[v].tx) as u64;
                let dy = sites[u].ty.abs_diff(sites[v].ty) as u64;
                let d2 = dx * dx + dy * dy;
                if d2 < best_d2 {
                    best_d2 = d2;
                    best_u = u;
                    best_v = v;
                }
            }
        }
        connected[best_v] = true;
        tunnel_edges.push((best_u, best_v));
    }
    // Add 2 extra cave loops between nearby non-tree sites.
    let mut extra_pairs: Vec<(u64, usize, usize)> = Vec::new();
    for u in 0..n_sites {
        for v in (u + 1)..n_sites {
            if !tunnel_edges.iter().any(|&(a, b)| (a == u && b == v) || (a == v && b == u)) {
                let dx = sites[u].tx.abs_diff(sites[v].tx) as u64;
                let dy = sites[u].ty.abs_diff(sites[v].ty) as u64;
                extra_pairs.push((dx * dx + dy * dy, u, v));
            }
        }
    }
    extra_pairs.sort_unstable();
    for &(_, u, v) in extra_pairs.iter().take(2) {
        tunnel_edges.push((u, v));
    }

    for (u, v) in tunnel_edges {
        let bow = rng.range_f64(-(min_dim as f64) * 0.08, (min_dim as f64) * 0.08);
        carve_cave_corridor(
            &mut land,
            w,
            h,
            border,
            (sites[u].tx, sites[u].ty),
            (sites[v].tx, sites[v].ty),
            tunnel_hw,
            bow,
        );
    }

    retain_connected_land(&mut land, w, h, Some(spawn_tile));
    fill_pinholes(&mut land, w, h);

    // 3. Domain-warped Voronoi biome assignment over carved cavern floor.
    let (biome_grid, node_id_map) = assign_warped_voronoi(
        &land,
        w,
        h,
        &sites,
        primary_count,
        &warp_x,
        &warp_y,
        None,
    );

    let inland_dist = bfs_distance_from_mask(&land, w, h, false);
    let detail_freq = (7.5 / (min_dim as f64)).clamp(0.03, 0.22);
    let mut tiles = vec![ground::IMPASSABLE; len];
    let mut nav_map = vec![0u16; len];
    let mut biome_counts: BTreeMap<BiomeKind, usize> = BTreeMap::new();

    for ty in 0..h {
        for tx in 0..w {
            let idx = tile_idx(tx, ty, w);
            if land[idx] {
                let biome = biome_grid[idx].unwrap_or(BiomeKind::Sinkhole);
                tiles[idx] = cave_biome_tile(biome, tx, ty, &detail_a, &detail_b, detail_freq);
                nav_map[idx] = 1;
                *biome_counts.entry(biome).or_insert(0) += 1;
            }
        }
    }

    // Guarantee clean Sinkhole spawn clearing around spawn tile.
    let clear_r: i32 = if min_dim >= 48 { 2 } else { 1 };
    for dy in -clear_r..=clear_r {
        for dx in -clear_r..=clear_r {
            if dx * dx + dy * dy > clear_r * clear_r {
                continue;
            }
            let nx = spawn_tile.0 as i32 + dx;
            let ny = spawn_tile.1 as i32 + dy;
            if nx >= 0 && ny >= 0 && (nx as u32) < w && (ny as u32) < h {
                let nidx = tile_idx(nx as u32, ny as u32, w);
                if land[nidx] {
                    tiles[nidx] = ground::SINKHOLE;
                }
            }
        }
    }

    // 4. Populate ServerMap and route underground paths between Sinkhole/Mud/Fungal/Ruins.
    let mut map = ServerMap::from_raw(w, h, tiles).with_tile_scale(DEFAULT_TILE_SCALE);
    let (roads, is_road_tile, road_writes) = build_road_network(
        &land,
        &inland_dist,
        w,
        h,
        &sites[..primary_count],
        &road_noise,
        &map,
        true,
    );
    let spawn_idx = tile_idx(spawn_tile.0, spawn_tile.1, w);
    for (idx, tile_id) in road_writes {
        if idx == spawn_idx {
            continue;
        }
        let tx = (idx % w as usize) as i32;
        let ty = (idx / w as usize) as i32;
        if tile_id == ground::DIRT && map.get_tile(tx, ty) == ground::ROAD {
            continue;
        }
        map.set_tile(tx, ty, tile_id);
    }
    map.set_node_id_map(node_id_map);
    map.set_nav_map(nav_map);
    populate_tile_names(&mut map);

    let spawn = map.tile_to_world_center(spawn_tile.0, spawn_tile.1);

    // 5. Place underground landmarks & resources.
    let mut lm_rng = rng.fork(0xCA7E_1A1D);
    let landmarks = place_cave_landmarks(
        &map,
        &land,
        &biome_grid,
        &is_road_tile,
        w,
        h,
        spawn_tile,
        spawn,
        &sites[..primary_count],
        &mut lm_rng,
    );

    let digest_128 = compute_world_digest(config, &map, spawn, &biome_counts, &landmarks, &roads);

    GeneratedWorld {
        map,
        spawn,
        biome_counts,
        landmarks,
        roads,
        sinkholes: Vec::new(),
        lunar_island: None,
        ocean_pois: OceanPoiMeta::default(),
        digest_128,
    }
}

/// Compute a canonical 128-bit digest for [`WorldGenPreset::FullDstArchipelago`], covering
/// all base world artifacts plus sinkholes, Lunar Island metadata, and ocean POIs.
#[allow(clippy::too_many_arguments)]
fn compute_archipelago_digest(
    config: &WorldGenConfig,
    map: &ServerMap,
    spawn: (f32, f32),
    biome_counts: &BTreeMap<BiomeKind, usize>,
    landmarks: &[WorldLandmark],
    roads: &[RoadSegment],
    sinkholes: &[CaveSinkholeMeta],
    lunar_island: Option<&LunarIslandMeta>,
    ocean_pois: &OceanPoiMeta,
) -> u128 {
    let base = compute_world_digest(config, map, spawn, biome_counts, landmarks, roads);
    let mut h = Digest128::new();
    h.mix_u64(base as u64);
    h.mix_u64((base >> 64) as u64);

    h.mix_u64(sinkholes.len() as u64);
    for sh in sinkholes {
        h.mix_u32(sh.id as u32);
        h.mix_u32(sh.tile.0);
        h.mix_u32(sh.tile.1);
        h.mix_f32(sh.x);
        h.mix_f32(sh.z);
        h.mix_u32(sh.biome.discriminant_u8() as u32);
        h.mix_u32(sh.target_shard_id);
    }

    match lunar_island {
        Some(li) => {
            h.mix_u32(1);
            h.mix_u32(li.center_tile.0);
            h.mix_u32(li.center_tile.1);
            h.mix_f32(li.center.0);
            h.mix_f32(li.center.1);
            h.mix_u32(li.landing_shore_tile.0);
            h.mix_u32(li.landing_shore_tile.1);
            h.mix_f32(li.landing_shore.0);
            h.mix_f32(li.landing_shore.1);
            h.mix_u32(li.celestial_altar_tile.0);
            h.mix_u32(li.celestial_altar_tile.1);
            h.mix_f32(li.celestial_altar.0);
            h.mix_f32(li.celestial_altar.1);
            h.mix_u64(li.land_tile_count as u64);
        }
        None => h.mix_u32(0),
    }

    for list in [
        &ocean_pois.moon_glass,
        &ocean_pois.lunar_fissures,
        &ocean_pois.bullkelp_beds,
        &ocean_pois.salt_formations,
        &ocean_pois.sea_stacks,
        &ocean_pois.driftwood,
    ] {
        h.mix_u64(list.len() as u64);
        for &(x, z) in list {
            h.mix_f32(x);
            h.mix_f32(z);
        }
    }

    h.finish()
}

/// Deterministically select spaced tile coordinates from a candidate list.
fn pick_spaced_tiles(
    candidates: &mut [(u32, u32)],
    target: usize,
    min_dist_tiles: i32,
    rng: &mut DeterministicRng,
    reserved: &[(u32, u32)],
) -> Vec<(u32, u32)> {
    rng.shuffle(candidates);
    let min_d2 = (min_dist_tiles as i64) * (min_dist_tiles as i64);
    let mut picked: Vec<(u32, u32)> = Vec::with_capacity(target);
    for &(tx, ty) in candidates.iter() {
        if picked.len() >= target {
            break;
        }
        let too_close = reserved
            .iter()
            .chain(picked.iter())
            .any(|&(rx, ry)| {
                let dx = tx as i64 - rx as i64;
                let dy = ty as i64 - ry as i64;
                dx * dx + dy * dy < min_d2
            });
        if !too_close {
            picked.push((tx, ty));
        }
    }
    picked
}

/// Full DST archipelago generator: mainland 7-biome continent with 2-3 paired cave sinkholes,
/// 4-tier ocean bathymetry, and a separate boat-reachable Lunar Island across open water.
fn generate_full_dst_archipelago(config: &WorldGenConfig) -> GeneratedWorld {
    let w = config.width;
    let h = config.height;
    let len = (w as usize) * (h as usize);
    let min_dim = w.min(h);

    let mut rng = DeterministicRng::from_seed(config.seed ^ 0xA9C4_19E1_A600_0003);
    let m_coast = NoiseLayer::from_rng(&mut rng);
    let m_fine = NoiseLayer::from_rng(&mut rng);
    let l_coast = NoiseLayer::from_rng(&mut rng);
    let warp_x = NoiseLayer::from_rng(&mut rng);
    let warp_y = NoiseLayer::from_rng(&mut rng);
    let detail_a = NoiseLayer::from_rng(&mut rng);
    let detail_b = NoiseLayer::from_rng(&mut rng);
    let road_noise = NoiseLayer::from_rng(&mut rng);

    // 1. Place Mainland and Lunar Island inside an inscribed ocean-bordered circle so
    // every angle and seed guarantees a wide open-water strait and outer ocean rings.
    let mid_x = (w as f64 - 1.0) * 0.5;
    let mid_y = (h as f64 - 1.0) * 0.5;
    let outer_pad = (min_dim as f64 * 0.0625).clamp(2.0, 11.0);
    let usable_r = (min_dim as f64 * 0.5 - outer_pad).max(6.0);

    let bearing = rng.range_f64(0.0, std::f64::consts::TAU);
    let ux = det_cos(bearing);
    let uy = det_sin(bearing);

    let m_cx = mid_x - ux * (usable_r * 0.30);
    let m_cy = mid_y - uy * (usable_r * 0.30);
    let m_r_cap = (usable_r * 0.58).max(4.0);

    let l_cx = mid_x + ux * (usable_r * 0.70);
    let l_cy = mid_y + uy * (usable_r * 0.70);
    let l_r_cap = (usable_r * 0.255).max(2.5);

    let mp2 = rng.range_f64(0.0, std::f64::consts::TAU);
    let mp3 = rng.range_f64(0.0, std::f64::consts::TAU);
    let mp5 = rng.range_f64(0.0, std::f64::consts::TAU);
    let ma2 = rng.range_f64(0.04, 0.09);
    let ma3 = rng.range_f64(0.03, 0.07);
    let ma5 = rng.range_f64(0.02, 0.04);

    let lp2 = rng.range_f64(0.0, std::f64::consts::TAU);
    let lp3 = rng.range_f64(0.0, std::f64::consts::TAU);
    let la2 = rng.range_f64(0.06, 0.14);
    let la3 = rng.range_f64(0.03, 0.08);

    let coast_freq = (4.2 / (min_dim as f64)).clamp(0.015, 0.16);
    let fine_freq = coast_freq * 2.3;
    let lunar_freq = (7.5 / (min_dim as f64)).clamp(0.025, 0.22);

    let mut mainland = vec![false; len];
    let mut lunar_land = vec![false; len];

    let inner_max_x = w.saturating_sub(1);
    let inner_max_y = h.saturating_sub(1);
    let lunar_min = if min_dim >= 32 { 2 } else { 1 };
    let lunar_max_x = w.saturating_sub(lunar_min);
    let lunar_max_y = h.saturating_sub(lunar_min);

    for ty in 1..inner_max_y {
        for tx in 1..inner_max_x {
            let idx = tile_idx(tx, ty, w);
            // Mainland continent mask.
            let mdx = tx as f64 - m_cx;
            let mdy = ty as f64 - m_cy;
            let mr = (mdx * mdx + mdy * mdy).sqrt() / m_r_cap;
            if mr <= 1.0 {
                let mtheta = det_atan2(mdy, mdx);
                let lobe = 0.80
                    + ma2 * det_cos(2.0 * mtheta + mp2)
                    + ma3 * det_cos(3.0 * mtheta + mp3)
                    + ma5 * det_cos(5.0 * mtheta + mp5);
                let c_n = (m_coast.fbm(tx as f64, ty as f64, coast_freq, 3) - 0.5) * 0.28;
                let f_n = (m_fine.fbm(tx as f64, ty as f64, fine_freq, 2) - 0.5) * 0.12;
                let radius = (lobe + c_n + f_n).clamp(0.46, 0.98);
                if mr <= radius || mr <= 0.36 {
                    mainland[idx] = true;
                }
            }

            // Separate Lunar Island mask.
            if tx >= lunar_min && tx < lunar_max_x && ty >= lunar_min && ty < lunar_max_y {
                let ldx = tx as f64 - l_cx;
                let ldy = ty as f64 - l_cy;
                let lr = (ldx * ldx + ldy * ldy).sqrt() / l_r_cap;
                if lr <= 1.0 {
                    let ltheta = det_atan2(ldy, ldx);
                    let lobe = 0.80
                        + la2 * det_cos(2.0 * ltheta + lp2)
                        + la3 * det_cos(3.0 * ltheta + lp3);
                    let ln = (l_coast.fbm(tx as f64, ty as f64, lunar_freq, 3) - 0.5) * 0.24;
                    let radius = (lobe + ln).clamp(0.56, 0.98);
                    if lr <= radius || lr <= 0.42 {
                        lunar_land[idx] = true;
                    }
                }
            }
        }
    }

    retain_connected_land(&mut mainland, w, h, None);
    fill_pinholes(&mut mainland, w, h);
    retain_connected_land(&mut lunar_land, w, h, None);
    fill_pinholes(&mut lunar_land, w, h);

    // Belt-and-suspenders moat guarantee: clear any lunar tile within 2 tiles of mainland.
    let mut cleared_moat = false;
    for ty in 0..h {
        for tx in 0..w {
            let idx = tile_idx(tx, ty, w);
            if !lunar_land[idx] {
                continue;
            }
            let x0 = tx.saturating_sub(2);
            let y0 = ty.saturating_sub(2);
            let x1 = (tx + 2).min(w - 1);
            let y1 = (ty + 2).min(h - 1);
            'check: for ny in y0..=y1 {
                for nx in x0..=x1 {
                    if mainland[tile_idx(nx, ny, w)] {
                        lunar_land[idx] = false;
                        cleared_moat = true;
                        break 'check;
                    }
                }
            }
        }
    }
    if cleared_moat {
        retain_connected_land(&mut lunar_land, w, h, None);
    }

    let mut combined_land = vec![false; len];
    for i in 0..len {
        combined_land[i] = mainland[i] || lunar_land[i];
    }

    // 2. Distance fields for mainland inland, lunar inland, and combined ocean bathymetry.
    let ocean_dist = bfs_distance_from_mask(&combined_land, w, h, true);
    let mainland_inland = bfs_distance_from_mask(&mainland, w, h, false);
    let lunar_inland = bfs_distance_from_mask(&lunar_land, w, h, false);

    // 3. Mainland spawn + 7 classic surface biomes.
    let mut site_rng = rng.fork(0x517E_0003);
    let spawn_tile = select_spawn_tile(&mainland, &mainland_inland, w, h, &mut site_rng);

    let mut other_primary = [
        BiomeKind::Forest,
        BiomeKind::Savanna,
        BiomeKind::Rocky,
        BiomeKind::Marsh,
        BiomeKind::Deciduous,
        BiomeKind::Mosaic,
    ];
    site_rng.shuffle(&mut other_primary);

    let mainland_count = mainland.iter().filter(|&&b| b).count();
    let satellite_count = (mainland_count / 1_100).min(10);
    let surface_pool = BiomeKind::surface_land_biomes();
    let mut satellites = Vec::with_capacity(satellite_count);
    for _ in 0..satellite_count {
        satellites.push(surface_pool[site_rng.range_usize(surface_pool.len())]);
    }

    let (sites, primary_count) = sample_biome_sites(
        &mainland,
        &mainland_inland,
        w,
        h,
        spawn_tile,
        BiomeKind::Grasslands,
        &other_primary,
        &satellites,
        &mut site_rng,
    );

    let (mut biome_grid, mut node_id_map) = assign_warped_voronoi(
        &mainland,
        w,
        h,
        &sites,
        primary_count,
        &warp_x,
        &warp_y,
        Some(BiomeKind::Ocean),
    );

    let lunar_node_id = (sites.len() + 1) as u16;
    for i in 0..len {
        if lunar_land[i] {
            biome_grid[i] = Some(BiomeKind::LunarIsland);
            node_id_map[i] = lunar_node_id;
        }
    }

    // 4. Identify Lunar Island center, boat landing shore, and Celestial Altar coordinates.
    let mut lunar_tiles: Vec<(u32, u32)> = Vec::new();
    let mut lunar_shore_tiles: Vec<(u32, u32)> = Vec::new();
    let mut lunar_interior_tiles: Vec<(u32, u32)> = Vec::new();
    let mut sum_x = 0u64;
    let mut sum_y = 0u64;
    for ty in 0..h {
        for tx in 0..w {
            let idx = tile_idx(tx, ty, w);
            if lunar_land[idx] {
                lunar_tiles.push((tx, ty));
                sum_x += tx as u64;
                sum_y += ty as u64;
                if lunar_inland[idx] <= 1 {
                    lunar_shore_tiles.push((tx, ty));
                } else {
                    lunar_interior_tiles.push((tx, ty));
                }
            }
        }
    }
    let lunar_count = lunar_tiles.len();
    let avg_lx = if lunar_count > 0 { sum_x as f64 / lunar_count as f64 } else { l_cx };
    let avg_ly = if lunar_count > 0 { sum_y as f64 / lunar_count as f64 } else { l_cy };

    let lunar_center_tile = lunar_tiles
        .iter()
        .copied()
        .min_by(|&(ax, ay), &(bx, by)| {
            let da = (ax as f64 - avg_lx).powi(2) + (ay as f64 - avg_ly).powi(2);
            let db = (bx as f64 - avg_lx).powi(2) + (by as f64 - avg_ly).powi(2);
            da.total_cmp(&db).then_with(|| (ay, ax).cmp(&(by, bx)))
        })
        .unwrap_or((l_cx.round() as u32, l_cy.round() as u32));

    let landing_shore_tile = lunar_shore_tiles
        .iter()
        .copied()
        .min_by(|&(ax, ay), &(bx, by)| {
            let da = (ax as f64 - m_cx).powi(2) + (ay as f64 - m_cy).powi(2);
            let db = (bx as f64 - m_cx).powi(2) + (by as f64 - m_cy).powi(2);
            da.total_cmp(&db).then_with(|| (ay, ax).cmp(&(by, bx)))
        })
        .unwrap_or(lunar_center_tile);

    let celestial_altar_tile = lunar_tiles
        .iter()
        .copied()
        .max_by(|&(ax, ay), &(bx, by)| {
            let da = lunar_inland[tile_idx(ax, ay, w)];
            let db = lunar_inland[tile_idx(bx, by, w)];
            da.cmp(&db)
                .then_with(|| {
                    let ca = (ax as f64 - avg_lx).powi(2) + (ay as f64 - avg_ly).powi(2);
                    let cb = (bx as f64 - avg_lx).powi(2) + (by as f64 - avg_ly).powi(2);
                    cb.total_cmp(&ca)
                })
                .then_with(|| (by, bx).cmp(&(ay, ax)))
        })
        .unwrap_or(lunar_center_tile);

    // 5. Rasterize tiles: Mainland 7 biomes, Lunar Island (PEBBLEBEACH/SHELLBEACH/METEOR),
    // and 4-tier official DST ocean bathymetry (+ shoreline ring).
    let detail_freq = (7.0 / (min_dim as f64)).clamp(0.03, 0.22);
    let mut tiles = vec![ground::IMPASSABLE; len];
    let mut nav_map = vec![0u16; len];
    let mut biome_counts: BTreeMap<BiomeKind, usize> = BTreeMap::new();

    let mut max_od = 0u32;
    for ty in 1..h.saturating_sub(1) {
        for tx in 1..w.saturating_sub(1) {
            let idx = tile_idx(tx, ty, w);
            if !combined_land[idx] && ocean_dist[idx] != u32::MAX {
                max_od = max_od.max(ocean_dist[idx]);
            }
        }
    }
    let (coastal_end, swell_end, rough_end) = if max_od >= 5 {
        let coastal = (max_od / 5).clamp(2, 4).min(max_od - 3);
        let swell = (max_od * 2 / 5).max(coastal + 1).min(max_od - 2);
        let rough = (max_od * 7 / 10).max(swell + 1).min(max_od - 1);
        (coastal, swell, rough)
    } else {
        (2, 3, 4)
    };

    let mut shellbeach_count = 0usize;
    let mut pebblebeach_count = 0usize;
    let mut meteor_count = 0usize;
    let mut coastal_tiles: Vec<(u32, u32)> = Vec::new();
    let mut swell_tiles: Vec<(u32, u32)> = Vec::new();
    let mut rough_tiles: Vec<(u32, u32)> = Vec::new();

    for ty in 0..h {
        for tx in 0..w {
            let idx = tile_idx(tx, ty, w);
            if mainland[idx] {
                let biome = biome_grid[idx].unwrap_or(BiomeKind::Grasslands);
                tiles[idx] = surface_biome_tile(biome, tx, ty, &detail_a, &detail_b, detail_freq);
                nav_map[idx] = 1;
                *biome_counts.entry(biome).or_insert(0) += 1;
            } else if lunar_land[idx] {
                let d = lunar_inland[idx];
                let na = detail_a.fbm(tx as f64, ty as f64, detail_freq * 1.4, 2);
                let nb = detail_b.fbm(tx as f64, ty as f64, detail_freq * 1.2, 2);
                let tile_id = if d <= 1 {
                    if na < 0.56 {
                        ground::PEBBLEBEACH
                    } else {
                        ground::SHELLBEACH
                    }
                } else if d == 2 {
                    if nb < 0.52 {
                        ground::PEBBLEBEACH
                    } else {
                        ground::METEOR
                    }
                } else if na > 0.80 {
                    ground::PEBBLEBEACH
                } else {
                    ground::METEOR
                };
                tiles[idx] = tile_id;
                nav_map[idx] = 1;
                match tile_id {
                    ground::SHELLBEACH => shellbeach_count += 1,
                    ground::PEBBLEBEACH => pebblebeach_count += 1,
                    ground::METEOR => meteor_count += 1,
                    _ => {}
                }
                *biome_counts.entry(BiomeKind::LunarIsland).or_insert(0) += 1;
            } else {
                let is_rim = tx == 0 || ty == 0 || tx + 1 == w || ty + 1 == h;
                let od = ocean_dist[idx];
                let (tile_id, ocean_biome) = if is_rim {
                    (ground::IMPASSABLE, BiomeKind::Ocean)
                } else if od <= 1 {
                    coastal_tiles.push((tx, ty));
                    (ground::OCEAN_COASTAL_SHORE, BiomeKind::Ocean)
                } else if od <= coastal_end {
                    coastal_tiles.push((tx, ty));
                    (ground::OCEAN_COASTAL, BiomeKind::Ocean)
                } else if od <= swell_end {
                    swell_tiles.push((tx, ty));
                    (ground::OCEAN_SWELL, BiomeKind::OceanSwell)
                } else if od <= rough_end {
                    rough_tiles.push((tx, ty));
                    (ground::OCEAN_ROUGH, BiomeKind::OceanRough)
                } else {
                    (ground::OCEAN_HAZARDOUS, BiomeKind::OceanHazardous)
                };
                tiles[idx] = tile_id;
                biome_grid[idx] = Some(ocean_biome);
                *biome_counts.entry(ocean_biome).or_insert(0) += 1;
            }
        }
    }

    // Guarantee landing shore is PEBBLEBEACH, Celestial Altar is METEOR, and all 3 lunar turfs appear.
    let landing_idx = tile_idx(landing_shore_tile.0, landing_shore_tile.1, w);
    if tiles[landing_idx] != ground::PEBBLEBEACH {
        if tiles[landing_idx] == ground::SHELLBEACH {
            shellbeach_count = shellbeach_count.saturating_sub(1);
        } else if tiles[landing_idx] == ground::METEOR {
            meteor_count = meteor_count.saturating_sub(1);
        }
        tiles[landing_idx] = ground::PEBBLEBEACH;
        pebblebeach_count += 1;
    }
    let altar_idx = tile_idx(celestial_altar_tile.0, celestial_altar_tile.1, w);
    if tiles[altar_idx] != ground::METEOR && altar_idx != landing_idx {
        if tiles[altar_idx] == ground::SHELLBEACH {
            shellbeach_count = shellbeach_count.saturating_sub(1);
        } else if tiles[altar_idx] == ground::PEBBLEBEACH {
            pebblebeach_count = pebblebeach_count.saturating_sub(1);
        }
        tiles[altar_idx] = ground::METEOR;
        meteor_count += 1;
    }
    if shellbeach_count == 0 {
        if let Some(&t) = lunar_shore_tiles
            .iter()
            .find(|&&t| t != landing_shore_tile && t != celestial_altar_tile)
        {
            tiles[tile_idx(t.0, t.1, w)] = ground::SHELLBEACH;
        }
    }
    if pebblebeach_count == 0 && landing_idx < len {
        tiles[landing_idx] = ground::PEBBLEBEACH;
    }
    if meteor_count == 0 && altar_idx < len {
        tiles[altar_idx] = ground::METEOR;
    }

    // Clean Grasslands spawn clearing on Mainland.
    let clear_r = spawn_clearing_radius(min_dim).min(5);
    for dy in -clear_r..=clear_r {
        for dx in -clear_r..=clear_r {
            if dx * dx + dy * dy > clear_r * clear_r {
                continue;
            }
            let nx = spawn_tile.0 as i32 + dx;
            let ny = spawn_tile.1 as i32 + dy;
            if nx >= 0 && ny >= 0 && (nx as u32) < w && (ny as u32) < h {
                let nidx = tile_idx(nx as u32, ny as u32, w);
                if mainland[nidx] {
                    tiles[nidx] = ground::GRASS;
                }
            }
        }
    }

    // 6. Build mainland road network and commit tiles.
    let mut map = ServerMap::from_raw(w, h, tiles).with_tile_scale(DEFAULT_TILE_SCALE);
    let (roads, is_road_tile, road_writes) = build_road_network(
        &mainland,
        &mainland_inland,
        w,
        h,
        &sites[..primary_count],
        &road_noise,
        &map,
        false,
    );
    let spawn_idx = tile_idx(spawn_tile.0, spawn_tile.1, w);
    for (idx, tile_id) in road_writes {
        if idx == spawn_idx {
            continue;
        }
        let tx = (idx % w as usize) as i32;
        let ty = (idx / w as usize) as i32;
        if tile_id == ground::DIRT && map.get_tile(tx, ty) == ground::ROAD {
            continue;
        }
        map.set_tile(tx, ty, tile_id);
    }
    map.set_node_id_map(node_id_map);
    map.set_nav_map(nav_map);
    populate_tile_names(&mut map);

    let spawn = map.tile_to_world_center(spawn_tile.0, spawn_tile.1);
    let lunar_center = map.tile_to_world_center(lunar_center_tile.0, lunar_center_tile.1);
    let landing_shore = map.tile_to_world_center(landing_shore_tile.0, landing_shore_tile.1);
    let celestial_altar = map.tile_to_world_center(celestial_altar_tile.0, celestial_altar_tile.1);

    // 7. Place mainland landmarks strictly on mainland.
    let mut lm_rng = rng.fork(0x1A1D_0003);
    let mut landmarks = place_surface_landmarks(
        &map,
        &mainland,
        &biome_grid,
        &is_road_tile,
        w,
        h,
        spawn_tile,
        spawn,
        &sites[..primary_count],
        &mut lm_rng,
    );

    // 8. Place 2-3 paired Cave Sinkholes across mainland non-spawn biomes.
    let mut sink_rng = rng.fork(0xCA7E_514C);
    let sinkhole_target = 2 + (sink_rng.next_u64() % 2) as usize;
    let min_spawn_dist = ((min_dim / 14) as i32).clamp(3, 8);
    let min_pair_dist = ((min_dim / 12) as i32).clamp(4, 10);
    let mut sink_candidates_by_hub: Vec<(u32, u32)> = Vec::new();
    for site in sites.iter().take(primary_count).skip(1) {
        'find_site: for r in 1..=7i32 {
            for dy in -r..=r {
                for dx in -r..=r {
                    let nx = site.tx as i32 + dx;
                    let ny = site.ty as i32 + dy;
                    if nx < 0 || ny < 0 || (nx as u32) >= w || (ny as u32) >= h {
                        continue;
                    }
                    let tx = nx as u32;
                    let ty = ny as u32;
                    let idx = tile_idx(tx, ty, w);
                    if !mainland[idx] || is_road_tile[idx] {
                        continue;
                    }
                    let sdx = tx as i64 - spawn_tile.0 as i64;
                    let sdy = ty as i64 - spawn_tile.1 as i64;
                    if sdx * sdx + sdy * sdy >= (min_spawn_dist as i64).pow(2) {
                        sink_candidates_by_hub.push((tx, ty));
                        break 'find_site;
                    }
                }
            }
        }
    }
    let mut sink_tiles = pick_spaced_tiles(
        &mut sink_candidates_by_hub,
        sinkhole_target,
        min_pair_dist,
        &mut sink_rng,
        &[spawn_tile],
    );
    if sink_tiles.len() < sinkhole_target {
        let mut fallback: Vec<(u32, u32)> = (0..h)
            .flat_map(|ty| (0..w).map(move |tx| (tx, ty)))
            .filter(|&(tx, ty)| {
                let idx = tile_idx(tx, ty, w);
                let sdx = tx as i64 - spawn_tile.0 as i64;
                let sdy = ty as i64 - spawn_tile.1 as i64;
                mainland[idx]
                    && !is_road_tile[idx]
                    && sdx * sdx + sdy * sdy >= (min_spawn_dist as i64).pow(2)
            })
            .collect();
        let mut reserved = vec![spawn_tile];
        reserved.extend_from_slice(&sink_tiles);
        let extra = pick_spaced_tiles(
            &mut fallback,
            sinkhole_target - sink_tiles.len(),
            min_pair_dist.min(5),
            &mut sink_rng,
            &reserved,
        );
        sink_tiles.extend(extra);
    }

    let mut sinkholes: Vec<CaveSinkholeMeta> = Vec::with_capacity(sink_tiles.len());
    for (idx_sh, (tx, ty)) in sink_tiles.into_iter().enumerate() {
        let (x, z) = map.tile_to_world_center(tx, ty);
        let biome = biome_grid[tile_idx(tx, ty, w)].unwrap_or(BiomeKind::Forest);
        sinkholes.push(CaveSinkholeMeta {
            id: idx_sh as u8,
            tile: (tx, ty),
            x,
            z,
            biome,
            target_shard_id: 1,
        });
        if !landmarks
            .iter()
            .any(|l| l.prefab == "cave_entrance" && l.tile == (tx, ty))
        {
            landmarks.push(WorldLandmark {
                prefab: "cave_entrance".to_string(),
                x,
                z,
                tile: (tx, ty),
                biome,
            });
        }
    }

    // 9. Populate Celestial Altar, Moon Glass, Fissures, Driftwood, Bullkelp, Salt & Sea Stacks.
    let mut poi_rng = rng.fork(0x0CEA_9010);
    landmarks.push(WorldLandmark {
        prefab: "moon_altar".to_string(),
        x: celestial_altar.0,
        z: celestial_altar.1,
        tile: celestial_altar_tile,
        biome: BiomeKind::LunarIsland,
    });

    let mut lunar_reserved = vec![landing_shore_tile, celestial_altar_tile];
    let mut mg_pool: Vec<(u32, u32)> = lunar_tiles
        .iter()
        .copied()
        .filter(|t| *t != landing_shore_tile && *t != celestial_altar_tile)
        .collect();
    let mg_tiles = pick_spaced_tiles(
        &mut mg_pool,
        (lunar_count / 55).clamp(4, 14),
        2,
        &mut poi_rng,
        &lunar_reserved,
    );
    lunar_reserved.extend_from_slice(&mg_tiles);

    let mut fissure_pool: Vec<(u32, u32)> = if lunar_interior_tiles.len() >= 4 {
        lunar_interior_tiles.clone()
    } else {
        lunar_tiles.clone()
    };
    let fissure_tiles = pick_spaced_tiles(
        &mut fissure_pool,
        (lunar_count / 140).clamp(2, 5),
        3,
        &mut poi_rng,
        &lunar_reserved,
    );
    lunar_reserved.extend_from_slice(&fissure_tiles);

    let mut driftwood_pool: Vec<(u32, u32)> = lunar_shore_tiles
        .iter()
        .copied()
        .filter(|t| *t != landing_shore_tile && *t != celestial_altar_tile)
        .collect();
    let driftwood_tiles = pick_spaced_tiles(
        &mut driftwood_pool,
        (lunar_count / 90).clamp(2, 8),
        2,
        &mut poi_rng,
        &lunar_reserved,
    );

    let kelp_tiles = pick_spaced_tiles(
        &mut coastal_tiles,
        (min_dim as usize / 12).clamp(4, 16),
        4,
        &mut poi_rng,
        &[],
    );
    let salt_tiles = pick_spaced_tiles(
        &mut swell_tiles,
        (min_dim as usize / 18).clamp(3, 10),
        4,
        &mut poi_rng,
        &[],
    );
    let mut stack_pool: Vec<(u32, u32)> = swell_tiles
        .iter()
        .copied()
        .chain(rough_tiles.iter().copied())
        .collect();
    let stack_tiles = pick_spaced_tiles(
        &mut stack_pool,
        (min_dim as usize / 16).clamp(4, 12),
        5,
        &mut poi_rng,
        &salt_tiles,
    );

    let mut ocean_pois = OceanPoiMeta::default();
    let mut record_poi = |tiles_list: Vec<(u32, u32)>,
                          prefab: &str,
                          target_vec: &mut Vec<(f32, f32)>| {
        for (tx, ty) in tiles_list {
            let (x, z) = map.tile_to_world_center(tx, ty);
            let biome = biome_grid[tile_idx(tx, ty, w)].unwrap_or(BiomeKind::Ocean);
            target_vec.push((x, z));
            landmarks.push(WorldLandmark {
                prefab: prefab.to_string(),
                x,
                z,
                tile: (tx, ty),
                biome,
            });
        }
    };
    record_poi(mg_tiles, "moonglass_rock", &mut ocean_pois.moon_glass);
    record_poi(fissure_tiles, "moon_fissure", &mut ocean_pois.lunar_fissures);
    record_poi(driftwood_tiles, "driftwood_log", &mut ocean_pois.driftwood);
    record_poi(kelp_tiles, "bullkelp_plant", &mut ocean_pois.bullkelp_beds);
    record_poi(salt_tiles, "saltstack", &mut ocean_pois.salt_formations);
    record_poi(stack_tiles, "seastack", &mut ocean_pois.sea_stacks);

    let lunar_island = Some(LunarIslandMeta {
        center_tile: lunar_center_tile,
        center: lunar_center,
        landing_shore_tile,
        landing_shore,
        celestial_altar_tile,
        celestial_altar,
        land_tile_count: lunar_count,
    });

    let digest_128 = compute_archipelago_digest(
        config,
        &map,
        spawn,
        &biome_counts,
        &landmarks,
        &roads,
        &sinkholes,
        lunar_island.as_ref(),
        &ocean_pois,
    );

    GeneratedWorld {
        map,
        spawn,
        biome_counts,
        landmarks,
        roads,
        sinkholes,
        lunar_island,
        ocean_pois,
        digest_128,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_grid::{PathFlags, PathStatus, Pathfinder};
    use crate::worldsim::is_ocean_tile;

    #[test]
    fn identical_seed_determinism() {
        let cfg = WorldGenConfig::forest(0x2026_0401, 96, 96);
        let a = generate_world(&cfg);
        let b = generate_world(&cfg);

        assert_eq!(a.digest_128, b.digest_128);
        assert_eq!(a.spawn, b.spawn);
        assert_eq!(a.map.tiles(), b.map.tiles());
        assert_eq!(a.biome_counts, b.biome_counts);
        assert_eq!(a.landmarks, b.landmarks);
        assert_eq!(a.roads, b.roads);
    }

    #[test]
    fn distinct_seed_variance() {
        let w1 = WorldGenConfig::forest(101, 96, 96).generate();
        let w2 = WorldGenConfig::forest(202, 96, 96).generate();
        let w3 = WorldGenConfig::forest(303, 96, 96).generate();

        assert_ne!(w1.digest_128, w2.digest_128);
        assert_ne!(w2.digest_128, w3.digest_128);
        assert_ne!(w1.digest_128, w3.digest_128);
        assert_ne!(w1.map.tiles(), w2.map.tiles());
        assert_ne!(w1.landmarks, w2.landmarks);

        // Verify meaningful tile divergence (>15% of map differs across seeds).
        let diff_tiles = w1
            .map
            .tiles()
            .iter()
            .zip(w2.map.tiles().iter())
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            diff_tiles * 100 / w1.map.tiles().len() >= 15,
            "expected >=15% tile divergence between distinct seeds, got {diff_tiles}"
        );
    }

    #[test]
    fn biome_hub_reachability_via_pathfinder() {
        for seed in [7u64, 42, 1337, 99_999] {
            let world = WorldGenConfig::forest(seed, 96, 96).generate();
            let hubs = world.biome_hubs();
            assert!(
                hubs.len() >= BiomeKind::surface_land_biomes().len(),
                "seed {seed}: expected all 7 surface biome hubs, got {}",
                hubs.len()
            );

            // Verify every single surface biome is represented in biome_counts.
            for &biome in BiomeKind::surface_land_biomes() {
                assert!(
                    world.biome_counts.get(&biome).copied().unwrap_or(0) > 0,
                    "seed {seed}: missing surface biome {biome:?}"
                );
            }
            assert!(
                world.biome_counts.get(&BiomeKind::Ocean).copied().unwrap_or(0) > 0,
                "seed {seed}: missing surrounding ocean"
            );

            let mut pf = Pathfinder::new();
            let land_only = PathFlags { allow_water: false, ignore_walls: false };

            for (biome, hub_pos) in &hubs {
                assert!(
                    world.map.is_passable_at_point(hub_pos.0, 0.0, hub_pos.1, false, true),
                    "seed {seed}: hub {biome:?} at {hub_pos:?} is not passable land"
                );
                let handle = pf.submit_search(&world.map, world.spawn, *hub_pos, land_only);
                assert_eq!(
                    pf.get_search_status(handle),
                    Some(PathStatus::Found),
                    "seed {seed}: Pathfinder failed to reach {biome:?} hub {hub_pos:?} from spawn {:?}",
                    world.spawn
                );
                let path = pf.get_search_result(handle).expect("found path must have waypoints");
                assert!(!path.is_empty());
            }
        }
    }

    #[test]
    fn zero_spawn_in_ocean_across_many_seeds() {
        for seed in 0..40u64 {
            let world = WorldGenConfig::forest(seed.wrapping_mul(0x9E37_79B9) ^ 0x55AA, 64, 64)
                .generate();
            let (sx, sz) = world.spawn;
            assert!(
                world.map.is_passable_at_point(sx, 0.0, sz, false, true),
                "seed {seed}: spawn ({sx}, {sz}) must be passable land"
            );
            assert!(
                !world.map.is_ocean_tile_at_point(sx, 0.0, sz),
                "seed {seed}: spawn ({sx}, {sz}) landed in ocean"
            );
            assert!(
                world.map.can_deploy_at_point(sx, sz, DEFAULT_TILE_SCALE),
                "seed {seed}: spawn clearing lacks full 1-tile land perimeter"
            );

            // Outer border must be non-land (IMPASSABLE/Ocean) all the way around.
            let (w, h) = world.map.get_size();
            for tx in 0..w as i32 {
                assert!(!is_land_tile(world.map.get_tile(tx, 0)));
                assert!(!is_land_tile(world.map.get_tile(tx, h as i32 - 1)));
            }
            for ty in 0..h as i32 {
                assert!(!is_land_tile(world.map.get_tile(0, ty)));
                assert!(!is_land_tile(world.map.get_tile(w as i32 - 1, ty)));
            }
        }
    }

    #[test]
    fn forest_continent_roads_ocean_and_landmarks_valid() {
        let world = WorldGenConfig::forest(2026, 96, 96).generate();
        let (w, h) = world.map.get_size();
        let total_tiles: usize = world.biome_counts.values().sum();
        assert_eq!(total_tiles, (w * h) as usize);

        // Must include IMPASSABLE, all 5 official ocean bathymetry rings, ROAD, and DIRT tiles.
        let tiles = world.map.tiles();
        assert!(tiles.contains(&ground::IMPASSABLE));
        assert!(tiles.contains(&ground::OCEAN_COASTAL_SHORE));
        assert!(tiles.contains(&ground::OCEAN_COASTAL));
        assert!(tiles.contains(&ground::OCEAN_SWELL));
        assert!(tiles.contains(&ground::OCEAN_ROUGH));
        assert!(tiles.contains(&ground::OCEAN_HAZARDOUS));
        assert!(tiles.contains(&ground::ROAD));
        assert!(tiles.contains(&ground::DIRT));

        // Road network must connect hubs strictly over walkable land.
        assert!(!world.roads.is_empty());
        for road in &world.roads {
            assert!(road.tile_id == ground::ROAD || road.tile_id == ground::DIRT);
            assert!(!road.tiles.is_empty());
            assert_eq!(road.tiles.len(), road.waypoints.len());
            for &(tx, ty) in &road.tiles {
                assert!(is_land_tile(world.map.get_tile(tx as i32, ty as i32)));
            }
        }

        // All 11 iconic DST surface prefabs present and strictly on passable land.
        for prefab in [
            "evergreen",
            "sapling",
            "grass",
            "berrybush",
            "flint",
            "rock1",
            "rock2",
            "spiderden",
            "pighouse",
            "cave_entrance",
            "multiplayer_portal",
        ] {
            assert!(
                world.landmark_count(prefab) >= 1,
                "expected at least one `{prefab}` landmark"
            );
        }
        assert_eq!(world.landmark_count("multiplayer_portal"), 1);
        for lm in &world.landmarks {
            assert!(
                world.map.is_passable_at_point(lm.x, 0.0, lm.z, false, true),
                "landmark {} at ({}, {}) is not on passable land",
                lm.prefab,
                lm.x,
                lm.z
            );
        }
    }

    #[test]
    fn official_tile_id_parity_against_dst_ground_ids() {
        let entries = official_tile_entries();
        assert_eq!(entries.len(), 76, "official DST GROUND table has exactly 76 entries");

        // Spot-check all core surface, cave, noise, wall, and ocean IDs + GROUND alias.
        let map: BTreeMap<&str, u16> = entries.iter().copied().collect();
        assert_eq!(map.len(), 76, "duplicate tile name in official_tile_entries()");
        assert_eq!(map["IMPASSABLE"], GROUND::IMPASSABLE);
        assert_eq!(GROUND::IMPASSABLE, 1);
        assert_eq!(GROUND::ROAD, 2);
        assert_eq!(GROUND::ROCKY, 3);
        assert_eq!(GROUND::DIRT, 4);
        assert_eq!(GROUND::SAVANNA, 5);
        assert_eq!(GROUND::GRASS, 6);
        assert_eq!(GROUND::FOREST, 7);
        assert_eq!(GROUND::MARSH, 8);
        assert_eq!(GROUND::CAVE, 13);
        assert_eq!(GROUND::FUNGUS, 14);
        assert_eq!(GROUND::SINKHOLE, 15);
        assert_eq!(GROUND::UNDERROCK, 16);
        assert_eq!(GROUND::MUD, 17);
        assert_eq!(GROUND::BRICK, 18);
        assert_eq!(GROUND::TILES, 20);
        assert_eq!(GROUND::TRIM, 22);
        assert_eq!(GROUND::FUNGUSRED, 24);
        assert_eq!(GROUND::FUNGUSGREEN, 25);
        assert_eq!(GROUND::DECIDUOUS, 30);
        assert_eq!(GROUND::DESERT_DIRT, 31);
        assert_eq!(GROUND::PEBBLEBEACH, 42);
        assert_eq!(GROUND::METEOR, 43);
        assert_eq!(GROUND::ARCHIVE, 45);
        assert_eq!(GROUND::FUNGUSMOON, 46);
        assert_eq!(GROUND::FARMING_SOIL, 47);
        assert_eq!(GROUND::FUNGUSMOON_NOISE, 120);
        assert_eq!(GROUND::UNDERGROUND, 128);
        assert_eq!(GROUND::WALL_ROCKY, 151);
        assert_eq!(GROUND::WALL_STONEEYE_GLOW, 163);
        assert_eq!(GROUND::FAKE_GROUND, 200);
        assert_eq!(GROUND::OCEAN_COASTAL, 201);
        assert_eq!(GROUND::OCEAN_START, 201);
        assert_eq!(GROUND::OCEAN_COASTAL_SHORE, 202);
        assert_eq!(GROUND::OCEAN_SWELL, 203);
        assert_eq!(GROUND::OCEAN_ROUGH, 204);
        assert_eq!(GROUND::OCEAN_WATERLOG, 208);
        assert_eq!(GROUND::OCEAN_END, 247);
        assert_eq!(GROUND::INVALID, 65_535);

        // If the DST oracle JSON cache exists on disk, verify 100% exact key & value parity.
        let oracle_candidates = [
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../.cache/dst_oracle/world_tiles.json"),
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../../opendst/.cache/dst_oracle/world_tiles.json"),
        ];
        if let Some(oracle_path) = oracle_candidates.into_iter().find(|p| p.is_file()) {
            let raw = std::fs::read_to_string(&oracle_path).expect("read world_tiles.json");
            let parsed: serde_json::Value =
                serde_json::from_str(&raw).expect("parse world_tiles.json");
            let oracle_tiles = parsed["tiles"]
                .as_object()
                .expect("world_tiles.json must contain a `tiles` object");
            assert_eq!(
                entries.len(),
                oracle_tiles.len(),
                "official_tile_entries count mismatch vs {}",
                oracle_path.display()
            );
            for (name, expected_val) in oracle_tiles {
                let expected_id = expected_val
                    .as_u64()
                    .expect("tile ID must be integer") as u16;
                assert_eq!(
                    map.get(name.as_str()).copied(),
                    Some(expected_id),
                    "tile ID mismatch for `{name}`"
                );
            }
        }
    }

    #[test]
    fn caves_underground_generation_and_reachability() {
        let cfg = WorldGenConfig::caves(777, 96, 96);
        let caves = generate_world(&cfg);
        let caves_repeat = generate_world(&cfg);
        assert_eq!(caves.digest_128, caves_repeat.digest_128);
        assert_eq!(caves.map.tiles(), caves_repeat.map.tiles());

        let caves_other = WorldGenConfig::caves(778, 96, 96).generate();
        assert_ne!(caves.digest_128, caves_other.digest_128);

        // All 4 cave biomes present; zero surface Ocean tiles.
        for &biome in BiomeKind::cave_land_biomes() {
            assert!(
                caves.biome_counts.get(&biome).copied().unwrap_or(0) > 0,
                "missing cave biome {biome:?}"
            );
        }
        assert!(!caves.biome_counts.contains_key(&BiomeKind::Ocean));
        assert!(
            !caves.map.tiles().iter().any(|&t| is_ocean_tile(t)),
            "caves should not contain ocean water tiles"
        );
        assert!(caves.map.tiles().contains(&ground::IMPASSABLE));

        // Spawn must be passable Sinkhole land with cave_entrance landmark.
        assert!(caves.map.is_passable_at_point(caves.spawn.0, 0.0, caves.spawn.1, false, true));
        assert!(caves.landmark_count("cave_entrance") >= 1);

        // Every cave biome hub must be reachable from Sinkhole spawn via Pathfinder.
        let hubs = caves.biome_hubs();
        assert!(hubs.len() >= BiomeKind::cave_land_biomes().len());
        let mut pf = Pathfinder::new();
        let flags = PathFlags { allow_water: false, ignore_walls: false };
        for (biome, hub_pos) in &hubs {
            let handle = pf.submit_search(&caves.map, caves.spawn, *hub_pos, flags);
            assert_eq!(
                pf.get_search_status(handle),
                Some(PathStatus::Found),
                "Pathfinder failed to reach cave hub {biome:?} at {hub_pos:?} from {:?}",
                caves.spawn
            );
        }

        // All cave landmarks must lie on passable cavern floor.
        for lm in &caves.landmarks {
            assert!(
                caves.map.is_passable_at_point(lm.x, 0.0, lm.z, false, true),
                "cave landmark {} at ({}, {}) not on passable cavern floor",
                lm.prefab,
                lm.x,
                lm.z
            );
        }
    }

    #[test]
    fn caves_multi_seed_reachability_and_zero_impassable_spawn() {
        for seed in [0u64, 1, 42, 1337, 98_765, u64::MAX] {
            let caves = WorldGenConfig::caves(seed, 80, 80).generate();
            assert!(
                caves.map.is_passable_at_point(caves.spawn.0, 0.0, caves.spawn.1, false, true),
                "cave seed {seed}: spawn not passable"
            );
            assert!(
                caves.map.can_deploy_at_point(caves.spawn.0, caves.spawn.1, DEFAULT_TILE_SCALE),
                "cave seed {seed}: spawn lacks clear floor perimeter"
            );
            for &biome in BiomeKind::cave_land_biomes() {
                assert!(
                    caves.biome_counts.get(&biome).copied().unwrap_or(0) > 0,
                    "cave seed {seed}: missing biome {biome:?}"
                );
            }
            let mut pf = Pathfinder::new();
            let flags = PathFlags { allow_water: false, ignore_walls: false };
            for (biome, hub_pos) in caves.biome_hubs() {
                let h = pf.submit_search(&caves.map, caves.spawn, hub_pos, flags);
                assert_eq!(
                    pf.get_search_status(h),
                    Some(PathStatus::Found),
                    "cave seed {seed}: hub {biome:?} unreachable from spawn"
                );
            }
        }
    }

    #[test]
    fn non_square_small_and_large_maps_and_server_map_metadata() {
        let cases = [
            WorldGenConfig::forest(11, 32, 32),
            WorldGenConfig::forest(22, 128, 80),
            WorldGenConfig::forest(33, 80, 128),
            WorldGenConfig::forest(44, 160, 160),
            WorldGenConfig::caves(55, 112, 72),
        ];

        for cfg in cases {
            let world = generate_world(&cfg);
            assert_eq!(world.map.get_size(), (cfg.width, cfg.height));
            assert!(world.map.is_passable_at_point(world.spawn.0, 0.0, world.spawn.1, false, true));
            assert!(world.map.get_node_id_at_point(world.spawn.0, 0.0, world.spawn.1) >= 1);
            assert_eq!(world.map.get_nav_at_point(world.spawn.0, 0.0, world.spawn.1), 1);
            assert_eq!(world.map.tile_name(ground::GRASS), Some("GRASS"));
            assert_eq!(world.map.tile_name(ground::OCEAN_COASTAL), Some("OCEAN_COASTAL"));
            assert_eq!(world.map.tile_name(ground::SINKHOLE), Some("SINKHOLE"));

            let mut pf = Pathfinder::new().with_max_steps(65_536);
            let flags = PathFlags { allow_water: false, ignore_walls: false };
            for (biome, hub_pos) in world.biome_hubs() {
                let h = pf.submit_search(&world.map, world.spawn, hub_pos, flags);
                assert_eq!(
                    pf.get_search_status(h),
                    Some(PathStatus::Found),
                    "cfg {cfg:?}: hub {biome:?} unreachable"
                );
            }
        }
    }

    #[test]
    fn config_and_metadata_serde_roundtrip_and_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<WorldGenConfig>();
        assert_send_sync::<WorldGenPreset>();
        assert_send_sync::<BiomeKind>();
        assert_send_sync::<WorldLandmark>();
        assert_send_sync::<RoadSegment>();
        assert_send_sync::<GeneratedWorld>();

        let cfg = WorldGenConfig::forest(0xCAFE_BABE, 64, 64);
        let json = serde_json::to_string(&cfg).expect("serialize config");
        let parsed: WorldGenConfig = serde_json::from_str(&json).expect("deserialize config");
        assert_eq!(cfg, parsed);

        let world = generate_world(&parsed);
        let lm_json = serde_json::to_string(&world.landmarks).expect("serialize landmarks");
        let lm_back: Vec<WorldLandmark> =
            serde_json::from_str(&lm_json).expect("deserialize landmarks");
        assert_eq!(world.landmarks, lm_back);

        let rd_json = serde_json::to_string(&world.roads).expect("serialize roads");
        let rd_back: Vec<RoadSegment> = serde_json::from_str(&rd_json).expect("deserialize roads");
        assert_eq!(world.roads, rd_back);
    }

    #[test]
    fn spawn_clearing_and_12u_spiderden_exclusion_on_standard_and_compact_maps() {
        for &(seed, dim) in &[(42u64, 96u32), (1337, 64), (2026, 48), (77, 32), (99, 24)] {
            let world = WorldGenConfig::forest(seed, dim, dim).generate();
            let (sx, sz) = world.spawn;
            let (stx, sty) = world
                .map
                .world_to_tile(sx, sz)
                .expect("spawn must map to a valid tile");

            // Verify zero spiderden within 12.0 world units of spawn (even on compact 24x24 / 32x32 maps).
            for lm in &world.landmarks {
                if lm.prefab == "spiderden" {
                    let dist = ((lm.x - sx).powi(2) + (lm.z - sz).powi(2)).sqrt();
                    assert!(
                        dist >= HOSTILE_SPAWN_EXCLUSION_WORLD - 1e-4,
                        "seed={seed} dim={dim}: spiderden at ({}, {}) is only {dist}u from spawn ({sx}, {sz})",
                        lm.x,
                        lm.z
                    );
                }
            }

            // On standard maps (>= 48), verify guaranteed radius >= 6 Grasslands clearing
            // (all land tiles within r <= 6 are GRASS or connecting ROAD/DIRT).
            if dim >= 48 {
                let mut clearing_tiles = 0usize;
                for dy in -6..=6i32 {
                    for dx in -6..=6i32 {
                        if dx * dx + dy * dy > 36 {
                            continue;
                        }
                        let t = world.map.get_tile(stx as i32 + dx, sty as i32 + dy);
                        assert!(
                            t == ground::GRASS || t == ground::ROAD || t == ground::DIRT,
                            "seed={seed} dim={dim}: spawn clearing tile ({}, {}) has non-clearing tile {t}",
                            stx as i32 + dx,
                            sty as i32 + dy
                        );
                        clearing_tiles += 1;
                    }
                }
                assert_eq!(clearing_tiles, 113, "disk of radius 6 contains 113 lattice tiles");
            }
        }
    }

    #[test]
    fn road_merge_is_upgrade_only_and_main_trunks_widen_to_two_tiles() {
        let world = WorldGenConfig::forest(2026, 96, 96).generate();
        let spawn_tile = world
            .map
            .world_to_tile(world.spawn.0, world.spawn.1)
            .expect("valid spawn tile");

        let mut cobble_centerline_tiles = std::collections::HashSet::new();
        for road in &world.roads {
            if road.tile_id == ground::ROAD {
                for &(tx, ty) in &road.tiles {
                    if (tx, ty) == spawn_tile {
                        continue;
                    }
                    cobble_centerline_tiles.insert((tx, ty));
                    assert_eq!(
                        world.map.get_tile(tx as i32, ty as i32),
                        ground::ROAD,
                        "ROAD tile at ({tx}, {ty}) must never be downgraded to DIRT"
                    );
                }
            }
        }
        let total_road_tiles = world
            .map
            .tiles()
            .iter()
            .filter(|&&t| t == ground::ROAD)
            .count();
        assert!(
            total_road_tiles > cobble_centerline_tiles.len(),
            "main ROAD trunks should widen to 2 tiles (total={total_road_tiles}, centerline={})",
            cobble_centerline_tiles.len()
        );
    }

    #[test]
    fn deterministic_trig_matches_std_and_five_ring_bathymetry_is_monotonic() {
        for i in -360..=360 {
            let x = (i as f64) * 0.03141592653589793;
            assert!((det_sin(x) - x.sin()).abs() < 1e-13, "det_sin mismatch at {x}");
            assert!((det_cos(x) - x.cos()).abs() < 1e-13, "det_cos mismatch at {x}");
        }
        for &(y, x) in &[
            (0.0, 1.0),
            (1.0, 0.0),
            (0.0, -1.0),
            (-1.0, 0.0),
            (1.0, 1.0),
            (1.0, -1.0),
            (-1.0, 1.0),
            (-1.0, -1.0),
            (0.3, 1.7),
            (-2.5, 0.4),
            (3.1, -0.2),
            (-0.1, -4.2),
        ] {
            assert!(
                (det_atan2(y, x) - y.atan2(x)).abs() < 1e-13,
                "det_atan2 mismatch at ({y}, {x})"
            );
        }

        // Verify all 5 official ocean rings are emitted on 128x128 default continent.
        let world = WorldGenConfig::forest(42, 128, 128).generate();
        let tiles = world.map.tiles();
        for ring in [
            ground::OCEAN_COASTAL_SHORE,
            ground::OCEAN_COASTAL,
            ground::OCEAN_SWELL,
            ground::OCEAN_ROUGH,
            ground::OCEAN_HAZARDOUS,
        ] {
            assert!(
                tiles.contains(&ring),
                "128x128 continent missing ocean bathymetry ring tile {ring}"
            );
        }
    }

    #[test]
    fn existing_forest_and_caves_seed_1337_digest_regression() {
        let forest = WorldGenConfig::forest(1337, 128, 128).generate();
        let caves = WorldGenConfig::caves(1337, 128, 128).generate();
        assert_eq!(
            format!("{:032x}", forest.digest_128),
            "9d4a7a00729a100ed0ddb0a94595767a",
            "ForestContinent seed 1337 digest regressed"
        );
        assert_eq!(
            format!("{:032x}", caves.digest_128),
            "a58141954a626846abde57c131e35c73",
            "CavesUnderground seed 1337 digest regressed"
        );
        assert!(forest.sinkholes.is_empty());
        assert!(forest.lunar_island.is_none());
        assert!(caves.sinkholes.is_empty());
        assert!(caves.lunar_island.is_none());
    }

    #[test]
    fn full_dst_archipelago_100_seed_fuzz_and_connectivity() {
        let land_only = PathFlags { allow_water: false, ignore_walls: false };
        let with_boat = PathFlags { allow_water: true, ignore_walls: false };

        let mut total_sinkholes = 0usize;
        let mut total_lunar_tiles = 0usize;
        let mut total_kelp = 0usize;
        let mut total_salt = 0usize;
        let mut total_stacks = 0usize;
        let mut total_moonglass = 0usize;
        let mut total_fissures = 0usize;
        let mut total_driftwood = 0usize;

        for seed in 0..100u64 {
            let s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD570_A9C4;
            let cfg = WorldGenConfig::archipelago(s, 160, 160);
            let world = generate_world(&cfg);

            // Determinism check on every 10th seed (keeps release fuzz fast).
            if seed % 10 == 0 {
                let repeat = generate_world(&cfg);
                assert_eq!(world.digest_128, repeat.digest_128, "seed {seed}: nondeterministic digest");
                assert_eq!(world.spawn, repeat.spawn);
                assert_eq!(world.sinkholes, repeat.sinkholes);
                assert_eq!(world.lunar_island, repeat.lunar_island);
                assert_eq!(world.ocean_pois, repeat.ocean_pois);
            }

            let (w, h) = world.map.get_size();
            assert_eq!((w, h), (160, 160));
            let tile_sum: usize = world.biome_counts.values().sum();
            assert_eq!(tile_sum, (w * h) as usize, "seed {seed}: biome count sum mismatch");

            // All 7 classic mainland biomes + LunarIsland + all 4 ocean tiers present.
            for &b in BiomeKind::surface_land_biomes() {
                assert!(
                    world.biome_counts.get(&b).copied().unwrap_or(0) > 0,
                    "seed {seed}: missing mainland biome {b:?}"
                );
            }
            assert!(
                world.biome_counts.get(&BiomeKind::LunarIsland).copied().unwrap_or(0) >= 80,
                "seed {seed}: Lunar Island too small"
            );
            for &ob in BiomeKind::ocean_biomes() {
                assert!(
                    world.biome_counts.get(&ob).copied().unwrap_or(0) > 0,
                    "seed {seed}: missing ocean biome tier {ob:?}"
                );
            }

            let tiles = world.map.tiles();
            for required_tile in [
                ground::OCEAN_COASTAL_SHORE,
                ground::OCEAN_COASTAL,
                ground::OCEAN_SWELL,
                ground::OCEAN_ROUGH,
                ground::OCEAN_HAZARDOUS,
                ground::PEBBLEBEACH,
                ground::METEOR,
                ground::SHELLBEACH,
            ] {
                assert!(
                    tiles.contains(&required_tile),
                    "seed {seed}: missing required DST tile {required_tile}"
                );
            }

            // Spawn must be passable mainland.
            assert!(
                world.map.is_passable_at_point(world.spawn.0, 0.0, world.spawn.1, false, true),
                "seed {seed}: spawn not passable land"
            );
            assert!(!world.map.is_ocean_tile_at_point(world.spawn.0, 0.0, world.spawn.1));

            // 2-3 paired cave sinkholes strictly on passable mainland.
            assert!(
                (2..=3).contains(&world.sinkholes.len()),
                "seed {seed}: expected 2-3 cave sinkholes, got {}",
                world.sinkholes.len()
            );
            for sh in &world.sinkholes {
                assert!(world.map.is_passable_at_point(sh.x, 0.0, sh.z, false, true));
                assert_eq!(sh.target_shard_id, 1);
            }
            total_sinkholes += world.sinkholes.len();

            // Lunar Island metadata + POIs strictly valid.
            let lunar = world.lunar_island.as_ref().expect("missing Lunar Island metadata");
            assert!(world.map.is_passable_at_point(
                lunar.landing_shore.0,
                0.0,
                lunar.landing_shore.1,
                false,
                true
            ));
            assert!(world.map.is_passable_at_point(
                lunar.celestial_altar.0,
                0.0,
                lunar.celestial_altar.1,
                false,
                true
            ));
            assert_eq!(
                world.map.get_tile(lunar.landing_shore_tile.0 as i32, lunar.landing_shore_tile.1 as i32),
                ground::PEBBLEBEACH
            );
            assert_eq!(
                world.map.get_tile(lunar.celestial_altar_tile.0 as i32, lunar.celestial_altar_tile.1 as i32),
                ground::METEOR
            );
            total_lunar_tiles += lunar.land_tile_count;

            assert!(!world.ocean_pois.moon_glass.is_empty());
            assert!(!world.ocean_pois.lunar_fissures.is_empty());
            assert!(!world.ocean_pois.bullkelp_beds.is_empty());
            assert!(!world.ocean_pois.salt_formations.is_empty());
            assert!(!world.ocean_pois.sea_stacks.is_empty());
            assert!(!world.ocean_pois.driftwood.is_empty());
            total_moonglass += world.ocean_pois.moon_glass.len();
            total_fissures += world.ocean_pois.lunar_fissures.len();
            total_kelp += world.ocean_pois.bullkelp_beds.len();
            total_salt += world.ocean_pois.salt_formations.len();
            total_stacks += world.ocean_pois.sea_stacks.len();
            total_driftwood += world.ocean_pois.driftwood.len();

            for &(x, z) in &world.ocean_pois.bullkelp_beds {
                assert!(world.map.is_ocean_tile_at_point(x, 0.0, z), "seed {seed}: kelp not in ocean");
            }
            for &(x, z) in &world.ocean_pois.salt_formations {
                assert!(world.map.is_ocean_tile_at_point(x, 0.0, z), "seed {seed}: salt not in ocean");
            }
            for &(x, z) in &world.ocean_pois.sea_stacks {
                assert!(world.map.is_ocean_tile_at_point(x, 0.0, z), "seed {seed}: seastack not in ocean");
            }
            for &(x, z) in &world.ocean_pois.moon_glass {
                assert!(!world.map.is_ocean_tile_at_point(x, 0.0, z), "seed {seed}: moon glass in ocean");
            }

            // Pathfinder checks:
            // 1) All mainland hubs reachable on foot.
            // 2) Lunar Island NOT reachable on foot (requires a Boat!).
            // 3) Lunar landing shore <-> Celestial Altar reachable on foot.
            // 4) Spawn -> Lunar landing shore reachable with allow_water=true.
            let mut pf = Pathfinder::new().with_max_steps(65_536);
            for (biome, hub_pos) in world.biome_hubs() {
                let handle = pf.submit_search(&world.map, world.spawn, hub_pos, land_only);
                assert_eq!(
                    pf.get_search_status(handle),
                    Some(PathStatus::Found),
                    "seed {seed}: mainland hub {biome:?} unreachable"
                );
            }
            let h_lunar_walk = pf.submit_search(&world.map, world.spawn, lunar.landing_shore, land_only);
            assert_ne!(
                pf.get_search_status(h_lunar_walk),
                Some(PathStatus::Found),
                "seed {seed}: Lunar Island must be separated by navigable ocean!"
            );
            let h_lunar_internal =
                pf.submit_search(&world.map, lunar.landing_shore, lunar.celestial_altar, land_only);
            assert_eq!(
                pf.get_search_status(h_lunar_internal),
                Some(PathStatus::Found),
                "seed {seed}: Lunar landing shore cannot reach Celestial Altar"
            );
            let h_lunar_boat =
                pf.submit_search(&world.map, world.spawn, lunar.landing_shore, with_boat);
            assert_eq!(
                pf.get_search_status(h_lunar_boat),
                Some(PathStatus::Found),
                "seed {seed}: Boat route from spawn to Lunar landing shore failed"
            );
        }

        println!(
            "ARCHIPELAGO_100_SEED_STATS sinkholes={total_sinkholes} lunar_tiles={total_lunar_tiles} moonglass={total_moonglass} fissures={total_fissures} kelp={total_kelp} salt={total_salt} seastacks={total_stacks} driftwood={total_driftwood}"
        );
    }
}
