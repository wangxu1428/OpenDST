//! Authoritative pure-Rust simulation engine.
//!
//! All state transitions happen here. Work is partitioned into deterministic fixed-size
//! chunks with disjoint mutable writes during the compute phase, read-only parallel spatial
//! queries after the grid barrier, and canonical serial commit with a deterministic digest.

use std::time::Instant;

use opendst_world::{NativeComponentKind, WorldState};
use rayon::prelude::*;
use rayon::ThreadPool;

use crate::digest::compute_world_digest;
use crate::scheduler::{SimCommand, TickOutcome, TickPhaseTimings};

pub const PARALLEL_ENTITY_THRESHOLD: usize = 256;
pub const SIM_CHUNK_SIZE: usize = 512;
pub const SIM_WORLD_BOUND: f32 = 1000.0;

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

#[derive(Debug, Default)]
pub struct SimEngine;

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
        let mut events = 0usize;

        // 1. Serial command intake & canonical conflict resolution.
        let intake_start = Instant::now();
        for cmd in commands {
            match cmd {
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
                    events += 1;
                }
                SimCommand::Despawn { entity } => {
                    if world.despawn_entity(*entity) {
                        events += 1;
                    }
                }
                SimCommand::SetVelocity { entity, vx, vz } => {
                    if world.set_velocity(*entity, *vx, *vz) {
                        events += 1;
                    }
                }
                SimCommand::SetPosition { entity, x, z } => {
                    if world.set_position(*entity, *x, *z) {
                        events += 1;
                    }
                }
                SimCommand::ConsumeResource {
                    entity,
                    amount,
                    actor: _,
                } => {
                    if let Some(slot) = world.resolve_slot(*entity) {
                        let available = world.resource_charges[slot];
                        if available >= *amount && *amount > 0 {
                            world.resource_charges[slot] = available - *amount;
                            events += 1;
                        }
                    }
                }
                SimCommand::ApplyDamage { entity, amount } => {
                    if let Some(slot) = world.resolve_slot(*entity) {
                        let next = (world.health[slot] - *amount).max(0.0);
                        world.health[slot] = next;
                        events += 1;
                    }
                }
            }
        }
        let queue_wait_us = intake_start.elapsed().as_micros() as u64;

        let slot_count = world.slot_count();
        let alive_entities = world.alive_count();
        let use_parallel =
            alive_entities >= PARALLEL_ENTITY_THRESHOLD && pool.current_num_threads() > 1;

        // 2. Parallel compute phase over disjoint column chunks.
        let compute_start = Instant::now();
        let (dynamic_entities, bounce_events) = if use_parallel {
            pool.install(|| {
                let pos_x = world.pos_x.as_mut_slice();
                let pos_z = world.pos_z.as_mut_slice();
                let vel_x = world.vel_x.as_mut_slice();
                let vel_z = world.vel_z.as_mut_slice();
                let alive = world.alive.as_slice();
                let dynamic = world.dynamic_flag.as_slice();

                pos_x
                    .par_chunks_mut(SIM_CHUNK_SIZE)
                    .zip(pos_z.par_chunks_mut(SIM_CHUNK_SIZE))
                    .zip(vel_x.par_chunks_mut(SIM_CHUNK_SIZE))
                    .zip(vel_z.par_chunks_mut(SIM_CHUNK_SIZE))
                    .zip(alive.par_chunks(SIM_CHUNK_SIZE))
                    .zip(dynamic.par_chunks(SIM_CHUNK_SIZE))
                    .map(|(((((cx, cz), cvx), cvz), calive), cdyn)| {
                        let mut dyn_count = 0usize;
                        let mut bounces = 0usize;
                        for i in 0..cx.len() {
                            if calive[i] == 0 {
                                continue;
                            }
                            if cdyn[i] != 0 {
                                dyn_count += 1;
                                if integrate_and_bounce(
                                    &mut cx[i],
                                    &mut cz[i],
                                    &mut cvx[i],
                                    &mut cvz[i],
                                    dt,
                                ) {
                                    bounces += 1;
                                }
                            }
                        }
                        (dyn_count, bounces)
                    })
                    .reduce(|| (0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
            })
        } else {
            let mut dyn_count = 0usize;
            let mut bounces = 0usize;
            for i in 0..slot_count {
                if world.alive[i] == 0 {
                    continue;
                }
                if world.dynamic_flag[i] != 0 {
                    dyn_count += 1;
                    if integrate_and_bounce(
                        &mut world.pos_x[i],
                        &mut world.pos_z[i],
                        &mut world.vel_x[i],
                        &mut world.vel_z[i],
                        dt,
                    ) {
                        bounces += 1;
                    }
                }
            }
            (dyn_count, bounces)
        };
        events += bounce_events;
        let integrate_us = compute_start.elapsed().as_micros() as u64;

        // 3. Synchronization barrier: rebuild flat spatial index (static/dynamic split).
        let barrier_start = Instant::now();
        world.rebuild_spatial_grid();
        let barrier_us = barrier_start.elapsed().as_micros() as u64;

        // 4. Read-only parallel spatial query phase (fixed chunk order, integer reduction).
        let query_start = Instant::now();
        let transform_bit = NativeComponentKind::Transform.bit();
        let stride = query_stride.max(1);
        let (query_count, candidate_pairs, query_events) = if query_radius > 0.0 && slot_count > 0 {
            let grid = world.spatial_grid();
            let pos_x = world.pos_x.as_slice();
            let pos_z = world.pos_z.as_slice();
            let alive = world.alive.as_slice();
            let dynamic = world.dynamic_flag.as_slice();
            let run_chunk = |chunk_start: usize, chunk_end: usize| {
                let mut local_buf = Vec::with_capacity(64);
                let mut queries = 0usize;
                let mut pairs = 0u64;
                let mut qevents = 0usize;
                for slot in chunk_start..chunk_end {
                    if alive[slot] == 0 || dynamic[slot] == 0 {
                        continue;
                    }
                    if slot % stride != 0 {
                        continue;
                    }
                    local_buf.clear();
                    grid.query_radius(
                        pos_x[slot],
                        pos_z[slot],
                        query_radius,
                        transform_bit,
                        0,
                        &mut local_buf,
                    );
                    queries += 1;
                    let hits = local_buf.len() as u64;
                    pairs += hits;
                    if hits > 1 {
                        qevents += 1;
                    }
                }
                (queries, pairs, qevents)
            };

            if use_parallel {
                let num_chunks = slot_count.div_ceil(SIM_CHUNK_SIZE);
                pool.install(|| {
                    (0..num_chunks)
                        .into_par_iter()
                        .map(|c| {
                            let start = c * SIM_CHUNK_SIZE;
                            let end = (start + SIM_CHUNK_SIZE).min(slot_count);
                            run_chunk(start, end)
                        })
                        .reduce(|| (0, 0, 0), |a, b| (a.0 + b.0, a.1 + b.1, a.2 + b.2))
                })
            } else {
                run_chunk(0, slot_count)
            }
        } else {
            (0, 0, 0)
        };
        let query_us = query_start.elapsed().as_micros() as u64;
        events += query_events;

        // 5. Serial commit phase: advance authoritative clock and compute deterministic digest.
        let commit_start = Instant::now();
        world.time.advance(dt);
        let digest = compute_world_digest(world);
        let serial_commit_us = commit_start.elapsed().as_micros() as u64;
        let total_us = tick_start.elapsed().as_micros() as u64;

        TickOutcome {
            world_id: world.world_id(),
            shard_kind: world.shard_kind(),
            tick: world.tick(),
            alive_entities,
            dynamic_entities,
            query_count,
            candidate_pairs,
            event_count: events,
            timings: TickPhaseTimings {
                compute_us: integrate_us.saturating_add(query_us),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheduler::{build_thread_pool, ThreadBudget};
    use opendst_world::{NativeComponentMask, ShardKind, WorldConfig, WorldId};

    fn build_fixture(seed: u64, count: usize) -> WorldState {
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
        for i in 0..count {
            let rx = ((next_u64() & 0xFFFF) as f32 / 65535.0 - 0.5) * 200.0;
            let rz = ((next_u64() & 0xFFFF) as f32 / 65535.0 - 0.5) * 200.0;
            let dynamic = i % 2 == 0;
            let vx = if dynamic {
                ((next_u64() & 0xFFFF) as f32 / 65535.0 - 0.5) * 24.0
            } else {
                0.0
            };
            let vz = if dynamic {
                ((next_u64() & 0xFFFF) as f32 / 65535.0 - 0.5) * 24.0
            } else {
                0.0
            };
            world.spawn_entity_full(
                if dynamic { "rabbit" } else { "evergreen" },
                rx,
                rz,
                vx,
                vz,
                mask,
                dynamic,
                100.0,
                1,
            );
        }
        world
    }

    #[test]
    fn single_thread_and_multi_thread_digest_exact_match() {
        let engine = SimEngine::new();
        let baseline_pool = build_thread_pool(ThreadBudget::new(1)).unwrap();
        let mut baseline = build_fixture(2026, 2048);
        let mut base_out = None;
        for _ in 0..10 {
            base_out = Some(engine.step_tick(&mut baseline, 1.0 / 30.0, &[], &baseline_pool, 12.0, 4));
        }
        let base_out = base_out.unwrap();

        for workers in [2usize, 4, 8] {
            let pool = build_thread_pool(ThreadBudget::new(workers)).unwrap();
            let mut world = build_fixture(2026, 2048);
            let mut out = None;
            for _ in 0..10 {
                out = Some(engine.step_tick(&mut world, 1.0 / 30.0, &[], &pool, 12.0, 4));
            }
            let out = out.unwrap();
            assert_eq!(out.digest, base_out.digest, "digest mismatch with {workers} workers");
            assert_eq!(out.query_count, base_out.query_count);
            assert_eq!(out.candidate_pairs, base_out.candidate_pairs);
            assert_eq!(out.event_count, base_out.event_count);
            assert_eq!(out.dynamic_entities, base_out.dynamic_entities);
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
        let resource =
            world.spawn_entity_full("berrybush", 0.0, 0.0, 0.0, 0.0, mask, false, 100.0, 1);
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
    }
}
