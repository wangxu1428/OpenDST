use std::collections::HashMap;

/// Half-width of the bounded flat grid's world, in world units.
pub const WORLD_HALF: f32 = 1024.0;
/// Width and height of one flat-grid cell, in world units.
pub const CELL_SIZE: f32 = 8.0;
/// Number of cells along each flat-grid axis (256x256 cells).
pub const GRID_DIM: usize = 256;
/// Total number of flat-grid cells.
pub const NUM_CELLS: usize = GRID_DIM * GRID_DIM;
// Internal flat CSR grid parameters (256x256 coarse cells of 8x8 units, with 4x4 micro-cells
// of 2x2 units allocated on demand for dense interior cells).
pub const FLAT_CELL_SIZE: f64 = CELL_SIZE as f64;
pub const FLAT_GRID_DIM: usize = GRID_DIM;
pub const FLAT_SUB_DIM: usize = 2;
pub const FLAT_SUB_CELL_SIZE: f64 = FLAT_CELL_SIZE / (FLAT_SUB_DIM as f64);
const FLAT_NUM_CELLS: usize = FLAT_GRID_DIM * FLAT_GRID_DIM;
const FLAT_INV_CELL_SIZE: f64 = 1.0 / FLAT_CELL_SIZE;
const FLAT_INV_SUB_CELL_SIZE: f64 = 1.0 / FLAT_SUB_CELL_SIZE;
const FLAT_SUBDIV_THRESHOLD: u32 = 48;
const _: () = assert!(FLAT_NUM_CELLS < (u32::MAX as usize));
const _: () = assert!(FLAT_GRID_DIM % 2 == 0);
const _: () = assert!(FLAT_GRID_DIM as f64 * FLAT_CELL_SIZE == WORLD_HALF as f64 * 2.0);

#[inline]
fn spread(mut value: u32) -> u32 {
    value &= 0x0000_FFFF;
    value = (value | (value << 8)) & 0x00FF_00FF;
    value = (value | (value << 4)) & 0x0F0F_0F0F;
    value = (value | (value << 2)) & 0x3333_3333;
    (value | (value << 1)) & 0x5555_5555
}

/// Interleave the low 16 bits of `x` and `y` into a 2D Morton code.
#[inline]
pub fn morton_encode_2d(x: u16, y: u16) -> u32 {
    spread(x as u32) | (spread(y as u32) << 1)
}

#[derive(Clone, Copy)]
struct Entry {
    x: f32,
    z: f32,
    tags: u64,
    cell: (i32, i32),
}

/// Mutable hash-grid retained for existing viewer and simulation callers.
pub struct SpatialGrid2D {
    cell_size: f32,
    cells: HashMap<(i32, i32), Vec<u32>>,
    entries: HashMap<u32, Entry>,
}

impl SpatialGrid2D {
    pub fn new(cell_size: f32) -> Self {
        Self {
            cell_size: if cell_size.is_finite() && cell_size > 0.0 {
                cell_size
            } else {
                CELL_SIZE
            },
            cells: HashMap::new(),
            entries: HashMap::new(),
        }
    }

    fn cell(&self, x: f32, z: f32) -> (i32, i32) {
        (
            (x / self.cell_size).floor() as i32,
            (z / self.cell_size).floor() as i32,
        )
    }

    pub fn clear(&mut self) {
        self.cells.clear();
        self.entries.clear();
    }

    pub fn insert(&mut self, id: u32, x: f32, z: f32, tag_mask: u64) {
        if self.entries.contains_key(&id) {
            self.remove_id(id);
        }
        let cell = self.cell(x, z);
        self.cells.entry(cell).or_default().push(id);
        self.entries.insert(
            id,
            Entry {
                x,
                z,
                tags: tag_mask,
                cell,
            },
        );
    }

    fn remove_id(&mut self, id: u32) {
        if let Some(entry) = self.entries.remove(&id) {
            let remove_cell = if let Some(ids) = self.cells.get_mut(&entry.cell) {
                if let Some(index) = ids.iter().position(|value| *value == id) {
                    ids.swap_remove(index);
                }
                ids.is_empty()
            } else {
                false
            };
            if remove_cell {
                self.cells.remove(&entry.cell);
            }
        }
    }

    pub fn update(
        &mut self,
        id: u32,
        old_x: f32,
        old_z: f32,
        new_x: f32,
        new_z: f32,
        tag_mask: u64,
    ) {
        if let Some(entry) = self.entries.get(&id).copied() {
            if entry.cell == self.cell(new_x, new_z) {
                if let Some(current) = self.entries.get_mut(&id) {
                    current.x = new_x;
                    current.z = new_z;
                    current.tags = tag_mask;
                }
            } else {
                self.remove_id(id);
                self.insert(id, new_x, new_z, tag_mask);
            }
        } else {
            let _ = (old_x, old_z);
            self.insert(id, new_x, new_z, tag_mask);
        }
    }

    pub fn remove(&mut self, id: u32, _x: f32, _z: f32) {
        self.remove_id(id);
    }

    pub fn query_radius_into(
        &self,
        cx: f32,
        cz: f32,
        radius: f32,
        must_tags: u64,
        cant_tags: u64,
        out: &mut Vec<u32>,
    ) {
        out.clear();
        if !cx.is_finite() || !cz.is_finite() || !radius.is_finite() || radius < 0.0 {
            return;
        }

        let radius64 = radius as f64;
        let radius_squared = radius64 * radius64;
        let cell_size = self.cell_size as f64;
        let min_x = ((cx as f64 - radius64) / cell_size).floor();
        let max_x = ((cx as f64 + radius64) / cell_size).floor();
        let min_z = ((cz as f64 - radius64) / cell_size).floor();
        let max_z = ((cz as f64 + radius64) / cell_size).floor();
        let scan_all = !min_x.is_finite()
            || !max_x.is_finite()
            || !min_z.is_finite()
            || !max_z.is_finite()
            || min_x < i32::MIN as f64
            || max_x > i32::MAX as f64
            || min_z < i32::MIN as f64
            || max_z > i32::MAX as f64
            || max_x - min_x > 4096.0
            || max_z - min_z > 4096.0;

        let mut push_if_match = |id: u32, entry: Entry| {
            if entry.tags & must_tags == must_tags && entry.tags & cant_tags == 0 {
                let dx = entry.x as f64 - cx as f64;
                let dz = entry.z as f64 - cz as f64;
                if dx * dx + dz * dz <= radius_squared {
                    out.push(id);
                }
            }
        };

        if scan_all {
            for (&id, &entry) in &self.entries {
                push_if_match(id, entry);
            }
            return;
        }

        let min = (min_x as i32, min_z as i32);
        let max = (max_x as i32, max_z as i32);
        for grid_z in min.1..=max.1 {
            for grid_x in min.0..=max.0 {
                if let Some(ids) = self.cells.get(&(grid_x, grid_z)) {
                    for id in ids {
                        if let Some(entry) = self.entries.get(id) {
                            push_if_match(*id, *entry);
                        }
                    }
                }
            }
        }
    }

    pub fn rebuild_morton_sorted<I>(&mut self, entries: I)
    where
        I: IntoIterator<Item = (u32, f32, f32, u64)>,
    {
        let mut sorted: Vec<_> = entries.into_iter().collect();
        sorted.sort_by_key(|(_, x, z, _)| {
            let ix = (*x / self.cell_size).floor().clamp(0.0, 65535.0) as u16;
            let iz = (*z / self.cell_size).floor().clamp(0.0, 65535.0) as u16;
            morton_encode_2d(ix, iz)
        });
        self.clear();
        for (id, x, z, tags) in sorted {
            self.insert(id, x, z, tags);
        }
    }
}

/// Read-only borrowed view into a flat CSR layer for zero-overhead SIMD spatial kernels.
#[derive(Clone, Copy)]
pub struct FlatLayerView<'a> {
    pub cell_starts: &'a [u32],
    pub cell_counts: &'a [u32],
    pub cell_sub_offset: &'a [u32],
    pub sub_starts: &'a [u32],
    pub sub_counts: &'a [u32],
    pub cell_tag_union: &'a [u64],
    pub cell_tag_all: &'a [u64],
    pub world_tag_union: u64,
    pub sorted_slots: &'a [u32],
    pub sorted_x: &'a [f32],
    pub sorted_z: &'a [f32],
    pub sorted_x64: &'a [f64],
    pub sorted_z64: &'a [f64],
    pub sorted_tags: &'a [u64],
}

/// A read-only-after-rebuild, flat CSR spatial index.
///
/// Rebuilds require exclusive access, while all queries take shared access and
/// can be executed concurrently from multiple threads.
struct FlatLayer {
    cell_starts: Vec<u32>,
    cell_counts: Vec<u32>,
    cell_sub_offset: Vec<u32>,
    sub_starts: Vec<u32>,
    sub_counts: Vec<u32>,
    cell_tag_union: Vec<u64>,
    cell_tag_all: Vec<u64>,
    world_tag_union: u64,
    touched_cells: Vec<u32>,
    entity_cells: Vec<u32>,
    sorted_slots: Vec<u32>,
    sorted_x: Vec<f32>,
    sorted_z: Vec<f32>,
    sorted_x64: Vec<f64>,
    sorted_z64: Vec<f64>,
    sorted_tags: Vec<u64>,
}

#[inline]
fn cell_bounds_1d(grid_coord: usize) -> (f64, f64) {
    let min = if grid_coord == 0 {
        f64::NEG_INFINITY
    } else {
        -(WORLD_HALF as f64) + (grid_coord as f64) * FLAT_CELL_SIZE
    };
    let max = if grid_coord == FLAT_GRID_DIM - 1 {
        f64::INFINITY
    } else {
        -(WORLD_HALF as f64) + ((grid_coord + 1) as f64) * FLAT_CELL_SIZE
    };
    (min, max)
}

#[inline]
fn axis_near_dist(c: f64, min: f64, max: f64) -> f64 {
    if c < min {
        min - c
    } else if c > max {
        c - max
    } else {
        0.0
    }
}

impl FlatLayer {
    fn new() -> Self {
        Self {
            cell_starts: vec![0; FLAT_NUM_CELLS],
            cell_counts: vec![0; FLAT_NUM_CELLS],
            cell_sub_offset: vec![u32::MAX; FLAT_NUM_CELLS],
            sub_starts: Vec::new(),
            sub_counts: Vec::new(),
            cell_tag_union: vec![0; FLAT_NUM_CELLS],
            cell_tag_all: vec![0; FLAT_NUM_CELLS],
            world_tag_union: 0,
            touched_cells: Vec::with_capacity(4096),
            entity_cells: Vec::new(),
            sorted_slots: Vec::new(),
            sorted_x: Vec::new(),
            sorted_z: Vec::new(),
            sorted_x64: Vec::new(),
            sorted_z64: Vec::new(),
            sorted_tags: Vec::new(),
        }
    }

    fn clear(&mut self) {
        for &c in &self.touched_cells {
            let idx = c as usize;
            self.cell_counts[idx] = 0;
            self.cell_sub_offset[idx] = u32::MAX;
        }
        self.sub_starts.clear();
        self.sub_counts.clear();
        self.world_tag_union = 0;
        self.touched_cells.clear();
        self.entity_cells.clear();
        self.sorted_slots.clear();
        self.sorted_x.clear();
        self.sorted_z.clear();
        self.sorted_x64.clear();
        self.sorted_z64.clear();
        self.sorted_tags.clear();
    }

    fn rebuild_subset(
        &mut self,
        subset_slots: &[u32],
        xs: &[f32],
        zs: &[f32],
        tags: &[u64],
        alive: &[u8],
    ) {
        for &c in &self.touched_cells {
            let idx = c as usize;
            self.cell_counts[idx] = 0;
            self.cell_sub_offset[idx] = u32::MAX;
        }
        self.sub_starts.clear();
        self.sub_counts.clear();
        self.world_tag_union = 0;
        self.touched_cells.clear();

        let n = subset_slots.len();
        self.entity_cells.resize(n, u32::MAX);
        let bounds = xs.len().min(zs.len()).min(tags.len()).min(alive.len());

        for (k, &slot_u32) in subset_slots.iter().enumerate() {
            let idx = slot_u32 as usize;
            if idx >= bounds || alive[idx] == 0 {
                self.entity_cells[k] = u32::MAX;
                continue;
            }
            let x = xs[idx];
            let z = zs[idx];
            if x.is_finite() && z.is_finite() {
                const MICRO_HALF: i64 = ((FLAT_GRID_DIM * FLAT_SUB_DIM) / 2) as i64;
                const MICRO_MAX: i64 = (FLAT_GRID_DIM * FLAT_SUB_DIM - 1) as i64;
                let micro_x = ((x as f64 * FLAT_INV_SUB_CELL_SIZE).floor() as i64)
                    .saturating_add(MICRO_HALF)
                    .clamp(0, MICRO_MAX) as usize;
                let micro_z = ((z as f64 * FLAT_INV_SUB_CELL_SIZE).floor() as i64)
                    .saturating_add(MICRO_HALF)
                    .clamp(0, MICRO_MAX) as usize;
                let gx = micro_x / FLAT_SUB_DIM;
                let gz = micro_z / FLAT_SUB_DIM;
                let sx = micro_x % FLAT_SUB_DIM;
                let sz = micro_z % FLAT_SUB_DIM;
                let cell = gz * FLAT_GRID_DIM + gx;
                let sub_idx = sz * FLAT_SUB_DIM + sx;
                self.entity_cells[k] = ((cell as u32) << 4) | (sub_idx as u32);
                let prev = self.cell_counts[cell];
                let tag = tags[idx];
                if prev == 0 {
                    self.touched_cells.push(cell as u32);
                    self.cell_tag_union[cell] = tag;
                    self.cell_tag_all[cell] = tag;
                } else {
                    self.cell_tag_union[cell] |= tag;
                    self.cell_tag_all[cell] &= tag;
                }
                self.cell_counts[cell] = prev.saturating_add(1);
                self.world_tag_union |= tag;
            } else {
                self.entity_cells[k] = u32::MAX;
            }
        }

        // Order touched cells in row-major spatial order for dense/medium worlds so
        // adjacent cells along a row are contiguous in `sorted_x`/`sorted_z`.
        if self.touched_cells.len() <= 8192 {
            self.touched_cells.sort_unstable();
        }

        let mut total = 0u32;
        let sub_cells_per_coarse = FLAT_SUB_DIM * FLAT_SUB_DIM;
        for &c in &self.touched_cells {
            let cell = c as usize;
            let count = self.cell_counts[cell];
            self.cell_starts[cell] = total;
            let gx = cell % FLAT_GRID_DIM;
            let gz = cell / FLAT_GRID_DIM;
            if count >= FLAT_SUBDIV_THRESHOLD
                && gx > 0
                && gx < FLAT_GRID_DIM - 1
                && gz > 0
                && gz < FLAT_GRID_DIM - 1
            {
                let sub_base = self.sub_counts.len() as u32;
                self.cell_sub_offset[cell] = sub_base;
                self.sub_counts.resize(sub_base as usize + sub_cells_per_coarse, 0);
                self.sub_starts.resize(sub_base as usize + sub_cells_per_coarse, 0);
            } else {
                self.cell_sub_offset[cell] = u32::MAX;
            }
            total = total.saturating_add(count);
        }

        let total = total as usize;
        self.sorted_slots.resize(total, 0);
        self.sorted_x.resize(total, 0.0);
        self.sorted_z.resize(total, 0.0);
        self.sorted_x64.resize(total, 0.0);
        self.sorted_z64.resize(total, 0.0);
        self.sorted_tags.resize(total, 0);

        if self.sub_counts.is_empty() {
            // Fast path when no coarse cell requires micro-cell subdivision (e.g., sparse worlds).
            for (k, &slot_u32) in subset_slots.iter().enumerate() {
                let packed = self.entity_cells[k];
                if packed == u32::MAX {
                    continue;
                }
                let idx = slot_u32 as usize;
                let cell = (packed >> 4) as usize;
                let destination = self.cell_starts[cell] as usize;
                if destination < total {
                    let x = xs[idx];
                    let z = zs[idx];
                    self.sorted_slots[destination] = slot_u32;
                    self.sorted_x[destination] = x;
                    self.sorted_z[destination] = z;
                    self.sorted_x64[destination] = x as f64;
                    self.sorted_z64[destination] = z as f64;
                    self.sorted_tags[destination] = tags[idx];
                    self.cell_starts[cell] = self.cell_starts[cell].wrapping_add(1);
                }
            }
            for &c in &self.touched_cells {
                let cell = c as usize;
                self.cell_starts[cell] =
                    self.cell_starts[cell].wrapping_sub(self.cell_counts[cell]);
            }
        } else {
            // Integer-only micro-cell count pass (no extra float math).
            for &packed in &self.entity_cells {
                if packed == u32::MAX {
                    continue;
                }
                let cell = (packed >> 4) as usize;
                let sub_base = self.cell_sub_offset[cell];
                if sub_base != u32::MAX {
                    let sub_idx = (packed & 0xF) as usize;
                    self.sub_counts[sub_base as usize + sub_idx] += 1;
                }
            }

            // Compute micro-cell prefix sums packed contiguously inside each coarse cell span.
            for &c in &self.touched_cells {
                let cell = c as usize;
                let sub_base = self.cell_sub_offset[cell];
                if sub_base == u32::MAX {
                    continue;
                }
                let base = sub_base as usize;
                let mut cursor = self.cell_starts[cell];
                for s in 0..sub_cells_per_coarse {
                    self.sub_starts[base + s] = cursor;
                    cursor = cursor.saturating_add(self.sub_counts[base + s]);
                }
            }

            // Scatter entities directly into their final micro-cell (or coarse-cell) positions.
            for (k, &slot_u32) in subset_slots.iter().enumerate() {
                let packed = self.entity_cells[k];
                if packed == u32::MAX {
                    continue;
                }
                let idx = slot_u32 as usize;
                let cell = (packed >> 4) as usize;
                let sub_base = self.cell_sub_offset[cell];
                let dest = if sub_base == u32::MAX {
                    let d = self.cell_starts[cell] as usize;
                    self.cell_starts[cell] = self.cell_starts[cell].wrapping_add(1);
                    d
                } else {
                    let s = sub_base as usize + (packed & 0xF) as usize;
                    let d = self.sub_starts[s] as usize;
                    self.sub_starts[s] = self.sub_starts[s].wrapping_add(1);
                    d
                };
                if dest < total {
                    let x = xs[idx];
                    let z = zs[idx];
                    self.sorted_slots[dest] = slot_u32;
                    self.sorted_x[dest] = x;
                    self.sorted_z[dest] = z;
                    self.sorted_x64[dest] = x as f64;
                    self.sorted_z64[dest] = z as f64;
                    self.sorted_tags[dest] = tags[idx];
                }
            }

            // Restore cursors back to start offsets.
            for &c in &self.touched_cells {
                let cell = c as usize;
                let sub_base = self.cell_sub_offset[cell];
                if sub_base == u32::MAX {
                    self.cell_starts[cell] =
                        self.cell_starts[cell].wrapping_sub(self.cell_counts[cell]);
                } else {
                    let base = sub_base as usize;
                    for s in 0..sub_cells_per_coarse {
                        self.sub_starts[base + s] =
                            self.sub_starts[base + s].wrapping_sub(self.sub_counts[base + s]);
                    }
                }
            }
        }
    }

    #[inline]
    fn as_view(&self) -> FlatLayerView<'_> {
        FlatLayerView {
            cell_starts: self.cell_starts.as_slice(),
            cell_counts: self.cell_counts.as_slice(),
            cell_sub_offset: self.cell_sub_offset.as_slice(),
            sub_starts: self.sub_starts.as_slice(),
            sub_counts: self.sub_counts.as_slice(),
            cell_tag_union: self.cell_tag_union.as_slice(),
            cell_tag_all: self.cell_tag_all.as_slice(),
            world_tag_union: self.world_tag_union,
            sorted_slots: self.sorted_slots.as_slice(),
            sorted_x: self.sorted_x.as_slice(),
            sorted_z: self.sorted_z.as_slice(),
            sorted_x64: self.sorted_x64.as_slice(),
            sorted_z64: self.sorted_z64.as_slice(),
            sorted_tags: self.sorted_tags.as_slice(),
        }
    }

    #[inline]
    fn for_each_radius_cell<F>(
        &self,
        cx: f32,
        cz: f32,
        radius: f64,
        radius_squared: f64,
        must_tags: u64,
        cant_tags: u64,
        visit_cell: &mut F,
    ) where
        F: FnMut(&[u32], &[f32], &[f32], &[u64], bool, bool),
    {
        if self.sorted_slots.is_empty() || (self.world_tag_union & must_tags) != must_tags {
            return;
        }
        let cx64 = cx as f64;
        let cz64 = cz as f64;
        let min_grid_x = FlatSpatialGrid::coord_index_f64(cx64 - radius);
        let max_grid_x = FlatSpatialGrid::coord_index_f64(cx64 + radius);
        let min_grid_z = FlatSpatialGrid::coord_index_f64(cz64 - radius);
        let max_grid_z = FlatSpatialGrid::coord_index_f64(cz64 + radius);

        let cell_counts = self.cell_counts.as_slice();
        let cell_starts = self.cell_starts.as_slice();
        let cell_tag_union = self.cell_tag_union.as_slice();
        let cell_tag_all = self.cell_tag_all.as_slice();
        let sorted_slots = self.sorted_slots.as_slice();
        let sorted_x = self.sorted_x.as_slice();
        let sorted_z = self.sorted_z.as_slice();
        let sorted_tags = self.sorted_tags.as_slice();

        for grid_z in min_grid_z..=max_grid_z {
            let (z_min, z_max) = cell_bounds_1d(grid_z);
            let near_dz = axis_near_dist(cz64, z_min, z_max);
            let near_dz_sq = near_dz * near_dz;
            if near_dz_sq > radius_squared {
                continue;
            }
            let z_interior = grid_z > 0 && grid_z < FLAT_GRID_DIM - 1;
            let far_dz_sq = if z_interior {
                let far_dz = (cz64 - z_min).abs().max((cz64 - z_max).abs());
                far_dz * far_dz
            } else {
                f64::INFINITY
            };
            let row_offset = grid_z * FLAT_GRID_DIM;
            for grid_x in min_grid_x..=max_grid_x {
                let cell = row_offset + grid_x;
                let count = cell_counts[cell] as usize;
                if count == 0 || (cell_tag_union[cell] & must_tags) != must_tags {
                    continue;
                }
                let (x_min, x_max) = cell_bounds_1d(grid_x);
                let near_dx = axis_near_dist(cx64, x_min, x_max);
                if near_dx * near_dx + near_dz_sq > radius_squared {
                    continue;
                }
                let fully_inside = if z_interior && grid_x > 0 && grid_x < FLAT_GRID_DIM - 1 {
                    let far_dx = (cx64 - x_min).abs().max((cx64 - x_max).abs());
                    far_dx * far_dx + far_dz_sq <= radius_squared
                } else {
                    false
                };
                let all_tags_match = (cell_tag_all[cell] & must_tags) == must_tags
                    && (cell_tag_union[cell] & cant_tags) == 0;
                if fully_inside || self.cell_sub_offset[cell] == u32::MAX {
                    let start = cell_starts[cell] as usize;
                    let end = start + count;
                    visit_cell(
                        &sorted_slots[start..end],
                        &sorted_x[start..end],
                        &sorted_z[start..end],
                        &sorted_tags[start..end],
                        all_tags_match,
                        fully_inside,
                    );
                } else {
                    let sub_base = self.cell_sub_offset[cell] as usize;
                    for sz in 0..FLAT_SUB_DIM {
                        let sz_min = z_min + (sz as f64) * FLAT_SUB_CELL_SIZE;
                        let sz_max = sz_min + FLAT_SUB_CELL_SIZE;
                        let s_near_dz = axis_near_dist(cz64, sz_min, sz_max);
                        let s_near_dz_sq = s_near_dz * s_near_dz;
                        if s_near_dz_sq > radius_squared {
                            continue;
                        }
                        let s_far_dz = (cz64 - sz_min).abs().max((cz64 - sz_max).abs());
                        let s_far_dz_sq = s_far_dz * s_far_dz;
                        let sub_row = sub_base + sz * FLAT_SUB_DIM;
                        for sx in 0..FLAT_SUB_DIM {
                            let s_idx = sub_row + sx;
                            let s_count = self.sub_counts[s_idx] as usize;
                            if s_count == 0 {
                                continue;
                            }
                            let sx_min = x_min + (sx as f64) * FLAT_SUB_CELL_SIZE;
                            let sx_max = sx_min + FLAT_SUB_CELL_SIZE;
                            let s_near_dx = axis_near_dist(cx64, sx_min, sx_max);
                            if s_near_dx * s_near_dx + s_near_dz_sq > radius_squared {
                                continue;
                            }
                            let s_far_dx = (cx64 - sx_min).abs().max((cx64 - sx_max).abs());
                            let sub_inside = s_far_dx * s_far_dx + s_far_dz_sq <= radius_squared;
                            let s_start = self.sub_starts[s_idx] as usize;
                            let s_end = s_start + s_count;
                            visit_cell(
                                &sorted_slots[s_start..s_end],
                                &sorted_x[s_start..s_end],
                                &sorted_z[s_start..s_end],
                                &sorted_tags[s_start..s_end],
                                all_tags_match,
                                sub_inside,
                            );
                        }
                    }
                }
            }
        }
    }

    fn query_radius_append(
        &self,
        cx: f32,
        cz: f32,
        radius: f64,
        radius_squared: f64,
        must_tags: u64,
        cant_tags: u64,
        out: &mut Vec<u32>,
    ) -> u64 {
        let cx64 = cx as f64;
        let cz64 = cz as f64;
        let mut candidates_examined = 0u64;
        self.for_each_radius_cell(
            cx,
            cz,
            radius,
            radius_squared,
            must_tags,
            cant_tags,
            &mut |slots, xs, zs, tags, all_tags_match, fully_inside| {
                let count = slots.len();
                candidates_examined += count as u64;
                if all_tags_match && fully_inside {
                    out.extend_from_slice(slots);
                    return;
                }
                if all_tags_match {
                    for i in 0..count {
                        let dx = xs[i] as f64 - cx64;
                        let dz = zs[i] as f64 - cz64;
                        if dx * dx + dz * dz <= radius_squared {
                            out.push(slots[i]);
                        }
                    }
                } else if fully_inside {
                    for i in 0..count {
                        let t = tags[i];
                        if t & must_tags == must_tags && t & cant_tags == 0 {
                            out.push(slots[i]);
                        }
                    }
                } else {
                    for i in 0..count {
                        let t = tags[i];
                        if t & must_tags != must_tags || t & cant_tags != 0 {
                            continue;
                        }
                        let dx = xs[i] as f64 - cx64;
                        let dz = zs[i] as f64 - cz64;
                        if dx * dx + dz * dz <= radius_squared {
                            out.push(slots[i]);
                        }
                    }
                }
            },
        );
        candidates_examined
    }

    #[inline]
    fn visit_radius_append<F>(
        &self,
        cx: f32,
        cz: f32,
        radius: f64,
        radius_squared: f64,
        must_tags: u64,
        cant_tags: u64,
        visit: &mut F,
    ) -> u64
    where
        F: FnMut(u32, f64, f64, f64),
    {
        let cx64 = cx as f64;
        let cz64 = cz as f64;
        let mut candidates_examined = 0u64;
        self.for_each_radius_cell(
            cx,
            cz,
            radius,
            radius_squared,
            must_tags,
            cant_tags,
            &mut |slots, xs, zs, tags, all_tags_match, fully_inside| {
                let count = slots.len();
                candidates_examined += count as u64;
                if all_tags_match && fully_inside {
                    for i in 0..count {
                        let dx = cx64 - xs[i] as f64;
                        let dz = cz64 - zs[i] as f64;
                        visit(slots[i], dx, dz, dx * dx + dz * dz);
                    }
                } else if all_tags_match {
                    for i in 0..count {
                        let dx = cx64 - xs[i] as f64;
                        let dz = cz64 - zs[i] as f64;
                        let dist_sq = dx * dx + dz * dz;
                        if dist_sq <= radius_squared {
                            visit(slots[i], dx, dz, dist_sq);
                        }
                    }
                } else {
                    for i in 0..count {
                        let t = tags[i];
                        if t & must_tags != must_tags || t & cant_tags != 0 {
                            continue;
                        }
                        let dx = cx64 - xs[i] as f64;
                        let dz = cz64 - zs[i] as f64;
                        let dist_sq = dx * dx + dz * dz;
                        if dist_sq <= radius_squared {
                            visit(slots[i], dx, dz, dist_sq);
                        }
                    }
                }
            },
        );
        candidates_examined
    }

    fn find_nearest_into(
        &self,
        cx: f32,
        cz: f32,
        radius: f64,
        radius_squared: f64,
        must_tags: u64,
        cant_tags: u64,
        exclude_slot: u32,
        nearest: &mut Option<(u32, f64)>,
    ) {
        let cx64 = cx as f64;
        let cz64 = cz as f64;
        self.for_each_radius_cell(
            cx,
            cz,
            radius,
            radius_squared,
            must_tags,
            cant_tags,
            &mut |slots, xs, zs, tags, all_tags_match, _fully_inside| {
                let count = slots.len();
                if all_tags_match {
                    for i in 0..count {
                        let slot = slots[i];
                        if slot == exclude_slot {
                            continue;
                        }
                        let dx = xs[i] as f64 - cx64;
                        let dz = zs[i] as f64 - cz64;
                        let distance_squared = dx * dx + dz * dz;
                        if distance_squared <= radius_squared
                            && nearest
                                .as_ref()
                                .map(|(_, best_squared)| distance_squared < *best_squared)
                                .unwrap_or(true)
                        {
                            *nearest = Some((slot, distance_squared));
                        }
                    }
                } else {
                    for i in 0..count {
                        let slot = slots[i];
                        if slot == exclude_slot {
                            continue;
                        }
                        let t = tags[i];
                        if t & must_tags != must_tags || t & cant_tags != 0 {
                            continue;
                        }
                        let dx = xs[i] as f64 - cx64;
                        let dz = zs[i] as f64 - cz64;
                        let distance_squared = dx * dx + dz * dz;
                        if distance_squared <= radius_squared
                            && nearest
                                .as_ref()
                                .map(|(_, best_squared)| distance_squared < *best_squared)
                                .unwrap_or(true)
                        {
                            *nearest = Some((slot, distance_squared));
                        }
                    }
                }
            },
        );
    }
}

/// A read-only-after-rebuild, dual-layer flat CSR spatial index.
///
/// Stationary entities stay cached in `static_layer` until `mark_static_dirty`
/// is called; `dynamic_layer` is rebuilt every tick over only moving entities.
pub struct FlatSpatialGrid {
    static_layer: FlatLayer,
    dynamic_layer: FlatLayer,
    static_dirty: bool,
    static_slots_buf: Vec<u32>,
    dynamic_slots_buf: Vec<u32>,
}

impl Default for FlatSpatialGrid {
    fn default() -> Self {
        Self::new()
    }
}

impl FlatSpatialGrid {
    pub fn new() -> Self {
        Self {
            static_layer: FlatLayer::new(),
            dynamic_layer: FlatLayer::new(),
            static_dirty: true,
            static_slots_buf: Vec::new(),
            dynamic_slots_buf: Vec::new(),
        }
    }

    #[inline]
    fn coord_index_f64(coord: f64) -> usize {
        ((coord * FLAT_INV_CELL_SIZE).floor() as i64)
            .saturating_add((FLAT_GRID_DIM / 2) as i64)
            .clamp(0, (FLAT_GRID_DIM - 1) as i64) as usize
    }

    #[inline]
    pub fn mark_static_dirty(&mut self) {
        self.static_dirty = true;
    }

    #[inline]
    pub fn dynamic_slots(&self) -> &[u32] {
        &self.dynamic_slots_buf
    }

    /// Spatially row-major sorted dynamic slots in `dynamic_layer` for cache-coherent iteration.
    #[inline]
    pub fn dynamic_sorted_slots(&self) -> &[u32] {
        &self.dynamic_layer.sorted_slots
    }

    /// Read-only borrowed views into `(dynamic_layer, static_layer)` for direct SIMD traversal.
    #[inline]
    pub fn layer_views(&self) -> (FlatLayerView<'_>, FlatLayerView<'_>) {
        (self.dynamic_layer.as_view(), self.static_layer.as_view())
    }

    /// Visits every non-empty cell across both dynamic and static layers overlapping `(cx, cz, radius)`.
    /// Passes `(slots, xs, zs, tags, all_tags_match, cell_fully_inside)`.
    #[inline]
    pub fn for_each_radius_cell<F>(
        &self,
        cx: f32,
        cz: f32,
        radius: f32,
        must_tags: u64,
        cant_tags: u64,
        mut visit_cell: F,
    ) where
        F: FnMut(&[u32], &[f32], &[f32], &[u64], bool, bool),
    {
        if !cx.is_finite() || !cz.is_finite() || !radius.is_finite() || radius < 0.0 {
            return;
        }
        let radius64 = radius as f64;
        let radius_squared = radius64 * radius64;
        self.dynamic_layer.for_each_radius_cell(
            cx,
            cz,
            radius64,
            radius_squared,
            must_tags,
            cant_tags,
            &mut visit_cell,
        );
        self.static_layer.for_each_radius_cell(
            cx,
            cz,
            radius64,
            radius_squared,
            must_tags,
            cant_tags,
            &mut visit_cell,
        );
    }

    /// Visits every non-empty cell in the dynamic layer only overlapping `(cx, cz, radius)`.
    #[inline]
    pub fn for_each_dynamic_radius_cell<F>(
        &self,
        cx: f32,
        cz: f32,
        radius: f32,
        must_tags: u64,
        cant_tags: u64,
        mut visit_cell: F,
    ) where
        F: FnMut(&[u32], &[f32], &[f32], &[u64], bool, bool),
    {
        if !cx.is_finite() || !cz.is_finite() || !radius.is_finite() || radius < 0.0 {
            return;
        }
        let radius64 = radius as f64;
        let radius_squared = radius64 * radius64;
        self.dynamic_layer.for_each_radius_cell(
            cx,
            cz,
            radius64,
            radius_squared,
            must_tags,
            cant_tags,
            &mut visit_cell,
        );
    }

    pub fn clear(&mut self) {
        self.static_layer.clear();
        self.dynamic_layer.clear();
        self.static_slots_buf.clear();
        self.dynamic_slots_buf.clear();
        self.static_dirty = true;
    }

    /// Single-layer rebuild retained for existing callers and parity tests.
    pub fn rebuild(&mut self, slots: &[u32], xs: &[f32], zs: &[f32], tags: &[u64], alive: &[u8]) {
        self.static_layer.clear();
        self.static_slots_buf.clear();
        self.dynamic_slots_buf.clear();
        self.dynamic_slots_buf.extend_from_slice(slots);
        self.dynamic_layer.rebuild_subset(slots, xs, zs, tags, alive);
        self.static_dirty = true;
    }

    /// Split rebuild: refreshes static entities only when marked dirty, and
    /// rebuilds dynamic entities every tick.
    pub fn rebuild_split(
        &mut self,
        xs: &[f32],
        zs: &[f32],
        tags: &[u64],
        alive: &[u8],
        is_dynamic_fn: impl Fn(usize) -> bool,
    ) {
        let len = xs.len().min(zs.len()).min(tags.len()).min(alive.len());
        if self.static_dirty {
            self.static_slots_buf.clear();
            self.dynamic_slots_buf.clear();
            for i in 0..len {
                if alive[i] == 0 {
                    continue;
                }
                if is_dynamic_fn(i) {
                    self.dynamic_slots_buf.push(i as u32);
                } else {
                    self.static_slots_buf.push(i as u32);
                }
            }
            self.static_layer
                .rebuild_subset(&self.static_slots_buf, xs, zs, tags, alive);
            self.static_dirty = false;
        }
        self.dynamic_layer
            .rebuild_subset(&self.dynamic_slots_buf, xs, zs, tags, alive);
    }

    pub fn query_radius(
        &self,
        cx: f32,
        cz: f32,
        radius: f32,
        must_tags: u64,
        cant_tags: u64,
        out: &mut Vec<u32>,
    ) {
        let _ = self.query_radius_counted(cx, cz, radius, must_tags, cant_tags, out);
    }

    /// Query entities and return the number of entries examined in matching grid cells.
    /// Tag and exact-distance filtering happen after a candidate is counted.
    pub fn query_radius_counted(
        &self,
        cx: f32,
        cz: f32,
        radius: f32,
        must_tags: u64,
        cant_tags: u64,
        out: &mut Vec<u32>,
    ) -> u64 {
        out.clear();
        if !cx.is_finite() || !cz.is_finite() || !radius.is_finite() || radius < 0.0 {
            return 0;
        }
        let radius = radius as f64;
        let radius_squared = radius * radius;
        self.dynamic_layer.query_radius_append(
            cx,
            cz,
            radius,
            radius_squared,
            must_tags,
            cant_tags,
            out,
        ) + self.static_layer.query_radius_append(
            cx,
            cz,
            radius,
            radius_squared,
            must_tags,
            cant_tags,
            out,
        )
    }

    /// Zero-allocation radius visitor handing `(slot, cx - x, cz - z, dist_sq)` directly
    /// from cell-contiguous CSR slices. Returns the total candidate entries examined.
    #[inline]
    pub fn visit_radius_counted<F>(
        &self,
        cx: f32,
        cz: f32,
        radius: f32,
        must_tags: u64,
        cant_tags: u64,
        mut visit: F,
    ) -> u64
    where
        F: FnMut(u32, f64, f64, f64),
    {
        if !cx.is_finite() || !cz.is_finite() || !radius.is_finite() || radius < 0.0 {
            return 0;
        }
        let radius = radius as f64;
        let radius_squared = radius * radius;
        self.dynamic_layer.visit_radius_append(
            cx,
            cz,
            radius,
            radius_squared,
            must_tags,
            cant_tags,
            &mut visit,
        ) + self.static_layer.visit_radius_append(
            cx,
            cz,
            radius,
            radius_squared,
            must_tags,
            cant_tags,
            &mut visit,
        )
    }

    pub fn find_nearest(
        &self,
        cx: f32,
        cz: f32,
        radius: f32,
        must_tags: u64,
        cant_tags: u64,
        exclude_slot: u32,
    ) -> Option<(u32, f32)> {
        if !cx.is_finite() || !cz.is_finite() || !radius.is_finite() || radius < 0.0 {
            return None;
        }
        let radius = radius as f64;
        let radius_squared = radius * radius;
        let mut nearest: Option<(u32, f64)> = None;
        self.dynamic_layer.find_nearest_into(
            cx,
            cz,
            radius,
            radius_squared,
            must_tags,
            cant_tags,
            exclude_slot,
            &mut nearest,
        );
        self.static_layer.find_nearest_into(
            cx,
            cz,
            radius,
            radius_squared,
            must_tags,
            cant_tags,
            exclude_slot,
            &mut nearest,
        );
        nearest.map(|(slot, distance_squared)| (slot, distance_squared.sqrt() as f32))
    }
}

#[cfg(test)]
mod tests {
    use super::{morton_encode_2d, FlatSpatialGrid, SpatialGrid2D, FLAT_GRID_DIM};

    fn random_u64(seed: &mut u64) -> u64 {
        let mut value = *seed;
        value ^= value << 13;
        value ^= value >> 7;
        value ^= value << 17;
        *seed = value;
        value
    }

    fn random_f32(seed: &mut u64) -> f32 {
        (random_u64(seed) as u32) as f32 / u32::MAX as f32
    }

    #[test]
    fn morton_basic() {
        assert_eq!(morton_encode_2d(1, 0), 1);
        assert_eq!(morton_encode_2d(0, 1), 2);
        assert_eq!(morton_encode_2d(3, 2), 13);
    }

    #[test]
    fn spatial_grid_2d_matches_bruteforce() {
        let mut grid = SpatialGrid2D::new(5.0);
        let mut entities = Vec::new();
        let mut seed = 7u64;
        for id in 0..1_000u32 {
            let x = random_f32(&mut seed) * 200.0 - 100.0;
            let z = random_f32(&mut seed) * 200.0 - 100.0;
            let tags = random_u64(&mut seed) & 0xff;
            entities.push((id, x, z, tags));
            grid.insert(id, x, z, tags);
        }

        let mut actual = Vec::new();
        for _ in 0..100 {
            let cx = random_f32(&mut seed) * 200.0 - 100.0;
            let cz = random_f32(&mut seed) * 200.0 - 100.0;
            let radius = random_f32(&mut seed) * 35.0;
            let must = random_u64(&mut seed) & 0xff;
            let cant = random_u64(&mut seed) & 0xff;
            grid.query_radius_into(cx, cz, radius, must, cant, &mut actual);
            actual.sort_unstable();

            let mut expected: Vec<_> = entities
                .iter()
                .filter(|(_, x, z, tags)| {
                    *tags & must == must
                        && *tags & cant == 0
                        && ((*x as f64 - cx as f64).powi(2)
                            + (*z as f64 - cz as f64).powi(2)
                            <= (radius as f64).powi(2))
                })
                .map(|(id, _, _, _)| *id)
                .collect();
            expected.sort_unstable();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn flat_spatial_grid_matches_bruteforce() {
        const ENTITY_COUNT: usize = 2_000;
        let mut slots = Vec::with_capacity(ENTITY_COUNT);
        let mut xs = Vec::with_capacity(ENTITY_COUNT);
        let mut zs = Vec::with_capacity(ENTITY_COUNT);
        let mut tags = Vec::with_capacity(ENTITY_COUNT);
        let mut alive = Vec::with_capacity(ENTITY_COUNT);
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;

        for index in 0..ENTITY_COUNT {
            let x = match index {
                0 => -2048.0,
                1 => 2048.0,
                2 => -4096.0,
                3 => 4096.0,
                4 => -0.0001,
                5 => -5e-14_f32,
                6 => -5e-14_f32,
                _ => random_f32(&mut seed) * 8_192.0 - 4_096.0,
            };
            let z = match index {
                0 => 2048.0,
                1 => -2048.0,
                2 => 4096.0,
                3 => -4096.0,
                4 => 0.0001,
                5 => 0.0,
                6 => 4.0,
                _ => random_f32(&mut seed) * 8_192.0 - 4_096.0,
            };
            slots.push(index as u32);
            xs.push(x);
            zs.push(z);
            tags.push(random_u64(&mut seed) & 0xff);
            alive.push(u8::from(index % 11 != 0));
        }

        let mut grid = FlatSpatialGrid::new();
        grid.rebuild(&slots, &xs, &zs, &tags, &alive);
        let neg_cell = 128 * FLAT_GRID_DIM + 127;
        assert_eq!(
            grid.dynamic_layer.cell_sub_offset[neg_cell],
            u32::MAX,
            "coarse phase expects cell (127, 128) to be non-subdivided"
        );
        let mut actual = Vec::new();

        let assert_query_parity = |grid: &FlatSpatialGrid,
                                   slots: &[u32],
                                   xs: &[f32],
                                   zs: &[f32],
                                   tags: &[u64],
                                   alive: &[u8],
                                   cx: f32,
                                   cz: f32,
                                   radius: f32,
                                   must: u64,
                                   cant: u64,
                                   exclude_slot: u32,
                                   actual: &mut Vec<u32>| {
            grid.query_radius(cx, cz, radius, must, cant, actual);
            actual.sort_unstable();

            let radius_squared = (radius as f64).powi(2);
            let mut expected: Vec<_> = (0..slots.len())
                .filter(|&index| {
                    alive[index] != 0
                        && tags[index] & must == must
                        && tags[index] & cant == 0
                        && (xs[index] as f64 - cx as f64).powi(2)
                            + (zs[index] as f64 - cz as f64).powi(2)
                            <= radius_squared
                })
                .map(|index| slots[index])
                .collect();
            expected.sort_unstable();
            assert_eq!(
                *actual, expected,
                "query mismatch at center ({cx}, {cz}) radius={radius}"
            );

            let expected_nearest = (0..slots.len())
                .filter(|&index| {
                    alive[index] != 0
                        && slots[index] != exclude_slot
                        && tags[index] & must == must
                        && tags[index] & cant == 0
                })
                .filter_map(|index| {
                    let dx = xs[index] as f64 - cx as f64;
                    let dz = zs[index] as f64 - cz as f64;
                    let distance_squared = dx * dx + dz * dz;
                    (distance_squared <= radius_squared)
                        .then_some((slots[index], distance_squared))
                })
                .min_by(|left, right| left.1.total_cmp(&right.1));
            let actual_nearest = grid.find_nearest(cx, cz, radius, must, cant, exclude_slot);
            match (actual_nearest, expected_nearest) {
                (
                    Some((actual_slot, actual_distance)),
                    Some((expected_slot, expected_squared)),
                ) => {
                    assert_eq!(actual_slot, expected_slot);
                    assert_eq!(actual_distance, expected_squared.sqrt() as f32);
                }
                (None, None) => {}
                (actual, expected) => {
                    panic!("nearest mismatch: actual={actual:?}, expected={expected:?}");
                }
            }
        };

        for query_index in 0..200 {
            let (cx, cz, radius, must, cant) = match query_index {
                0 => (xs[4], zs[4], 0.0, 0, 0),
                1 => (-5e-14_f32, 0.0, 0.0, 0, 0),
                2 => (-5e-14_f32, 4.0, 0.0, 0, 0),
                3 => (-1e-13_f32, 0.0, 6e-14_f32, 0, 0),
                4 => (-1e-13_f32, 4.0, 6e-14_f32, 0, 0),
                5 => (4.0_f32, 4.0_f32, 4.0_f32, 0, 0),
                _ => (
                    random_f32(&mut seed) * 10_240.0 - 5_120.0,
                    random_f32(&mut seed) * 10_240.0 - 5_120.0,
                    random_f32(&mut seed) * 700.0,
                    random_u64(&mut seed) & 0xff,
                    random_u64(&mut seed) & 0xff,
                ),
            };
            let exclude_slot = random_u64(&mut seed) as u32 % slots.len() as u32;
            assert_query_parity(
                &grid,
                &slots,
                &xs,
                &zs,
                &tags,
                &alive,
                cx,
                cz,
                radius,
                must,
                cant,
                exclude_slot,
                &mut actual,
            );
            if query_index == 1 {
                assert!(actual.contains(&5), "coarse cell missed (-5e-14, 0.0)");
            } else if query_index == 2 {
                assert!(actual.contains(&6), "coarse cell missed (-5e-14, 4.0)");
            }
        }

        // Subdivided (>= 48 entities) edge-case verification across x = 0.0 boundary
        // for both (-5e-14, 0.0) and (-5e-14, 4.0) micro-cells.
        let base_slot = slots.len() as u32;
        for i in 0..64u32 {
            let slot = base_slot + i;
            let (sx, sz) = match i % 4 {
                0 => (-6.0 + (i as f32) * 0.02, 1.5 + (i as f32) * 0.02),
                1 => (-2.0 + (i as f32) * 0.02, 1.5 + (i as f32) * 0.02),
                2 => (-6.0 + (i as f32) * 0.02, 5.5 + (i as f32) * 0.02),
                _ => (-2.0 + (i as f32) * 0.02, 5.5 + (i as f32) * 0.02),
            };
            slots.push(slot);
            xs.push(sx);
            zs.push(sz);
            tags.push(random_u64(&mut seed) & 0xff);
            alive.push(1);
        }
        let pos_base_slot = slots.len() as u32;
        for i in 0..64u32 {
            let slot = pos_base_slot + i;
            let (sx, sz) = match i % 4 {
                0 => (1.5 + (i as f32) * 0.02, 1.5 + (i as f32) * 0.02),
                1 => (5.5 + (i as f32) * 0.02, 1.5 + (i as f32) * 0.02),
                2 => (1.5 + (i as f32) * 0.02, 5.5 + (i as f32) * 0.02),
                _ => (5.5 + (i as f32) * 0.02, 5.5 + (i as f32) * 0.02),
            };
            slots.push(slot);
            xs.push(sx);
            zs.push(sz);
            tags.push(random_u64(&mut seed) & 0xff);
            alive.push(1);
        }
        grid.rebuild(&slots, &xs, &zs, &tags, &alive);
        let pos_cell = 128 * FLAT_GRID_DIM + 128;
        assert_ne!(
            grid.dynamic_layer.cell_sub_offset[neg_cell],
            u32::MAX,
            "subdivided phase expects cell (127, 128) to have >= 48 entities"
        );
        assert_ne!(
            grid.dynamic_layer.cell_sub_offset[pos_cell],
            u32::MAX,
            "subdivided phase expects cell (128, 128) to have >= 48 entities"
        );

        let subdiv_queries = [
            (-5e-14_f32, 0.0_f32, 0.0_f32),
            (-5e-14_f32, 4.0_f32, 0.0_f32),
            (-1e-13_f32, 0.0_f32, 6e-14_f32),
            (-1e-13_f32, 4.0_f32, 6e-14_f32),
            (-5e-14_f32, 0.0_f32, 3.5_f32),
            (-5e-14_f32, 4.0_f32, 3.5_f32),
            (4.0_f32, 4.0_f32, 4.0_f32),
            (0.0_f32, 4.0_f32, 1.0_f32),
        ];
        for (q_idx, (cx, cz, radius)) in subdiv_queries.into_iter().enumerate() {
            let exclude_slot = random_u64(&mut seed) as u32 % slots.len() as u32;
            assert_query_parity(
                &grid,
                &slots,
                &xs,
                &zs,
                &tags,
                &alive,
                cx,
                cz,
                radius,
                0,
                0,
                exclude_slot,
                &mut actual,
            );
            if q_idx == 0 {
                assert!(actual.contains(&5), "subdivided cell missed (-5e-14, 0.0)");
            } else if q_idx == 1 {
                assert!(actual.contains(&6), "subdivided cell missed (-5e-14, 4.0)");
            }
        }
    }

    #[test]
    fn counted_radius_reports_examined_entries_and_rejects_nan() {
        let slots: Vec<u32> = (0..128).collect();
        let xs = vec![0.0f32; 128];
        let zs = vec![0.0f32; 128];
        let tags = vec![1u64; 128];
        let alive = vec![1u8; 128];
        let mut grid = FlatSpatialGrid::new();
        grid.rebuild(&slots, &xs, &zs, &tags, &alive);

        let mut found = Vec::new();
        let candidates = grid.query_radius_counted(0.0, 0.0, 0.0, 1, 0, &mut found);
        assert_eq!(found, slots);
        assert_eq!(candidates, 128, "all colocated-cell entries were examined");
        assert_eq!(grid.query_radius_counted(f32::NAN, 0.0, 1.0, 1, 0, &mut found), 0);
        assert!(found.is_empty());
        assert_eq!(grid.query_radius_counted(0.0, 0.0, f32::NAN, 1, 0, &mut found), 0);
        assert!(found.is_empty());
    }
}
