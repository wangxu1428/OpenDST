//! Pure-Rust Vulkan/wgpu-ready Multi-Biome Minimap, Fog-of-War, and BILD/ANIM Frame Clock.
//!
//! Emits [`HudVertex`] NDC triangle lists directly compatible with [`crate::hud`]'s existing
//! UI pipeline (zero extra GPU pipelines required), paired with a complete 76-entry official
//! DST `GROUND` / `WORLD_TILES` color palette, deterministic packed-bitset fog-of-war, and a
//! deterministic multi-frame BILD/ANIM clip clock.

use std::fmt;

use opendst_formats::anim::{AnimClip, BuildSymbol, BuildSymbolFrame};
use opendst_world::ServerMap;
use serde::{Deserialize, Serialize};

use crate::hud::HudVertex;

// ============================================================================
// 1. Complete Official DST 76-Tile GROUND / WORLD_TILES Palette
// ============================================================================

/// Complete official Don't Starve Together 76-entry `GROUND` / `WORLD_TILES` numeric ID table
/// (mirroring `scripts/constants.lua`).
///
/// Re-exports shared tile IDs from [`opendst_world::worldsim::world_tiles`] as the single source
/// of truth while completing the verified 76-entry palette table.
pub mod ground_tiles {
    pub use opendst_world::worldsim::world_tiles::{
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

    /// All 76 official DST `GROUND` / `WORLD_TILES` constant `(name, id)` pairs.
    pub const ALL_76: [(&str, u16); 76] = [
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
    ];
}

/// Map any official DST `GROUND` / `WORLD_TILES` ID to a visually readable RGBA color
/// (`[r, g, b, a]` in `0.0..=1.0`) inspired by classic Don't Starve Together map aesthetics.
pub fn tile_minimap_rgba(tile_id: u16) -> [f32; 4] {
    use ground_tiles as gt;
    match tile_id {
        // Void / impassable / invalid
        gt::IMPASSABLE => [0.07, 0.08, 0.10, 1.0],
        gt::INVALID => [0.04, 0.04, 0.06, 1.0],
        gt::UNDERGROUND => [0.09, 0.08, 0.11, 1.0],
        gt::FAKE_GROUND => [0.16, 0.17, 0.18, 1.0],

        // Classic surface biomes
        gt::ROAD => [0.76, 0.66, 0.48, 1.0],
        gt::ROCKY => [0.46, 0.45, 0.43, 1.0],
        gt::DIRT => [0.56, 0.44, 0.31, 1.0],
        gt::SAVANNA => [0.78, 0.68, 0.30, 1.0],
        gt::GRASS => [0.42, 0.59, 0.27, 1.0],
        gt::FOREST => [0.19, 0.35, 0.18, 1.0],
        gt::MARSH => [0.35, 0.28, 0.39, 1.0],
        gt::WEB => [0.72, 0.72, 0.75, 1.0],
        gt::DECIDUOUS => [0.66, 0.41, 0.19, 1.0],
        gt::DESERT_DIRT => [0.72, 0.56, 0.37, 1.0],
        gt::PEBBLEBEACH => [0.67, 0.65, 0.57, 1.0],
        gt::METEOR => [0.52, 0.56, 0.60, 1.0],
        gt::SHELLBEACH => [0.77, 0.72, 0.59, 1.0],
        gt::FARMING_SOIL => [0.36, 0.25, 0.16, 1.0],

        // Crafted / player-placed turfs
        gt::WOODFLOOR => [0.58, 0.40, 0.22, 1.0],
        gt::CARPET => [0.55, 0.21, 0.29, 1.0],
        gt::CHECKER => [0.68, 0.64, 0.58, 1.0],
        gt::SCALE => [0.38, 0.47, 0.34, 1.0],

        // Caves, fungal forests & ancient ruins
        gt::CAVE => [0.32, 0.31, 0.34, 1.0],
        gt::FUNGUS => [0.24, 0.40, 0.52, 1.0],
        gt::SINKHOLE => [0.33, 0.45, 0.24, 1.0],
        gt::UNDERROCK => [0.25, 0.25, 0.28, 1.0],
        gt::MUD => [0.38, 0.30, 0.22, 1.0],
        gt::BRICK => [0.47, 0.38, 0.27, 1.0],
        gt::BRICK_GLOW => [0.64, 0.53, 0.34, 1.0],
        gt::TILES => [0.43, 0.37, 0.30, 1.0],
        gt::TILES_GLOW => [0.61, 0.52, 0.38, 1.0],
        gt::TRIM => [0.38, 0.33, 0.27, 1.0],
        gt::TRIM_GLOW => [0.56, 0.48, 0.35, 1.0],
        gt::FUNGUSRED => [0.56, 0.25, 0.24, 1.0],
        gt::FUNGUSGREEN => [0.25, 0.49, 0.34, 1.0],
        gt::ARCHIVE => [0.58, 0.55, 0.46, 1.0],
        gt::FUNGUSMOON => [0.35, 0.58, 0.62, 1.0],

        // Event realms (The Forge & The Gorge)
        gt::LAVAARENA_FLOOR => [0.48, 0.27, 0.20, 1.0],
        gt::LAVAARENA_TRIM => [0.35, 0.19, 0.16, 1.0],
        gt::QUAGMIRE_PEATFOREST => [0.26, 0.36, 0.25, 1.0],
        gt::QUAGMIRE_PARKFIELD => [0.48, 0.56, 0.31, 1.0],
        gt::QUAGMIRE_PARKSTONE => [0.58, 0.56, 0.50, 1.0],
        gt::QUAGMIRE_GATEWAY => [0.45, 0.47, 0.42, 1.0],
        gt::QUAGMIRE_SOIL => [0.42, 0.32, 0.21, 1.0],
        gt::QUAGMIRE_CITYSTONE => [0.62, 0.60, 0.55, 1.0],

        // Procedural noise transition turfs
        gt::FUNGUSMOON_NOISE => [0.31, 0.52, 0.57, 1.0],
        gt::METEORMINE_NOISE => [0.47, 0.51, 0.56, 1.0],
        gt::METEORCOAST_NOISE => [0.58, 0.61, 0.62, 1.0],
        gt::DIRT_NOISE => [0.53, 0.42, 0.29, 1.0],
        gt::ABYSS_NOISE => [0.12, 0.11, 0.15, 1.0],
        gt::GROUND_NOISE => [0.40, 0.48, 0.29, 1.0],
        gt::CAVE_NOISE => [0.29, 0.28, 0.32, 1.0],
        gt::FUNGUS_NOISE => [0.27, 0.41, 0.47, 1.0],

        // Cave / ruin perimeter walls
        gt::WALL_ROCKY => [0.29, 0.28, 0.27, 1.0],
        gt::WALL_DIRT => [0.36, 0.28, 0.20, 1.0],
        gt::WALL_MARSH => [0.24, 0.19, 0.28, 1.0],
        gt::WALL_CAVE => [0.21, 0.20, 0.23, 1.0],
        gt::WALL_FUNGUS => [0.18, 0.28, 0.36, 1.0],
        gt::WALL_SINKHOLE => [0.22, 0.30, 0.17, 1.0],
        gt::WALL_MUD => [0.25, 0.20, 0.15, 1.0],
        gt::WALL_TOP => [0.16, 0.16, 0.18, 1.0],
        gt::WALL_WOOD => [0.39, 0.27, 0.16, 1.0],
        gt::WALL_HUNESTONE => [0.34, 0.30, 0.25, 1.0],
        gt::WALL_HUNESTONE_GLOW => [0.52, 0.44, 0.30, 1.0],
        gt::WALL_STONEEYE => [0.31, 0.33, 0.36, 1.0],
        gt::WALL_STONEEYE_GLOW => [0.44, 0.56, 0.58, 1.0],

        // Ocean depths (progressive readability from shoals to hazardous abyss)
        gt::OCEAN_COASTAL_SHORE => [0.23, 0.47, 0.56, 1.0],
        gt::OCEAN_COASTAL => [0.16, 0.38, 0.49, 1.0],
        gt::OCEAN_SWELL => [0.11, 0.29, 0.42, 1.0],
        gt::OCEAN_ROUGH => [0.08, 0.21, 0.35, 1.0],
        gt::OCEAN_BRINEPOOL => [0.18, 0.45, 0.46, 1.0],
        gt::OCEAN_BRINEPOOL_SHORE => [0.27, 0.53, 0.52, 1.0],
        gt::OCEAN_HAZARDOUS => [0.06, 0.14, 0.24, 1.0],
        gt::OCEAN_WATERLOG => [0.14, 0.34, 0.33, 1.0],
        209..=gt::OCEAN_END => [0.07, 0.18, 0.30, 1.0],

        // Fallback for modded / unrecognized tile IDs
        _ => [0.28, 0.26, 0.29, 1.0],
    }
}

// ============================================================================
// 2. MinimapFogOfWar Bitset & Deterministic Serialization
// ============================================================================

const FOW_MAGIC: [u8; 4] = *b"DFOW";
const FOW_VERSION: u8 = 1;
const FOW_HEADER_BYTES: usize = 4 + 1 + 4 + 4; // magic + version + width + height

/// Error returned when deserializing a [`MinimapFogOfWar`] byte buffer fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FogDeserializeError {
    TooShort { actual: usize, min_expected: usize },
    InvalidMagic([u8; 4]),
    UnsupportedVersion(u8),
    DimensionsOverflow { width: u32, height: u32 },
    LengthMismatch { expected: usize, actual: usize },
}

impl fmt::Display for FogDeserializeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort { actual, min_expected } => {
                write!(f, "fog-of-war buffer too short: {actual} bytes (expected at least {min_expected})")
            }
            Self::InvalidMagic(m) => write!(f, "invalid fog-of-war magic header: {m:?}"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported fog-of-war version: {v}"),
            Self::DimensionsOverflow { width, height } => {
                write!(f, "fog-of-war dimensions overflow usize: {width}x{height}")
            }
            Self::LengthMismatch { expected, actual } => {
                write!(f, "fog-of-war byte length mismatch: expected {expected}, got {actual}")
            }
        }
    }
}

impl std::error::Error for FogDeserializeError {}

/// Packed bitset tracking explored minimap tiles with deterministic binary & serde serialization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MinimapFogOfWar {
    width: u32,
    height: u32,
    /// Row-major packed bits (`idx = ty * width + tx`, word = `idx / 64`, bit = `idx % 64`).
    bits: Vec<u64>,
    explored_count: usize,
}

impl<'de> Deserialize<'de> for MinimapFogOfWar {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct RawMinimapFogOfWar {
            width: u32,
            height: u32,
            bits: Vec<u64>,
            explored_count: usize,
        }

        let raw = RawMinimapFogOfWar::deserialize(deserializer)?;
        let total = (raw.width as usize)
            .checked_mul(raw.height as usize)
            .ok_or_else(|| {
                serde::de::Error::custom(format!(
                    "fog-of-war dimensions overflow usize: {}x{}",
                    raw.width, raw.height
                ))
            })?;
        let expected_words = total.div_ceil(64);
        if raw.bits.len() != expected_words {
            return Err(serde::de::Error::custom(format!(
                "fog-of-war bits length mismatch: expected {expected_words} words for {}x{}, got {}",
                raw.width,
                raw.height,
                raw.bits.len()
            )));
        }
        let rem_bits = total & 63;
        if rem_bits != 0 {
            if let Some(&last) = raw.bits.last() {
                let valid_mask = (1u64 << rem_bits) - 1;
                if (last & !valid_mask) != 0 {
                    return Err(serde::de::Error::custom(
                        "fog-of-war trailing unused bits must be zero",
                    ));
                }
            }
        }
        let actual_explored: usize = raw.bits.iter().map(|w| w.count_ones() as usize).sum();
        if raw.explored_count != actual_explored {
            return Err(serde::de::Error::custom(format!(
                "fog-of-war explored_count mismatch: header says {}, bitset has {actual_explored}",
                raw.explored_count
            )));
        }
        Ok(Self {
            width: raw.width,
            height: raw.height,
            bits: raw.bits,
            explored_count: actual_explored,
        })
    }
}

impl MinimapFogOfWar {
    /// Create a fully unexplored fog-of-war bitset for a `width x height` tile map.
    ///
    /// # Panics
    /// Panics if `width * height` overflows `usize`.
    pub fn new(width: u32, height: u32) -> Self {
        let total = (width as usize)
            .checked_mul(height as usize)
            .expect("MinimapFogOfWar dimensions overflow usize");
        let word_count = total.div_ceil(64);
        Self {
            width,
            height,
            bits: vec![0u64; word_count],
            explored_count: 0,
        }
    }

    /// Create an unexplored fog-of-war bitset matching the dimensions of `map`.
    pub fn for_map(map: &ServerMap) -> Self {
        let (w, h) = map.get_size();
        Self::new(w, h)
    }

    #[inline]
    pub fn width(&self) -> u32 {
        self.width
    }

    #[inline]
    pub fn height(&self) -> u32 {
        self.height
    }

    #[inline]
    pub fn total_tiles(&self) -> usize {
        (self.width as usize)
            .checked_mul(self.height as usize)
            .unwrap_or(0)
    }

    #[inline]
    pub fn explored_count(&self) -> usize {
        self.explored_count
    }

    /// Fraction of map tiles currently explored in `[0.0, 1.0]`. Returns `0.0` for empty maps.
    pub fn explored_ratio(&self) -> f32 {
        let total = self.total_tiles();
        if total == 0 {
            return 0.0;
        }
        (self.explored_count as f32 / total as f32).clamp(0.0, 1.0)
    }

    #[inline]
    fn tile_index(&self, tile_x: u32, tile_y: u32) -> Option<usize> {
        if tile_x >= self.width || tile_y >= self.height {
            return None;
        }
        (tile_y as usize)
            .checked_mul(self.width as usize)?
            .checked_add(tile_x as usize)
    }

    /// Returns `true` if tile `(tile_x, tile_y)` is within bounds and explored.
    #[inline]
    pub fn is_explored(&self, tile_x: u32, tile_y: u32) -> bool {
        let Some(idx) = self.tile_index(tile_x, tile_y) else {
            return false;
        };
        self.bits
            .get(idx >> 6)
            .is_some_and(|&word| (word & (1u64 << (idx & 63))) != 0)
    }

    /// Mark a single tile explored. Returns `true` if the tile transitioned from hidden to explored.
    #[inline]
    pub fn set_explored(&mut self, tile_x: u32, tile_y: u32) -> bool {
        let Some(idx) = self.tile_index(tile_x, tile_y) else {
            return false;
        };
        let Some(word) = self.bits.get_mut(idx >> 6) else {
            return false;
        };
        let mask = 1u64 << (idx & 63);
        if (*word & mask) == 0 {
            *word |= mask;
            self.explored_count += 1;
            true
        } else {
            false
        }
    }

    /// Reveal all tiles within Euclidean radius `radius` (in tiles) around `(tile_x, tile_y)`.
    ///
    /// Uses exact integer circle distance (`dx*dx + dy*dy <= r*r`) for cross-platform determinism.
    /// Returns the number of newly revealed tiles.
    pub fn reveal_radius(&mut self, tile_x: i32, tile_y: i32, radius: i32) -> usize {
        if self.width == 0 || self.height == 0 || radius < 0 {
            return 0;
        }
        let max_x = (self.width - 1) as i64;
        let max_y = (self.height - 1) as i64;
        let cx = tile_x as i64;
        let cy = tile_y as i64;
        let r = radius as i64;
        let r_sq = r * r;

        let x_start = (cx - r).max(0);
        let x_end = (cx + r).min(max_x);
        let y_start = (cy - r).max(0);
        let y_end = (cy + r).min(max_y);
        if x_start > x_end || y_start > y_end {
            return 0;
        }

        let mut newly_revealed = 0usize;
        for y in y_start..=y_end {
            let dy = y - cy;
            let dy_sq = dy * dy;
            for x in x_start..=x_end {
                let dx = x - cx;
                if dx * dx + dy_sq <= r_sq && self.set_explored(x as u32, y as u32) {
                    newly_revealed += 1;
                }
            }
        }
        newly_revealed
    }

    /// Convenience helper converting world `(world_x, world_z)` and world-unit radius into a
    /// tile-space [`Self::reveal_radius`] call using `map`'s scale and dimensions.
    pub fn reveal_world_radius(
        &mut self,
        map: &ServerMap,
        world_x: f32,
        world_z: f32,
        world_radius: f32,
    ) -> usize {
        if !world_x.is_finite() || !world_z.is_finite() || !world_radius.is_finite() || world_radius < 0.0 {
            return 0;
        }
        let (w, h) = map.get_size();
        let scale = map.tile_scale();
        if w == 0 || h == 0 || !scale.is_finite() || scale <= 0.0 {
            return 0;
        }
        let centre_x = (w as f32 - 1.0) * 0.5;
        let centre_z = (h as f32 - 1.0) * 0.5;
        let tx = (world_x / scale + centre_x).round() as i32;
        let ty = (world_z / scale + centre_z).round() as i32;
        let tile_radius = (world_radius / scale).ceil().max(0.0) as i32;
        self.reveal_radius(tx, ty, tile_radius)
    }

    /// Reveal every tile on the map (e.g., debug reveal / map scroll / spectator mode).
    pub fn reveal_all(&mut self) {
        let total = self.total_tiles();
        if total == 0 {
            return;
        }
        for word in &mut self.bits {
            *word = u64::MAX;
        }
        let rem = total & 63;
        if rem != 0 {
            if let Some(last) = self.bits.last_mut() {
                *last = (1u64 << rem) - 1;
            }
        }
        self.explored_count = total;
    }

    /// Reset all tiles to unexplored.
    pub fn clear(&mut self) {
        for word in &mut self.bits {
            *word = 0;
        }
        self.explored_count = 0;
    }

    /// Deterministic, compact, platform-independent binary serialization (`DFOW` v1 format).
    ///
    /// Layout:
    /// - `[0..4]`: magic `"DFOW"`
    /// - `[4]`: version `1u8`
    /// - `[5..9]`: `width` (`u32` little-endian)
    /// - `[9..13]`: `height` (`u32` little-endian)
    /// - `[13..]`: `ceil(width * height / 8)` packed bitset bytes (LSB-first per byte, trailing bits zeroed)
    pub fn to_bytes(&self) -> Vec<u8> {
        let total = self.total_tiles();
        let payload_bytes = total.div_ceil(8);
        let mut out = Vec::with_capacity(FOW_HEADER_BYTES + payload_bytes);
        out.extend_from_slice(&FOW_MAGIC);
        out.push(FOW_VERSION);
        out.extend_from_slice(&self.width.to_le_bytes());
        out.extend_from_slice(&self.height.to_le_bytes());

        let mut remaining_bytes = payload_bytes;
        for &word in &self.bits {
            if remaining_bytes == 0 {
                break;
            }
            let le = word.to_le_bytes();
            let take = remaining_bytes.min(8);
            out.extend_from_slice(&le[..take]);
            remaining_bytes -= take;
        }

        // Canonicalize unused trailing bits in the final byte to zero.
        let rem_bits = total & 7;
        if rem_bits != 0 {
            if let Some(last) = out.last_mut() {
                *last &= (1u8 << rem_bits) - 1;
            }
        }
        out
    }

    /// Deserialize from the deterministic `DFOW` v1 byte format produced by [`Self::to_bytes`].
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, FogDeserializeError> {
        if bytes.len() < FOW_HEADER_BYTES {
            return Err(FogDeserializeError::TooShort {
                actual: bytes.len(),
                min_expected: FOW_HEADER_BYTES,
            });
        }
        let magic: [u8; 4] = [bytes[0], bytes[1], bytes[2], bytes[3]];
        if magic != FOW_MAGIC {
            return Err(FogDeserializeError::InvalidMagic(magic));
        }
        let version = bytes[4];
        if version != FOW_VERSION {
            return Err(FogDeserializeError::UnsupportedVersion(version));
        }
        let width = u32::from_le_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]);
        let height = u32::from_le_bytes([bytes[9], bytes[10], bytes[11], bytes[12]]);
        let total = (width as usize)
            .checked_mul(height as usize)
            .ok_or(FogDeserializeError::DimensionsOverflow { width, height })?;
        let payload_bytes = total.div_ceil(8);
        let expected_len = FOW_HEADER_BYTES + payload_bytes;
        if bytes.len() != expected_len {
            return Err(FogDeserializeError::LengthMismatch {
                expected: expected_len,
                actual: bytes.len(),
            });
        }

        let payload = &bytes[FOW_HEADER_BYTES..];
        let word_count = total.div_ceil(64);
        let mut bits = vec![0u64; word_count];
        for (word_idx, chunk) in payload.chunks(8).enumerate() {
            let mut buf = [0u8; 8];
            buf[..chunk.len()].copy_from_slice(chunk);
            bits[word_idx] = u64::from_le_bytes(buf);
        }

        // Mask any trailing unused bits beyond `total` to enforce invariant integrity.
        let rem_bits = total & 63;
        if rem_bits != 0 {
            if let Some(last) = bits.last_mut() {
                *last &= (1u64 << rem_bits) - 1;
            }
        }

        let explored_count: usize = bits.iter().map(|w| w.count_ones() as usize).sum();
        Ok(Self {
            width,
            height,
            bits,
            explored_count,
        })
    }
}

// ============================================================================
// 3. Minimap Markers, Viewport Rect & NDC HudVertex Builder
// ============================================================================

/// Semantic category for a minimap entity/structure/POI icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MinimapMarkerKind {
    Player,
    PeerPlayer,
    Campfire,
    ScienceMachine,
    AlchemyEngine,
    Prestihatitator,
    Tent,
    IceBox,
    Abigail,
    Cookpot,
    SpiderDen,
    PigHouse,
    Boss,
    CaveEntrance,
}

impl MinimapMarkerKind {
    /// Distinct readable RGBA icon tint for each minimap marker category.
    pub fn color(self) -> [f32; 4] {
        match self {
            Self::Player => [1.00, 0.95, 0.52, 1.0],
            Self::PeerPlayer => [0.35, 0.88, 1.00, 1.0],
            Self::Campfire => [1.00, 0.56, 0.16, 1.0],
            Self::ScienceMachine => [0.92, 0.82, 0.34, 1.0],
            Self::AlchemyEngine => [0.32, 0.90, 1.00, 1.0],
            Self::Prestihatitator => [0.76, 0.42, 1.00, 1.0],
            Self::Tent => [0.90, 0.78, 0.62, 1.0],
            Self::IceBox => [0.58, 0.84, 0.98, 1.0],
            Self::Abigail => [0.88, 0.78, 1.00, 1.0],
            Self::Cookpot => [0.86, 0.34, 0.24, 1.0],
            Self::SpiderDen => [0.84, 0.78, 0.94, 1.0],
            Self::PigHouse => [0.92, 0.58, 0.54, 1.0],
            Self::Boss => [0.98, 0.16, 0.20, 1.0],
            Self::CaveEntrance => [0.40, 0.78, 0.74, 1.0],
        }
    }

    /// Relative icon half-size as a fraction of the minimap inner dimension.
    pub fn relative_size(self) -> f32 {
        match self {
            Self::Player => 0.032,
            Self::Boss => 0.036,
            Self::PeerPlayer | Self::Abigail => 0.028,
            Self::CaveEntrance | Self::AlchemyEngine | Self::Prestihatitator => 0.028,
            Self::Campfire | Self::ScienceMachine | Self::Tent | Self::IceBox | Self::Cookpot | Self::PigHouse => 0.024,
            Self::SpiderDen => 0.022,
        }
    }

    /// Whether this marker is drawn as a diamond (actors, bosses, cave entrances) vs outlined square (structures).
    pub fn is_diamond(self) -> bool {
        matches!(
            self,
            Self::Player | Self::PeerPlayer | Self::Abigail | Self::Boss | Self::CaveEntrance
        )
    }

    /// Whether this marker requires its underlying tile to be explored in fog-of-war to appear.
    pub fn requires_explored(self) -> bool {
        !matches!(self, Self::Player | Self::PeerPlayer | Self::Abigail)
    }
}

/// Positioned minimap icon marker in world coordinates `(world_x, world_z)`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MinimapMarker {
    pub kind: MinimapMarkerKind,
    pub world_x: f32,
    pub world_z: f32,
}

impl MinimapMarker {
    /// Construct a marker directly at world position `(world_x, world_z)`.
    pub fn new(kind: MinimapMarkerKind, world_x: f32, world_z: f32) -> Self {
        Self {
            kind,
            world_x,
            world_z,
        }
    }

    /// Construct a marker centered on tile `(tx, ty)` using `map`'s exact tile-to-world math.
    pub fn from_tile(kind: MinimapMarkerKind, map: &ServerMap, tx: u32, ty: u32) -> Self {
        let (world_x, world_z) = map.tile_to_world_center(tx, ty);
        Self {
            kind,
            world_x,
            world_z,
        }
    }
}

/// Minimap placement rectangle in Vulkan/wgpu NDC coordinates (`x` in `[-1, 1]` left-to-right,
/// `y` in `[-1, 1]` bottom-to-top, matching [`crate::hud::HudVertex`]).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MinimapRect {
    pub x_min: f32,
    pub y_min: f32,
    pub x_max: f32,
    pub y_max: f32,
}

impl MinimapRect {
    /// Construct a validated NDC rectangle (normalizes min/max order and clamps to `[-1.0, 1.0]`).
    pub fn from_ndc(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        let x0 = if x0.is_finite() { x0.clamp(-1.0, 1.0) } else { -1.0 };
        let x1 = if x1.is_finite() { x1.clamp(-1.0, 1.0) } else { 1.0 };
        let y0 = if y0.is_finite() { y0.clamp(-1.0, 1.0) } else { -1.0 };
        let y1 = if y1.is_finite() { y1.clamp(-1.0, 1.0) } else { 1.0 };
        Self {
            x_min: x0.min(x1),
            y_min: y0.min(y1),
            x_max: x0.max(x1),
            y_max: y0.max(y1),
        }
    }

    /// Construct an NDC rectangle from top-left pixel coordinates `(x, y, width, height)` inside a
    /// `(screen_width, screen_height)` viewport (matching `crate::hud` pixel layout).
    pub fn from_screen_pixels(
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        screen_width: u32,
        screen_height: u32,
    ) -> Self {
        let vw = screen_width.max(1) as f32;
        let vh = screen_height.max(1) as f32;
        let w = width.max(0.0);
        let h = height.max(0.0);
        let x_min = (x / vw) * 2.0 - 1.0;
        let x_max = ((x + w) / vw) * 2.0 - 1.0;
        let y_max = 1.0 - (y / vh) * 2.0;
        let y_min = 1.0 - ((y + h) / vh) * 2.0;
        Self::from_ndc(x_min, y_min, x_max, y_max)
    }

    /// Preset for a classic top-right square minimap panel in screen pixels.
    pub fn top_right(size_px: f32, margin_px: f32, screen_width: u32, screen_height: u32) -> Self {
        let x = (screen_width as f32 - size_px - margin_px).max(0.0);
        let y = margin_px.max(0.0);
        Self::from_screen_pixels(x, y, size_px, size_px, screen_width, screen_height)
    }

    #[inline]
    pub fn width(&self) -> f32 {
        (self.x_max - self.x_min).max(0.0)
    }

    #[inline]
    pub fn height(&self) -> f32 {
        (self.y_max - self.y_min).max(0.0)
    }

    #[inline]
    pub fn is_valid(&self) -> bool {
        self.x_min.is_finite()
            && self.x_max.is_finite()
            && self.y_min.is_finite()
            && self.y_max.is_finite()
            && self.x_max > self.x_min
            && self.y_max > self.y_min
    }
}

#[inline]
fn push_ndc_quad(out: &mut Vec<HudVertex>, x0: f32, y0: f32, x1: f32, y1: f32, color: [f32; 4]) {
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    // Matches `crate::hud::push_rect` CCW winding: [tl, bl, br, tl, br, tr] (+y up in NDC).
    let tl = HudVertex { pos: [x0, y1], color };
    let tr = HudVertex { pos: [x1, y1], color };
    let bl = HudVertex { pos: [x0, y0], color };
    let br = HudVertex { pos: [x1, y0], color };
    out.extend_from_slice(&[tl, bl, br, tl, br, tr]);
}

#[inline]
fn push_clipped_ndc_quad(
    out: &mut Vec<HudVertex>,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    clip: MinimapRect,
    color: [f32; 4],
) {
    let cx0 = x0.max(clip.x_min);
    let cx1 = x1.min(clip.x_max);
    let cy0 = y0.max(clip.y_min);
    let cy1 = y1.min(clip.y_max);
    push_ndc_quad(out, cx0, cy0, cx1, cy1, color);
}

/// Clip a convex polygon against a single axis-aligned half-plane via Sutherland-Hodgman.
#[inline]
fn clip_poly_half_plane<FIn, FInt>(
    input: &[[f32; 2]],
    output: &mut [[f32; 2]; 8],
    inside: FIn,
    intersect: FInt,
) -> usize
where
    FIn: Fn([f32; 2]) -> bool,
    FInt: Fn([f32; 2], [f32; 2]) -> [f32; 2],
{
    let n = input.len();
    if n == 0 {
        return 0;
    }
    let mut out_len = 0usize;
    let mut prev = input[n - 1];
    let mut prev_in = inside(prev);
    for &curr in input {
        let curr_in = inside(curr);
        if curr_in {
            if !prev_in && out_len < output.len() {
                output[out_len] = intersect(prev, curr);
                out_len += 1;
            }
            if out_len < output.len() {
                output[out_len] = curr;
                out_len += 1;
            }
        } else if prev_in && out_len < output.len() {
            output[out_len] = intersect(prev, curr);
            out_len += 1;
        }
        prev = curr;
        prev_in = curr_in;
    }
    out_len
}

#[inline]
fn push_clipped_ndc_diamond(
    out: &mut Vec<HudVertex>,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    clip: MinimapRect,
    color: [f32; 4],
) {
    if rx <= 0.0 || ry <= 0.0 || !clip.is_valid() {
        return;
    }
    // CCW diamond vertices: [top, left, bottom, right].
    let mut buf_a = [
        [cx, cy + ry],
        [cx - rx, cy],
        [cx, cy - ry],
        [cx + rx, cy],
        [0.0; 2],
        [0.0; 2],
        [0.0; 2],
        [0.0; 2],
    ];
    let mut buf_b = [[0.0_f32; 2]; 8];

    // 1. x >= clip.x_min
    let len = clip_poly_half_plane(
        &buf_a[..4],
        &mut buf_b,
        |p| p[0] >= clip.x_min,
        |a, b| {
            let t = (clip.x_min - a[0]) / (b[0] - a[0]);
            [clip.x_min, a[1] + t * (b[1] - a[1])]
        },
    );
    // 2. x <= clip.x_max
    let len = clip_poly_half_plane(
        &buf_b[..len],
        &mut buf_a,
        |p| p[0] <= clip.x_max,
        |a, b| {
            let t = (clip.x_max - a[0]) / (b[0] - a[0]);
            [clip.x_max, a[1] + t * (b[1] - a[1])]
        },
    );
    // 3. y >= clip.y_min
    let len = clip_poly_half_plane(
        &buf_a[..len],
        &mut buf_b,
        |p| p[1] >= clip.y_min,
        |a, b| {
            let t = (clip.y_min - a[1]) / (b[1] - a[1]);
            [(a[0] + t * (b[0] - a[0])).clamp(clip.x_min, clip.x_max), clip.y_min]
        },
    );
    // 4. y <= clip.y_max
    let len = clip_poly_half_plane(
        &buf_b[..len],
        &mut buf_a,
        |p| p[1] <= clip.y_max,
        |a, b| {
            let t = (clip.y_max - a[1]) / (b[1] - a[1]);
            [(a[0] + t * (b[0] - a[0])).clamp(clip.x_min, clip.x_max), clip.y_max]
        },
    );

    if len < 3 {
        return;
    }

    // Fan-triangulate the resulting convex CCW polygon.
    let v0 = HudVertex { pos: buf_a[0], color };
    for i in 1..(len - 1) {
        out.push(v0);
        out.push(HudVertex { pos: buf_a[i], color });
        out.push(HudVertex { pos: buf_a[i + 1], color });
    }
}

/// Build Vulkan/wgpu-ready [`HudVertex`] NDC triangles for the multi-biome minimap, fog-of-war
/// backdrop, parchment frame, and entity/POI markers.
///
/// - Automatically centers on the first [`MinimapMarkerKind::Player`] marker when present, or the
///   map center otherwise.
/// - Adjacent explored tiles on the same row sharing an identical palette color are run-length
///   merged into a single quad for low vertex counts on full DST maps.
/// - Every emitted vertex is strictly bounded within `viewport_rect`.
pub fn build_minimap_vertices(
    map: &ServerMap,
    fog: &MinimapFogOfWar,
    markers: &[MinimapMarker],
    viewport_rect: MinimapRect,
    zoom: f32,
) -> Vec<HudVertex> {
    let (map_w, map_h) = map.get_size();
    let centre_x = (map_w as f32 - 1.0) * 0.5;
    let centre_z = (map_h as f32 - 1.0) * 0.5;
    let scale = map.tile_scale();

    let focus = markers
        .iter()
        .find(|m| m.kind == MinimapMarkerKind::Player && m.world_x.is_finite() && m.world_z.is_finite())
        .filter(|_| map_w > 0 && map_h > 0 && scale.is_finite() && scale > 0.0)
        .map(|p| (p.world_x / scale + centre_x, p.world_z / scale + centre_z))
        .unwrap_or((centre_x, centre_z));

    build_minimap_vertices_centered(map, fog, markers, viewport_rect, zoom, focus)
}

/// Lower-level variant of [`build_minimap_vertices`] accepting an explicit `focus_tile` `(tx, ty)`
/// center for manual minimap panning.
pub fn build_minimap_vertices_centered(
    map: &ServerMap,
    fog: &MinimapFogOfWar,
    markers: &[MinimapMarker],
    viewport_rect: MinimapRect,
    zoom: f32,
    focus_tile: (f32, f32),
) -> Vec<HudVertex> {
    let rect = MinimapRect::from_ndc(
        viewport_rect.x_min,
        viewport_rect.y_min,
        viewport_rect.x_max,
        viewport_rect.y_max,
    );
    if !rect.is_valid() {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(512);

    // 1. Unexplored fog-of-war parchment/obsidian backdrop + hairline gold border.
    let backdrop_color = [0.05, 0.055, 0.075, 0.92];
    let border_color = [0.78, 0.68, 0.44, 0.90];
    push_ndc_quad(&mut out, rect.x_min, rect.y_min, rect.x_max, rect.y_max, backdrop_color);

    let bx = (rect.width() * 0.015).clamp(0.002, rect.width() * 0.1);
    let by = (rect.height() * 0.015).clamp(0.002, rect.height() * 0.1);
    push_ndc_quad(&mut out, rect.x_min, rect.y_max - by, rect.x_max, rect.y_max, border_color);
    push_ndc_quad(&mut out, rect.x_min, rect.y_min, rect.x_max, rect.y_min + by, border_color);
    push_ndc_quad(&mut out, rect.x_min, rect.y_min, rect.x_min + bx, rect.y_max, border_color);
    push_ndc_quad(&mut out, rect.x_max - bx, rect.y_min, rect.x_max, rect.y_max, border_color);

    let inner = MinimapRect {
        x_min: rect.x_min + bx,
        y_min: rect.y_min + by,
        x_max: rect.x_max - bx,
        y_max: rect.y_max - by,
    };
    if !inner.is_valid() {
        return out;
    }

    let (map_w, map_h) = map.get_size();
    if map_w == 0 || map_h == 0 {
        return out;
    }

    let safe_zoom = if zoom.is_finite() && zoom > 0.0 {
        zoom.clamp(0.25, 32.0)
    } else {
        1.0
    };
    let focus_x = if focus_tile.0.is_finite() {
        focus_tile.0
    } else {
        (map_w as f32 - 1.0) * 0.5
    };
    let focus_y = if focus_tile.1.is_finite() {
        focus_tile.1
    } else {
        (map_h as f32 - 1.0) * 0.5
    };

    let visible_span = (map_w.max(map_h) as f32) / safe_zoom;
    let half_span = visible_span * 0.5;
    let inner_w = inner.width();
    let inner_h = inner.height();
    let tile_ndc_w = inner_w / visible_span;
    let tile_ndc_h = inner_h / visible_span;
    let center_ndc_x = (inner.x_min + inner.x_max) * 0.5;
    let center_ndc_y = (inner.y_min + inner.y_max) * 0.5;

    // 2. Cull visible tile window and emit run-length merged quads for explored terrain.
    let min_tx = ((focus_x - half_span - 0.5).floor() as i64).clamp(0, (map_w - 1) as i64) as u32;
    let max_tx = ((focus_x + half_span + 0.5).ceil() as i64).clamp(0, (map_w - 1) as i64) as u32;
    let min_ty = ((focus_y - half_span - 0.5).floor() as i64).clamp(0, (map_h - 1) as i64) as u32;
    let max_ty = ((focus_y + half_span + 0.5).ceil() as i64).clamp(0, (map_h - 1) as i64) as u32;

    for ty in min_ty..=max_ty {
        // Tile `ty` spans `[ty - 0.5, ty + 0.5]` in tile-space; +ty goes downward (-y in NDC).
        let y1 = center_ndc_y - ((ty as f32 - 0.5) - focus_y) * tile_ndc_h;
        let y0 = center_ndc_y - ((ty as f32 + 0.5) - focus_y) * tile_ndc_h;
        if y1 <= inner.y_min || y0 >= inner.y_max {
            continue;
        }

        let mut run_start: Option<u32> = None;
        let mut run_color = [0.0f32; 4];

        for tx in min_tx..=max_tx {
            let explored = fog.is_explored(tx, ty);
            if explored {
                let tile_id = map.get_tile(tx as i32, ty as i32);
                let color = tile_minimap_rgba(tile_id);
                match run_start {
                    Some(_) if color == run_color => {}
                    Some(start_tx) => {
                        let x0 = center_ndc_x + ((start_tx as f32 - 0.5) - focus_x) * tile_ndc_w;
                        let x1 = center_ndc_x + ((tx as f32 - 0.5) - focus_x) * tile_ndc_w;
                        push_clipped_ndc_quad(&mut out, x0, y0, x1, y1, inner, run_color);
                        run_start = Some(tx);
                        run_color = color;
                    }
                    None => {
                        run_start = Some(tx);
                        run_color = color;
                    }
                }
            } else if let Some(start_tx) = run_start.take() {
                let x0 = center_ndc_x + ((start_tx as f32 - 0.5) - focus_x) * tile_ndc_w;
                let x1 = center_ndc_x + ((tx as f32 - 0.5) - focus_x) * tile_ndc_w;
                push_clipped_ndc_quad(&mut out, x0, y0, x1, y1, inner, run_color);
            }
        }

        if let Some(start_tx) = run_start {
            let x0 = center_ndc_x + ((start_tx as f32 - 0.5) - focus_x) * tile_ndc_w;
            let x1 = center_ndc_x + ((max_tx as f32 + 0.5) - focus_x) * tile_ndc_w;
            push_clipped_ndc_quad(&mut out, x0, y0, x1, y1, inner, run_color);
        }
    }

    // 3. Emit markers (POIs gated by fog-of-war; Player & PeerPlayer always rendered on top).
    let scale = map.tile_scale();
    if !scale.is_finite() || scale <= 0.0 {
        return out;
    }
    let centre_x = (map_w as f32 - 1.0) * 0.5;
    let centre_z = (map_h as f32 - 1.0) * 0.5;
    let outline_color = [0.05, 0.05, 0.07, 0.96];

    // Draw world POIs first, then peer players, then local player on top for clear readability.
    for pass in 0..3u8 {
        for marker in markers {
            let marker_pass = match marker.kind {
                MinimapMarkerKind::Player => 2,
                MinimapMarkerKind::PeerPlayer => 1,
                _ => 0,
            };
            if marker_pass != pass {
                continue;
            }
            if !marker.world_x.is_finite() || !marker.world_z.is_finite() {
                continue;
            }
            if marker.kind.requires_explored() {
                let Some((tx, ty)) = map.world_to_tile(marker.world_x, marker.world_z) else {
                    continue;
                };
                if !fog.is_explored(tx, ty) {
                    continue;
                }
            }

            let tile_fx = marker.world_x / scale + centre_x;
            let tile_fz = marker.world_z / scale + centre_z;
            let mx = center_ndc_x + (tile_fx - focus_x) * tile_ndc_w;
            let my = center_ndc_y - (tile_fz - focus_y) * tile_ndc_h;
            if mx < inner.x_min || mx > inner.x_max || my < inner.y_min || my > inner.y_max {
                continue;
            }

            let rel = marker.kind.relative_size();
            let rx = inner_w * rel;
            let ry = inner_h * rel;
            let outline_scale = 1.35;
            let color = marker.kind.color();

            if marker.kind.is_diamond() {
                push_clipped_ndc_diamond(
                    &mut out,
                    mx,
                    my,
                    rx * outline_scale,
                    ry * outline_scale,
                    inner,
                    outline_color,
                );
                push_clipped_ndc_diamond(&mut out, mx, my, rx, ry, inner, color);
            } else {
                push_clipped_ndc_quad(
                    &mut out,
                    mx - rx * outline_scale,
                    my - ry * outline_scale,
                    mx + rx * outline_scale,
                    my + ry * outline_scale,
                    inner,
                    outline_color,
                );
                push_clipped_ndc_quad(&mut out, mx - rx, my - ry, mx + rx, my + ry, inner, color);
            }
        }
    }

    out
}

// ============================================================================
// 4. Deterministic BILD/ANIM Animation Frame Clock
// ============================================================================

/// Playback mode for [`AnimFrameClock`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AnimPlaybackMode {
    /// Wrap continuously from the final frame back to frame `0` (e.g., idle, walk, run).
    Loop,
    /// Play through once and hold on the final frame with [`AnimFrameClock::is_finished`] == `true`
    /// (e.g., attack, chop, mine, pickup).
    OneShot,
}

/// Small micro-frame tolerance to absorb binary floating-point rounding on exact decimal steps
/// (such as `0.02f32 * 50.0` or `0.04f32 * 25.0`) without affecting sub-frame boundaries.
const FRAME_EPSILON: f64 = 1e-6;

/// Deterministic animation frame selector for multi-frame Klei BILD/ANIM clip playback.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AnimFrameClock {
    frame_count: usize,
    fps: f32,
    mode: AnimPlaybackMode,
    speed_scale: f32,
    elapsed_sec: f64,
    loop_count: u64,
}

impl AnimFrameClock {
    /// Construct a new animation clock starting at frame `0` (`elapsed_sec == 0.0`).
    ///
    /// Non-finite or negative `fps` values are sanitized to `30.0` (standard DST clip rate);
    /// `fps == 0.0` is preserved as a paused static clip.
    pub fn new(frame_count: usize, fps: f32, mode: AnimPlaybackMode) -> Self {
        let safe_fps = if fps.is_finite() && fps >= 0.0 {
            fps
        } else {
            30.0
        };
        Self {
            frame_count,
            fps: safe_fps,
            mode,
            speed_scale: 1.0,
            elapsed_sec: 0.0,
            loop_count: 0,
        }
    }

    /// Construct an animation clock directly from a decoded Klei [`AnimClip`].
    pub fn from_clip(clip: &AnimClip, mode: AnimPlaybackMode) -> Self {
        Self::new(clip.frames.len(), clip.fps, mode)
    }

    /// Builder-style speed multiplier (e.g. `2.0` for 2x attack speed, `0.5` for slow-mo, `0.0` paused).
    pub fn with_speed_scale(mut self, speed_scale: f32) -> Self {
        self.set_speed_scale(speed_scale);
        self
    }

    /// Update speed multiplier. Negative or non-finite values are clamped to `0.0`.
    pub fn set_speed_scale(&mut self, speed_scale: f32) {
        self.speed_scale = if speed_scale.is_finite() && speed_scale > 0.0 {
            speed_scale
        } else {
            0.0
        };
    }

    #[inline]
    pub fn speed_scale(&self) -> f32 {
        self.speed_scale
    }

    #[inline]
    pub fn fps(&self) -> f32 {
        self.fps
    }

    #[inline]
    pub fn frame_count(&self) -> usize {
        self.frame_count
    }

    #[inline]
    pub fn mode(&self) -> AnimPlaybackMode {
        self.mode
    }

    #[inline]
    pub fn elapsed_sec(&self) -> f64 {
        self.elapsed_sec
    }

    #[inline]
    pub fn loop_count(&self) -> u64 {
        self.loop_count
    }

    /// Unscaled clip duration in seconds (`frame_count / fps`). Returns `0.0` if empty or `fps == 0`.
    pub fn duration_sec(&self) -> f64 {
        if self.frame_count == 0 || self.fps <= 0.0 {
            return 0.0;
        }
        self.frame_count as f64 / self.fps as f64
    }

    /// Reset playback back to frame `0` while keeping clip settings and `speed_scale`.
    pub fn reset(&mut self) {
        self.elapsed_sec = 0.0;
        self.loop_count = 0;
    }

    /// Switch to a new clip and reset playback to frame `0` (preserving `speed_scale`).
    pub fn switch_clip(&mut self, frame_count: usize, fps: f32, mode: AnimPlaybackMode) {
        self.frame_count = frame_count;
        self.fps = if fps.is_finite() && fps >= 0.0 {
            fps
        } else {
            30.0
        };
        self.mode = mode;
        self.elapsed_sec = 0.0;
        self.loop_count = 0;
    }

    /// Advance the clock by `dt_sec` seconds (scaled by `speed_scale`) and return the selected frame index.
    ///
    /// Non-finite or `<= 0.0` deltas are ignored without modifying state. In [`AnimPlaybackMode::Loop`],
    /// `elapsed_sec` is wrapped into `[0.0, duration_sec)` while accumulating completed integer loops
    /// with saturating addition so arbitrary runtimes and large `dt_sec` never stall frame advancement.
    pub fn advance(&mut self, dt_sec: f32) -> usize {
        if dt_sec.is_finite()
            && dt_sec > 0.0
            && self.speed_scale > 0.0
            && self.fps > 0.0
            && self.frame_count > 0
        {
            let scaled_dt = (dt_sec as f64) * (self.speed_scale as f64);
            let duration = self.duration_sec();
            if scaled_dt.is_finite() && duration > 0.0 {
                let new_elapsed = self.elapsed_sec + scaled_dt;
                let frame_count_f = self.frame_count as f64;
                match self.mode {
                    AnimPlaybackMode::Loop => {
                        let total_frames = new_elapsed * (self.fps as f64) + FRAME_EPSILON;
                        let completed_f = (total_frames / frame_count_f).floor().max(0.0);
                        let completed = if completed_f >= u64::MAX as f64 {
                            u64::MAX
                        } else {
                            completed_f as u64
                        };
                        if completed > 0 {
                            self.loop_count = self.loop_count.saturating_add(completed);
                        }
                        let wrapped = new_elapsed.rem_euclid(duration);
                        self.elapsed_sec = if !wrapped.is_finite()
                            || wrapped * (self.fps as f64) + FRAME_EPSILON >= frame_count_f
                        {
                            0.0
                        } else {
                            wrapped
                        };
                    }
                    AnimPlaybackMode::OneShot => {
                        self.elapsed_sec = new_elapsed;
                        let total_frames = self.elapsed_sec * (self.fps as f64) + FRAME_EPSILON;
                        if !self.elapsed_sec.is_finite() || total_frames >= frame_count_f {
                            self.elapsed_sec = duration;
                            self.loop_count = 1;
                        }
                    }
                }
            }
        }
        self.current_frame()
    }

    /// Currently active frame index in `0..frame_count` (or `0` when `frame_count == 0`).
    pub fn current_frame(&self) -> usize {
        self.sample_frame_unscaled(self.elapsed_sec)
    }

    /// Stateless deterministic frame lookup for an external unscaled timeline timestamp `time_sec`
    /// (applies `speed_scale`, `fps`, `frame_count`, and `mode`).
    pub fn sample_frame_at(&self, time_sec: f64) -> usize {
        if !time_sec.is_finite() || time_sec <= 0.0 || self.speed_scale <= 0.0 {
            return 0;
        }
        self.sample_frame_unscaled(time_sec * (self.speed_scale as f64))
    }

    fn sample_frame_unscaled(&self, scaled_time_sec: f64) -> usize {
        if self.frame_count == 0 || self.fps <= 0.0 || !scaled_time_sec.is_finite() || scaled_time_sec <= 0.0 {
            return 0;
        }
        let raw_step = (scaled_time_sec * (self.fps as f64) + FRAME_EPSILON).floor().max(0.0) as u64;
        match self.mode {
            AnimPlaybackMode::Loop => (raw_step % (self.frame_count as u64)) as usize,
            AnimPlaybackMode::OneShot => raw_step.min((self.frame_count - 1) as u64) as usize,
        }
    }

    /// Returns `true` when a [`AnimPlaybackMode::OneShot`] clip has completed its full duration
    /// (or has 0 frames). Always `false` for non-empty [`AnimPlaybackMode::Loop`] clips.
    pub fn is_finished(&self) -> bool {
        if self.frame_count == 0 {
            return true;
        }
        match self.mode {
            AnimPlaybackMode::Loop => false,
            AnimPlaybackMode::OneShot => {
                if self.fps <= 0.0 {
                    return false;
                }
                self.elapsed_sec * (self.fps as f64) + FRAME_EPSILON >= self.frame_count as f64
            }
        }
    }

    /// Normalized playback progress in `[0.0, 1.0]`.
    pub fn normalized_progress(&self) -> f32 {
        let duration = self.duration_sec();
        if duration <= 0.0 {
            return if self.frame_count == 0 { 1.0 } else { 0.0 };
        }
        match self.mode {
            AnimPlaybackMode::Loop => {
                let rem = self.elapsed_sec.rem_euclid(duration);
                (rem / duration).clamp(0.0, 1.0) as f32
            }
            AnimPlaybackMode::OneShot => (self.elapsed_sec / duration).clamp(0.0, 1.0) as f32,
        }
    }
}

/// Resolve the active BILD [`BuildSymbolFrame`] for a Klei ANIM element's `frame_num`.
///
/// Klei BILD symbols store keyframe spans `[frame_num, frame_num + duration)`. Falls back to
/// the closest preceding frame or first frame when `anim_frame_num` lies outside explicit spans.
pub fn select_build_symbol_frame(symbol: &BuildSymbol, anim_frame_num: u32) -> Option<&BuildSymbolFrame> {
    if symbol.frames.is_empty() {
        return None;
    }
    for frame in &symbol.frames {
        let span = frame.duration.max(1);
        let end = frame.frame_num.saturating_add(span);
        if anim_frame_num >= frame.frame_num && anim_frame_num < end {
            return Some(frame);
        }
    }
    symbol
        .frames
        .iter()
        .rev()
        .find(|f| f.frame_num <= anim_frame_num)
        .or_else(|| symbol.frames.first())
}

// ============================================================================
// 5. Comprehensive Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use opendst_formats::anim::AnimFrame;
    use std::collections::HashSet;

    fn luma(rgba: [f32; 4]) -> f32 {
        0.2126 * rgba[0] + 0.7152 * rgba[1] + 0.0722 * rgba[2]
    }

    #[test]
    fn all_76_official_dst_tiles_map_to_valid_readable_rgba() {
        assert_eq!(ground_tiles::ALL_76.len(), 76);

        for &(name, tile_id) in &ground_tiles::ALL_76 {
            let rgba = tile_minimap_rgba(tile_id);
            for (ch_idx, &ch) in rgba.iter().enumerate() {
                assert!(
                    ch.is_finite() && (0.0..=1.0).contains(&ch),
                    "tile {name} ({tile_id}) channel {ch_idx} out of [0, 1]: {ch}"
                );
            }
            assert_eq!(rgba[3], 1.0, "tile {name} ({tile_id}) should be opaque");
        }

        // Core DST biomes must have pairwise-distinct colors for instant minimap legibility.
        let core_biomes = [
            ground_tiles::FOREST,
            ground_tiles::GRASS,
            ground_tiles::SAVANNA,
            ground_tiles::ROCKY,
            ground_tiles::MARSH,
            ground_tiles::DECIDUOUS,
            ground_tiles::ROAD,
            ground_tiles::CAVE,
            ground_tiles::SINKHOLE,
            ground_tiles::MUD,
            ground_tiles::FUNGUS,
            ground_tiles::FUNGUSRED,
            ground_tiles::FUNGUSGREEN,
            ground_tiles::BRICK,
            ground_tiles::OCEAN_COASTAL_SHORE,
            ground_tiles::OCEAN_COASTAL,
            ground_tiles::OCEAN_SWELL,
            ground_tiles::OCEAN_ROUGH,
            ground_tiles::OCEAN_HAZARDOUS,
        ];
        let unique_colors: HashSet<[u32; 4]> = core_biomes
            .iter()
            .map(|&id| tile_minimap_rgba(id).map(f32::to_bits))
            .collect();
        assert_eq!(
            unique_colors.len(),
            core_biomes.len(),
            "all core biomes must map to distinct minimap colors"
        );

        // Ocean depths should darken monotonically from shore to hazardous abyss.
        let l_shore = luma(tile_minimap_rgba(ground_tiles::OCEAN_COASTAL_SHORE));
        let l_coastal = luma(tile_minimap_rgba(ground_tiles::OCEAN_COASTAL));
        let l_swell = luma(tile_minimap_rgba(ground_tiles::OCEAN_SWELL));
        let l_rough = luma(tile_minimap_rgba(ground_tiles::OCEAN_ROUGH));
        let l_hazardous = luma(tile_minimap_rgba(ground_tiles::OCEAN_HAZARDOUS));
        assert!(l_shore > l_coastal && l_coastal > l_swell && l_swell > l_rough && l_rough > l_hazardous);

        // Extended ocean range (209..=247) and unknown IDs still return valid finite RGBA.
        for id in [209u16, 230, ground_tiles::OCEAN_END, 999, 60_000] {
            let c = tile_minimap_rgba(id);
            assert!(c.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)));
        }
    }

    #[test]
    fn fog_of_war_reveal_radius_ratio_and_serialization_roundtrip() {
        // Non-multiple-of-64 dimensions (17x13 = 221 tiles) to exercise trailing bit masking.
        let mut fog = MinimapFogOfWar::new(17, 13);
        assert_eq!(fog.total_tiles(), 221);
        assert_eq!(fog.explored_count(), 0);
        assert_eq!(fog.explored_ratio(), 0.0);
        assert!(!fog.is_explored(8, 6));

        // Reveal radius 3 around (8, 6): exact integer circle has 29 lattice points.
        let newly = fog.reveal_radius(8, 6, 3);
        assert_eq!(newly, 29);
        assert_eq!(fog.explored_count(), 29);
        assert!(fog.is_explored(8, 6));
        assert!(fog.is_explored(11, 6)); // dx=3, dy=0 -> 9 <= 9
        assert!(fog.is_explored(10, 8)); // dx=2, dy=2 -> 8 <= 9
        assert!(!fog.is_explored(11, 8)); // dx=3, dy=2 -> 13 > 9 (outside circle)
        assert!((fog.explored_ratio() - (29.0 / 221.0)).abs() < 1e-6);

        // Re-revealing same circle is idempotent (0 newly revealed).
        assert_eq!(fog.reveal_radius(8, 6, 3), 0);
        // Negative radius does nothing.
        assert_eq!(fog.reveal_radius(0, 0, -2), 0);
        // Clamped corner reveal stays strictly in bounds.
        let corner_new = fog.reveal_radius(0, 0, 2);
        assert_eq!(corner_new, 6); // (0,0),(1,0),(2,0),(0,1),(1,1),(0,2)
        assert!(fog.is_explored(0, 0));
        assert!(fog.is_explored(2, 0));
        assert!(!fog.is_explored(2, 2));

        // Deterministic binary roundtrip.
        let bytes_a = fog.to_bytes();
        let bytes_b = fog.to_bytes();
        assert_eq!(bytes_a, bytes_b, "binary serialization must be byte-identical");
        let restored = MinimapFogOfWar::from_bytes(&bytes_a).expect("valid DFOW payload");
        assert_eq!(restored, fog);
        assert_eq!(restored.explored_count(), fog.explored_count());
        assert_eq!(restored.explored_ratio(), fog.explored_ratio());

        // Deterministic serde JSON roundtrip.
        let json_a = serde_json::to_string(&fog).expect("serialize json");
        let json_b = serde_json::to_string(&fog).expect("serialize json");
        assert_eq!(json_a, json_b);
        let from_json: MinimapFogOfWar = serde_json::from_str(&json_a).expect("deserialize json");
        assert_eq!(from_json, fog);

        // Reveal all & verify exact 1.0 ratio + trailing bits cleanly zeroed in binary export.
        fog.reveal_all();
        assert_eq!(fog.explored_count(), 221);
        assert_eq!(fog.explored_ratio(), 1.0);
        let full_bytes = fog.to_bytes();
        // 221 % 8 == 5 -> upper 3 bits of last byte must be 0.
        assert_eq!(full_bytes.last().copied().unwrap() & 0b1110_0000, 0);
        let restored_full = MinimapFogOfWar::from_bytes(&full_bytes).unwrap();
        assert_eq!(restored_full.explored_count(), 221);
        assert_eq!(restored_full.explored_ratio(), 1.0);

        // Reject corrupt/truncated payloads cleanly.
        assert!(matches!(
            MinimapFogOfWar::from_bytes(&bytes_a[..4]),
            Err(FogDeserializeError::TooShort { .. })
        ));
        let mut bad_magic = bytes_a.clone();
        bad_magic[0] = b'X';
        assert!(matches!(
            MinimapFogOfWar::from_bytes(&bad_magic),
            Err(FogDeserializeError::InvalidMagic(_))
        ));
        let mut bad_ver = bytes_a.clone();
        bad_ver[4] = 99;
        assert!(matches!(
            MinimapFogOfWar::from_bytes(&bad_ver),
            Err(FogDeserializeError::UnsupportedVersion(99))
        ));
        let mut bad_len = bytes_a.clone();
        bad_len.push(0);
        assert!(matches!(
            MinimapFogOfWar::from_bytes(&bad_len),
            Err(FogDeserializeError::LengthMismatch { .. })
        ));

        // Empty map safety.
        let empty = MinimapFogOfWar::new(0, 0);
        assert_eq!(empty.explored_ratio(), 0.0);
        assert_eq!(MinimapFogOfWar::from_bytes(&empty.to_bytes()).unwrap(), empty);
    }

    #[test]
    fn minimap_vertices_generate_bounded_ndc_triangles_for_biomes_and_markers() {
        // Build a 16x16 multi-biome island surrounded by coastal ocean.
        let mut tiles = vec![ground_tiles::OCEAN_COASTAL; 16 * 16];
        for ty in 2..14 {
            for tx in 2..14 {
                let tile = match (tx / 4, ty / 4) {
                    (0, _) => ground_tiles::FOREST,
                    (1, 0..=1) => ground_tiles::GRASS,
                    (1, _) => ground_tiles::SAVANNA,
                    (2, 0..=1) => ground_tiles::DECIDUOUS,
                    (2, _) => ground_tiles::ROCKY,
                    _ => ground_tiles::MARSH,
                };
                tiles[ty * 16 + tx] = tile;
            }
        }
        // Add a diagonal road & cave sinkhole patch.
        tiles[8 * 16 + 8] = ground_tiles::ROAD;
        tiles[9 * 16 + 9] = ground_tiles::SINKHOLE;
        let map = ServerMap::from_raw(16, 16, tiles);

        let mut fog = MinimapFogOfWar::for_map(&map);
        let (px, pz) = map.tile_to_world_center(8, 8);
        assert!(fog.reveal_world_radius(&map, px, pz, 12.0) > 0);

        let markers = vec![
            MinimapMarker::from_tile(MinimapMarkerKind::Player, &map, 8, 8),
            MinimapMarker::from_tile(MinimapMarkerKind::PeerPlayer, &map, 1, 1), // visible even in fog
            MinimapMarker::from_tile(MinimapMarkerKind::Campfire, &map, 8, 7),
            MinimapMarker::from_tile(MinimapMarkerKind::ScienceMachine, &map, 7, 8),
            MinimapMarker::from_tile(MinimapMarkerKind::Cookpot, &map, 9, 8),
            MinimapMarker::from_tile(MinimapMarkerKind::SpiderDen, &map, 6, 8),
            MinimapMarker::from_tile(MinimapMarkerKind::PigHouse, &map, 8, 9),
            MinimapMarker::from_tile(MinimapMarkerKind::Boss, &map, 9, 9),
            MinimapMarker::from_tile(MinimapMarkerKind::CaveEntrance, &map, 7, 7),
            // Unexplored distant boss should be culled by fog-of-war:
            MinimapMarker::from_tile(MinimapMarkerKind::Boss, &map, 15, 15),
        ];

        let viewport = MinimapRect::top_right(220.0, 16.0, 1280, 720);
        assert!(viewport.is_valid());

        let verts = build_minimap_vertices(&map, &fog, &markers, viewport, 1.0);
        assert!(!verts.is_empty());
        assert_eq!(verts.len() % 3, 0, "must emit complete triangles");
        for v in &verts {
            assert!(v.pos[0].is_finite() && v.pos[1].is_finite());
            assert!(
                v.pos[0] >= viewport.x_min - 1e-5 && v.pos[0] <= viewport.x_max + 1e-5,
                "vertex x={} outside [{}, {}]",
                v.pos[0],
                viewport.x_min,
                viewport.x_max
            );
            assert!(
                v.pos[1] >= viewport.y_min - 1e-5 && v.pos[1] <= viewport.y_max + 1e-5,
                "vertex y={} outside [{}, {}]",
                v.pos[1],
                viewport.y_min,
                viewport.y_max
            );
            assert!(v.color.iter().all(|c| c.is_finite() && (0.0..=1.0).contains(c)));
        }

        // Verify zoomed view (3.0x) remains strictly bounded and non-empty.
        let zoomed_verts = build_minimap_vertices(&map, &fog, &markers, viewport, 3.0);
        assert!(!zoomed_verts.is_empty());
        assert_eq!(zoomed_verts.len() % 3, 0);
        assert!(zoomed_verts.iter().all(|v| {
            v.pos[0] >= viewport.x_min - 1e-5
                && v.pos[0] <= viewport.x_max + 1e-5
                && v.pos[1] >= viewport.y_min - 1e-5
                && v.pos[1] <= viewport.y_max + 1e-5
        }));

        // Verify fog hides unexplored POIs: adding an unexplored POI adds 0 vertices,
        // whereas revealing its tile makes it appear.
        let mut extra_markers = markers.clone();
        extra_markers.push(MinimapMarker::from_tile(MinimapMarkerKind::Campfire, &map, 14, 14));
        let verts_hidden = build_minimap_vertices(&map, &fog, &extra_markers, viewport, 1.0);
        assert_eq!(verts_hidden.len(), verts.len(), "unexplored POI must stay hidden");

        fog.set_explored(14, 14);
        let verts_revealed = build_minimap_vertices(&map, &fog, &extra_markers, viewport, 1.0);
        assert!(
            verts_revealed.len() > verts_hidden.len(),
            "revealed tile + POI marker must emit additional vertices"
        );

        // Verify all 9 marker kinds emit vertices when explored.
        fog.reveal_all();
        let all_kinds = [
            MinimapMarkerKind::Player,
            MinimapMarkerKind::PeerPlayer,
            MinimapMarkerKind::Campfire,
            MinimapMarkerKind::ScienceMachine,
            MinimapMarkerKind::Cookpot,
            MinimapMarkerKind::SpiderDen,
            MinimapMarkerKind::PigHouse,
            MinimapMarkerKind::Boss,
            MinimapMarkerKind::CaveEntrance,
        ];
        let base_count = build_minimap_vertices(&map, &fog, &[], viewport, 1.0).len();
        for kind in all_kinds {
            let single = [MinimapMarker::from_tile(kind, &map, 8, 8)];
            let with_marker = build_minimap_vertices(&map, &fog, &single, viewport, 1.0);
            assert!(
                with_marker.len() > base_count,
                "marker kind {kind:?} failed to emit vertices"
            );
        }
    }

    #[test]
    fn anim_frame_clock_looping_oneshot_speed_scaling_and_determinism() {
        // 1. Looping walk clip: 4 frames @ 10 fps (0.1s per frame, 0.4s cycle).
        let mut loop_clock = AnimFrameClock::new(4, 10.0, AnimPlaybackMode::Loop);
        assert_eq!(loop_clock.current_frame(), 0);
        assert!(!loop_clock.is_finished());
        assert_eq!(loop_clock.advance(0.1), 1);
        assert_eq!(loop_clock.advance(0.1), 2);
        assert_eq!(loop_clock.advance(0.1), 3);
        assert_eq!(loop_clock.advance(0.1), 0);
        assert_eq!(loop_clock.loop_count(), 1);
        assert!(!loop_clock.is_finished());
        assert_eq!(loop_clock.advance(0.3), 3);
        assert_eq!(loop_clock.advance(0.1), 0);
        assert_eq!(loop_clock.loop_count(), 2);

        // 2. One-shot attack/chop clip: 5 frames @ 25 fps (0.04s per frame, 0.20s duration).
        let mut chop_clock = AnimFrameClock::new(5, 25.0, AnimPlaybackMode::OneShot);
        assert_eq!(chop_clock.current_frame(), 0);
        assert!(!chop_clock.is_finished());
        assert_eq!(chop_clock.advance(0.04), 1);
        assert_eq!(chop_clock.advance(0.04), 2);
        assert_eq!(chop_clock.advance(0.04), 3);
        assert_eq!(chop_clock.advance(0.04), 4);
        assert!(!chop_clock.is_finished(), "final frame should remain active for its duration");
        assert_eq!(chop_clock.advance(0.04), 4);
        assert!(chop_clock.is_finished());
        assert_eq!(chop_clock.normalized_progress(), 1.0);
        // Further advances clamp on final frame.
        assert_eq!(chop_clock.advance(1.5), 4);
        assert!(chop_clock.is_finished());

        // 3. Speed scaling (2.0x fast attack, 0.5x slow walk, 0.0x paused).
        chop_clock.reset();
        chop_clock.set_speed_scale(2.0);
        assert!(!chop_clock.is_finished());
        assert_eq!(chop_clock.advance(0.04), 2); // 0.04 * 2.0 = 0.08s -> frame 2
        assert_eq!(chop_clock.advance(0.06), 4); // 0.08 + 0.12 = 0.20s -> finished
        assert!(chop_clock.is_finished());

        let mut slow_clock = AnimFrameClock::new(4, 10.0, AnimPlaybackMode::Loop).with_speed_scale(0.5);
        assert_eq!(slow_clock.advance(0.1), 0); // effective 0.05s -> frame 0
        assert_eq!(slow_clock.advance(0.1), 1); // effective 0.10s -> frame 1
        slow_clock.set_speed_scale(0.0);
        assert_eq!(slow_clock.advance(5.0), 1); // paused

        // 4. Determinism: identical sequences & AnimClip + BuildSymbol integration.
        let clip = AnimClip {
            name: "chop_loop".to_string(),
            facing_byte: 0,
            root_hash: 0,
            fps: 30.0,
            frames: vec![AnimFrame::default(); 12],
        };
        let mut a = AnimFrameClock::from_clip(&clip, AnimPlaybackMode::Loop).with_speed_scale(1.25);
        let mut b = AnimFrameClock::from_clip(&clip, AnimPlaybackMode::Loop).with_speed_scale(1.25);
        let dts = [0.016f32, 0.033, 0.008, 0.050, 0.025, 0.100, 0.016];
        let mut total_t = 0.0f64;
        for &dt in &dts {
            total_t += dt as f64;
            let fa = a.advance(dt);
            let fb = b.advance(dt);
            assert_eq!(fa, fb);
            assert_eq!(fa, a.sample_frame_at(total_t));
        }

        // BILD symbol keyframe span resolution.
        let symbol = BuildSymbol {
            name: "swap_axe".to_string(),
            hash: 1,
            frames: vec![
                BuildSymbolFrame { frame_num: 0, duration: 3, ..Default::default() },
                BuildSymbolFrame { frame_num: 3, duration: 2, ..Default::default() },
                BuildSymbolFrame { frame_num: 5, duration: 1, ..Default::default() },
            ],
        };
        assert_eq!(select_build_symbol_frame(&symbol, 0).unwrap().frame_num, 0);
        assert_eq!(select_build_symbol_frame(&symbol, 2).unwrap().frame_num, 0);
        assert_eq!(select_build_symbol_frame(&symbol, 3).unwrap().frame_num, 3);
        assert_eq!(select_build_symbol_frame(&symbol, 4).unwrap().frame_num, 3);
        assert_eq!(select_build_symbol_frame(&symbol, 5).unwrap().frame_num, 5);
        assert_eq!(select_build_symbol_frame(&symbol, 99).unwrap().frame_num, 5);

        // Edge cases: empty clip and invalid dt values.
        let mut empty = AnimFrameClock::new(0, 30.0, AnimPlaybackMode::OneShot);
        assert!(empty.is_finished());
        assert_eq!(empty.advance(0.1), 0);
        assert_eq!(a.advance(-1.0), a.current_frame());
        assert_eq!(a.advance(f32::NAN), a.current_frame());

        // Switching clips resets elapsed time & loop counter while preserving speed_scale.
        a.switch_clip(6, 12.0, AnimPlaybackMode::OneShot);
        assert_eq!(a.current_frame(), 0);
        assert_eq!(a.loop_count(), 0);
        assert_eq!(a.elapsed_sec(), 0.0);
        assert_eq!(a.speed_scale(), 1.25);
        assert!(!a.is_finished());
        assert_eq!(a.normalized_progress(), 0.0);
        a.advance(0.2); // 0.2 * 1.25 = 0.25s out of 0.5s duration -> progress = 0.5, frame 3
        assert_eq!(a.current_frame(), 3);
        assert!((a.normalized_progress() - 0.5).abs() < 1e-5);
    }

    #[test]
    fn minimap_run_length_merges_contiguous_biome_rows() {
        // Uniform 16x16 grassland map: each row should collapse to 1 quad (6 verts),
        // so backdrop (6) + 4 border edges (24) + 16 rows * 6 (96) = 126 vertices total
        // instead of 30 + 256 * 6 = 1566 vertices.
        let map = ServerMap::from_raw(16, 16, vec![ground_tiles::GRASS; 16 * 16]);
        let mut fog = MinimapFogOfWar::for_map(&map);
        fog.reveal_all();
        let viewport = MinimapRect::from_ndc(0.4, 0.4, 0.95, 0.95);
        let verts = build_minimap_vertices(&map, &fog, &[], viewport, 1.0);
        assert_eq!(verts.len(), 30 + 16 * 6);
    }

    #[test]
    fn minimap_screen_pixel_rect_and_degenerate_inputs_are_safe() {
        // Verify exact match with `crate::hud` NDC transform: x_ndc = (x/vw)*2 - 1, y_ndc = 1 - (y/vh)*2.
        let rect = MinimapRect::from_screen_pixels(640.0, 0.0, 640.0, 360.0, 1280, 720);
        assert!((rect.x_min - 0.0).abs() < 1e-6);
        assert!((rect.x_max - 1.0).abs() < 1e-6);
        assert!((rect.y_min - 0.0).abs() < 1e-6);
        assert!((rect.y_max - 1.0).abs() < 1e-6);

        // Degenerate zero-area rect yields empty vertex list.
        let map = ServerMap::from_raw(4, 4, vec![ground_tiles::FOREST; 16]);
        let mut fog = MinimapFogOfWar::for_map(&map);
        fog.reveal_all();
        let degenerate = MinimapRect::from_ndc(0.5, 0.5, 0.5, 0.5);
        assert!(build_minimap_vertices(&map, &fog, &[], degenerate, 1.0).is_empty());

        // Empty map and non-finite zoom / marker coordinates must not panic or produce NaN.
        let empty_map = ServerMap::from_raw(0, 0, Vec::new());
        let empty_fog = MinimapFogOfWar::for_map(&empty_map);
        let bad_markers = [
            MinimapMarker::new(MinimapMarkerKind::Player, f32::NAN, 0.0),
            MinimapMarker::new(MinimapMarkerKind::Boss, f32::INFINITY, -f32::INFINITY),
        ];
        let verts = build_minimap_vertices(&empty_map, &empty_fog, &bad_markers, rect, f32::NAN);
        assert_eq!(verts.len() % 3, 0);
        assert!(verts.iter().all(|v| v.pos[0].is_finite() && v.pos[1].is_finite()));
    }

    #[test]
    fn official_76_tile_names_and_ids_match_distinct_categories() {
        // Verify unique names (76) and exact 75 distinct IDs (OCEAN_START aliases OCEAN_COASTAL = 201).
        let names: HashSet<&str> = ground_tiles::ALL_76.iter().map(|&(n, _)| n).collect();
        let ids: HashSet<u16> = ground_tiles::ALL_76.iter().map(|&(_, id)| id).collect();
        assert_eq!(names.len(), 76);
        assert_eq!(ids.len(), 75);
        assert_eq!(ground_tiles::OCEAN_START, ground_tiles::OCEAN_COASTAL);
        assert_eq!(tile_minimap_rgba(ground_tiles::OCEAN_START), tile_minimap_rgba(ground_tiles::OCEAN_COASTAL));
    }

    #[test]
    fn anim_frame_clock_long_runtime_and_huge_dt_never_stall() {
        // 4 frames @ 10 fps (0.4s cycle). Advance by a huge jump (1e15s), then verify
        // small frame steps continue advancing smoothly without float-precision stalling.
        let mut clock = AnimFrameClock::new(4, 10.0, AnimPlaybackMode::Loop);
        let _ = clock.advance(1e15_f32);
        assert!(clock.elapsed_sec() >= 0.0 && clock.elapsed_sec() < clock.duration_sec());
        assert!(clock.loop_count() > 1_000_000);

        let f0 = clock.current_frame();
        let f1 = clock.advance(0.1);
        let f2 = clock.advance(0.1);
        let f3 = clock.advance(0.1);
        let f4 = clock.advance(0.1);
        assert_eq!(f1, (f0 + 1) % 4);
        assert_eq!(f2, (f0 + 2) % 4);
        assert_eq!(f3, (f0 + 3) % 4);
        assert_eq!(f4, f0);

        // Extreme f32::MAX delta saturates loop_count cleanly and still allows frame stepping.
        let _ = clock.advance(f32::MAX);
        assert_eq!(clock.loop_count(), u64::MAX);
        assert!(clock.elapsed_sec().is_finite());
        assert!(clock.elapsed_sec() >= 0.0 && clock.elapsed_sec() < clock.duration_sec());
        let after_max = clock.current_frame();
        assert_eq!(clock.advance(0.1), (after_max + 1) % 4);
    }

    #[test]
    fn push_clipped_ndc_diamond_sutherland_hodgman_exact_clipping() {
        let clip = MinimapRect::from_ndc(0.0, 0.0, 1.0, 1.0);
        let color = [1.0, 0.0, 0.0, 1.0];

        // 1. Fully interior diamond -> 4 vertices -> 2 triangles (6 verts).
        let mut inside = Vec::new();
        push_clipped_ndc_diamond(&mut inside, 0.5, 0.5, 0.2, 0.2, clip, color);
        assert_eq!(inside.len(), 6);

        // 2. Diamond straddling right edge x = 1.0: center (0.9, 0.5), rx=0.2, ry=0.2.
        // Right corner (1.1, 0.5) is clipped off into 2 vertices at (1.0, 0.6) and (1.0, 0.4),
        // producing a 5-vertex convex polygon -> 3 triangles (9 verts).
        let mut partial = Vec::new();
        push_clipped_ndc_diamond(&mut partial, 0.9, 0.5, 0.2, 0.2, clip, color);
        assert_eq!(partial.len(), 9);
        for v in &partial {
            assert!(v.pos[0] >= clip.x_min - 1e-6 && v.pos[0] <= clip.x_max + 1e-6);
            assert!(v.pos[1] >= clip.y_min - 1e-6 && v.pos[1] <= clip.y_max + 1e-6);
        }
        assert!(partial.iter().any(|v| (v.pos[0] - 1.0).abs() < 1e-5 && (v.pos[1] - 0.6).abs() < 1e-5));
        assert!(partial.iter().any(|v| (v.pos[0] - 1.0).abs() < 1e-5 && (v.pos[1] - 0.4).abs() < 1e-5));

        // 3. Completely outside clip rect -> 0 vertices emitted.
        let mut outside = Vec::new();
        push_clipped_ndc_diamond(&mut outside, 1.5, 0.5, 0.2, 0.2, clip, color);
        assert!(outside.is_empty());
    }

    #[test]
    fn fog_of_war_serde_validates_invariants_and_rejects_malformed_input() {
        let mut fog = MinimapFogOfWar::new(10, 10);
        fog.set_explored(3, 4);
        fog.set_explored(9, 9);
        let json = serde_json::to_string(&fog).expect("serialize fog");
        let back: MinimapFogOfWar = serde_json::from_str(&json).expect("valid fog deserializes");
        assert_eq!(back, fog);

        // Truncated bits vector must be rejected instead of allowing later OOB panics.
        let bad_short = r#"{"width":10,"height":10,"bits":[],"explored_count":0}"#;
        assert!(serde_json::from_str::<MinimapFogOfWar>(bad_short).is_err());

        // Mismatched explored_count must be rejected.
        let bad_count = r#"{"width":4,"height":4,"bits":[3],"explored_count":99}"#;
        assert!(serde_json::from_str::<MinimapFogOfWar>(bad_count).is_err());

        // Non-zero unused trailing bits (4x4 = 16 bits, bit 20 is out of range) must be rejected.
        let bad_trailing = r#"{"width":4,"height":4,"bits":[1048576],"explored_count":1}"#;
        assert!(serde_json::from_str::<MinimapFogOfWar>(bad_trailing).is_err());
    }
}
