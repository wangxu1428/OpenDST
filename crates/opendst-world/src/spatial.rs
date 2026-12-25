use std::collections::HashMap;

/// Half-width of the bounded flat grid's world, in world units.
pub const WORLD_HALF: f32 = 1024.0;
/// Width and height of one flat-grid cell, in world units.
pub const CELL_SIZE: f32 = 8.0;
/// Number of cells along each flat-grid axis (256x256 cells).
pub const GRID_DIM: usize = 256;
/// Total number of flat-grid cells.
pub const NUM_CELLS: usize = GRID_DIM * GRID_DIM;
const INV_CELL_SIZE_F64: f64 = 1.0 / (CELL_SIZE as f64);
const _: () = assert!(NUM_CELLS < (u32::MAX as usize));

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

/// A read-only-after-rebuild, flat CSR spatial index.
///
/// Rebuilds require exclusive access, while all queries take shared access and
/// can be executed concurrently from multiple threads.
struct FlatLayer {
    cell_starts: Vec<u32>,
    cell_counts: Vec<u32>,
    cell_cursor: Vec<u32>,
    cell_tag_union: Vec<u64>,
    world_tag_union: u64,
    touched_cells: Vec<u32>,
    entity_cells: Vec<u32>,
    sorted_slots: Vec<u32>,
    sorted_x: Vec<f32>,
    sorted_z: Vec<f32>,
    sorted_tags: Vec<u64>,
}

impl FlatLayer {
    fn new() -> Self {
        Self {
            cell_starts: vec![0; NUM_CELLS],
            cell_counts: vec![0; NUM_CELLS],
            cell_cursor: vec![0; NUM_CELLS],
            cell_tag_union: vec![0; NUM_CELLS],
            world_tag_union: 0,
            touched_cells: Vec::with_capacity(4096),
            entity_cells: Vec::new(),
            sorted_slots: Vec::new(),
            sorted_x: Vec::new(),
            sorted_z: Vec::new(),
            sorted_tags: Vec::new(),
        }
    }

    fn clear(&mut self) {
        for &c in &self.touched_cells {
            let idx = c as usize;
            self.cell_starts[idx] = 0;
            self.cell_counts[idx] = 0;
            self.cell_cursor[idx] = 0;
            self.cell_tag_union[idx] = 0;
        }
        self.world_tag_union = 0;
        self.touched_cells.clear();
        self.entity_cells.clear();
        self.sorted_slots.clear();
        self.sorted_x.clear();
        self.sorted_z.clear();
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
            self.cell_starts[idx] = 0;
            self.cell_tag_union[idx] = 0;
        }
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
                let cell = FlatSpatialGrid::cell_index(x, z);
                self.entity_cells[k] = cell as u32;
                let prev = self.cell_counts[cell];
                if prev == 0 {
                    self.touched_cells.push(cell as u32);
                }
                self.cell_counts[cell] = prev.saturating_add(1);
                let tag = tags[idx];
                self.cell_tag_union[cell] |= tag;
                self.world_tag_union |= tag;
            } else {
                self.entity_cells[k] = u32::MAX;
            }
        }

        let mut total = 0u32;
        for &c in &self.touched_cells {
            let cell = c as usize;
            self.cell_starts[cell] = total;
            self.cell_cursor[cell] = total;
            total = total.saturating_add(self.cell_counts[cell]);
        }

        let total = total as usize;
        self.sorted_slots.resize(total, 0);
        self.sorted_x.resize(total, 0.0);
        self.sorted_z.resize(total, 0.0);
        self.sorted_tags.resize(total, 0);

        for (k, &slot_u32) in subset_slots.iter().enumerate() {
            let cell_u16 = self.entity_cells[k];
            if cell_u16 == u32::MAX {
                continue;
            }
            let idx = slot_u32 as usize;
            let cell = cell_u16 as usize;
            let destination = self.cell_cursor[cell] as usize;
            if destination < total {
                self.sorted_slots[destination] = slot_u32;
                self.sorted_x[destination] = xs[idx];
                self.sorted_z[destination] = zs[idx];
                self.sorted_tags[destination] = tags[idx];
                self.cell_cursor[cell] = self.cell_cursor[cell].saturating_add(1);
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
        if self.sorted_slots.is_empty() || (self.world_tag_union & must_tags) != must_tags {
            return 0;
        }
        let min_x = FlatSpatialGrid::cell_index_f64(cx as f64 - radius, cz as f64);
        let max_x = FlatSpatialGrid::cell_index_f64(cx as f64 + radius, cz as f64);
        let min_z = FlatSpatialGrid::cell_index_f64(cx as f64, cz as f64 - radius);
        let max_z = FlatSpatialGrid::cell_index_f64(cx as f64, cz as f64 + radius);
        let min_grid_x = min_x % GRID_DIM;
        let max_grid_x = max_x % GRID_DIM;
        let min_grid_z = min_z / GRID_DIM;
        let max_grid_z = max_z / GRID_DIM;

        let mut candidates_examined = 0u64;
        for grid_z in min_grid_z..=max_grid_z {
            for grid_x in min_grid_x..=max_grid_x {
                let cell = grid_z * GRID_DIM + grid_x;
                let count = self.cell_counts[cell] as usize;
                if count == 0 || (self.cell_tag_union[cell] & must_tags) != must_tags {
                    continue;
                }
                let start = self.cell_starts[cell] as usize;
                let end = start + count;
                for index in start..end {
                    candidates_examined += 1;
                    let tags = self.sorted_tags[index];
                    if tags & must_tags != must_tags || tags & cant_tags != 0 {
                        continue;
                    }
                    let dx = self.sorted_x[index] as f64 - cx as f64;
                    let dz = self.sorted_z[index] as f64 - cz as f64;
                    if dx * dx + dz * dz <= radius_squared {
                        out.push(self.sorted_slots[index]);
                    }
                }
            }
        }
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
        if self.sorted_slots.is_empty() || (self.world_tag_union & must_tags) != must_tags {
            return 0;
        }
        let cx64 = cx as f64;
        let cz64 = cz as f64;
        let min_x = FlatSpatialGrid::cell_index_f64(cx64 - radius, cz64);
        let max_x = FlatSpatialGrid::cell_index_f64(cx64 + radius, cz64);
        let min_z = FlatSpatialGrid::cell_index_f64(cx64, cz64 - radius);
        let max_z = FlatSpatialGrid::cell_index_f64(cx64, cz64 + radius);
        let min_grid_x = min_x % GRID_DIM;
        let max_grid_x = max_x % GRID_DIM;
        let min_grid_z = min_z / GRID_DIM;
        let max_grid_z = max_z / GRID_DIM;

        let mut candidates_examined = 0u64;
        for grid_z in min_grid_z..=max_grid_z {
            let row_offset = grid_z * GRID_DIM;
            for grid_x in min_grid_x..=max_grid_x {
                let cell = row_offset + grid_x;
                let count = self.cell_counts[cell] as usize;
                if count == 0 || (self.cell_tag_union[cell] & must_tags) != must_tags {
                    continue;
                }
                let start = self.cell_starts[cell] as usize;
                let end = start + count;
                let slots = &self.sorted_slots[start..end];
                let xs = &self.sorted_x[start..end];
                let zs = &self.sorted_z[start..end];
                let tags = &self.sorted_tags[start..end];
                candidates_examined += count as u64;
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
        }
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
        if self.sorted_slots.is_empty() || (self.world_tag_union & must_tags) != must_tags {
            return;
        }
        let min_x = FlatSpatialGrid::cell_index_f64(cx as f64 - radius, cz as f64);
        let max_x = FlatSpatialGrid::cell_index_f64(cx as f64 + radius, cz as f64);
        let min_z = FlatSpatialGrid::cell_index_f64(cx as f64, cz as f64 - radius);
        let max_z = FlatSpatialGrid::cell_index_f64(cx as f64, cz as f64 + radius);
        let min_grid_x = min_x % GRID_DIM;
        let max_grid_x = max_x % GRID_DIM;
        let min_grid_z = min_z / GRID_DIM;
        let max_grid_z = max_z / GRID_DIM;

        for grid_z in min_grid_z..=max_grid_z {
            for grid_x in min_grid_x..=max_grid_x {
                let cell = grid_z * GRID_DIM + grid_x;
                let count = self.cell_counts[cell] as usize;
                if count == 0 || (self.cell_tag_union[cell] & must_tags) != must_tags {
                    continue;
                }
                let start = self.cell_starts[cell] as usize;
                let end = start + count;
                for index in start..end {
                    let slot = self.sorted_slots[index];
                    if slot == exclude_slot {
                        continue;
                    }
                    let tags = self.sorted_tags[index];
                    if tags & must_tags != must_tags || tags & cant_tags != 0 {
                        continue;
                    }
                    let dx = self.sorted_x[index] as f64 - cx as f64;
                    let dz = self.sorted_z[index] as f64 - cz as f64;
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
        }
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
    fn cell_index(x: f32, z: f32) -> usize {
        Self::cell_index_f64(x as f64, z as f64)
    }

    #[inline]
    fn cell_index_f64(x: f64, z: f64) -> usize {
        let grid_x = (((x + WORLD_HALF as f64) * INV_CELL_SIZE_F64).floor() as usize)
            .min(GRID_DIM - 1);
        let grid_z = (((z + WORLD_HALF as f64) * INV_CELL_SIZE_F64).floor() as usize)
            .min(GRID_DIM - 1);
        grid_z * GRID_DIM + grid_x
    }

    #[inline]
    pub fn mark_static_dirty(&mut self) {
        self.static_dirty = true;
    }

    #[inline]
    pub fn dynamic_slots(&self) -> &[u32] {
        &self.dynamic_slots_buf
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
    use super::{morton_encode_2d, FlatSpatialGrid, SpatialGrid2D};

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
                _ => random_f32(&mut seed) * 8_192.0 - 4_096.0,
            };
            let z = match index {
                0 => 2048.0,
                1 => -2048.0,
                2 => 4096.0,
                3 => -4096.0,
                4 => 0.0001,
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
        let mut actual = Vec::new();

        for query_index in 0..200 {
            let (cx, cz, radius, must, cant) = if query_index == 0 {
                (xs[4], zs[4], 0.0, 0, 0)
            } else {
                (
                    random_f32(&mut seed) * 10_240.0 - 5_120.0,
                    random_f32(&mut seed) * 10_240.0 - 5_120.0,
                    random_f32(&mut seed) * 700.0,
                    random_u64(&mut seed) & 0xff,
                    random_u64(&mut seed) & 0xff,
                )
            };
            grid.query_radius(cx, cz, radius, must, cant, &mut actual);
            actual.sort_unstable();

            let radius_squared = (radius as f64).powi(2);
            let mut expected: Vec<_> = (0..ENTITY_COUNT)
                .filter(|index| {
                    alive[*index] != 0
                        && tags[*index] & must == must
                        && tags[*index] & cant == 0
                        && (xs[*index] as f64 - cx as f64).powi(2)
                            + (zs[*index] as f64 - cz as f64).powi(2)
                            <= radius_squared
                })
                .map(|index| slots[index])
                .collect();
            expected.sort_unstable();
            assert_eq!(actual, expected, "query mismatch at center ({cx}, {cz})");

            let exclude_slot = random_u64(&mut seed) as u32 % ENTITY_COUNT as u32;
            let expected_nearest = (0..ENTITY_COUNT)
                .filter(|index| {
                    alive[*index] != 0
                        && slots[*index] != exclude_slot
                        && tags[*index] & must == must
                        && tags[*index] & cant == 0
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
                (Some((actual_slot, actual_distance)), Some((expected_slot, expected_squared))) => {
                    assert_eq!(actual_slot, expected_slot);
                    assert_eq!(actual_distance, expected_squared.sqrt() as f32);
                }
                (None, None) => {}
                (actual, expected) => {
                    panic!("nearest mismatch: actual={actual:?}, expected={expected:?}");
                }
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
