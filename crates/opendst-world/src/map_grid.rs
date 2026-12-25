//! Pure-Rust server-side tile map and deterministic A* pathfinder.
//!
//! No scripting runtime, GPU, platform, or process-global state. All types are `Send + Sync`.
//! Coordinate math matches `opendst_formats::save::WorldMapData` and `opendst-client`:
//! tile `(tx, ty)` spans `[(tx - width/2) * scale, (tx + 1 - width/2) * scale]` on X
//! (and analogously Z), so its center is `((tx - (width - 1)/2) * scale, (ty - (height - 1)/2) * scale)`.

use crate::worldsim::{is_land_tile, is_ocean_tile, world_tiles};
use opendst_formats::save::WorldMapData;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::BinaryHeap;

/// Default Klei DST tile size in world units.
pub const DEFAULT_TILE_SCALE: f32 = 4.0;

/// Default maximum A* node expansions per search before returning [`PathStatus::Failed`].
pub const DEFAULT_MAX_PATH_STEPS: usize = 16_384;

/// Fixed-point orthogonal move cost (1.0 * 1000).
const ORTHO_COST: u64 = 1_000;
/// Fixed-point diagonal move cost (floor(sqrt(2) * 1000) <= sqrt(2) * 1000, admissible).
const DIAG_COST: u64 = 1_414;

/// Server-side tile grid mirroring Klei DST's `Map` queries.
#[derive(Debug, Clone)]
pub struct ServerMap {
    width: u32,
    height: u32,
    tile_scale: f32,
    tiles: Vec<u16>,
    node_id_map: Vec<u16>,
    nav_map: Vec<u16>,
    tile_id_to_name: FxHashMap<u16, String>,
}

impl ServerMap {
    /// Construct a `ServerMap` from a parsed [`WorldMapData`] save payload.
    pub fn from_world_map_data(data: &WorldMapData) -> Self {
        let len = (data.width as usize).saturating_mul(data.height as usize);
        let mut tiles = data.tiles.clone();
        tiles.resize(len, world_tiles::INVALID);
        let tile_scale = if data.tile_scale.is_finite() && data.tile_scale > 0.0 {
            data.tile_scale
        } else {
            DEFAULT_TILE_SCALE
        };
        let mut tile_id_to_name = FxHashMap::with_capacity_and_hasher(data.tile_id_to_name.len(), Default::default());
        for (&id, name) in &data.tile_id_to_name {
            tile_id_to_name.insert(id, name.clone());
        }
        Self {
            width: data.width,
            height: data.height,
            tile_scale,
            tiles,
            node_id_map: vec![0; len],
            nav_map: vec![0; len],
            tile_id_to_name,
        }
    }

    /// Construct a `ServerMap` from raw row-major tile IDs with [`DEFAULT_TILE_SCALE`].
    ///
    /// If `tiles.len()` differs from `width * height`, it is truncated or padded with
    /// [`world_tiles::INVALID`].
    pub fn from_raw(width: u32, height: u32, mut tiles: Vec<u16>) -> Self {
        let len = (width as usize).saturating_mul(height as usize);
        tiles.resize(len, world_tiles::INVALID);
        Self {
            width,
            height,
            tile_scale: DEFAULT_TILE_SCALE,
            tiles,
            node_id_map: vec![0; len],
            nav_map: vec![0; len],
            tile_id_to_name: FxHashMap::default(),
        }
    }

    /// Override the world-space tile scale (ignored if non-finite or `<= 0.0`).
    pub fn with_tile_scale(mut self, tile_scale: f32) -> Self {
        if tile_scale.is_finite() && tile_scale > 0.0 {
            self.tile_scale = tile_scale;
        }
        self
    }

    /// Replace the node-ID overlay map (truncated or zero-padded to `width * height`).
    pub fn set_node_id_map(&mut self, mut node_id_map: Vec<u16>) {
        node_id_map.resize(self.tiles.len(), 0);
        self.node_id_map = node_id_map;
    }

    /// Replace the navigation overlay map (truncated or zero-padded to `width * height`).
    pub fn set_nav_map(&mut self, mut nav_map: Vec<u16>) {
        nav_map.resize(self.tiles.len(), 0);
        self.nav_map = nav_map;
    }

    /// Register or replace a display name for a numeric tile ID.
    pub fn set_tile_name(&mut self, tile: u16, name: String) {
        self.tile_id_to_name.insert(tile, name);
    }

    /// Look up the registered display name for a tile ID.
    pub fn tile_name(&self, tile: u16) -> Option<&str> {
        self.tile_id_to_name.get(&tile).map(String::as_str)
    }

    /// Map dimensions in tiles as `(width, height)`.
    pub fn get_size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// World units per tile edge.
    pub fn tile_scale(&self) -> f32 {
        self.tile_scale
    }

    /// Raw row-major tile slice.
    pub fn tiles(&self) -> &[u16] {
        &self.tiles
    }

    #[inline]
    fn tile_index(&self, tx: u32, ty: u32) -> Option<usize> {
        if tx >= self.width || ty >= self.height {
            return None;
        }
        Some(ty as usize * self.width as usize + tx as usize)
    }

    /// Convert world `(x, z)` coordinates to tile `(tx, ty)`, or `None` if out of bounds.
    ///
    /// Matches `opendst_formats::save::WorldMapData::world_to_tile` exactly.
    pub fn world_to_tile(&self, x: f32, z: f32) -> Option<(u32, u32)> {
        if self.width == 0
            || self.height == 0
            || !x.is_finite()
            || !z.is_finite()
            || !self.tile_scale.is_finite()
            || self.tile_scale <= 0.0
        {
            return None;
        }
        let centre_x = (self.width as f32 - 1.0) * 0.5;
        let centre_z = (self.height as f32 - 1.0) * 0.5;
        let tx = (x / self.tile_scale + centre_x).round();
        let ty = (z / self.tile_scale + centre_z).round();
        if tx < 0.0 || ty < 0.0 || tx >= self.width as f32 || ty >= self.height as f32 {
            return None;
        }
        Some((tx as u32, ty as u32))
    }

    /// Convert tile `(tx, ty)` to its world-space cell center `(x, z)`.
    ///
    /// Matches `opendst_formats::save::WorldMapData::tile_to_world` exactly.
    pub fn tile_to_world_center(&self, tx: u32, ty: u32) -> (f32, f32) {
        let centre_x = (self.width as f32 - 1.0) * 0.5;
        let centre_z = (self.height as f32 - 1.0) * 0.5;
        ((tx as f32 - centre_x) * self.tile_scale, (ty as f32 - centre_z) * self.tile_scale)
    }

    /// Read tile ID at `(tx, ty)`, returning [`world_tiles::INVALID`] if out of bounds.
    pub fn get_tile(&self, tx: i32, ty: i32) -> u16 {
        if tx < 0 || ty < 0 {
            return world_tiles::INVALID;
        }
        let Some(idx) = self.tile_index(tx as u32, ty as u32) else {
            return world_tiles::INVALID;
        };
        self.tiles[idx]
    }

    /// Set tile ID at `(tx, ty)`. Out-of-bounds writes are ignored.
    pub fn set_tile(&mut self, tx: i32, ty: i32, tile: u16) {
        if tx < 0 || ty < 0 {
            return;
        }
        if let Some(idx) = self.tile_index(tx as u32, ty as u32) {
            self.tiles[idx] = tile;
        }
    }

    /// Set node ID at `(tx, ty)`. Out-of-bounds writes are ignored.
    pub fn set_node_id(&mut self, tx: i32, ty: i32, node_id: u16) {
        if tx < 0 || ty < 0 {
            return;
        }
        if let Some(idx) = self.tile_index(tx as u32, ty as u32) {
            self.node_id_map[idx] = node_id;
        }
    }

    /// Set navigation flag at `(tx, ty)`. Out-of-bounds writes are ignored.
    pub fn set_nav(&mut self, tx: i32, ty: i32, nav: u16) {
        if tx < 0 || ty < 0 {
            return;
        }
        if let Some(idx) = self.tile_index(tx as u32, ty as u32) {
            self.nav_map[idx] = nav;
        }
    }

    /// Tile ID at world coordinate `(x, _y, z)`, or [`world_tiles::INVALID`] if out of bounds.
    pub fn get_tile_at_point(&self, x: f32, _y: f32, z: f32) -> u16 {
        let Some((tx, ty)) = self.world_to_tile(x, z) else {
            return world_tiles::INVALID;
        };
        self.tiles[ty as usize * self.width as usize + tx as usize]
    }

    /// Whether world coordinate `(x, y, z)` is passable.
    ///
    /// Note: dynamic boat-deck walkability (when `exclude_boats == false`) is layered on top
    /// by the runtime entity system; `ServerMap` evaluates the underlying terrain grid.
    pub fn is_passable_at_point(
        &self,
        x: f32,
        y: f32,
        z: f32,
        allow_water: bool,
        _exclude_boats: bool,
    ) -> bool {
        let tile = self.get_tile_at_point(x, y, z);
        is_land_tile(tile) || (allow_water && is_ocean_tile(tile))
    }

    /// Whether world coordinate `(x, y, z)` is above solid ground (or ocean when `allow_water`).
    pub fn is_above_ground_at_point(&self, x: f32, y: f32, z: f32, allow_water: bool) -> bool {
        let tile = self.get_tile_at_point(x, y, z);
        is_land_tile(tile) || (allow_water && is_ocean_tile(tile))
    }

    /// Whether world coordinate `(x, y, z)` lies on a visual land tile.
    pub fn is_visual_ground_at_point(&self, x: f32, y: f32, z: f32) -> bool {
        is_land_tile(self.get_tile_at_point(x, y, z))
    }

    /// Whether the tile under world coordinate `(x, y, z)` is an ocean tile.
    pub fn is_ocean_tile_at_point(&self, x: f32, y: f32, z: f32) -> bool {
        is_ocean_tile(self.get_tile_at_point(x, y, z))
    }

    /// Whether world coordinate `(x, y, z)` is open ocean.
    ///
    /// Note: boat-deck override (when `allow_boats == false`) is layered on top by the
    /// runtime entity system; `ServerMap` evaluates the underlying terrain grid.
    pub fn is_ocean_at_point(&self, x: f32, y: f32, z: f32, _allow_boats: bool) -> bool {
        self.is_ocean_tile_at_point(x, y, z)
    }

    /// Graph node ID at world coordinate `(x, _y, z)`, or `0` if out of bounds or unset.
    pub fn get_node_id_at_point(&self, x: f32, _y: f32, z: f32) -> u16 {
        let Some((tx, ty)) = self.world_to_tile(x, z) else {
            return 0;
        };
        self.node_id_map[ty as usize * self.width as usize + tx as usize]
    }

    /// Navigation mask value at world coordinate `(x, _y, z)`, or `0` if out of bounds or unset.
    pub fn get_nav_at_point(&self, x: f32, _y: f32, z: f32) -> u16 {
        let Some((tx, ty)) = self.world_to_tile(x, z) else {
            return 0;
        };
        self.nav_map[ty as usize * self.width as usize + tx as usize]
    }

    /// Whether a deployable may be placed at `(x, z)` with `min_spacing` land clearance.
    ///
    /// Checks that `(x, z)` is on a land tile and, when `min_spacing > 0.0`, that 8 evenly
    /// spaced perimeter samples at radius `min_spacing` are also on land tiles.
    /// Entity-to-entity spacing checks are composed on top via `SpatialGrid2D`.
    pub fn can_deploy_at_point(&self, x: f32, z: f32, min_spacing: f32) -> bool {
        if !x.is_finite() || !z.is_finite() || !min_spacing.is_finite() || min_spacing < 0.0 {
            return false;
        }
        if !self.is_visual_ground_at_point(x, 0.0, z) {
            return false;
        }
        if min_spacing == 0.0 {
            return true;
        }
        let diag = min_spacing * std::f32::consts::FRAC_1_SQRT_2;
        const DIRS: [(f32, f32); 8] = [
            (1.0, 0.0),
            (-1.0, 0.0),
            (0.0, 1.0),
            (0.0, -1.0),
            (1.0, 1.0),
            (1.0, -1.0),
            (-1.0, 1.0),
            (-1.0, -1.0),
        ];
        for (dx, dz) in DIRS {
            let (ox, oz) = if dx != 0.0 && dz != 0.0 {
                (dx * diag, dz * diag)
            } else {
                (dx * min_spacing, dz * min_spacing)
            };
            if !self.is_visual_ground_at_point(x + ox, 0.0, z + oz) {
                return false;
            }
        }
        true
    }

    #[inline]
    fn is_tile_walkable(&self, tx: u32, ty: u32, allow_water: bool) -> bool {
        let Some(idx) = self.tile_index(tx, ty) else {
            return false;
        };
        let tile = self.tiles[idx];
        is_land_tile(tile) || (allow_water && is_ocean_tile(tile))
    }
}

/// Opaque handle identifying a submitted pathfinding query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PathHandle(pub u32);

/// Completion state of a pathfinding query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PathStatus {
    Pending,
    Found,
    Failed,
}

/// Traversal flags controlling A* tile walkability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PathFlags {
    pub allow_water: bool,
    pub ignore_walls: bool,
}

/// Stored outcome of a pathfinding query.
#[derive(Debug, Clone, PartialEq)]
pub struct PathSearchResult {
    pub status: PathStatus,
    pub points: Vec<(f32, f32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OpenNode {
    f_cost: u64,
    h_cost: u64,
    idx: usize,
}

impl Ord for OpenNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .f_cost
            .cmp(&self.f_cost)
            .then_with(|| other.h_cost.cmp(&self.h_cost))
            .then_with(|| other.idx.cmp(&self.idx))
    }
}

impl PartialOrd for OpenNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[inline]
fn octile_heuristic(ax: u32, ay: u32, bx: u32, by: u32) -> u64 {
    let dx = ax.abs_diff(bx) as u64;
    let dy = ay.abs_diff(by) as u64;
    let (hi, lo) = if dx >= dy { (dx, dy) } else { (dy, dx) };
    ORTHO_COST * hi + (DIAG_COST - ORTHO_COST) * lo
}

/// Deterministic, bounded A* grid pathfinder over a [`ServerMap`].
#[derive(Debug, Clone)]
pub struct Pathfinder {
    walls: FxHashSet<(u32, u32)>,
    wall_counts: FxHashMap<(u32, u32), u32>,
    searches: FxHashMap<PathHandle, PathSearchResult>,
    next_handle: u32,
    max_steps: usize,
}

impl Default for Pathfinder {
    fn default() -> Self {
        Self::new()
    }
}

impl Pathfinder {
    /// Create a new pathfinder with [`DEFAULT_MAX_PATH_STEPS`].
    pub fn new() -> Self {
        Self {
            walls: FxHashSet::default(),
            wall_counts: FxHashMap::default(),
            searches: FxHashMap::default(),
            next_handle: 1,
            max_steps: DEFAULT_MAX_PATH_STEPS,
        }
    }

    /// Configure the maximum number of A* node expansions per search.
    pub fn with_max_steps(mut self, max_steps: usize) -> Self {
        self.max_steps = max_steps.max(1);
        self
    }

    /// Update the maximum number of A* node expansions per search.
    pub fn set_max_steps(&mut self, max_steps: usize) {
        self.max_steps = max_steps.max(1);
    }

    /// Current expansion budget per search.
    pub fn max_steps(&self) -> usize {
        self.max_steps
    }

    /// Mark tile `(tx, ty)` as blocked by a wall (ref-counted). Negative coords are ignored.
    pub fn add_wall(&mut self, tx: i32, ty: i32) {
        if tx < 0 || ty < 0 {
            return;
        }
        let key = (tx as u32, ty as u32);
        let count = self.wall_counts.entry(key).or_insert(0);
        *count = count.saturating_add(1);
        self.walls.insert(key);
    }

    /// Decrement the wall count at tile `(tx, ty)`, clearing the wall when count reaches zero.
    pub fn remove_wall(&mut self, tx: i32, ty: i32) {
        if tx < 0 || ty < 0 {
            return;
        }
        let key = (tx as u32, ty as u32);
        if let Some(count) = self.wall_counts.get_mut(&key) {
            if *count <= 1 {
                self.wall_counts.remove(&key);
                self.walls.remove(&key);
            } else {
                *count -= 1;
            }
        }
    }

    /// Whether tile `(tx, ty)` currently has at least one wall.
    pub fn has_wall(&self, tx: i32, ty: i32) -> bool {
        if tx < 0 || ty < 0 {
            return false;
        }
        self.walls.contains(&(tx as u32, ty as u32))
    }

    /// World-space convenience wrapper around [`Self::add_wall`].
    pub fn add_wall_at_point(&mut self, map: &ServerMap, x: f32, z: f32) {
        if let Some((tx, ty)) = map.world_to_tile(x, z) {
            self.add_wall(tx as i32, ty as i32);
        }
    }

    /// World-space convenience wrapper around [`Self::remove_wall`].
    pub fn remove_wall_at_point(&mut self, map: &ServerMap, x: f32, z: f32) {
        if let Some((tx, ty)) = map.world_to_tile(x, z) {
            self.remove_wall(tx as i32, ty as i32);
        }
    }

    /// World-space convenience wrapper around [`Self::has_wall`].
    pub fn has_wall_at_point(&self, map: &ServerMap, x: f32, z: f32) -> bool {
        map.world_to_tile(x, z).is_some_and(|(tx, ty)| self.walls.contains(&(tx, ty)))
    }

    /// Submit an A* search from world `(start.0, start.1)` to `(goal.0, goal.1)`.
    pub fn submit_search(
        &mut self,
        map: &ServerMap,
        start: (f32, f32),
        goal: (f32, f32),
        flags: PathFlags,
    ) -> PathHandle {
        let handle = self.alloc_handle();
        let result = match self.find_path(map, start, goal, flags) {
            Some(points) => PathSearchResult { status: PathStatus::Found, points },
            None => PathSearchResult { status: PathStatus::Failed, points: Vec::new() },
        };
        self.searches.insert(handle, result);
        handle
    }

    /// Query the status of a previously submitted search.
    pub fn get_search_status(&self, handle: PathHandle) -> Option<PathStatus> {
        self.searches.get(&handle).map(|r| r.status)
    }

    /// Borrow the waypoint list of a completed search, or `None` if missing or not found.
    pub fn get_search_result(&self, handle: PathHandle) -> Option<&[(f32, f32)]> {
        self.searches.get(&handle).and_then(|r| {
            if r.status == PathStatus::Found {
                Some(r.points.as_slice())
            } else {
                None
            }
        })
    }

    /// Cancel and discard a stored search handle. Returns `true` if the handle existed.
    pub fn kill_search(&mut self, handle: PathHandle) -> bool {
        self.searches.remove(&handle).is_some()
    }

    /// Number of stored search handles currently retained.
    pub fn active_search_count(&self) -> usize {
        self.searches.len()
    }

    fn alloc_handle(&mut self) -> PathHandle {
        let id = self.next_handle;
        self.next_handle = self.next_handle.wrapping_add(1);
        if self.next_handle == 0 {
            self.next_handle = 1;
        }
        PathHandle(id)
    }

    #[inline]
    fn is_walkable(&self, map: &ServerMap, tx: u32, ty: u32, flags: PathFlags) -> bool {
        if !map.is_tile_walkable(tx, ty, flags.allow_water) {
            return false;
        }
        if !flags.ignore_walls && self.walls.contains(&(tx, ty)) {
            return false;
        }
        true
    }

    fn find_path(
        &self,
        map: &ServerMap,
        start: (f32, f32),
        goal: (f32, f32),
        flags: PathFlags,
    ) -> Option<Vec<(f32, f32)>> {
        let (sx, sy) = map.world_to_tile(start.0, start.1)?;
        let (gx, gy) = map.world_to_tile(goal.0, goal.1)?;
        if !self.is_walkable(map, sx, sy, flags) || !self.is_walkable(map, gx, gy, flags) {
            return None;
        }
        if (sx, sy) == (gx, gy) {
            return Some(vec![goal]);
        }

        let (width, height) = map.get_size();
        let w = width as usize;
        let h = height as usize;
        let start_idx = sy as usize * w + sx as usize;
        let goal_idx = gy as usize * w + gx as usize;

        let mut g_score: FxHashMap<usize, u64> = FxHashMap::default();
        let mut came_from: FxHashMap<usize, usize> = FxHashMap::default();
        let mut closed: FxHashSet<usize> = FxHashSet::default();
        let mut open = BinaryHeap::new();

        g_score.insert(start_idx, 0);
        let h0 = octile_heuristic(sx, sy, gx, gy);
        open.push(OpenNode { f_cost: h0, h_cost: h0, idx: start_idx });

        const NEIGHBORS: [(i32, i32, u64); 8] = [
            (1, 0, ORTHO_COST),
            (-1, 0, ORTHO_COST),
            (0, 1, ORTHO_COST),
            (0, -1, ORTHO_COST),
            (1, 1, DIAG_COST),
            (1, -1, DIAG_COST),
            (-1, 1, DIAG_COST),
            (-1, -1, DIAG_COST),
        ];

        let mut expanded = 0usize;
        let mut found = false;

        while let Some(current) = open.pop() {
            if current.idx == goal_idx {
                found = true;
                break;
            }
            if !closed.insert(current.idx) {
                continue;
            }
            if expanded >= self.max_steps {
                return None;
            }
            expanded += 1;

            let cx = (current.idx % w) as i32;
            let cy = (current.idx / w) as i32;
            let cur_g = g_score[&current.idx];

            for (dx, dy, step_cost) in NEIGHBORS {
                let nx = cx + dx;
                let ny = cy + dy;
                if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                    continue;
                }
                let nxu = nx as u32;
                let nyu = ny as u32;
                if !self.is_walkable(map, nxu, nyu, flags) {
                    continue;
                }
                // Prevent diagonal corner-cutting across blocked orthogonal neighbors.
                if dx != 0 && dy != 0 {
                    if !self.is_walkable(map, (cx + dx) as u32, cy as u32, flags)
                        || !self.is_walkable(map, cx as u32, (cy + dy) as u32, flags)
                    {
                        continue;
                    }
                }
                let n_idx = nyu as usize * w + nxu as usize;
                if closed.contains(&n_idx) {
                    continue;
                }
                let tentative_g = cur_g.saturating_add(step_cost);
                if g_score.get(&n_idx).is_some_and(|&best| tentative_g >= best) {
                    continue;
                }
                g_score.insert(n_idx, tentative_g);
                came_from.insert(n_idx, current.idx);
                let h_cost = octile_heuristic(nxu, nyu, gx, gy);
                open.push(OpenNode { f_cost: tentative_g.saturating_add(h_cost), h_cost, idx: n_idx });
            }
        }

        if !found {
            return None;
        }

        let mut rev_tiles = Vec::new();
        let mut cursor = goal_idx;
        rev_tiles.push(cursor);
        while cursor != start_idx {
            cursor = *came_from.get(&cursor)?;
            rev_tiles.push(cursor);
        }
        rev_tiles.reverse();

        let mut points = Vec::with_capacity(rev_tiles.len());
        let last_pos = rev_tiles.len() - 1;
        for (i, idx) in rev_tiles.into_iter().enumerate() {
            if i == 0 {
                points.push(start);
            } else if i == last_pos {
                points.push(goal);
            } else {
                let tx = (idx % w) as u32;
                let ty = (idx / w) as u32;
                points.push(map.tile_to_world_center(tx, ty));
            }
        }
        Some(points)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn make_land_map(width: u32, height: u32) -> ServerMap {
        ServerMap::from_raw(width, height, vec![world_tiles::DIRT; (width * height) as usize])
    }

    #[test]
    fn send_sync_check() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ServerMap>();
        assert_send_sync::<Pathfinder>();
    }

    #[test]
    fn coordinate_round_trip_matches_world_map_data() {
        let mut names = HashMap::new();
        names.insert(world_tiles::DIRT, "DIRT".to_string());
        let data = WorldMapData {
            width: 10,
            height: 8,
            tile_scale: 4.0,
            tiles: vec![world_tiles::DIRT; 80],
            tile_id_to_name: names,
            entities: Vec::new(),
            seed: Some(42),
            world_name: "test".to_string(),
        };
        let map = ServerMap::from_world_map_data(&data);
        assert_eq!(map.get_size(), (10, 8));
        assert_eq!(map.tile_scale(), 4.0);
        assert_eq!(map.tile_name(world_tiles::DIRT), Some("DIRT"));

        for ty in 0..8 {
            for tx in 0..10 {
                let (wx, wz) = map.tile_to_world_center(tx, ty);
                assert_eq!((wx, wz), data.tile_to_world(tx, ty));
                assert_eq!(map.world_to_tile(wx, wz), Some((tx, ty)));
                assert_eq!(map.world_to_tile(wx, wz), data.world_to_tile(wx, wz));
            }
        }

        // Corner tile 0 spans [-20, -16] on X, center -18.
        assert_eq!(map.tile_to_world_center(0, 0), (-18.0, -14.0));
        assert_eq!(map.world_to_tile(-20.1, 0.0), None);
        assert_eq!(map.world_to_tile(20.1, 0.0), None);
        assert_eq!(map.world_to_tile(f32::NAN, 0.0), None);
    }

    #[test]
    fn land_ocean_impassable_and_node_queries() {
        let mut map = make_land_map(6, 6);
        map.set_tile(1, 1, world_tiles::OCEAN_COASTAL);
        map.set_tile(2, 2, world_tiles::IMPASSABLE);
        map.set_node_id(3, 3, 77);

        let (lx, lz) = map.tile_to_world_center(0, 0);
        assert_eq!(map.get_tile_at_point(lx, 0.0, lz), world_tiles::DIRT);
        assert!(map.is_passable_at_point(lx, 0.0, lz, false, false));
        assert!(map.is_above_ground_at_point(lx, 0.0, lz, false));
        assert!(map.is_visual_ground_at_point(lx, 0.0, lz));
        assert!(!map.is_ocean_tile_at_point(lx, 0.0, lz));
        assert!(!map.is_ocean_at_point(lx, 0.0, lz, true));

        let (ox, oz) = map.tile_to_world_center(1, 1);
        assert_eq!(map.get_tile_at_point(ox, 0.0, oz), world_tiles::OCEAN_COASTAL);
        assert!(!map.is_passable_at_point(ox, 0.0, oz, false, false));
        assert!(map.is_passable_at_point(ox, 0.0, oz, true, false));
        assert!(!map.is_above_ground_at_point(ox, 0.0, oz, false));
        assert!(map.is_above_ground_at_point(ox, 0.0, oz, true));
        assert!(!map.is_visual_ground_at_point(ox, 0.0, oz));
        assert!(map.is_ocean_tile_at_point(ox, 0.0, oz));
        assert!(map.is_ocean_at_point(ox, 0.0, oz, false));

        let (ix, iz) = map.tile_to_world_center(2, 2);
        assert!(!map.is_passable_at_point(ix, 0.0, iz, true, false));
        assert!(!map.is_above_ground_at_point(ix, 0.0, iz, true));
        assert!(!map.is_visual_ground_at_point(ix, 0.0, iz));
        assert!(!map.is_ocean_tile_at_point(ix, 0.0, iz));

        // Out-of-bounds queries
        assert_eq!(map.get_tile(-1, 0), world_tiles::INVALID);
        assert_eq!(map.get_tile(99, 99), world_tiles::INVALID);
        assert_eq!(map.get_tile_at_point(999.0, 0.0, 999.0), world_tiles::INVALID);
        assert_eq!(map.get_node_id_at_point(999.0, 0.0, 999.0), 0);

        let (nx, nz) = map.tile_to_world_center(3, 3);
        assert_eq!(map.get_node_id_at_point(nx, 0.0, nz), 77);

        // Deploy clearance
        assert!(map.can_deploy_at_point(nx, nz, 0.0));
        assert!(!map.can_deploy_at_point(nx, nz, 4.0)); // near impassable (2,2)
        assert!(!map.can_deploy_at_point(ox, oz, 0.0));
        assert!(!map.can_deploy_at_point(nx, nz, -1.0));
        assert!(map.can_deploy_at_point(
            map.tile_to_world_center(4, 4).0,
            map.tile_to_world_center(4, 4).1,
            3.5
        ));
    }

    #[test]
    fn pathfinder_routes_around_impassable_and_walls() {
        let mut map = make_land_map(7, 5);
        // Vertical barrier of impassable tiles at x=3, y=0..=3, leaving gap at (3, 4).
        for ty in 0..4 {
            map.set_tile(3, ty, world_tiles::IMPASSABLE);
        }
        let mut pf = Pathfinder::new();
        let start = map.tile_to_world_center(1, 1);
        let goal = map.tile_to_world_center(5, 1);

        let h = pf.submit_search(&map, start, goal, PathFlags::default());
        assert_eq!(pf.get_search_status(h), Some(PathStatus::Found));
        let pts = pf.get_search_result(h).unwrap();
        assert_eq!(pts.first().copied(), Some(start));
        assert_eq!(pts.last().copied(), Some(goal));
        // Must pass through the gap at tile (3, 4).
        let gap = map.tile_to_world_center(3, 4);
        assert!(pts.iter().any(|&p| p == gap), "expected path through gap {gap:?}, got {pts:?}");
        for &(px, pz) in pts {
            assert!(map.is_passable_at_point(px, 0.0, pz, false, false));
        }

        // Seal the gap with a wall (ref-counted!).
        pf.add_wall(3, 4);
        pf.add_wall(3, 4);
        assert!(pf.has_wall(3, 4));
        let blocked = pf.submit_search(&map, start, goal, PathFlags::default());
        assert_eq!(pf.get_search_status(blocked), Some(PathStatus::Failed));
        assert!(pf.get_search_result(blocked).is_none());

        // ignore_walls bypasses the wall.
        let bypass = pf.submit_search(
            &map,
            start,
            goal,
            PathFlags { allow_water: false, ignore_walls: true },
        );
        assert_eq!(pf.get_search_status(bypass), Some(PathStatus::Found));

        // Removing one wall leaves the second active; removing the second clears it.
        pf.remove_wall(3, 4);
        assert!(pf.has_wall(3, 4));
        pf.remove_wall(3, 4);
        assert!(!pf.has_wall(3, 4));

        // Cleanup handle.
        assert!(pf.kill_search(h));
        assert_eq!(pf.get_search_status(h), None);
        assert!(!pf.kill_search(h));
    }

    #[test]
    fn pathfinder_respects_water_flag_and_step_budget() {
        let mut map = make_land_map(10, 10);
        for ty in 0..10 {
            map.set_tile(5, ty, world_tiles::OCEAN_COASTAL);
        }
        let mut pf = Pathfinder::new();
        let start = map.tile_to_world_center(2, 5);
        let goal = map.tile_to_world_center(8, 5);

        let land_only = pf.submit_search(&map, start, goal, PathFlags { allow_water: false, ignore_walls: false });
        assert_eq!(pf.get_search_status(land_only), Some(PathStatus::Failed));

        let with_water = pf.submit_search(&map, start, goal, PathFlags { allow_water: true, ignore_walls: false });
        assert_eq!(pf.get_search_status(with_water), Some(PathStatus::Found));

        // Budget cap forces failure cleanly without hanging.
        let mut tight_pf = Pathfinder::new().with_max_steps(2);
        let capped = tight_pf.submit_search(&map, start, goal, PathFlags { allow_water: true, ignore_walls: false });
        assert_eq!(tight_pf.get_search_status(capped), Some(PathStatus::Failed));

        // Same-tile query succeeds immediately.
        let same = pf.submit_search(&map, start, start, PathFlags::default());
        assert_eq!(pf.get_search_result(same), Some(&[start][..]));
    }
}
