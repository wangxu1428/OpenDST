//! Pure-Rust OpenDST v0.4 world state, spatial indexes, terrain grid, and network variables.

pub mod components;
pub mod map_grid;
pub mod netvars;
pub mod spatial;
pub mod world;
pub mod worldgen;
pub mod worldsim;

pub use components::{NativeComponentKind, NativeComponentMask};
pub use map_grid::{
    PathFlags, PathHandle, PathSearchResult, PathStatus, Pathfinder, ServerMap,
    DEFAULT_MAX_PATH_STEPS, DEFAULT_TILE_SCALE,
};
pub use netvars::{NetVarId, NetVarKind, NetVarStore, NetVarValue, SMALL_BYTE_MAX, TINY_BYTE_MAX};
pub use spatial::{morton_encode_2d, FlatSpatialGrid, SpatialGrid2D};
pub use world::{
    EntityId, PrefabInterner, ShardKind, WorldConfig, WorldId, WorldState, WorldTime,
};
pub use worldgen::{
    generate_world, BiomeKind, CaveSinkholeMeta, GeneratedWorld, LunarIslandMeta, OceanPoiMeta,
    RoadSegment, WorldGenConfig, WorldGenPreset, WorldLandmark,
};
pub use worldsim::{
    perlin_3d, perlin_3d_unit, EncodedWorldMap, MazePoints, RoadResult, SitePoints, WorldSimCore,
    WorldSimState, WormholeExtra,
};
