//! Authoritative pure-Rust simulation engine.
//!
//! Each tick integrates disjoint SoA chunks, rebuilds the spatial barrier, generates
//! read-only local intents in parallel, and commits those intents in canonical order.

use std::time::Instant;

use opendst_world::{EntityId, NativeComponentKind, WorldState};
use rayon::prelude::*;
use rayon::ThreadPool;

use crate::digest::compute_world_digest;
use crate::scheduler::{SimCommand, SimIntent, TickOutcome, TickPhaseTimings};

pub const PARALLEL_ENTITY_THRESHOLD: usize = 256;
pub const SIM_CHUNK_SIZE: usize = 512;
pub const PERCEPTION_CHUNK_SIZE: usize = 128;
pub const SIM_WORLD_BOUND: f32 = 1000.0;
pub const MAX_STEER_IMPULSE: f32 = 2.0;
pub const MAX_SIM_SPEED: f32 = 120.0;
const STEER_FIXED_SCALE: f64 = 65_536.0;
const STEER_STRENGTH: f64 = 0.01;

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

#[derive(Default)]
struct ChunkResult {
    chunk_index: usize,
    local_steer: Vec<(usize, f32, f32)>,
    local_intents: Vec<SimIntent>,
    query_count: usize,
    candidate_pairs: u64,
    query_events: usize,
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

        // Phase 4: workers use local hit, steering, and intent buffers only.
        let perception_start = Instant::now();
        let transform_bit = NativeComponentKind::Transform.bit();
        let stride = query_stride.max(1);
        let visible_entities = (0..slot_count)
            .filter(|&slot| {
                world.alive[slot] != 0
                    && world.pos_x[slot] >= -128.0
                    && world.pos_x[slot] <= 128.0
                    && world.pos_z[slot] >= -128.0
                    && world.pos_z[slot] <= 128.0
            })
            .count();
        let chunks = slot_count.div_ceil(PERCEPTION_CHUNK_SIZE);
        let run_chunk = |chunk_index: usize| {
            let chunk_start = chunk_index * PERCEPTION_CHUNK_SIZE;
            let chunk_end = (chunk_start + PERCEPTION_CHUNK_SIZE).min(slot_count);
            let mut result = ChunkResult {
                chunk_index,
                local_steer: Vec::new(),
                local_intents: Vec::new(),
                query_count: 0,
                candidate_pairs: 0,
                query_events: 0,
            };
            let grid = world.spatial_grid();
            let alive = world.alive.as_slice();
            let dynamic = world.dynamic_flag.as_slice();
            let sleeping = world.sleeping.as_slice();
            let resource_charges = world.resource_charges.as_slice();
            let generations = world.generations.as_slice();
            for slot in chunk_start..chunk_end {
                if alive[slot] == 0
                    || dynamic[slot] == 0
                    || sleeping[slot] != 0
                    || slot % stride != 0
                {
                    continue;
                }
                if !query_radius.is_finite() || query_radius < 0.0 {
                    continue;
                }
                let actor = EntityId::new(slot as u32, generations[slot]);
                let mut steer_x_fixed = 0i64;
                let mut steer_z_fixed = 0i64;
                let mut hit_count = 0usize;
                result.candidate_pairs += grid.visit_radius_counted(
                    world.pos_x[slot],
                    world.pos_z[slot],
                    query_radius,
                    transform_bit,
                    0,
                    |target_slot_u32, dx, dz, distance_squared| {
                        hit_count += 1;
                        let target_slot = target_slot_u32 as usize;
                        if target_slot == slot || target_slot >= slot_count {
                            return;
                        }
                        if distance_squared <= 16.0 && resource_charges[target_slot] > 0 {
                            result.local_intents.push(SimIntent::HarvestResource {
                                target: EntityId::new(target_slot_u32, generations[target_slot]),
                                actor,
                                amount: 1,
                            });
                        }
                        if distance_squared <= 9.0 && sleeping[target_slot] != 0 {
                            result.local_intents.push(SimIntent::WakeEntity {
                                target: EntityId::new(target_slot_u32, generations[target_slot]),
                                actor,
                            });
                        }
                        if distance_squared > 0.0 {
                            let inverse_distance = distance_squared.sqrt().recip();
                            steer_x_fixed = steer_x_fixed.saturating_add(
                                (dx * inverse_distance * STEER_FIXED_SCALE).round() as i64,
                            );
                            steer_z_fixed = steer_z_fixed.saturating_add(
                                (dz * inverse_distance * STEER_FIXED_SCALE).round() as i64,
                            );
                        }
                    },
                );
                result.query_count += 1;
                if hit_count > 1 {
                    result.query_events += 1;
                }
                let steer_x = (steer_x_fixed as f64 / STEER_FIXED_SCALE * STEER_STRENGTH) as f32;
                let steer_z = (steer_z_fixed as f64 / STEER_FIXED_SCALE * STEER_STRENGTH) as f32;
                if steer_x != 0.0 || steer_z != 0.0 {
                    result.local_steer.push((slot, steer_x, steer_z));
                }
            }
            result
        };

        let mut chunk_results: Vec<ChunkResult> = if query_radius.is_finite() && query_radius > 0.0 {
            if use_parallel {
                pool.install(|| (0..chunks).into_par_iter().map(run_chunk).collect())
            } else {
                (0..chunks).map(run_chunk).collect()
            }
        } else {
            Vec::new()
        };
        chunk_results.sort_by_key(|chunk| chunk.chunk_index);
        let mut query_count = 0usize;
        let mut candidate_pairs = 0u64;
        let mut query_events = 0usize;
        let mut local_steer = Vec::new();
        let mut intents = Vec::new();
        for chunk in chunk_results {
            query_count += chunk.query_count;
            candidate_pairs = candidate_pairs.saturating_add(chunk.candidate_pairs);
            query_events += chunk.query_events;
            local_steer.extend(chunk.local_steer);
            intents.extend(chunk.local_intents);
        }
        let perception_us = perception_start.elapsed().as_micros() as u64;
        event_count += query_events;

        // Phase 5: deterministic slot-ordered steering and canonical serial conflict commit.
        let commit_start = Instant::now();
        local_steer.sort_unstable_by_key(|(slot, _, _)| *slot);
        for (slot, delta_x, delta_z) in local_steer {
            let clamped_dx = delta_x.clamp(-MAX_STEER_IMPULSE, MAX_STEER_IMPULSE);
            let clamped_dz = delta_z.clamp(-MAX_STEER_IMPULSE, MAX_STEER_IMPULSE);
            world.vel_x[slot] = (world.vel_x[slot] + clamped_dx).clamp(-MAX_SIM_SPEED, MAX_SIM_SPEED);
            world.vel_z[slot] = (world.vel_z[slot] + clamped_dz).clamp(-MAX_SIM_SPEED, MAX_SIM_SPEED);
        }
        intents.sort_unstable_by_key(|intent| {
            let (target, rank, actor) = intent_sort_key(*intent);
            (target.to_raw(), rank, actor.to_raw())
        });
        let intents_generated = intents.len();
        let mut intents_committed = 0usize;
        let mut intents_rejected = 0usize;
        for intent in intents {
            match intent {
                SimIntent::HarvestResource {
                    target,
                    actor,
                    amount,
                } => {
                    let valid_target = world.resolve_slot(target);
                    let valid_actor = world.resolve_slot(actor);
                    if let (Some(target_slot), Some(actor_slot)) = (valid_target, valid_actor) {
                        if amount > 0 && world.resource_charges[target_slot] >= amount {
                            world.resource_charges[target_slot] -= amount;
                            world.harvest_count[actor_slot] = world.harvest_count[actor_slot]
                                .saturating_add(amount as u32);
                            intents_committed += 1;
                            event_count += 1;
                        } else {
                            intents_rejected += 1;
                        }
                    } else {
                        intents_rejected += 1;
                    }
                }
                SimIntent::WakeEntity { target, actor: _ } => {
                    if let Some(target_slot) = world.resolve_slot(target) {
                        if world.sleeping[target_slot] != 0 {
                            world.sleeping[target_slot] = 0;
                            world.wake_tick[target_slot] = u64::MAX;
                            structural_mutations += 1;
                            intents_committed += 1;
                            event_count += 1;
                        } else {
                            intents_rejected += 1;
                        }
                    } else {
                        intents_rejected += 1;
                    }
                }
                SimIntent::ApplyDamage {
                    target,
                    actor: _,
                    amount_bits,
                } => {
                    if let Some(target_slot) = world.resolve_slot(target) {
                        let amount = f32::from_bits(amount_bits);
                        world.health[target_slot] = (world.health[target_slot] - amount).max(0.0);
                        intents_committed += 1;
                        event_count += 1;
                    } else {
                        intents_rejected += 1;
                    }
                }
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

fn intent_sort_key(intent: SimIntent) -> (EntityId, u8, EntityId) {
    match intent {
        SimIntent::HarvestResource { target, actor, .. } => (target, 0, actor),
        SimIntent::ApplyDamage { target, actor, .. } => (target, 1, actor),
        SimIntent::WakeEntity { target, actor } => (target, 2, actor),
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
}
