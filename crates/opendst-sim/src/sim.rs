//! Authoritative pure-Rust simulation engine.
//!
//! Each tick integrates disjoint SoA chunks, rebuilds the spatial barrier, generates
//! read-only local intents in parallel, and commits those intents in canonical order.

use std::time::Instant;

use opendst_world::spatial::{
    FlatLayerView, FLAT_CELL_SIZE, FLAT_GRID_DIM, FLAT_SUB_CELL_SIZE, FLAT_SUB_DIM, WORLD_HALF,
};
use opendst_world::{EntityId, FlatSpatialGrid, NativeComponentKind, WorldState};
use rayon::prelude::*;
use rayon::ThreadPool;

use crate::digest::compute_world_digest;
use crate::scheduler::{SimCommand, TickOutcome, TickPhaseTimings};

pub const PARALLEL_ENTITY_THRESHOLD: usize = 256;
pub const SIM_CHUNK_SIZE: usize = 512;
pub const PERCEPTION_CHUNK_SIZE: usize = 32;
pub const SIM_WORLD_BOUND: f32 = 1000.0;
pub const MAX_STEER_IMPULSE: f32 = 2.0;
pub const MAX_SIM_SPEED: f32 = 120.0;
const STEER_FIXED_SCALE: f64 = 65_536.0;
const STEER_STRENGTH: f64 = 0.01;
const HARVEST_RADIUS: f32 = 4.0;
const HARVEST_RADIUS_SQ: f64 = 16.0;
const WAKE_RADIUS: f32 = 3.0;
const WAKE_RADIUS_SQ: f64 = 9.0;

#[inline]
fn integrate_and_bounce(x: &mut f32, z: &mut f32, vx: &mut f32, vz: &mut f32, dt: f32) -> bool {
    let mut bounced = false;
    let mut nx = *x + *vx * dt;
    let mut nz = *z + *vz * dt;

    if nx > SIM_WORLD_BOUND {
        nx = SIM_WORLD_BOUND - (nx - SIM_WORLD_BOUND);
        *vx = -*vx;
        bounced = true;
    } else if nx < -SIM_WORLD_BOUND {
        nx = -SIM_WORLD_BOUND + (-SIM_WORLD_BOUND - nx);
        *vx = -*vx;
        bounced = true;
    }

    if nz > SIM_WORLD_BOUND {
        nz = SIM_WORLD_BOUND - (nz - SIM_WORLD_BOUND);
        *vz = -*vz;
        bounced = true;
    } else if nz < -SIM_WORLD_BOUND {
        nz = -SIM_WORLD_BOUND + (-SIM_WORLD_BOUND - nz);
        *vz = -*vz;
        bounced = true;
    }

    *x = nx.clamp(-SIM_WORLD_BOUND, SIM_WORLD_BOUND);
    *z = nz.clamp(-SIM_WORLD_BOUND, SIM_WORLD_BOUND);
    bounced
}

#[inline]
fn integrate_slot(
    x: &mut f32,
    z: &mut f32,
    vx: &mut f32,
    vz: &mut f32,
    alive: u8,
    dynamic: u8,
    sleeping: u8,
    dt: f32,
) -> (usize, usize) {
    if alive == 0 || dynamic == 0 || sleeping != 0 {
        return (0, 0);
    }
    (1, usize::from(integrate_and_bounce(x, z, vx, vz, dt)))
}

/// Scalar reference implementation for contiguous transform columns.
pub fn integrate_batch_scalar(
    pos_x: &mut [f32],
    pos_z: &mut [f32],
    vel_x: &mut [f32],
    vel_z: &mut [f32],
    alive: &[u8],
    dynamic: &[u8],
    sleeping: &[u8],
    dt: f32,
) -> (usize, usize) {
    let len = pos_x
        .len()
        .min(pos_z.len())
        .min(vel_x.len())
        .min(vel_z.len())
        .min(alive.len())
        .min(dynamic.len())
        .min(sleeping.len());
    let (mut active_dynamic, mut bounces) = (0usize, 0usize);
    for i in 0..len {
        let (active, bounced) = integrate_slot(
            &mut pos_x[i],
            &mut pos_z[i],
            &mut vel_x[i],
            &mut vel_z[i],
            alive[i],
            dynamic[i],
            sleeping[i],
            dt,
        );
        active_dynamic += active;
        bounces += bounced;
    }
    (active_dynamic, bounces)
}

/// Eight-wide unrolled batch with the scalar reference path for the exact tail.
pub fn integrate_batch_chunked8(
    pos_x: &mut [f32],
    pos_z: &mut [f32],
    vel_x: &mut [f32],
    vel_z: &mut [f32],
    alive: &[u8],
    dynamic: &[u8],
    sleeping: &[u8],
    dt: f32,
) -> (usize, usize) {
    let len = pos_x
        .len()
        .min(pos_z.len())
        .min(vel_x.len())
        .min(vel_z.len())
        .min(alive.len())
        .min(dynamic.len())
        .min(sleeping.len());
    let unrolled_end = len / 8 * 8;
    let (mut active_dynamic, mut bounces) = (0usize, 0usize);
    for base in (0..unrolled_end).step_by(8) {
        for i in base..base + 8 {
            let (active, bounced) = integrate_slot(
                &mut pos_x[i],
                &mut pos_z[i],
                &mut vel_x[i],
                &mut vel_z[i],
                alive[i],
                dynamic[i],
                sleeping[i],
                dt,
            );
            active_dynamic += active;
            bounces += bounced;
        }
    }
    for i in unrolled_end..len {
        let (active, bounced) = integrate_slot(
            &mut pos_x[i],
            &mut pos_z[i],
            &mut vel_x[i],
            &mut vel_z[i],
            alive[i],
            dynamic[i],
            sleeping[i],
            dt,
        );
        active_dynamic += active;
        bounces += bounced;
    }
    (active_dynamic, bounces)
}

#[derive(Debug, Default)]
pub struct SimEngine;

struct SteerChunkResult {
    local_steer: [(u32, f32, f32); PERCEPTION_CHUNK_SIZE],
    steer_len: usize,
    query_count: usize,
    candidate_pairs: u64,
    query_events: usize,
}

impl Default for SteerChunkResult {
    fn default() -> Self {
        Self {
            local_steer: [(0, 0.0, 0.0); PERCEPTION_CHUNK_SIZE],
            steer_len: 0,
            query_count: 0,
            candidate_pairs: 0,
            query_events: 0,
        }
    }
}

impl SteerChunkResult {
    #[inline]
    fn push_steer(&mut self, slot: u32, sx: f32, sz: f32) {
        let idx = self.steer_len;
        self.local_steer[idx] = (slot, sx, sz);
        self.steer_len = idx + 1;
    }
}

enum HarvestCommit {
    Small {
        target_slot: usize,
        actors: [u64; 8],
        committed: u8,
        total_hits: usize,
    },
    Large {
        target_slot: usize,
        actors: Vec<u64>,
        total_hits: usize,
    },
}

#[inline]
fn accumulate_steering_scalar_pair(
    dx: f64,
    dz: f64,
    distance_squared: f64,
    steer_x_fixed: &mut i64,
    steer_z_fixed: &mut i64,
) {
    if distance_squared > 0.0 {
        let inverse_distance = distance_squared.sqrt().recip();
        *steer_x_fixed = steer_x_fixed
            .saturating_add((dx * inverse_distance * STEER_FIXED_SCALE).round() as i64);
        *steer_z_fixed = steer_z_fixed
            .saturating_add((dz * inverse_distance * STEER_FIXED_SCALE).round() as i64);
    }
}

fn accumulate_steering_scalar(
    grid: &FlatSpatialGrid,
    cx: f32,
    cz: f32,
    query_radius: f32,
    must_tags: u64,
) -> (i64, i64, usize, u64) {
    let cx64 = cx as f64;
    let cz64 = cz as f64;
    let radius_sq = (query_radius as f64) * (query_radius as f64);
    let mut steer_x_fixed = 0i64;
    let mut steer_z_fixed = 0i64;
    let mut hit_count = 0usize;
    let mut candidates = 0u64;

    grid.for_each_radius_cell(
        cx,
        cz,
        query_radius,
        must_tags,
        0,
        |_slots, xs, zs, tags, all_tags_match, fully_inside| {
            let count = xs.len();
            candidates += count as u64;
            if all_tags_match && fully_inside {
                hit_count += count;
                for i in 0..count {
                    let dx = cx64 - xs[i] as f64;
                    let dz = cz64 - zs[i] as f64;
                    let d2 = dx * dx + dz * dz;
                    accumulate_steering_scalar_pair(
                        dx,
                        dz,
                        d2,
                        &mut steer_x_fixed,
                        &mut steer_z_fixed,
                    );
                }
            } else if all_tags_match {
                for i in 0..count {
                    let dx = cx64 - xs[i] as f64;
                    let dz = cz64 - zs[i] as f64;
                    let d2 = dx * dx + dz * dz;
                    if d2 <= radius_sq {
                        hit_count += 1;
                        accumulate_steering_scalar_pair(
                            dx,
                            dz,
                            d2,
                            &mut steer_x_fixed,
                            &mut steer_z_fixed,
                        );
                    }
                }
            } else {
                for i in 0..count {
                    if tags[i] & must_tags != must_tags {
                        continue;
                    }
                    let dx = cx64 - xs[i] as f64;
                    let dz = cz64 - zs[i] as f64;
                    let d2 = dx * dx + dz * dz;
                    if d2 <= radius_sq {
                        hit_count += 1;
                        accumulate_steering_scalar_pair(
                            dx,
                            dz,
                            d2,
                            &mut steer_x_fixed,
                            &mut steer_z_fixed,
                        );
                    }
                }
            }
        },
    );

    (steer_x_fixed, steer_z_fixed, hit_count, candidates)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn hsum_f64x4_to_i64(v: std::arch::x86_64::__m256d) -> i64 {
    let mut lanes = [0.0f64; 4];
    std::arch::x86_64::_mm256_storeu_pd(lanes.as_mut_ptr(), v);
    (lanes[0] as i64)
        .saturating_add(lanes[1] as i64)
        .saturating_add(lanes[2] as i64)
        .saturating_add(lanes[3] as i64)
}

#[cold]
#[inline(never)]
fn accumulate_slice_exact_scalar_inside(
    cx64: f64,
    cz64: f64,
    xs: &[f64],
    zs: &[f64],
    steer_x_fixed: &mut i64,
    steer_z_fixed: &mut i64,
) {
    let n = xs.len().min(zs.len());
    for i in 0..n {
        let dx = cx64 - xs[i];
        let dz = cz64 - zs[i];
        accumulate_steering_scalar_pair(dx, dz, dx * dx + dz * dz, steer_x_fixed, steer_z_fixed);
    }
}

#[cold]
#[inline(never)]
fn accumulate_slice_exact_scalar_partial(
    cx64: f64,
    cz64: f64,
    radius_sq64: f64,
    xs: &[f64],
    zs: &[f64],
    steer_x_fixed: &mut i64,
    steer_z_fixed: &mut i64,
) {
    let n = xs.len().min(zs.len());
    for i in 0..n {
        let dx = cx64 - xs[i];
        let dz = cz64 - zs[i];
        let d2 = dx * dx + dz * dz;
        if d2 <= radius_sq64 {
            accumulate_steering_scalar_pair(dx, dz, d2, steer_x_fixed, steer_z_fixed);
        }
    }
}

/// Call-free, branch-free 4-lane `f64` NR2+FMA kernel for a fully-inside contiguous `f64` slice.
/// Accumulates lane safety bitmasks across the entire slice and validates ONCE at the end;
/// in the ~0.02% case where any lane falls within `1e-6` of a half-integer tie or `(0, 1e-30)`,
/// discards the local vector sum and recomputes that single slice with exact scalar IEEE-754.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn process_slice_inside_fma(
    cx64: f64,
    cz64: f64,
    xs: &[f64],
    zs: &[f64],
    acc_x: &mut std::arch::x86_64::__m256d,
    acc_z: &mut std::arch::x86_64::__m256d,
    steer_x_fixed: &mut i64,
    steer_z_fixed: &mut i64,
) {
    use std::arch::x86_64::*;
    let count = xs.len().min(zs.len());
    if count == 0 {
        return;
    }
    let cx_v = _mm256_set1_pd(cx64);
    let cz_v = _mm256_set1_pd(cz64);
    let zero = _mm256_setzero_pd();
    let neg_half = _mm256_set1_pd(-0.5);
    let three_halves = _mm256_set1_pd(1.5);
    let scale = _mm256_set1_pd(STEER_FIXED_SCALE);
    let abs_mask = _mm256_set1_pd(f64::from_bits(0x7FFF_FFFF_FFFF_FFFF));
    let min_d2 = _mm256_set1_pd(1e-30);

    let mut lx = zero;
    let mut lz = zero;
    let mut max_err = zero;
    let mut d2_all_ok = _mm256_cmp_pd(zero, zero, _CMP_EQ_OQ);
    let vec_end = count & !3;
    let xp = xs.as_ptr();
    let zp = zs.as_ptr();
    let mut i = 0usize;
    while i < vec_end {
        let dx = _mm256_sub_pd(cx_v, _mm256_loadu_pd(xp.add(i)));
        let dz = _mm256_sub_pd(cz_v, _mm256_loadu_pd(zp.add(i)));
        let d2 = _mm256_add_pd(_mm256_mul_pd(dx, dx), _mm256_mul_pd(dz, dz));
        let safe_d2 = _mm256_max_pd(d2, min_d2);
        let y0 = _mm256_cvtps_pd(_mm_rsqrt_ps(_mm256_cvtpd_ps(safe_d2)));
        let nhd2 = _mm256_mul_pd(neg_half, safe_d2);
        let y1 = _mm256_mul_pd(
            y0,
            _mm256_fmadd_pd(nhd2, _mm256_mul_pd(y0, y0), three_halves),
        );
        let y2 = _mm256_mul_pd(
            y1,
            _mm256_fmadd_pd(nhd2, _mm256_mul_pd(y1, y1), three_halves),
        );
        let y2s = _mm256_mul_pd(y2, scale);
        let sx = _mm256_mul_pd(dx, y2s);
        let sz = _mm256_mul_pd(dz, y2s);
        let rx = _mm256_round_pd(sx, _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC);
        let rz = _mm256_round_pd(sz, _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC);
        let ex = _mm256_and_pd(abs_mask, _mm256_sub_pd(sx, rx));
        let ez = _mm256_and_pd(abs_mask, _mm256_sub_pd(sz, rz));
        max_err = _mm256_max_pd(max_err, _mm256_max_pd(ex, ez));
        let d2_ok = _mm256_or_pd(
            _mm256_cmp_pd(d2, min_d2, _CMP_GE_OQ),
            _mm256_cmp_pd(d2, zero, _CMP_EQ_OQ),
        );
        d2_all_ok = _mm256_and_pd(d2_all_ok, d2_ok);
        lx = _mm256_add_pd(lx, rx);
        lz = _mm256_add_pd(lz, rz);
        i += 4;
    }

    let rem = count - vec_end;
    if rem != 0 {
        let mut dx_arr = [0.0f64; 4];
        let mut dz_arr = [0.0f64; 4];
        dx_arr[0] = cx64 - *xp.add(vec_end);
        dz_arr[0] = cz64 - *zp.add(vec_end);
        if rem >= 2 {
            dx_arr[1] = cx64 - *xp.add(vec_end + 1);
            dz_arr[1] = cz64 - *zp.add(vec_end + 1);
        }
        if rem == 3 {
            dx_arr[2] = cx64 - *xp.add(vec_end + 2);
            dz_arr[2] = cz64 - *zp.add(vec_end + 2);
        }
        let dx = _mm256_loadu_pd(dx_arr.as_ptr());
        let dz = _mm256_loadu_pd(dz_arr.as_ptr());
        let d2 = _mm256_add_pd(_mm256_mul_pd(dx, dx), _mm256_mul_pd(dz, dz));
        let safe_d2 = _mm256_max_pd(d2, min_d2);
        let y0 = _mm256_cvtps_pd(_mm_rsqrt_ps(_mm256_cvtpd_ps(safe_d2)));
        let nhd2 = _mm256_mul_pd(neg_half, safe_d2);
        let y1 = _mm256_mul_pd(
            y0,
            _mm256_fmadd_pd(nhd2, _mm256_mul_pd(y0, y0), three_halves),
        );
        let y2 = _mm256_mul_pd(
            y1,
            _mm256_fmadd_pd(nhd2, _mm256_mul_pd(y1, y1), three_halves),
        );
        let y2s = _mm256_mul_pd(y2, scale);
        let sx = _mm256_mul_pd(dx, y2s);
        let sz = _mm256_mul_pd(dz, y2s);
        let rx = _mm256_round_pd(sx, _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC);
        let rz = _mm256_round_pd(sz, _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC);
        let ex = _mm256_and_pd(abs_mask, _mm256_sub_pd(sx, rx));
        let ez = _mm256_and_pd(abs_mask, _mm256_sub_pd(sz, rz));
        max_err = _mm256_max_pd(max_err, _mm256_max_pd(ex, ez));
        let d2_ok = _mm256_or_pd(
            _mm256_cmp_pd(d2, min_d2, _CMP_GE_OQ),
            _mm256_cmp_pd(d2, zero, _CMP_EQ_OQ),
        );
        d2_all_ok = _mm256_and_pd(d2_all_ok, d2_ok);
        lx = _mm256_add_pd(lx, rx);
        lz = _mm256_add_pd(lz, rz);
    }

    let safe_thresh = _mm256_set1_pd(0.499_999);
    let all_ok = _mm256_and_pd(d2_all_ok, _mm256_cmp_pd(max_err, safe_thresh, _CMP_LT_OQ));
    if _mm256_movemask_pd(all_ok) == 0xF {
        *acc_x = _mm256_add_pd(*acc_x, lx);
        *acc_z = _mm256_add_pd(*acc_z, lz);
    } else {
        accumulate_slice_exact_scalar_inside(cx64, cz64, xs, zs, steer_x_fixed, steer_z_fixed);
    }
}

/// Call-free 4-lane branchless `f64` NR2+FMA kernel for a partial `f64` slice with
/// deferred once-per-slice validation.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn process_slice_partial_fma(
    cx64: f64,
    cz64: f64,
    radius_sq64: f64,
    xs: &[f64],
    zs: &[f64],
    acc_x: &mut std::arch::x86_64::__m256d,
    acc_z: &mut std::arch::x86_64::__m256d,
    steer_x_fixed: &mut i64,
    steer_z_fixed: &mut i64,
    hit_count: &mut usize,
) {
    use std::arch::x86_64::*;
    let count = xs.len().min(zs.len());
    if count == 0 {
        return;
    }
    let cx_v = _mm256_set1_pd(cx64);
    let cz_v = _mm256_set1_pd(cz64);
    let r2_v = _mm256_set1_pd(radius_sq64);
    let zero = _mm256_setzero_pd();
    let neg_half = _mm256_set1_pd(-0.5);
    let three_halves = _mm256_set1_pd(1.5);
    let scale = _mm256_set1_pd(STEER_FIXED_SCALE);
    let abs_mask = _mm256_set1_pd(f64::from_bits(0x7FFF_FFFF_FFFF_FFFF));
    let min_d2 = _mm256_set1_pd(1e-30);
    let safe_thresh = _mm256_set1_pd(0.499_999);

    let mut lx = zero;
    let mut lz = zero;
    let mut any_bad = zero;
    let mut local_hits = 0usize;
    let vec_end = count & !3;
    let xp = xs.as_ptr();
    let zp = zs.as_ptr();
    let mut i = 0usize;
    while i < vec_end {
        let dx = _mm256_sub_pd(cx_v, _mm256_loadu_pd(xp.add(i)));
        let dz = _mm256_sub_pd(cz_v, _mm256_loadu_pd(zp.add(i)));
        let d2 = _mm256_add_pd(_mm256_mul_pd(dx, dx), _mm256_mul_pd(dz, dz));
        let in_rad = _mm256_cmp_pd(d2, r2_v, _CMP_LE_OQ);
        let mask = _mm256_movemask_pd(in_rad) as u32;
        if mask != 0 {
            local_hits += mask.count_ones() as usize;
            let safe_d2 = _mm256_max_pd(_mm256_and_pd(in_rad, d2), min_d2);
            let y0 = _mm256_cvtps_pd(_mm_rsqrt_ps(_mm256_cvtpd_ps(safe_d2)));
            let nhd2 = _mm256_mul_pd(neg_half, safe_d2);
            let y1 = _mm256_mul_pd(
                y0,
                _mm256_fmadd_pd(nhd2, _mm256_mul_pd(y0, y0), three_halves),
            );
            let y2 = _mm256_mul_pd(
                y1,
                _mm256_fmadd_pd(nhd2, _mm256_mul_pd(y1, y1), three_halves),
            );
            let y2s = _mm256_mul_pd(y2, scale);
            let sx = _mm256_mul_pd(_mm256_and_pd(in_rad, dx), y2s);
            let sz = _mm256_mul_pd(_mm256_and_pd(in_rad, dz), y2s);
            let rx = _mm256_round_pd(sx, _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC);
            let rz = _mm256_round_pd(sz, _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC);
            let ex = _mm256_and_pd(abs_mask, _mm256_sub_pd(sx, rx));
            let ez = _mm256_and_pd(abs_mask, _mm256_sub_pd(sz, rz));
            let err_ok = _mm256_cmp_pd(_mm256_max_pd(ex, ez), safe_thresh, _CMP_LT_OQ);
            let d2_ok = _mm256_or_pd(
                _mm256_cmp_pd(d2, min_d2, _CMP_GE_OQ),
                _mm256_cmp_pd(d2, zero, _CMP_EQ_OQ),
            );
            any_bad = _mm256_or_pd(any_bad, _mm256_andnot_pd(_mm256_and_pd(d2_ok, err_ok), in_rad));
            lx = _mm256_add_pd(lx, rx);
            lz = _mm256_add_pd(lz, rz);
        }
        i += 4;
    }

    let rem = count - vec_end;
    if rem != 0 {
        let mut dx_arr = [1e15_f64; 4];
        let mut dz_arr = [0.0f64; 4];
        dx_arr[0] = cx64 - *xp.add(vec_end);
        dz_arr[0] = cz64 - *zp.add(vec_end);
        if rem >= 2 {
            dx_arr[1] = cx64 - *xp.add(vec_end + 1);
            dz_arr[1] = cz64 - *zp.add(vec_end + 1);
        }
        if rem == 3 {
            dx_arr[2] = cx64 - *xp.add(vec_end + 2);
            dz_arr[2] = cz64 - *zp.add(vec_end + 2);
        }
        let dx = _mm256_loadu_pd(dx_arr.as_ptr());
        let dz = _mm256_loadu_pd(dz_arr.as_ptr());
        let d2 = _mm256_add_pd(_mm256_mul_pd(dx, dx), _mm256_mul_pd(dz, dz));
        let in_rad = _mm256_cmp_pd(d2, r2_v, _CMP_LE_OQ);
        let mask = (_mm256_movemask_pd(in_rad) as u32) & ((1u32 << rem) - 1);
        if mask != 0 {
            local_hits += mask.count_ones() as usize;
            let safe_d2 = _mm256_max_pd(_mm256_and_pd(in_rad, d2), min_d2);
            let y0 = _mm256_cvtps_pd(_mm_rsqrt_ps(_mm256_cvtpd_ps(safe_d2)));
            let nhd2 = _mm256_mul_pd(neg_half, safe_d2);
            let y1 = _mm256_mul_pd(
                y0,
                _mm256_fmadd_pd(nhd2, _mm256_mul_pd(y0, y0), three_halves),
            );
            let y2 = _mm256_mul_pd(
                y1,
                _mm256_fmadd_pd(nhd2, _mm256_mul_pd(y1, y1), three_halves),
            );
            let y2s = _mm256_mul_pd(y2, scale);
            let sx = _mm256_mul_pd(_mm256_and_pd(in_rad, dx), y2s);
            let sz = _mm256_mul_pd(_mm256_and_pd(in_rad, dz), y2s);
            let rx = _mm256_round_pd(sx, _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC);
            let rz = _mm256_round_pd(sz, _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC);
            let ex = _mm256_and_pd(abs_mask, _mm256_sub_pd(sx, rx));
            let ez = _mm256_and_pd(abs_mask, _mm256_sub_pd(sz, rz));
            let err_ok = _mm256_cmp_pd(_mm256_max_pd(ex, ez), safe_thresh, _CMP_LT_OQ);
            let d2_ok = _mm256_or_pd(
                _mm256_cmp_pd(d2, min_d2, _CMP_GE_OQ),
                _mm256_cmp_pd(d2, zero, _CMP_EQ_OQ),
            );
            any_bad = _mm256_or_pd(any_bad, _mm256_andnot_pd(_mm256_and_pd(d2_ok, err_ok), in_rad));
            lx = _mm256_add_pd(lx, rx);
            lz = _mm256_add_pd(lz, rz);
        }
    }

    *hit_count += local_hits;
    if _mm256_movemask_pd(any_bad) == 0 {
        *acc_x = _mm256_add_pd(*acc_x, lx);
        *acc_z = _mm256_add_pd(*acc_z, lz);
    } else {
        accumulate_slice_exact_scalar_partial(
            cx64,
            cz64,
            radius_sq64,
            xs,
            zs,
            steer_x_fixed,
            steer_z_fixed,
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[inline]
fn grid_coord_f64(coord: f64) -> usize {
    ((coord * (1.0 / FLAT_CELL_SIZE)).floor() as i64)
        .saturating_add((FLAT_GRID_DIM / 2) as i64)
        .clamp(0, (FLAT_GRID_DIM - 1) as i64) as usize
}

#[cfg(target_arch = "x86_64")]
#[inline]
fn flat_cell_bounds_1d(grid_coord: usize) -> (f64, f64) {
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

#[cfg(target_arch = "x86_64")]
#[inline]
fn flat_axis_near_dist(c: f64, min: f64, max: f64) -> f64 {
    if c < min {
        min - c
    } else if c > max {
        c - max
    } else {
        0.0
    }
}

/// Full-AVX2+FMA single-layer radius steering pass traversing coarse 8x8 cells and on-demand
/// micro-cells for partial dense cells with register-resident `f64` exact integer accumulators.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn accumulate_layer_steering_avx2_fma(
    view: FlatLayerView<'_>,
    cx64: f64,
    cz64: f64,
    radius64: f64,
    radius_sq64: f64,
    must_tags: u64,
    acc_x: &mut std::arch::x86_64::__m256d,
    acc_z: &mut std::arch::x86_64::__m256d,
    steer_x_fixed: &mut i64,
    steer_z_fixed: &mut i64,
    hit_count: &mut usize,
    candidates: &mut u64,
) {
    if view.sorted_slots.is_empty() || (view.world_tag_union & must_tags) != must_tags {
        return;
    }
    let min_grid_x = grid_coord_f64(cx64 - radius64);
    let max_grid_x = grid_coord_f64(cx64 + radius64);
    let min_grid_z = grid_coord_f64(cz64 - radius64);
    let max_grid_z = grid_coord_f64(cz64 + radius64);

    let cell_counts = view.cell_counts;
    let cell_starts = view.cell_starts;
    let cell_sub_offset = view.cell_sub_offset;
    let sub_starts = view.sub_starts;
    let sub_counts = view.sub_counts;
    let cell_tag_union = view.cell_tag_union;
    let cell_tag_all = view.cell_tag_all;
    let sorted_x64 = view.sorted_x64;
    let sorted_z64 = view.sorted_z64;
    let sorted_tags = view.sorted_tags;

    for grid_z in min_grid_z..=max_grid_z {
        let (z_min, z_max) = flat_cell_bounds_1d(grid_z);
        let near_dz = flat_axis_near_dist(cz64, z_min, z_max);
        let near_dz_sq = near_dz * near_dz;
        if near_dz_sq > radius_sq64 {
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
            let (x_min, x_max) = flat_cell_bounds_1d(grid_x);
            let near_dx = flat_axis_near_dist(cx64, x_min, x_max);
            if near_dx * near_dx + near_dz_sq > radius_sq64 {
                continue;
            }
            let fully_inside = if z_interior && grid_x > 0 && grid_x < FLAT_GRID_DIM - 1 {
                let far_dx = (cx64 - x_min).abs().max((cx64 - x_max).abs());
                far_dx * far_dx + far_dz_sq <= radius_sq64
            } else {
                false
            };
            let all_tags_match = (cell_tag_all[cell] & must_tags) == must_tags;

            if !all_tags_match {
                if fully_inside || cell_sub_offset[cell] == u32::MAX {
                    let start = cell_starts[cell] as usize;
                    let end = start + count;
                    let xs = &sorted_x64[start..end];
                    let zs = &sorted_z64[start..end];
                    let tags = &sorted_tags[start..end];
                    *candidates += count as u64;
                    for i in 0..count {
                        if tags[i] & must_tags != must_tags {
                            continue;
                        }
                        let dx = cx64 - xs[i];
                        let dz = cz64 - zs[i];
                        let d2 = dx * dx + dz * dz;
                        if d2 <= radius_sq64 {
                            *hit_count += 1;
                            accumulate_steering_scalar_pair(
                                dx,
                                dz,
                                d2,
                                steer_x_fixed,
                                steer_z_fixed,
                            );
                        }
                    }
                } else {
                    let sub_base = cell_sub_offset[cell] as usize;
                    for sz in 0..FLAT_SUB_DIM {
                        let sz_min = z_min + (sz as f64) * FLAT_SUB_CELL_SIZE;
                        let sz_max = sz_min + FLAT_SUB_CELL_SIZE;
                        let s_near_dz = flat_axis_near_dist(cz64, sz_min, sz_max);
                        let s_near_dz_sq = s_near_dz * s_near_dz;
                        if s_near_dz_sq > radius_sq64 {
                            continue;
                        }
                        let sub_row = sub_base + sz * FLAT_SUB_DIM;
                        for sx in 0..FLAT_SUB_DIM {
                            let s_idx = sub_row + sx;
                            let s_count = sub_counts[s_idx] as usize;
                            if s_count == 0 {
                                continue;
                            }
                            let sx_min = x_min + (sx as f64) * FLAT_SUB_CELL_SIZE;
                            let sx_max = sx_min + FLAT_SUB_CELL_SIZE;
                            let s_near_dx = flat_axis_near_dist(cx64, sx_min, sx_max);
                            if s_near_dx * s_near_dx + s_near_dz_sq > radius_sq64 {
                                continue;
                            }
                            let s_start = sub_starts[s_idx] as usize;
                            let s_end = s_start + s_count;
                            let xs = &sorted_x64[s_start..s_end];
                            let zs = &sorted_z64[s_start..s_end];
                            let tags = &sorted_tags[s_start..s_end];
                            *candidates += s_count as u64;
                            for i in 0..s_count {
                                if tags[i] & must_tags != must_tags {
                                    continue;
                                }
                                let dx = cx64 - xs[i];
                                let dz = cz64 - zs[i];
                                let d2 = dx * dx + dz * dz;
                                if d2 <= radius_sq64 {
                                    *hit_count += 1;
                                    accumulate_steering_scalar_pair(
                                        dx,
                                        dz,
                                        d2,
                                        steer_x_fixed,
                                        steer_z_fixed,
                                    );
                                }
                            }
                        }
                    }
                }
                continue;
            }

            if fully_inside {
                let start = cell_starts[cell] as usize;
                let end = start + count;
                *candidates += count as u64;
                *hit_count += count;
                process_slice_inside_fma(
                    cx64,
                    cz64,
                    &sorted_x64[start..end],
                    &sorted_z64[start..end],
                    acc_x,
                    acc_z,
                    steer_x_fixed,
                    steer_z_fixed,
                );
            } else if cell_sub_offset[cell] == u32::MAX {
                let start = cell_starts[cell] as usize;
                let end = start + count;
                *candidates += count as u64;
                process_slice_partial_fma(
                    cx64,
                    cz64,
                    radius_sq64,
                    &sorted_x64[start..end],
                    &sorted_z64[start..end],
                    acc_x,
                    acc_z,
                    steer_x_fixed,
                    steer_z_fixed,
                    hit_count,
                );
            } else {
                let sub_base = cell_sub_offset[cell] as usize;
                for sz in 0..FLAT_SUB_DIM {
                    let sz_min = z_min + (sz as f64) * FLAT_SUB_CELL_SIZE;
                    let sz_max = sz_min + FLAT_SUB_CELL_SIZE;
                    let s_near_dz = flat_axis_near_dist(cz64, sz_min, sz_max);
                    let s_near_dz_sq = s_near_dz * s_near_dz;
                    if s_near_dz_sq > radius_sq64 {
                        continue;
                    }
                    let s_far_dz = (cz64 - sz_min).abs().max((cz64 - sz_max).abs());
                    let s_far_dz_sq = s_far_dz * s_far_dz;
                    let sub_row = sub_base + sz * FLAT_SUB_DIM;
                    for sx in 0..FLAT_SUB_DIM {
                        let s_idx = sub_row + sx;
                        let s_count = sub_counts[s_idx] as usize;
                        if s_count == 0 {
                            continue;
                        }
                        let sx_min = x_min + (sx as f64) * FLAT_SUB_CELL_SIZE;
                        let sx_max = sx_min + FLAT_SUB_CELL_SIZE;
                        let s_near_dx = flat_axis_near_dist(cx64, sx_min, sx_max);
                        if s_near_dx * s_near_dx + s_near_dz_sq > radius_sq64 {
                            continue;
                        }
                        let s_start = sub_starts[s_idx] as usize;
                        let s_end = s_start + s_count;
                        *candidates += s_count as u64;
                        let s_far_dx = (cx64 - sx_min).abs().max((cx64 - sx_max).abs());
                        if s_far_dx * s_far_dx + s_far_dz_sq <= radius_sq64 {
                            *hit_count += s_count;
                            process_slice_inside_fma(
                                cx64,
                                cz64,
                                &sorted_x64[s_start..s_end],
                                &sorted_z64[s_start..s_end],
                                acc_x,
                                acc_z,
                                steer_x_fixed,
                                steer_z_fixed,
                            );
                        } else {
                            process_slice_partial_fma(
                                cx64,
                                cz64,
                                radius_sq64,
                                &sorted_x64[s_start..s_end],
                                &sorted_z64[s_start..s_end],
                                acc_x,
                                acc_z,
                                steer_x_fixed,
                                steer_z_fixed,
                                hit_count,
                            );
                        }
                    }
                }
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn run_steer_slice_avx2_fma(
    slots_chunk: &[u32],
    grid: &FlatSpatialGrid,
    sleeping: &[u8],
    pos_x: &[f32],
    pos_z: &[f32],
    query_radius: f32,
    stride: usize,
    must_tags: u64,
) -> SteerChunkResult {
    use std::arch::x86_64::*;
    let mut result = SteerChunkResult::default();
    let (dyn_view, sta_view) = grid.layer_views();
    let radius64 = query_radius as f64;
    let radius_sq64 = radius64 * radius64;

    for &slot_u32 in slots_chunk {
        let slot = slot_u32 as usize;
        if sleeping[slot] != 0 || slot % stride != 0 {
            continue;
        }
        let cx = pos_x[slot];
        let cz = pos_z[slot];
        if !cx.is_finite() || !cz.is_finite() {
            result.query_count += 1;
            continue;
        }
        let cx64 = cx as f64;
        let cz64 = cz as f64;
        let mut acc_x = _mm256_setzero_pd();
        let mut acc_z = _mm256_setzero_pd();
        let mut steer_x_fixed = 0i64;
        let mut steer_z_fixed = 0i64;
        let mut hit_count = 0usize;
        let mut candidates = 0u64;

        accumulate_layer_steering_avx2_fma(
            dyn_view,
            cx64,
            cz64,
            radius64,
            radius_sq64,
            must_tags,
            &mut acc_x,
            &mut acc_z,
            &mut steer_x_fixed,
            &mut steer_z_fixed,
            &mut hit_count,
            &mut candidates,
        );
        accumulate_layer_steering_avx2_fma(
            sta_view,
            cx64,
            cz64,
            radius64,
            radius_sq64,
            must_tags,
            &mut acc_x,
            &mut acc_z,
            &mut steer_x_fixed,
            &mut steer_z_fixed,
            &mut hit_count,
            &mut candidates,
        );

        steer_x_fixed = steer_x_fixed.saturating_add(hsum_f64x4_to_i64(acc_x));
        steer_z_fixed = steer_z_fixed.saturating_add(hsum_f64x4_to_i64(acc_z));

        result.candidate_pairs += candidates;
        result.query_count += 1;
        if hit_count > 1 {
            result.query_events += 1;
        }
        let steer_x = (steer_x_fixed as f64 / STEER_FIXED_SCALE * STEER_STRENGTH) as f32;
        let steer_z = (steer_z_fixed as f64 / STEER_FIXED_SCALE * STEER_STRENGTH) as f32;
        if steer_x != 0.0 || steer_z != 0.0 {
            result.push_steer(slot_u32, steer_x, steer_z);
        }
    }
    result
}

#[inline]
fn accumulate_steering_radius(
    grid: &FlatSpatialGrid,
    cx: f32,
    cz: f32,
    query_radius: f32,
    must_tags: u64,
) -> (i64, i64, usize, u64) {
    accumulate_steering_scalar(grid, cx, cz, query_radius, must_tags)
}

impl SimEngine {
    pub fn new() -> Self {
        Self
    }

    /// Execute one authoritative simulation tick on `world` using the supplied shared `pool`.
    pub fn step_tick(
        &self,
        world: &mut WorldState,
        dt: f32,
        commands: &[SimCommand],
        pool: &ThreadPool,
        query_radius: f32,
        query_stride: usize,
    ) -> TickOutcome {
        let tick_start = Instant::now();
        let mut event_count = 0usize;
        let mut structural_mutations = 0usize;

        // Phase 1: canonical command order followed by mandatory due-wake processing.
        let intake_start = Instant::now();
        let mut command_order: Vec<usize> = (0..commands.len()).collect();
        command_order.sort_by_key(|&index| (command_rank(&commands[index]), index));
        for index in command_order {
            match &commands[index] {
                SimCommand::Spawn {
                    prefab,
                    x,
                    z,
                    vx,
                    vz,
                    native_mask,
                    dynamic,
                    health,
                    resource_charges,
                } => {
                    world.spawn_entity_full(
                        prefab,
                        *x,
                        *z,
                        *vx,
                        *vz,
                        *native_mask,
                        *dynamic,
                        *health,
                        *resource_charges,
                    );
                    event_count += 1;
                    structural_mutations += 1;
                }
                SimCommand::Despawn { entity } => {
                    if world.despawn_entity(*entity) {
                        event_count += 1;
                        structural_mutations += 1;
                    }
                }
                SimCommand::SetVelocity { entity, vx, vz } => {
                    if world.set_velocity(*entity, *vx, *vz) {
                        event_count += 1;
                    }
                }
                SimCommand::SetPosition { entity, x, z } => {
                    if world.set_position(*entity, *x, *z) {
                        event_count += 1;
                    }
                }
                SimCommand::ConsumeResource {
                    entity,
                    amount,
                    actor,
                } => {
                    if let (Some(target_slot), Some(actor_slot)) =
                        (world.resolve_slot(*entity), world.resolve_slot(*actor))
                    {
                        let available = world.resource_charges[target_slot];
                        if *amount > 0 && available >= *amount {
                            world.resource_charges[target_slot] = available - *amount;
                            world.harvest_count[actor_slot] =
                                world.harvest_count[actor_slot].saturating_add(*amount as u32);
                            event_count += 1;
                        }
                    }
                }
                SimCommand::ApplyDamage { entity, amount } => {
                    if let Some(slot) = world.resolve_slot(*entity) {
                        world.health[slot] = (world.health[slot] - *amount).max(0.0);
                        event_count += 1;
                    }
                }
                SimCommand::SetSleeping {
                    entity,
                    sleeping,
                    wake_tick,
                } => {
                    if world.set_sleeping(*entity, *sleeping, *wake_tick) {
                        event_count += 1;
                        structural_mutations += 1;
                    }
                }
            }
        }
        let next_tick = world.tick().saturating_add(1);
        for slot in 0..world.slot_count() {
            if world.alive[slot] != 0
                && world.sleeping[slot] != 0
                && world.wake_tick[slot] <= next_tick
            {
                world.sleeping[slot] = 0;
                world.wake_tick[slot] = u64::MAX;
                event_count += 1;
                structural_mutations += 1;
            }
        }
        let queue_wait_us = intake_start.elapsed().as_micros() as u64;

        let slot_count = world.slot_count();
        let use_parallel = world.active_count() >= PARALLEL_ENTITY_THRESHOLD
            && pool.current_num_threads() > 1;

        // Phase 2: contiguous disjoint transform integration, inline below the threshold.
        let compute_start = Instant::now();
        let (_integrated_dynamic_entities, bounce_events) = if use_parallel {
            pool.install(|| {
                let pos_x = world.pos_x.as_mut_slice();
                let pos_z = world.pos_z.as_mut_slice();
                let vel_x = world.vel_x.as_mut_slice();
                let vel_z = world.vel_z.as_mut_slice();
                let alive = world.alive.as_slice();
                let dynamic = world.dynamic_flag.as_slice();
                let sleeping = world.sleeping.as_slice();
                pos_x
                    .par_chunks_mut(SIM_CHUNK_SIZE)
                    .zip(pos_z.par_chunks_mut(SIM_CHUNK_SIZE))
                    .zip(vel_x.par_chunks_mut(SIM_CHUNK_SIZE))
                    .zip(vel_z.par_chunks_mut(SIM_CHUNK_SIZE))
                    .zip(alive.par_chunks(SIM_CHUNK_SIZE))
                    .zip(dynamic.par_chunks(SIM_CHUNK_SIZE))
                    .zip(sleeping.par_chunks(SIM_CHUNK_SIZE))
                    .map(|((((((cx, cz), cvx), cvz), calive), cdyn), csleep)| {
                        integrate_batch_chunked8(cx, cz, cvx, cvz, calive, cdyn, csleep, dt)
                    })
                    .reduce(|| (0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
            })
        } else {
            integrate_batch_scalar(
                &mut world.pos_x,
                &mut world.pos_z,
                &mut world.vel_x,
                &mut world.vel_z,
                &world.alive,
                &world.dynamic_flag,
                &world.sleeping,
                dt,
            )
        };
        event_count += bounce_events;
        let integrate_us = compute_start.elapsed().as_micros() as u64;

        // Phase 3: spatial index barrier. Static slots remain cached until marked dirty.
        let barrier_start = Instant::now();
        world.rebuild_spatial_grid();
        let barrier_us = barrier_start.elapsed().as_micros() as u64;

        // Phase 4: spatially coherent perception steering + target-driven intent resolution.
        let perception_start = Instant::now();
        let transform_bit = NativeComponentKind::Transform.bit();
        let stride = query_stride.max(1);
        let perception_enabled = query_radius.is_finite() && query_radius > 0.0;

        let mut visible_entities = 0usize;
        let mut resource_targets: Vec<usize> = Vec::new();
        let mut sleep_targets: Vec<usize> = Vec::new();
        {
            let alive = world.alive.as_slice();
            let pos_x = world.pos_x.as_slice();
            let pos_z = world.pos_z.as_slice();
            let masks = world.native_masks.as_slice();
            let resource_charges = world.resource_charges.as_slice();
            let sleeping = world.sleeping.as_slice();
            for slot in 0..slot_count {
                if alive[slot] == 0 {
                    continue;
                }
                let x = pos_x[slot];
                let z = pos_z[slot];
                if x >= -128.0 && x <= 128.0 && z >= -128.0 && z <= 128.0 {
                    visible_entities += 1;
                }
                if perception_enabled
                    && (masks[slot] & transform_bit) == transform_bit
                    && x.is_finite()
                    && z.is_finite()
                {
                    if resource_charges[slot] > 0 {
                        resource_targets.push(slot);
                    }
                    if sleeping[slot] != 0 {
                        sleep_targets.push(slot);
                    }
                }
            }
        }

        #[cfg(target_arch = "x86_64")]
        let use_avx2_fma =
            std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma");
        #[cfg(not(target_arch = "x86_64"))]
        let use_avx2_fma = false;

        let mut query_count = 0usize;
        let mut candidate_pairs = 0u64;
        let mut query_events = 0usize;
        let mut steer_chunks: Vec<SteerChunkResult> = Vec::new();
        let mut harvest_commits: Vec<HarvestCommit> = Vec::new();
        let mut wake_commits: Vec<(usize, usize)> = Vec::new();

        if perception_enabled {
            let grid = world.spatial_grid();
            let alive = world.alive.as_slice();
            let dynamic = world.dynamic_flag.as_slice();
            let sleeping = world.sleeping.as_slice();
            let pos_x = world.pos_x.as_slice();
            let pos_z = world.pos_z.as_slice();
            let generations = world.generations.as_slice();
            let resource_charges = world.resource_charges.as_slice();

            let dynamic_sorted = grid.dynamic_sorted_slots();
            let use_spatial_order = dynamic_sorted.len() == grid.dynamic_slots().len();
            let use_avx2_fast =
                use_avx2_fma && query_radius >= 1e-6 && query_radius <= 1e14;

            if use_spatial_order {
                let run_steer_slice = |slots_chunk: &[u32]| {
                    #[cfg(target_arch = "x86_64")]
                    if use_avx2_fast {
                        // SAFETY: Guarded by `is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma")`.
                        return unsafe {
                            run_steer_slice_avx2_fma(
                                slots_chunk,
                                grid,
                                sleeping,
                                pos_x,
                                pos_z,
                                query_radius,
                                stride,
                                transform_bit,
                            )
                        };
                    }
                    let mut result = SteerChunkResult::default();
                    for &slot_u32 in slots_chunk {
                        let slot = slot_u32 as usize;
                        if sleeping[slot] != 0 || slot % stride != 0 {
                            continue;
                        }
                        let (steer_x_fixed, steer_z_fixed, hit_count, examined) =
                            accumulate_steering_radius(
                                grid,
                                pos_x[slot],
                                pos_z[slot],
                                query_radius,
                                transform_bit,
                            );
                        result.candidate_pairs += examined;
                        result.query_count += 1;
                        if hit_count > 1 {
                            result.query_events += 1;
                        }
                        let steer_x =
                            (steer_x_fixed as f64 / STEER_FIXED_SCALE * STEER_STRENGTH) as f32;
                        let steer_z =
                            (steer_z_fixed as f64 / STEER_FIXED_SCALE * STEER_STRENGTH) as f32;
                        if steer_x != 0.0 || steer_z != 0.0 {
                            result.push_steer(slot_u32, steer_x, steer_z);
                        }
                    }
                    result
                };
                steer_chunks = if use_parallel {
                    pool.install(|| {
                        dynamic_sorted
                            .par_chunks(PERCEPTION_CHUNK_SIZE)
                            .map(run_steer_slice)
                            .collect()
                    })
                } else {
                    dynamic_sorted
                        .chunks(PERCEPTION_CHUNK_SIZE)
                        .map(run_steer_slice)
                        .collect()
                };
            } else {
                let chunks = slot_count.div_ceil(PERCEPTION_CHUNK_SIZE);
                let run_chunk = |chunk_index: usize| {
                    let chunk_start = chunk_index * PERCEPTION_CHUNK_SIZE;
                    let chunk_end = (chunk_start + PERCEPTION_CHUNK_SIZE).min(slot_count);
                    let mut result = SteerChunkResult::default();
                    for slot in chunk_start..chunk_end {
                        if alive[slot] == 0
                            || dynamic[slot] == 0
                            || sleeping[slot] != 0
                            || slot % stride != 0
                        {
                            continue;
                        }
                        let (steer_x_fixed, steer_z_fixed, hit_count, examined) =
                            accumulate_steering_radius(
                                grid,
                                pos_x[slot],
                                pos_z[slot],
                                query_radius,
                                transform_bit,
                            );
                        result.candidate_pairs += examined;
                        result.query_count += 1;
                        if hit_count > 1 {
                            result.query_events += 1;
                        }
                        let steer_x =
                            (steer_x_fixed as f64 / STEER_FIXED_SCALE * STEER_STRENGTH) as f32;
                        let steer_z =
                            (steer_z_fixed as f64 / STEER_FIXED_SCALE * STEER_STRENGTH) as f32;
                        if steer_x != 0.0 || steer_z != 0.0 {
                            result.push_steer(slot as u32, steer_x, steer_z);
                        }
                    }
                    result
                };
                steer_chunks = if use_parallel {
                    pool.install(|| (0..chunks).into_par_iter().map(run_chunk).collect())
                } else {
                    (0..chunks).map(run_chunk).collect()
                };
            }

            // Target-driven HarvestResource resolution: query dynamic actors within min(query_radius, 4.0)
            // and keep only the `charges` smallest `actor.to_raw()` (exact parity with canonical sort).
            if !resource_targets.is_empty() {
                let harvest_r = query_radius.min(HARVEST_RADIUS);
                let harvest_r_sq =
                    ((query_radius as f64) * (query_radius as f64)).min(HARVEST_RADIUS_SQ);
                let resolve_harvest = |&target_slot: &usize| -> HarvestCommit {
                    let k = resource_charges[target_slot] as usize;
                    let tx = pos_x[target_slot];
                    let tz = pos_z[target_slot];
                    let tx64 = tx as f64;
                    let tz64 = tz as f64;
                    let mut total_hits = 0usize;
                    if k <= 8 {
                        let mut top = [u64::MAX; 8];
                        let mut len = 0usize;
                        grid.for_each_dynamic_radius_cell(
                            tx,
                            tz,
                            harvest_r,
                            0,
                            0,
                            |slots, xs, zs, _tags, _all_tags, fully_inside| {
                                for i in 0..slots.len() {
                                    let actor_slot_u32 = slots[i];
                                    let actor_slot = actor_slot_u32 as usize;
                                    if actor_slot == target_slot
                                        || sleeping[actor_slot] != 0
                                        || actor_slot % stride != 0
                                    {
                                        continue;
                                    }
                                    if !fully_inside {
                                        let dx = xs[i] as f64 - tx64;
                                        let dz = zs[i] as f64 - tz64;
                                        if dx * dx + dz * dz > harvest_r_sq {
                                            continue;
                                        }
                                    }
                                    total_hits += 1;
                                    let raw =
                                        EntityId::new(actor_slot_u32, generations[actor_slot])
                                            .to_raw();
                                    if len < k {
                                        let mut pos = len;
                                        while pos > 0 && top[pos - 1] > raw {
                                            top[pos] = top[pos - 1];
                                            pos -= 1;
                                        }
                                        top[pos] = raw;
                                        len += 1;
                                    } else if k > 0 && raw < top[k - 1] {
                                        let mut pos = k - 1;
                                        while pos > 0 && top[pos - 1] > raw {
                                            top[pos] = top[pos - 1];
                                            pos -= 1;
                                        }
                                        top[pos] = raw;
                                    }
                                }
                            },
                        );
                        HarvestCommit::Small {
                            target_slot,
                            actors: top,
                            committed: len as u8,
                            total_hits,
                        }
                    } else {
                        let mut actors = Vec::new();
                        grid.for_each_dynamic_radius_cell(
                            tx,
                            tz,
                            harvest_r,
                            0,
                            0,
                            |slots, xs, zs, _tags, _all_tags, fully_inside| {
                                for i in 0..slots.len() {
                                    let actor_slot_u32 = slots[i];
                                    let actor_slot = actor_slot_u32 as usize;
                                    if actor_slot == target_slot
                                        || sleeping[actor_slot] != 0
                                        || actor_slot % stride != 0
                                    {
                                        continue;
                                    }
                                    if !fully_inside {
                                        let dx = xs[i] as f64 - tx64;
                                        let dz = zs[i] as f64 - tz64;
                                        if dx * dx + dz * dz > harvest_r_sq {
                                            continue;
                                        }
                                    }
                                    total_hits += 1;
                                    actors.push(
                                        EntityId::new(actor_slot_u32, generations[actor_slot])
                                            .to_raw(),
                                    );
                                }
                            },
                        );
                        if actors.len() > k {
                            actors.select_nth_unstable(k);
                            actors.truncate(k);
                        }
                        actors.sort_unstable();
                        HarvestCommit::Large {
                            target_slot,
                            actors,
                            total_hits,
                        }
                    }
                };
                harvest_commits = if use_parallel && resource_targets.len() >= 64 {
                    pool.install(|| resource_targets.par_iter().map(resolve_harvest).collect())
                } else {
                    resource_targets.iter().map(resolve_harvest).collect()
                };
            }

            // Target-driven WakeEntity resolution: any awake querying actor within min(query_radius, 3.0)
            // commits 1 wake and rejects the remaining (total_hits - 1) intents.
            if !sleep_targets.is_empty() {
                let wake_r = query_radius.min(WAKE_RADIUS);
                let wake_r_sq = ((query_radius as f64) * (query_radius as f64)).min(WAKE_RADIUS_SQ);
                let resolve_wake = |&target_slot: &usize| -> (usize, usize) {
                    let tx = pos_x[target_slot];
                    let tz = pos_z[target_slot];
                    let tx64 = tx as f64;
                    let tz64 = tz as f64;
                    let mut total_hits = 0usize;
                    grid.for_each_dynamic_radius_cell(
                        tx,
                        tz,
                        wake_r,
                        0,
                        0,
                        |slots, xs, zs, _tags, _all_tags, fully_inside| {
                            for i in 0..slots.len() {
                                let actor_slot = slots[i] as usize;
                                if actor_slot == target_slot
                                    || sleeping[actor_slot] != 0
                                    || actor_slot % stride != 0
                                {
                                    continue;
                                }
                                if !fully_inside {
                                    let dx = xs[i] as f64 - tx64;
                                    let dz = zs[i] as f64 - tz64;
                                    if dx * dx + dz * dz > wake_r_sq {
                                        continue;
                                    }
                                }
                                total_hits += 1;
                            }
                        },
                    );
                    (target_slot, total_hits)
                };
                wake_commits = if use_parallel && sleep_targets.len() >= 64 {
                    pool.install(|| sleep_targets.par_iter().map(resolve_wake).collect())
                } else {
                    sleep_targets.iter().map(resolve_wake).collect()
                };
            }

            for chunk in &steer_chunks {
                query_count += chunk.query_count;
                candidate_pairs = candidate_pairs.saturating_add(chunk.candidate_pairs);
                query_events += chunk.query_events;
            }
        }
        let perception_us = perception_start.elapsed().as_micros() as u64;
        event_count += query_events;

        // Phase 5: deterministic disjoint steering and canonical serial conflict commit.
        let commit_start = Instant::now();
        for chunk in &steer_chunks {
            for &(slot_u32, delta_x, delta_z) in &chunk.local_steer[..chunk.steer_len] {
                let slot = slot_u32 as usize;
                let clamped_dx = delta_x.clamp(-MAX_STEER_IMPULSE, MAX_STEER_IMPULSE);
                let clamped_dz = delta_z.clamp(-MAX_STEER_IMPULSE, MAX_STEER_IMPULSE);
                world.vel_x[slot] =
                    (world.vel_x[slot] + clamped_dx).clamp(-MAX_SIM_SPEED, MAX_SIM_SPEED);
                world.vel_z[slot] =
                    (world.vel_z[slot] + clamped_dz).clamp(-MAX_SIM_SPEED, MAX_SIM_SPEED);
            }
        }
        let mut intents_generated = 0usize;
        let mut intents_committed = 0usize;
        let mut intents_rejected = 0usize;
        for commit in harvest_commits {
            match commit {
                HarvestCommit::Small {
                    target_slot,
                    actors,
                    committed,
                    total_hits,
                } => {
                    let c = committed as usize;
                    if c > 0 {
                        world.resource_charges[target_slot] -= c as u16;
                        for &actor_raw in &actors[..c] {
                            let actor_slot = EntityId::from_raw(actor_raw).index() as usize;
                            world.harvest_count[actor_slot] =
                                world.harvest_count[actor_slot].saturating_add(1);
                        }
                    }
                    intents_generated += total_hits;
                    intents_committed += c;
                    intents_rejected += total_hits - c;
                    event_count += c;
                }
                HarvestCommit::Large {
                    target_slot,
                    actors,
                    total_hits,
                } => {
                    let c = actors.len();
                    if c > 0 {
                        world.resource_charges[target_slot] -= c as u16;
                        for actor_raw in actors {
                            let actor_slot = EntityId::from_raw(actor_raw).index() as usize;
                            world.harvest_count[actor_slot] =
                                world.harvest_count[actor_slot].saturating_add(1);
                        }
                    }
                    intents_generated += total_hits;
                    intents_committed += c;
                    intents_rejected += total_hits - c;
                    event_count += c;
                }
            }
        }
        for (target_slot, total_hits) in wake_commits {
            if total_hits > 0 {
                world.sleeping[target_slot] = 0;
                world.wake_tick[target_slot] = u64::MAX;
                structural_mutations += 1;
                intents_generated += total_hits;
                intents_committed += 1;
                intents_rejected += total_hits - 1;
                event_count += 1;
            }
        }
        world.time.advance(dt);
        let digest = compute_world_digest(world);
        let serial_commit_us = commit_start.elapsed().as_micros() as u64;
        let total_us = tick_start.elapsed().as_micros() as u64;
        let total_entities = world.alive_count();
        let bytes_accessed_est = (slot_count as u64)
            .saturating_mul(66)
            .saturating_add(candidate_pairs.saturating_mul(15));

        TickOutcome {
            world_id: world.world_id(),
            shard_kind: world.shard_kind(),
            tick: world.tick(),
            alive_entities: total_entities,
            total_entities,
            active_entities: world.active_count(),
            visible_entities,
            dynamic_entities: world.dynamic_count(),
            query_count,
            candidate_pairs,
            event_count,
            structural_mutations,
            bytes_accessed_est,
            intents_generated,
            intents_committed,
            intents_rejected,
            timings: TickPhaseTimings {
                compute_us: integrate_us.saturating_add(perception_us),
                queue_wait_us,
                lock_us: 0,
                barrier_us,
                serial_commit_us,
                total_us,
            },
            digest,
        }
    }
}

fn command_rank(command: &SimCommand) -> u8 {
    match command {
        SimCommand::Spawn { .. } => 0,
        SimCommand::Despawn { .. } => 1,
        SimCommand::SetVelocity { .. } => 2,
        SimCommand::SetPosition { .. } => 3,
        SimCommand::ConsumeResource { .. } => 4,
        SimCommand::ApplyDamage { .. } => 5,
        SimCommand::SetSleeping { .. } => 6,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheduler::{build_thread_pool, ThreadBudget};
    use opendst_world::{
        NativeComponentMask, ShardKind, SpatialGrid2D, WorldConfig, WorldId, WorldState,
    };

    #[derive(Clone, Copy)]
    enum FixtureScenario {
        Sparse,
        DenseZone,
        CrossZoneMotion,
    }

    fn build_fixture(seed: u64, count: usize, scenario: FixtureScenario) -> WorldState {
        let mut world = WorldState::with_capacity(
            WorldId(1),
            WorldConfig {
                shard_kind: ShardKind::Master,
                name: "determinism-fixture".into(),
                seed,
            },
            count,
        );
        let mask = NativeComponentMask::from_kind(NativeComponentKind::Transform);
        let mut s = seed ^ 0x9e37_79b9_7f4a_7c15;
        let mut next_u64 = || {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            s
        };
        let (extent, speed) = match scenario {
            FixtureScenario::Sparse => (1800.0f32, 8.0f32),
            FixtureScenario::DenseZone => (96.0f32, 18.0f32),
            FixtureScenario::CrossZoneMotion => (640.0f32, 96.0f32),
        };
        for i in 0..count {
            let rx = ((next_u64() & 0xFFFF) as f32 / 65535.0 - 0.5) * extent;
            let rz = ((next_u64() & 0xFFFF) as f32 / 65535.0 - 0.5) * extent;
            let is_resource = i % 17 == 1;
            let dynamic = !is_resource && i % 2 == 0;
            let vx = if dynamic {
                ((next_u64() & 0xFFFF) as f32 / 65535.0 - 0.5) * speed
            } else {
                0.0
            };
            let vz = if dynamic {
                ((next_u64() & 0xFFFF) as f32 / 65535.0 - 0.5) * speed
            } else {
                0.0
            };
            let prefab = if is_resource {
                "berrybush"
            } else if dynamic {
                "rabbit"
            } else {
                "evergreen"
            };
            let resource_charges = if is_resource {
                (next_u64() % 3 + 1) as u16
            } else {
                0
            };
            if dynamic && i % 29 == 0 {
                world.spawn_entity_sleeping(
                    prefab,
                    rx,
                    rz,
                    vx,
                    vz,
                    mask,
                    true,
                    100.0,
                    resource_charges,
                    5,
                );
            } else {
                world.spawn_entity_full(
                    prefab,
                    rx,
                    rz,
                    vx,
                    vz,
                    mask,
                    dynamic,
                    100.0,
                    resource_charges,
                );
            }
        }
        world
    }

    #[test]
    fn single_thread_vs_all_thread_counts_bit_exact() {
        let engine = SimEngine::new();
        let worker_counts = [1usize, 2, 4, 8, 12, 16, 20];
        for scenario in [
            FixtureScenario::DenseZone,
            FixtureScenario::Sparse,
            FixtureScenario::CrossZoneMotion,
        ] {
            let baseline_pool = build_thread_pool(ThreadBudget::new(1)).unwrap();
            let mut baseline = build_fixture(2026, 1_024, scenario);
            let mut base_trace = Vec::new();
            for _ in 0..10 {
                let out = engine.step_tick(
                    &mut baseline,
                    1.0 / 30.0,
                    &[],
                    &baseline_pool,
                    12.0,
                    2,
                );
                let harvest: u64 = baseline.harvest_count.iter().map(|v| *v as u64).sum();
                base_trace.push((
                    out.digest,
                    harvest,
                    out.intents_committed,
                    out.intents_rejected,
                    out.query_count,
                    out.candidate_pairs,
                    out.event_count,
                ));
            }
            for workers in worker_counts.into_iter().skip(1) {
                let pool = build_thread_pool(ThreadBudget::new(workers)).unwrap();
                let mut world = build_fixture(2026, 1_024, scenario);
                let mut trace = Vec::new();
                for _ in 0..10 {
                    let out = engine.step_tick(
                        &mut world,
                        1.0 / 30.0,
                        &[],
                        &pool,
                        12.0,
                        2,
                    );
                    let harvest: u64 = world.harvest_count.iter().map(|v| *v as u64).sum();
                    trace.push((
                        out.digest,
                        harvest,
                        out.intents_committed,
                        out.intents_rejected,
                        out.query_count,
                        out.candidate_pairs,
                        out.event_count,
                    ));
                }
                assert_eq!(trace, base_trace, "tick trace mismatch with {workers} workers");
            }
        }
    }

    #[test]
    fn parallel_dual_actor_last_resource_contention_replay() {
        let engine = SimEngine::new();
        let mask = NativeComponentMask::from_kind(NativeComponentKind::Transform);
        let worker_counts = [1usize, 2, 4, 8, 16, 20];
        let mut baseline_digest = None;
        for workers in worker_counts {
            let pool = build_thread_pool(ThreadBudget::new(workers)).unwrap();
            let mut world = WorldState::with_capacity(
                WorldId(2),
                WorldConfig {
                    shard_kind: ShardKind::Master,
                    name: "last-berry-replay".into(),
                    seed: 7,
                },
                1_026,
            );
            let berry = world.spawn_entity_full("berrybush", 0.0, 0.0, 0.0, 0.0, mask, false, 100.0, 1);
            let actor_a = world.spawn_entity_full("wilson", -1.0, 0.0, 0.0, 0.0, mask, true, 100.0, 0);
            let actor_b = world.spawn_entity_full("willow", 1.0, 0.0, 0.0, 0.0, mask, true, 100.0, 0);
            for i in 0..1_024 {
                world.spawn_entity_full(
                    "rabbit",
                    100.0 + (i % 64) as f32 * 8.0,
                    400.0 + (i / 64) as f32 * 8.0,
                    0.0,
                    0.0,
                    mask,
                    true,
                    100.0,
                    0,
                );
            }
            let out = engine.step_tick(&mut world, 1.0 / 30.0, &[], &pool, 8.0, 1);
            assert_eq!(world.resource_charges(berry), Some(0));
            assert_eq!(world.harvest_count(actor_a), Some(1));
            assert_eq!(world.harvest_count(actor_b), Some(0));
            assert_eq!(out.intents_committed, 1);
            assert_eq!(out.intents_rejected, 1);
            assert!(out.query_count > 1_000);
            if let Some(expected) = baseline_digest {
                assert_eq!(out.digest, expected, "digest mismatch with {workers} workers");
            } else {
                baseline_digest = Some(out.digest);
            }
        }
    }

    #[test]
    fn sleeping_entity_wakes_on_exact_due_tick_1t_vs_8t() {
        let engine = SimEngine::new();
        let mask = NativeComponentMask::from_kind(NativeComponentKind::Transform);
        let mut worlds = Vec::new();
        let mut pools = Vec::new();
        for workers in [1usize, 8] {
            let pool = build_thread_pool(ThreadBudget::new(workers)).unwrap();
            let mut world = WorldState::new(
                WorldId(3),
                WorldConfig {
                    shard_kind: ShardKind::Master,
                    name: "sleep-expiry".into(),
                    seed: 9,
                },
            );
            let entity = world.spawn_entity_sleeping(
                "rabbit", 0.0, 0.0, 30.0, 0.0, mask, true, 100.0, 0, 5,
            );
            worlds.push((world, entity));
            pools.push(pool);
        }
        for tick in 1..=5 {
            let left = engine.step_tick(&mut worlds[0].0, 1.0 / 30.0, &[], &pools[0], 0.0, 1);
            let right = engine.step_tick(&mut worlds[1].0, 1.0 / 30.0, &[], &pools[1], 0.0, 1);
            assert_eq!(left.digest, right.digest);
            if tick < 5 {
                assert_eq!(worlds[0].0.is_sleeping(worlds[0].1), Some(true));
                assert_eq!(worlds[0].0.position(worlds[0].1), Some((0.0, 0.0)));
            } else {
                assert_eq!(worlds[0].0.is_sleeping(worlds[0].1), Some(false));
                assert_eq!(worlds[0].0.position(worlds[0].1), Some((1.0, 0.0)));
                assert_eq!(left.structural_mutations, 1);
            }
        }
    }

    #[test]
    fn scalar_vs_chunked8_integration_exact_parity() {
        for len in [0usize, 1, 7, 8, 15, 16, 17, 31, 32, 33, 512, 1025] {
            let mut x = vec![0.0f32; len];
            let mut z = vec![0.0f32; len];
            let mut vx = vec![0.0f32; len];
            let mut vz = vec![0.0f32; len];
            let mut alive = vec![1u8; len];
            let dynamic = vec![1u8; len];
            let mut sleeping = vec![0u8; len];
            for i in 0..len {
                x[i] = match i % 8 {
                    0 => 999.9,
                    1 => -999.9,
                    _ => i as f32 * 0.25 - 100.0,
                };
                z[i] = match i % 8 {
                    2 => 999.8,
                    3 => -999.8,
                    _ => i as f32 * -0.125 + 70.0,
                };
                vx[i] = if i % 2 == 0 { 12.0 } else { -17.0 };
                vz[i] = if i % 3 == 0 { -11.0 } else { 6.0 };
                if i % 11 == 0 {
                    alive[i] = 0;
                }
                if i % 7 == 0 {
                    sleeping[i] = 1;
                }
            }
            let (mut scalar_x, mut scalar_z, mut scalar_vx, mut scalar_vz) =
                (x.clone(), z.clone(), vx.clone(), vz.clone());
            let (mut chunk_x, mut chunk_z, mut chunk_vx, mut chunk_vz) = (x, z, vx, vz);
            let scalar_counts = integrate_batch_scalar(
                &mut scalar_x,
                &mut scalar_z,
                &mut scalar_vx,
                &mut scalar_vz,
                &alive,
                &dynamic,
                &sleeping,
                1.0,
            );
            let chunk_counts = integrate_batch_chunked8(
                &mut chunk_x,
                &mut chunk_z,
                &mut chunk_vx,
                &mut chunk_vz,
                &alive,
                &dynamic,
                &sleeping,
                1.0,
            );
            assert_eq!(scalar_counts, chunk_counts, "length {len}");
            assert_eq!(scalar_x, chunk_x, "x length {len}");
            assert_eq!(scalar_z, chunk_z, "z length {len}");
            assert_eq!(scalar_vx, chunk_vx, "vx length {len}");
            assert_eq!(scalar_vz, chunk_vz, "vz length {len}");
        }
    }

    #[test]
    fn spatial_grid_vs_flat_grid_vs_naive_oracle_parity() {
        for scenario in [
            FixtureScenario::Sparse,
            FixtureScenario::DenseZone,
            FixtureScenario::CrossZoneMotion,
        ] {
            let world = build_fixture(31, 256, scenario);
            let slots: Vec<u32> = (0..world.slot_count() as u32).collect();
            let mut flat = opendst_world::FlatSpatialGrid::new();
            flat.rebuild(
                &slots,
                &world.pos_x,
                &world.pos_z,
                &world.native_masks,
                &world.alive,
            );
            let mut hash = SpatialGrid2D::new(8.0);
            for slot in 0..world.slot_count() {
                if world.alive[slot] != 0 {
                    hash.insert(
                        slot as u32,
                        world.pos_x[slot],
                        world.pos_z[slot],
                        world.native_masks[slot],
                    );
                }
            }
            for q in 0..64 {
                let center_slot = (q * 37) % world.slot_count();
                let cx = world.pos_x[center_slot];
                let cz = world.pos_z[center_slot];
                let radius = if q % 3 == 0 { 0.0 } else { 12.0 + q as f32 };
                let must = NativeComponentKind::Transform.bit();
                let mut flat_found = Vec::new();
                let mut hash_found = Vec::new();
                flat.query_radius(cx, cz, radius, must, 0, &mut flat_found);
                hash.query_radius_into(cx, cz, radius, must, 0, &mut hash_found);
                flat_found.sort_unstable();
                hash_found.sort_unstable();
                let radius_squared = (radius as f64).powi(2);
                let mut expected: Vec<u32> = (0..world.slot_count())
                    .filter(|&slot| {
                        if world.alive[slot] == 0
                            || world.native_masks[slot] & must != must
                        {
                            return false;
                        }
                        let dx = world.pos_x[slot] as f64 - cx as f64;
                        let dz = world.pos_z[slot] as f64 - cz as f64;
                        dx * dx + dz * dz <= radius_squared
                    })
                    .map(|slot| slot as u32)
                    .collect();
                expected.sort_unstable();
                assert_eq!(flat_found, expected);
                assert_eq!(hash_found, expected);
            }
        }
    }

    #[test]
    fn concurrent_resource_consumption_only_deducts_once() {
        let engine = SimEngine::new();
        let pool = build_thread_pool(ThreadBudget::new(2)).unwrap();
        let mut world = WorldState::new(
            WorldId(2),
            WorldConfig {
                shard_kind: ShardKind::Master,
                name: "conflict-test".into(),
                seed: 7,
            },
        );
        let mask = NativeComponentMask::from_kind(NativeComponentKind::Transform);
        let resource = world.spawn_entity_full("berrybush", 0.0, 0.0, 0.0, 0.0, mask, false, 100.0, 1);
        let actor_a = world.spawn_entity("wilson", 1.0, 0.0, mask);
        let actor_b = world.spawn_entity("willow", -1.0, 0.0, mask);
        let commands = vec![
            SimCommand::ConsumeResource {
                entity: resource,
                amount: 1,
                actor: actor_a,
            },
            SimCommand::ConsumeResource {
                entity: resource,
                amount: 1,
                actor: actor_b,
            },
        ];
        let out = engine.step_tick(&mut world, 1.0 / 30.0, &commands, &pool, 0.0, 1);
        assert_eq!(world.resource_charges(resource), Some(0));
        assert_eq!(out.event_count, 1, "last resource charge must only commit once");
        assert_eq!(world.harvest_count(actor_a), Some(1));
    }

    #[test]
    fn zero_query_radius_disables_perception_intents() {
        let engine = SimEngine::new();
        let pool = build_thread_pool(ThreadBudget::new(2)).unwrap();
        let mask = NativeComponentMask::from_kind(NativeComponentKind::Transform);
        let mut world = WorldState::new(
            WorldId(4),
            WorldConfig {
                shard_kind: ShardKind::Master,
                name: "disabled-perception".into(),
                seed: 11,
            },
        );
        let berry = world.spawn_entity_full("berrybush", 0.0, 0.0, 0.0, 0.0, mask, false, 100.0, 1);
        world.spawn_entity_full("wilson", 0.0, 0.0, 0.0, 0.0, mask, true, 100.0, 0);
        let out = engine.step_tick(&mut world, 1.0 / 30.0, &[], &pool, 0.0, 1);
        assert_eq!(out.query_count, 0);
        assert_eq!(out.intents_generated, 0);
        assert_eq!(world.resource_charges(berry), Some(1));
    }

    #[test]
    fn dense_zone_velocity_stays_bounded_without_corner_singularity() {
        let engine = SimEngine::new();
        let pool = build_thread_pool(ThreadBudget::new(4)).unwrap();
        let mut world = build_fixture(42, 1_024, FixtureScenario::DenseZone);
        for _ in 0..120 {
            engine.step_tick(&mut world, 1.0 / 30.0, &[], &pool, 12.0, 2);
        }
        let mut corner_piled = 0usize;
        let mut alive_dynamic = 0usize;
        for slot in 0..world.slot_count() {
            if world.alive[slot] == 0 || world.dynamic_flag[slot] == 0 {
                continue;
            }
            alive_dynamic += 1;
            assert!(
                world.vel_x[slot].abs() <= MAX_SIM_SPEED && world.vel_z[slot].abs() <= MAX_SIM_SPEED,
                "velocity exceeded physical bound at slot {slot}: ({}, {})",
                world.vel_x[slot],
                world.vel_z[slot],
            );
            if world.pos_x[slot].abs() >= SIM_WORLD_BOUND - 1.0
                && world.pos_z[slot].abs() >= SIM_WORLD_BOUND - 1.0
            {
                corner_piled += 1;
            }
        }
        assert!(alive_dynamic > 0);
        assert!(
            corner_piled * 20 < alive_dynamic,
            "corner singularity regression: {corner_piled}/{alive_dynamic} dynamic entities collapsed onto world corners",
        );
    }

    #[test]
    fn avx2_fma_steering_matches_scalar_oracle_on_edge_cases() {
        let mut world = build_fixture(2026_05, 2_048, FixtureScenario::DenseZone);
        let transform = NativeComponentMask::from_kind(NativeComponentKind::Transform);
        let empty = NativeComponentMask::default();
        // Edge cases: colocated (d2==0), sub-1e-30 spacing, exact 3-4-5 / 45-deg ties,
        // mixed tags in a dense cell, and border/out-of-bounds coordinates.
        let edge_cases = [
            (0.0f32, 0.0f32, transform),
            (0.0f32, 0.0f32, transform),
            (-5e-14f32, 0.0f32, transform),
            (-5e-14f32, 4.0f32, transform),
            (1e-18f32, 0.0f32, transform),
            (3.0f32, 4.0f32, transform),
            (-3.0f32, -4.0f32, transform),
            (1.0f32, 1.0f32, transform),
            (0.5f32, 0.5f32, empty),
            (-2048.0f32, 2048.0f32, transform),
            (-2047.0f32, 2048.0f32, transform),
            (4096.0f32, -4096.0f32, transform),
            (4095.0f32, -4096.0f32, transform),
        ];
        for (idx, (x, z, mask)) in edge_cases.into_iter().enumerate() {
            world.spawn_entity_full(
                "edge",
                x,
                z,
                0.0,
                0.0,
                mask,
                idx % 2 == 0,
                100.0,
                0,
            );
        }
        // Populate >= 48 mixed-tag entities in both a dynamic coarse cell [8, 16) x [8, 16)
        // and a static coarse cell [16, 24) x [8, 16) across all 4 micro-cells to force
        // subdivided partial-cell traversal in the `!all_tags_match` branch.
        for idx in 0..60usize {
            let (ox, oz) = match idx % 4 {
                0 => (0.75 + (idx as f32) * 0.02, 0.75 + (idx as f32) * 0.02),
                1 => (4.75 + (idx as f32) * 0.02, 0.75 + (idx as f32) * 0.02),
                2 => (0.75 + (idx as f32) * 0.02, 4.75 + (idx as f32) * 0.02),
                _ => (4.75 + (idx as f32) * 0.02, 4.75 + (idx as f32) * 0.02),
            };
            let mask = if idx % 3 == 0 { empty } else { transform };
            world.spawn_entity_full(
                "subdiv_mixed_dyn",
                8.0 + ox,
                8.0 + oz,
                0.0,
                0.0,
                mask,
                true,
                100.0,
                0,
            );
            world.spawn_entity_full(
                "subdiv_mixed_sta",
                16.0 + ox,
                8.0 + oz,
                0.0,
                0.0,
                mask,
                false,
                100.0,
                0,
            );
        }
        world.rebuild_spatial_grid();
        let grid = world.spatial_grid();
        let dyn_sorted = grid.dynamic_sorted_slots();
        let transform_bit = NativeComponentKind::Transform.bit();
        let (dyn_view, sta_view) = grid.layer_views();
        let dyn_mixed_cell = 129 * FLAT_GRID_DIM + 129;
        let sta_mixed_cell = 129 * FLAT_GRID_DIM + 130;
        assert_ne!(
            dyn_view.cell_sub_offset[dyn_mixed_cell],
            u32::MAX,
            "dynamic mixed-tag cell must be subdivided (>= 48)"
        );
        assert!(
            (dyn_view.cell_tag_union[dyn_mixed_cell] & transform_bit) == transform_bit
                && (dyn_view.cell_tag_all[dyn_mixed_cell] & transform_bit) == 0,
            "dynamic subdivided cell must have mixed tags"
        );
        assert_ne!(
            sta_view.cell_sub_offset[sta_mixed_cell],
            u32::MAX,
            "static mixed-tag cell must be subdivided (>= 48)"
        );
        assert!(
            (sta_view.cell_tag_union[sta_mixed_cell] & transform_bit) == transform_bit
                && (sta_view.cell_tag_all[sta_mixed_cell] & transform_bit) == 0,
            "static subdivided cell must have mixed tags"
        );

        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma") {
            for radius in [0.001f32, 4.0, 12.0, 24.0] {
                let mut avx_map = std::collections::BTreeMap::new();
                let mut avx_queries = 0usize;
                let mut avx_candidates = 0u64;
                let mut avx_events = 0usize;
                for chunk in dyn_sorted.chunks(PERCEPTION_CHUNK_SIZE) {
                    let res = unsafe {
                        run_steer_slice_avx2_fma(
                            chunk,
                            grid,
                            &world.sleeping,
                            &world.pos_x,
                            &world.pos_z,
                            radius,
                            1,
                            transform_bit,
                        )
                    };
                    avx_queries += res.query_count;
                    avx_candidates += res.candidate_pairs;
                    avx_events += res.query_events;
                    for &(slot, sx, sz) in &res.local_steer[..res.steer_len] {
                        avx_map.insert(slot, (sx.to_bits(), sz.to_bits()));
                    }
                }

                let mut scalar_map = std::collections::BTreeMap::new();
                let mut scalar_queries = 0usize;
                let mut scalar_candidates = 0u64;
                let mut scalar_events = 0usize;
                for &slot_u32 in dyn_sorted {
                    let slot = slot_u32 as usize;
                    if world.sleeping[slot] != 0 {
                        continue;
                    }
                    let (sx_fix, sz_fix, hits, cand) = accumulate_steering_scalar(
                        grid,
                        world.pos_x[slot],
                        world.pos_z[slot],
                        radius,
                        transform_bit,
                    );
                    scalar_queries += 1;
                    scalar_candidates += cand;
                    if hits > 1 {
                        scalar_events += 1;
                    }
                    let sx = (sx_fix as f64 / STEER_FIXED_SCALE * STEER_STRENGTH) as f32;
                    let sz = (sz_fix as f64 / STEER_FIXED_SCALE * STEER_STRENGTH) as f32;
                    if sx != 0.0 || sz != 0.0 {
                        scalar_map.insert(slot_u32, (sx.to_bits(), sz.to_bits()));
                    }
                }

                assert_eq!(avx_queries, scalar_queries, "radius={radius}");
                assert_eq!(avx_candidates, scalar_candidates, "radius={radius}");
                assert_eq!(avx_events, scalar_events, "radius={radius}");
                assert_eq!(avx_map, scalar_map, "bit-exact steering mismatch radius={radius}");
            }
        }
    }
}
