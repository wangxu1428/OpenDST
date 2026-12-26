// SPDX-License-Identifier: LicenseRef-Freeware-Non-Commercial
// OpenDST v4.0 — Lock-Free Triple-Buffered 30Hz -> 240Hz+ Render Snapshot Interpolation

use std::cell::UnsafeCell;
use std::f32::consts::{PI, TAU};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

use crate::lighting::DynamicLightSpec;
pub use crate::hybrid_scene::HybridAnimMeta;

/// Squared world-unit movement threshold per single 30Hz tick above which interpolation snaps.
/// 8.0^2 = 64.0 wu^2 prevents teleports/cave-hops from smearing across the map.
pub const TELEPORT_SNAP_DIST_SQ: f32 = 64.0;

const INDEX_MASK: u8 = 0b0011;
const READY_BIT: u8 = 0b0100;

/// Simulation entity state captured inside a 30Hz `RenderSnapshot`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SnapshotEntity {
    pub entity_id: u64,
    pub prefab_id: u16,
    pub pos: [f32; 3],
    pub facing_rad: f32,
    pub scale: f32,
    pub anim_speed: f32,
    pub tint: [f32; 4],
}

/// Complete read-only presentation snapshot published by the 30Hz sim/net thread.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderSnapshot {
    pub sim_tick: u64,
    pub sim_time_sec: f64,
    pub day_phase_01: f32,
    pub camera_target: [f32; 3],
    pub camera_yaw: f32,
    pub camera_zoom: f32,
    pub entities: Vec<SnapshotEntity>,
    pub lights: Vec<DynamicLightSpec>,
    pub hybrid_meta: Vec<HybridAnimMeta>,
    pub ambient_light: Option<[f32; 3]>,
    pub season: Arc<str>,
}

impl Default for RenderSnapshot {
    fn default() -> Self {
        Self {
            sim_tick: 0,
            sim_time_sec: 0.0,
            day_phase_01: 0.25,
            camera_target: [0.0; 3],
            camera_yaw: 0.0,
            camera_zoom: 22.0,
            entities: Vec::new(),
            lights: Vec::new(),
            hybrid_meta: Vec::new(),
            ambient_light: None,
            season: Arc::from("autumn"),
        }
    }
}

/// Interpolated entity state produced at render-thread cadence (240Hz+).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InterpolatedEntity {
    pub entity_id: u64,
    pub prefab_id: u16,
    pub pos: [f32; 3],
    pub facing_rad: f32,
    pub scale: f32,
    pub anim_speed: f32,
    pub tint: [f32; 4],
    pub snapped: bool,
}

/// Interpolated frame packet consumed by the 240Hz+ renderer.
#[derive(Debug, Clone, PartialEq)]
pub struct InterpolatedFrame {
    pub prev_tick: u64,
    pub curr_tick: u64,
    pub alpha: f32,
    pub sim_time_sec: f64,
    pub anim_phase_sec: f64,
    pub day_phase_01: f32,
    pub camera_target: [f32; 3],
    pub camera_yaw: f32,
    pub camera_zoom: f32,
    pub entities: Vec<InterpolatedEntity>,
    pub lights: Vec<DynamicLightSpec>,
    pub hybrid_meta: Vec<HybridAnimMeta>,
    pub ambient_light: Option<[f32; 3]>,
    pub season: Arc<str>,
}

struct TripleBufferInner {
    slots: [UnsafeCell<RenderSnapshot>; 3],
    /// Bits `[0..=1]` hold the middle slot index (`0..=2`); bit `2` indicates a fresh unread snapshot.
    middle_state: AtomicU8,
}

// SAFETY: Ownership invariant ensures `{producer.write_idx, consumer.read_idx, middle_state & 3}`
// is always a permutation of `{0, 1, 2}`. Only the producer mutates `slots[write_idx]` and only the
// consumer reads `slots[read_idx]`, synchronized via AcqRel swaps on `middle_state`.
unsafe impl Sync for TripleBufferInner {}

/// Lock-free triple-buffered snapshot channel connecting a 30Hz producer to a 240Hz+ consumer.
pub struct RenderSnapshotChannel;

impl RenderSnapshotChannel {
    pub fn split() -> (SnapshotProducer, SnapshotConsumer) {
        let inner = Arc::new(TripleBufferInner {
            slots: [
                UnsafeCell::new(RenderSnapshot::default()),
                UnsafeCell::new(RenderSnapshot::default()),
                UnsafeCell::new(RenderSnapshot::default()),
            ],
            middle_state: AtomicU8::new(2),
        });
        let producer = SnapshotProducer { inner: Arc::clone(&inner), write_idx: 0 };
        let consumer = SnapshotConsumer {
            inner,
            read_idx: 1,
            prev: RenderSnapshot::default(),
            curr: RenderSnapshot::default(),
            has_curr: false,
            has_prev: false,
            anim_phase_sec: 0.0,
            subframe_elapsed_sec: 0.0,
        };
        (producer, consumer)
    }
}

pub struct SnapshotProducer {
    inner: Arc<TripleBufferInner>,
    write_idx: u8,
}

// SAFETY: `SnapshotProducer` has unique ownership of `write_idx` and is `Send` (not `Sync` via `&`).
unsafe impl Send for SnapshotProducer {}

impl SnapshotProducer {
    /// Publishes a snapshot without locking or blocking the consumer.
    /// Ensures `entities` and `lights` are sorted by ID so the consumer can merge-scan in O(N).
    pub fn publish(&mut self, mut snapshot: RenderSnapshot) {
        snapshot.entities.sort_unstable_by_key(|e| e.entity_id);
        snapshot.lights.sort_unstable_by_key(|l| l.id);
        snapshot.hybrid_meta.sort_unstable_by_key(|m| m.entity_id);
        // SAFETY: `self.write_idx` is exclusively owned by this producer until swapped into `middle_state`.
        unsafe {
            *self.inner.slots[self.write_idx as usize].get() = snapshot;
        }
        let prev_mid = self.inner.middle_state.swap(self.write_idx | READY_BIT, Ordering::AcqRel);
        self.write_idx = prev_mid & INDEX_MASK;
    }

    /// Zero-allocation in-place publish variant for steady-state 30Hz ticks.
    pub fn publish_with<F>(&mut self, build: F)
    where
        F: FnOnce(&mut RenderSnapshot),
    {
        // SAFETY: `self.write_idx` is exclusively owned by this producer until swapped into `middle_state`.
        let slot = unsafe { &mut *self.inner.slots[self.write_idx as usize].get() };
        build(slot);
        slot.entities.sort_unstable_by_key(|e| e.entity_id);
        slot.lights.sort_unstable_by_key(|l| l.id);
        slot.hybrid_meta.sort_unstable_by_key(|m| m.entity_id);
        let prev_mid = self.inner.middle_state.swap(self.write_idx | READY_BIT, Ordering::AcqRel);
        self.write_idx = prev_mid & INDEX_MASK;
    }
}

pub struct SnapshotConsumer {
    inner: Arc<TripleBufferInner>,
    read_idx: u8,
    prev: RenderSnapshot,
    curr: RenderSnapshot,
    has_curr: bool,
    has_prev: bool,
    anim_phase_sec: f64,
    subframe_elapsed_sec: f32,
}

// SAFETY: `SnapshotConsumer` has unique ownership of `read_idx` and its local `prev`/`curr` copies.
unsafe impl Send for SnapshotConsumer {}

impl SnapshotConsumer {
    /// Non-blocking poll for the latest published snapshot. Returns `true` if a new snapshot arrived.
    pub fn poll_latest(&mut self) -> bool {
        if (self.inner.middle_state.load(Ordering::Acquire) & READY_BIT) == 0 {
            return false;
        }
        let prev_mid = self.inner.middle_state.swap(self.read_idx, Ordering::AcqRel);
        self.read_idx = prev_mid & INDEX_MASK;
        // SAFETY: `self.read_idx` was just released by producer via `middle_state` and is now exclusively ours.
        let latest = unsafe { &*self.inner.slots[self.read_idx as usize].get() };
        if self.has_curr {
            std::mem::swap(&mut self.prev, &mut self.curr);
            self.has_prev = true;
        }
        self.curr.clone_from(latest);
        self.has_curr = true;
        self.subframe_elapsed_sec = 0.0;
        true
    }

    pub fn has_snapshot(&self) -> bool {
        self.has_curr
    }

    pub fn current_tick(&self) -> u64 {
        self.curr.sim_tick
    }

    pub fn current_sim_time_sec(&self) -> f64 {
        self.curr.sim_time_sec
    }

    pub fn anim_phase_sec(&self) -> f64 {
        self.anim_phase_sec
    }

    /// Interpolates between `prev` and `curr` at clamped `now_alpha in [0.0, 1.0]`
    /// and advances `anim_phase_sec` continuously by `wall_dt` decoupled from 30Hz ticks.
    pub fn sample(&mut self, now_alpha: f32, wall_dt: f32) -> InterpolatedFrame {
        let dt = if wall_dt.is_finite() && wall_dt > 0.0 { wall_dt as f64 } else { 0.0 };
        self.anim_phase_sec += dt;
        self.subframe_elapsed_sec = (self.subframe_elapsed_sec + dt.min(0.25) as f32).min(0.5);

        let alpha = if now_alpha.is_finite() { now_alpha.clamp(0.0, 1.0) } else { 1.0 };
        if !self.has_curr {
            return InterpolatedFrame {
                prev_tick: 0,
                curr_tick: 0,
                alpha,
                sim_time_sec: 0.0,
                anim_phase_sec: self.anim_phase_sec,
                day_phase_01: 0.25,
                camera_target: [0.0; 3],
                camera_yaw: 0.0,
                camera_zoom: 22.0,
                entities: Vec::new(),
                lights: Vec::new(),
                hybrid_meta: Vec::new(),
                ambient_light: None,
                season: Arc::from("autumn"),
            };
        }

        if !self.has_prev {
            let entities = self
                .curr
                .entities
                .iter()
                .map(|e| InterpolatedEntity {
                    entity_id: e.entity_id,
                    prefab_id: e.prefab_id,
                    pos: e.pos,
                    facing_rad: e.facing_rad,
                    scale: e.scale,
                    anim_speed: e.anim_speed,
                    tint: e.tint,
                    snapped: true,
                })
                .collect();
            let hybrid_meta =
                advance_hybrid_meta(&self.curr.hybrid_meta, &self.curr.entities, self.subframe_elapsed_sec);
            let ambient_light = sanitize_ambient(self.curr.ambient_light);
            return InterpolatedFrame {
                prev_tick: self.curr.sim_tick,
                curr_tick: self.curr.sim_tick,
                alpha: 1.0,
                sim_time_sec: self.curr.sim_time_sec,
                anim_phase_sec: self.anim_phase_sec,
                day_phase_01: self.curr.day_phase_01,
                camera_target: self.curr.camera_target,
                camera_yaw: self.curr.camera_yaw,
                camera_zoom: self.curr.camera_zoom,
                entities,
                lights: self.curr.lights.clone(),
                hybrid_meta,
                ambient_light,
                season: Arc::clone(&self.curr.season),
            };
        }

        let sim_time_sec = self.prev.sim_time_sec
            + (self.curr.sim_time_sec - self.prev.sim_time_sec) * alpha as f64;
        let day_phase_01 = lerp1(self.prev.day_phase_01, self.curr.day_phase_01, alpha);
        let camera_target = lerp3(self.prev.camera_target, self.curr.camera_target, alpha);
        let camera_yaw = lerp_angle(self.prev.camera_yaw, self.curr.camera_yaw, alpha);
        let camera_zoom = lerp1(self.prev.camera_zoom, self.curr.camera_zoom, alpha);

        let entities = merge_interpolate_entities(&self.prev.entities, &self.curr.entities, alpha);
        let lights = merge_interpolate_lights(&self.prev.lights, &self.curr.lights, alpha);
        let hybrid_meta =
            advance_hybrid_meta(&self.curr.hybrid_meta, &self.curr.entities, self.subframe_elapsed_sec);
        let ambient_light =
            interpolate_ambient(self.prev.ambient_light, self.curr.ambient_light, alpha);

        InterpolatedFrame {
            prev_tick: self.prev.sim_tick,
            curr_tick: self.curr.sim_tick,
            alpha,
            sim_time_sec,
            anim_phase_sec: self.anim_phase_sec,
            day_phase_01,
            camera_target,
            camera_yaw,
            camera_zoom,
            entities,
            lights,
            hybrid_meta,
            ambient_light,
            season: Arc::clone(&self.curr.season),
        }
    }
}

/// Computes the signed shortest angular difference from `from` to `to` in `[-PI, PI]`.
pub fn shortest_angle_delta(from: f32, to: f32) -> f32 {
    if !from.is_finite() || !to.is_finite() {
        return 0.0;
    }
    let mut delta = (to - from) % TAU;
    if !delta.is_finite() {
        return 0.0;
    }
    if delta > PI {
        delta -= TAU;
    } else if delta < -PI {
        delta += TAU;
    }
    delta
}

/// Shortest-arc angular linear interpolation across the `-PI/+PI` wrap seam.
pub fn lerp_angle(from: f32, to: f32, alpha: f32) -> f32 {
    if !from.is_finite() || !to.is_finite() || !alpha.is_finite() {
        return if to.is_finite() {
            to
        } else if from.is_finite() {
            from
        } else {
            0.0
        };
    }
    from + shortest_angle_delta(from, to) * alpha
}

#[inline]
fn is_finite3(v: [f32; 3]) -> bool {
    v[0].is_finite() && v[1].is_finite() && v[2].is_finite()
}

#[inline]
fn snap_finite_pos(curr: [f32; 3], prev: [f32; 3]) -> [f32; 3] {
    if is_finite3(curr) {
        curr
    } else if is_finite3(prev) {
        prev
    } else {
        [0.0; 3]
    }
}

#[inline]
fn finite_or(curr: f32, prev: f32, fallback: f32) -> f32 {
    if curr.is_finite() {
        curr
    } else if prev.is_finite() {
        prev
    } else {
        fallback
    }
}

fn merge_interpolate_entities(
    prev: &[SnapshotEntity],
    curr: &[SnapshotEntity],
    alpha: f32,
) -> Vec<InterpolatedEntity> {
    let mut out = Vec::with_capacity(curr.len());
    let mut i = 0usize;
    let mut j = 0usize;
    while i < prev.len() && j < curr.len() {
        let pe = &prev[i];
        let ce = &curr[j];
        if pe.entity_id < ce.entity_id {
            // Entity despawned between prev and curr.
            i += 1;
        } else if pe.entity_id > ce.entity_id {
            // Newly spawned entity: emit directly without smearing from origin.
            out.push(InterpolatedEntity {
                entity_id: ce.entity_id,
                prefab_id: ce.prefab_id,
                pos: ce.pos,
                facing_rad: ce.facing_rad,
                scale: ce.scale,
                anim_speed: ce.anim_speed,
                tint: ce.tint,
                snapped: true,
            });
            j += 1;
        } else {
            let dx = ce.pos[0] - pe.pos[0];
            let dy = ce.pos[1] - pe.pos[1];
            let dz = ce.pos[2] - pe.pos[2];
            let dist_sq = dx * dx + dy * dy + dz * dz;
            let (pos, facing_rad, scale, snapped) =
                if !dist_sq.is_finite() || dist_sq > TELEPORT_SNAP_DIST_SQ {
                    (
                        snap_finite_pos(ce.pos, pe.pos),
                        finite_or(ce.facing_rad, pe.facing_rad, 0.0),
                        finite_or(ce.scale, pe.scale, 1.0),
                        true,
                    )
                } else {
                    (
                        [pe.pos[0] + dx * alpha, pe.pos[1] + dy * alpha, pe.pos[2] + dz * alpha],
                        lerp_angle(pe.facing_rad, ce.facing_rad, alpha),
                        lerp1(pe.scale, ce.scale, alpha),
                        false,
                    )
                };
            out.push(InterpolatedEntity {
                entity_id: ce.entity_id,
                prefab_id: ce.prefab_id,
                pos,
                facing_rad,
                scale,
                anim_speed: lerp1(pe.anim_speed, ce.anim_speed, alpha),
                tint: lerp4(pe.tint, ce.tint, alpha),
                snapped,
            });
            i += 1;
            j += 1;
        }
    }
    for ce in &curr[j..] {
        out.push(InterpolatedEntity {
            entity_id: ce.entity_id,
            prefab_id: ce.prefab_id,
            pos: ce.pos,
            facing_rad: ce.facing_rad,
            scale: ce.scale,
            anim_speed: ce.anim_speed,
            tint: ce.tint,
            snapped: true,
        });
    }
    out
}

fn merge_interpolate_lights(
    prev: &[DynamicLightSpec],
    curr: &[DynamicLightSpec],
    alpha: f32,
) -> Vec<DynamicLightSpec> {
    let mut out = Vec::with_capacity(curr.len());
    let mut i = 0usize;
    let mut j = 0usize;
    while i < prev.len() && j < curr.len() {
        let pl = &prev[i];
        let cl = &curr[j];
        if pl.id < cl.id {
            i += 1;
        } else if pl.id > cl.id {
            out.push(*cl);
            j += 1;
        } else {
            let dx = cl.pos[0] - pl.pos[0];
            let dy = cl.pos[1] - pl.pos[1];
            let dz = cl.pos[2] - pl.pos[2];
            let dist_sq = dx * dx + dy * dy + dz * dz;
            let pos = if !dist_sq.is_finite() || dist_sq > TELEPORT_SNAP_DIST_SQ {
                snap_finite_pos(cl.pos, pl.pos)
            } else {
                [pl.pos[0] + dx * alpha, pl.pos[1] + dy * alpha, pl.pos[2] + dz * alpha]
            };
            out.push(DynamicLightSpec {
                id: cl.id,
                pos,
                radius: lerp1(pl.radius, cl.radius, alpha),
                intensity: lerp1(pl.intensity, cl.intensity, alpha),
                color: lerp3(pl.color, cl.color, alpha),
                flicker_amp: cl.flicker_amp,
                flicker_hz: cl.flicker_hz,
            });
            i += 1;
            j += 1;
        }
    }
    out.extend_from_slice(&curr[j..]);
    out
}

#[inline]
fn lerp1(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [lerp1(a[0], b[0], t), lerp1(a[1], b[1], t), lerp1(a[2], b[2], t)]
}

#[inline]
fn lerp4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [lerp1(a[0], b[0], t), lerp1(a[1], b[1], t), lerp1(a[2], b[2], t), lerp1(a[3], b[3], t)]
}

#[inline]
fn sanitize_ambient(amb: Option<[f32; 3]>) -> Option<[f32; 3]> {
    amb.filter(|rgb| rgb.iter().all(|v| v.is_finite()))
}

fn interpolate_ambient(
    prev: Option<[f32; 3]>,
    curr: Option<[f32; 3]>,
    alpha: f32,
) -> Option<[f32; 3]> {
    match (sanitize_ambient(prev), sanitize_ambient(curr)) {
        (Some(p), Some(c)) => Some(lerp3(p, c, alpha)),
        (None, Some(c)) => Some(c),
        (Some(p), None) => Some(p),
        (None, None) => None,
    }
}

fn advance_hybrid_meta(
    meta: &[HybridAnimMeta],
    entities: &[SnapshotEntity],
    subframe_dt: f32,
) -> Vec<HybridAnimMeta> {
    if meta.is_empty() {
        return Vec::new();
    }
    let dt = if subframe_dt.is_finite() && subframe_dt > 0.0 {
        subframe_dt
    } else {
        0.0
    };
    let mut out = Vec::with_capacity(meta.len());
    let mut ent_idx = 0usize;
    for m in meta {
        while ent_idx < entities.len() && entities[ent_idx].entity_id < m.entity_id {
            ent_idx += 1;
        }
        let ent_speed = if ent_idx < entities.len() && entities[ent_idx].entity_id == m.entity_id {
            let s = entities[ent_idx].anim_speed;
            if s.is_finite() && s >= 0.0 { s } else { 1.0 }
        } else {
            1.0
        };
        let effective_speed = ent_speed;
        let base_t = if m.anim_time_sec.is_finite() && m.anim_time_sec >= 0.0 {
            m.anim_time_sec
        } else {
            0.0
        };
        let mut cloned = m.clone();
        cloned.anim_time_sec = base_t + dt * effective_speed;
        cloned.scale_xyz = [
            if m.scale_xyz[0].is_finite() && m.scale_xyz[0] > 0.0 { m.scale_xyz[0] } else { 1.0 },
            if m.scale_xyz[1].is_finite() && m.scale_xyz[1] > 0.0 { m.scale_xyz[1] } else { 1.0 },
            if m.scale_xyz[2].is_finite() && m.scale_xyz[2] > 0.0 { m.scale_xyz[2] } else { 1.0 },
        ];
        cloned.add_colour = [
            if m.add_colour[0].is_finite() { m.add_colour[0] } else { 0.0 },
            if m.add_colour[1].is_finite() { m.add_colour[1] } else { 0.0 },
            if m.add_colour[2].is_finite() { m.add_colour[2] } else { 0.0 },
            if m.add_colour[3].is_finite() { m.add_colour[3] } else { 0.0 },
        ];
        out.push(cloned);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::{Duration, Instant};

    fn make_entity(id: u64, x: f32, z: f32, facing_rad: f32) -> SnapshotEntity {
        SnapshotEntity {
            entity_id: id,
            prefab_id: 1,
            pos: [x, 0.0, z],
            facing_rad,
            scale: 1.0,
            anim_speed: 1.0,
            tint: [1.0; 4],
        }
    }

    #[test]
    fn eight_subframe_monotonic_interpolation() {
        let (mut tx, mut rx) = RenderSnapshotChannel::split();
        tx.publish(RenderSnapshot {
            sim_tick: 1,
            sim_time_sec: 1.0 / 30.0,
            day_phase_01: 0.5,
            camera_target: [0.0, 0.0, 0.0],
            camera_yaw: 0.0,
            camera_zoom: 20.0,
            entities: vec![make_entity(1, 0.0, 0.0, 0.0)],
            lights: vec![DynamicLightSpec {
                id: 10,
                pos: [0.0, 1.5, 0.0],
                radius: 8.0,
                intensity: 1.0,
                color: [1.0, 0.6, 0.2],
                flicker_amp: 0.1,
                flicker_hz: 2.0,
            }],
            ..Default::default()
        });
        assert!(rx.poll_latest());
        tx.publish(RenderSnapshot {
            sim_tick: 2,
            sim_time_sec: 2.0 / 30.0,
            day_phase_01: 0.6,
            camera_target: [4.0, 0.0, -2.0],
            camera_yaw: 0.4,
            camera_zoom: 24.0,
            entities: vec![make_entity(1, 4.0, 2.0, 0.8)],
            lights: vec![DynamicLightSpec {
                id: 10,
                pos: [2.0, 1.5, 2.0],
                radius: 12.0,
                intensity: 2.0,
                color: [1.0, 0.8, 0.4],
                flicker_amp: 0.1,
                flicker_hz: 2.0,
            }],
            ..Default::default()
        });
        assert!(rx.poll_latest());

        let wall_dt = 1.0 / 240.0;
        let mut prev_x = -1.0f32;
        let mut prev_zoom = -1.0f32;
        let mut prev_light_r = -1.0f32;
        let mut prev_phase = 0.0f64;
        for step in 0..8 {
            let alpha = step as f32 / 8.0;
            let frame = rx.sample(alpha, wall_dt);
            assert!(frame.entities[0].pos[0] > prev_x);
            assert!(frame.camera_zoom > prev_zoom);
            assert!(frame.lights[0].radius > prev_light_r);
            assert!(frame.anim_phase_sec > prev_phase);
            assert!(!frame.entities[0].snapped);
            prev_x = frame.entities[0].pos[0];
            prev_zoom = frame.camera_zoom;
            prev_light_r = frame.lights[0].radius;
            prev_phase = frame.anim_phase_sec;
        }
        assert!((rx.anim_phase_sec() - (8.0 / 240.0)).abs() < 1e-6);
    }

    #[test]
    fn shortest_arc_angle_wraps_across_pi() {
        let a = -PI + 0.10;
        let b = PI - 0.10;
        let mid = lerp_angle(a, b, 0.5);
        // Crossing the -PI/+PI seam has angular length 0.20, so midpoint stays near +/-PI, never 0.
        assert!(mid.abs() > PI - 0.05, "expected midpoint near +-PI, got {mid}");
        let rev_mid = lerp_angle(b, a, 0.5);
        assert!(rev_mid.abs() > PI - 0.05, "expected reverse midpoint near +-PI, got {rev_mid}");
    }

    #[test]
    fn teleport_snap_guard_prevents_smearing() {
        let (mut tx, mut rx) = RenderSnapshotChannel::split();
        tx.publish(RenderSnapshot {
            sim_tick: 1,
            entities: vec![make_entity(1, 0.0, 0.0, 0.0), make_entity(2, 0.0, 0.0, 0.0)],
            ..Default::default()
        });
        rx.poll_latest();
        tx.publish(RenderSnapshot {
            sim_tick: 2,
            // Entity 1 moves 9.0 wu (> 8.0) -> must snap straight to 9.0;
            // Entity 2 moves 6.0 wu (<= 8.0) -> must interpolate smoothly.
            entities: vec![make_entity(1, 9.0, 0.0, 1.5), make_entity(2, 6.0, 0.0, 0.0)],
            ..Default::default()
        });
        rx.poll_latest();

        let f = rx.sample(0.25, 1.0 / 240.0);
        assert!(f.entities[0].snapped);
        assert!((f.entities[0].pos[0] - 9.0).abs() < 1e-5);
        assert!((f.entities[0].facing_rad - 1.5).abs() < 1e-5);
        assert!(!f.entities[1].snapped);
        assert!((f.entities[1].pos[0] - 1.5).abs() < 1e-5);
    }

    #[test]
    fn spawn_and_despawn_merge_scan() {
        let (mut tx, mut rx) = RenderSnapshotChannel::split();
        tx.publish(RenderSnapshot {
            sim_tick: 1,
            entities: vec![make_entity(30, 0.0, 0.0, 0.0), make_entity(10, 0.0, 0.0, 0.0)],
            ..Default::default()
        });
        rx.poll_latest();
        tx.publish(RenderSnapshot {
            sim_tick: 2,
            // Entity 10 despawned, 20 spawned, 30 persisted, 40 spawned.
            entities: vec![
                make_entity(40, 5.0, 0.0, 0.0),
                make_entity(20, 12.0, 0.0, 0.0),
                make_entity(30, 2.0, 0.0, 0.0),
            ],
            ..Default::default()
        });
        rx.poll_latest();

        let f = rx.sample(0.5, 1.0 / 240.0);
        let ids: Vec<u64> = f.entities.iter().map(|e| e.entity_id).collect();
        assert_eq!(ids, vec![20, 30, 40]);
        assert!(f.entities[0].snapped);
        assert!((f.entities[0].pos[0] - 12.0).abs() < 1e-5);
        assert!(!f.entities[1].snapped);
        assert!((f.entities[1].pos[0] - 1.0).abs() < 1e-5);
        assert!(f.entities[2].snapped);
        assert!((f.entities[2].pos[0] - 5.0).abs() < 1e-5);
    }

    #[test]
    fn multithreaded_30hz_producer_240hz_consumer_zero_torn_reads() {
        let (mut tx, mut rx) = RenderSnapshotChannel::split();
        let total_ticks = 60u64;
        let producer = thread::spawn(move || {
            for tick in 1..=total_ticks {
                let entities: Vec<SnapshotEntity> = (0..16u64)
                    .map(|idx| {
                        let base = (tick * 100 + idx) as f32 * 0.01;
                        SnapshotEntity {
                            entity_id: idx + 1,
                            prefab_id: (idx as u16) + 1,
                            pos: [base, base * 2.0, base * 3.0],
                            facing_rad: tick as f32 * 0.05,
                            scale: 1.0 + (tick as f32 * 0.001),
                            anim_speed: 1.0,
                            tint: [1.0, 0.9, 0.8, 1.0],
                        }
                    })
                    .collect();
                tx.publish(RenderSnapshot {
                    sim_tick: tick,
                    sim_time_sec: tick as f64 / 30.0,
                    day_phase_01: 0.75 + (tick as f32 / total_ticks as f32) * 0.25,
                    camera_target: [tick as f32 * 0.1, 0.0, tick as f32 * -0.1],
                    camera_yaw: tick as f32 * 0.02,
                    camera_zoom: 22.0,
                    entities,
                    lights: vec![DynamicLightSpec::campfire(1, [0.0, 1.5, 0.0])],
                    ..Default::default()
                });
                thread::sleep(Duration::from_millis(2));
            }
        });

        let start = Instant::now();
        let mut last_tick = 0u64;
        let mut samples_checked = 0usize;
        while last_tick < total_ticks && start.elapsed() < Duration::from_secs(5) {
            if rx.poll_latest() {
                assert!(rx.current_tick() >= last_tick, "tick moved backwards");
                last_tick = rx.current_tick();
            }
            if rx.has_snapshot() {
                let f = rx.sample(0.5, 1.0 / 240.0);
                assert_eq!(f.entities.len(), 16);
                for (idx, ent) in f.entities.iter().enumerate() {
                    assert_eq!(ent.entity_id, idx as u64 + 1);
                    // Cross-field invariant holds under linear interpolation of affine coords:
                    // y == 2 * x and z == 3 * x with zero torn reads!
                    assert!((ent.pos[1] - ent.pos[0] * 2.0).abs() < 1e-4, "torn y: {:?}", ent);
                    assert!((ent.pos[2] - ent.pos[0] * 3.0).abs() < 1e-4, "torn z: {:?}", ent);
                }
                samples_checked += 1;
            }
            thread::sleep(Duration::from_micros(250));
        }
        producer.join().expect("producer thread panicked");
        assert!(samples_checked >= 10, "expected >= 10 sampled frames, got {samples_checked}");
        assert_eq!(last_tick, total_ticks);
    }

    #[test]
    fn non_finite_inputs_snap_to_finite_coordinates_and_angles() {
        assert_eq!(shortest_angle_delta(f32::NAN, 1.0), 0.0);
        assert_eq!(shortest_angle_delta(1.0, f32::INFINITY), 0.0);
        assert_eq!(shortest_angle_delta(f32::MIN, f32::MAX), 0.0);
        assert!(lerp_angle(f32::NAN, 1.25, 0.5).is_finite());
        assert!((lerp_angle(f32::NAN, 1.25, 0.5) - 1.25).abs() < 1e-6);
        assert!((lerp_angle(0.75, f32::INFINITY, 0.5) - 0.75).abs() < 1e-6);
        assert_eq!(lerp_angle(f32::NAN, f32::NEG_INFINITY, 0.5), 0.0);

        let (mut tx, mut rx) = RenderSnapshotChannel::split();
        tx.publish(RenderSnapshot {
            sim_tick: 1,
            entities: vec![
                make_entity(1, f32::NAN, 0.0, f32::NAN),
                make_entity(2, 3.0, 4.0, 0.5),
                make_entity(3, f32::INFINITY, 0.0, f32::INFINITY),
            ],
            lights: vec![
                DynamicLightSpec::campfire(1, [f32::NAN, 1.5, 0.0]),
                DynamicLightSpec::campfire(2, [2.0, 1.5, -1.0]),
                DynamicLightSpec::campfire(3, [f32::NEG_INFINITY, 1.5, 0.0]),
            ],
            ..Default::default()
        });
        rx.poll_latest();
        tx.publish(RenderSnapshot {
            sim_tick: 2,
            entities: vec![
                make_entity(1, 5.0, 2.0, 1.0),
                make_entity(2, f32::INFINITY, 0.0, f32::NAN),
                make_entity(3, f32::NAN, 0.0, f32::NEG_INFINITY),
            ],
            lights: vec![
                DynamicLightSpec::campfire(1, [6.0, 1.5, 1.0]),
                DynamicLightSpec::campfire(2, [f32::NAN, 1.5, 0.0]),
                DynamicLightSpec::campfire(3, [f32::INFINITY, 1.5, 0.0]),
            ],
            ..Default::default()
        });
        rx.poll_latest();

        let f = rx.sample(0.5, 1.0 / 240.0);
        assert!(f.entities[0].snapped);
        assert_eq!(f.entities[0].pos, [5.0, 0.0, 2.0]);
        assert!(f.entities[1].snapped);
        assert_eq!(f.entities[1].pos, [3.0, 0.0, 4.0]);
        assert!(f.entities[2].snapped);
        assert_eq!(f.entities[2].pos, [0.0, 0.0, 0.0]);
        for ent in &f.entities {
            assert!(ent.pos.iter().all(|v| v.is_finite()));
            assert!(ent.facing_rad.is_finite());
            assert!(ent.scale.is_finite());
        }
        assert_eq!(f.lights[0].pos, [6.0, 1.5, 1.0]);
        assert_eq!(f.lights[1].pos, [2.0, 1.5, -1.0]);
        assert_eq!(f.lights[2].pos, [0.0, 0.0, 0.0]);
    }

    #[test]
    fn hybrid_meta_zero_anim_speed_freezes_looping_anim() {
        let mut ent = make_entity(7, 1.0, 2.0, 0.0);
        ent.anim_speed = 0.0;
        let meta = vec![HybridAnimMeta {
            entity_id: 7,
            anim_time_sec: 1.25,
            looping: true,
            ..Default::default()
        }];
        let out = advance_hybrid_meta(&meta, &[ent], 0.5);
        assert_eq!(out.len(), 1);
        assert!(
            (out[0].anim_time_sec - 1.25).abs() < 1e-6,
            "anim_speed=0.0 must keep looping anim frozen, got {}",
            out[0].anim_time_sec
        );
        let mut bad_ent = ent;
        bad_ent.anim_speed = f32::NAN;
        let out_bad = advance_hybrid_meta(&meta, &[bad_ent], 0.5);
        assert!((out_bad[0].anim_time_sec - 1.75).abs() < 1e-6);
    }
}
