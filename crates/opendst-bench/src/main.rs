//! Production-path benchmark & deterministic replay CLI for OpenDST v0.4.

use std::time::Instant;

use clap::{Parser, ValueEnum};
use opendst_sim::{
    build_thread_pool, compute_world_digest, SimEngine, ThreadBudget, TickOutcome,
    TickPhaseTimings,
};
use opendst_world::{
    FlatSpatialGrid, NativeComponentKind, NativeComponentMask, ShardKind, SpatialGrid2D,
    WorldConfig, WorldId, WorldState,
};
use serde::Serialize;

#[derive(Debug, Clone, Copy, ValueEnum, Serialize)]
#[value(rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
enum Scenario {
    Sparse,
    DenseZone,
    CrossZoneMotion,
}

#[derive(Debug, Parser)]
#[command(
    name = "opendst-bench",
    version,
    about = "OpenDST v0.4 production-path simulation benchmark & replay tool"
)]
struct Cli {
    #[arg(long, value_enum, default_value_t = Scenario::DenseZone)]
    scenario: Scenario,
    #[arg(long, default_value_t = 5000)]
    entities: usize,
    #[arg(long, default_value_t = 20)]
    ticks: usize,
    #[arg(long, default_value_t = 0)]
    threads: usize,
    #[arg(long, default_value_t = 42)]
    seed: u64,
    #[arg(long)]
    json: bool,
    /// Include per-tick authoritative digest sequence (`tick_digests`) for divergence checks.
    #[arg(long)]
    trace_digests: bool,
    /// Compare FlatSpatialGrid, SpatialGrid2D, and a brute-force oracle.
    #[arg(long)]
    spatial_compare: bool,
    #[arg(long, default_value_t = 10_000)]
    queries: usize,
}

#[derive(Serialize)]
struct TickSample {
    tick: u64,
    alive_entities: usize,
    total_entities: usize,
    active_entities: usize,
    visible_entities: usize,
    dynamic_entities: usize,
    query_count: usize,
    candidate_pairs: u64,
    event_count: usize,
    structural_mutations: usize,
    intents_generated: usize,
    intents_committed: usize,
    intents_rejected: usize,
    bytes_accessed_est: u64,
    timings: TickPhaseTimings,
    digest: String,
}

#[derive(Serialize)]
struct BenchReport {
    version: &'static str,
    scenario: Scenario,
    entities: usize,
    ticks: usize,
    threads_requested: usize,
    threads_used: usize,
    seed: u64,
    total_elapsed_us: u64,
    total_ms: f64,
    avg_tick_us: f64,
    p50_tick_us: u64,
    p95_tick_us: u64,
    p99_tick_us: u64,
    max_tick_us: u64,
    total_entities: usize,
    active_entities: usize,
    visible_entities: usize,
    query_count: usize,
    candidate_pairs: u64,
    event_count: usize,
    structural_mutations: usize,
    intents_committed: usize,
    intents_rejected: usize,
    bytes_accessed_est: u64,
    final_digest: String,
    world_digest: String,
    final_query_count: usize,
    final_candidate_pairs: u64,
    final_event_count: usize,
    slowest_tick_phases: TickPhaseTimings,
    #[serde(skip_serializing_if = "Option::is_none")]
    tick_digests: Option<Vec<String>>,
    tick_samples: Vec<TickSample>,
}

#[derive(Serialize)]
struct SpatialCompareReport {
    scenario: Scenario,
    entities: usize,
    queries: usize,
    parity_queries_checked: usize,
    flat_matches_naive: bool,
    hash_matches_naive: bool,
    flat_rebuild_us: u64,
    flat_query_us: u64,
    flat_total_us: u64,
    hash_rebuild_us: u64,
    hash_query_us: u64,
    hash_total_us: u64,
    winner: &'static str,
}

fn percentile_sorted(sorted: &[u64], pct: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((sorted.len() - 1) as f64 * pct).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn build_scenario_world(scenario: Scenario, entities: usize, seed: u64) -> (WorldState, f32, usize) {
    let mut world = WorldState::with_capacity(
        WorldId(0),
        WorldConfig {
            shard_kind: ShardKind::Master,
            name: "bench".into(),
            seed,
        },
        entities,
    );
    let mask = NativeComponentMask::from_kind(NativeComponentKind::Transform);
    let mut s = seed ^ 0x9e37_79b9_7f4a_7c15;
    let mut next_u64 = || {
        s = s
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        s
    };
    let mut next_f = || ((next_u64() & 0xFFFF) as f32) / 65535.0;

    let (extent, speed, query_radius, query_stride) = match scenario {
        Scenario::Sparse => (1800.0f32, 8.0f32, 10.0f32, 4usize),
        Scenario::DenseZone => (96.0f32, 18.0f32, 12.0f32, 2usize),
        Scenario::CrossZoneMotion => (640.0f32, 96.0f32, 14.0f32, 2usize),
    };

    for i in 0..entities {
        let rx = (next_f() - 0.5) * extent;
        let rz = (next_f() - 0.5) * extent;
        let resource = i % 20 == 1;
        let dynamic = !resource && i % 7 != 3;
        let sleeping = dynamic && i % 23 == 0;
        let vx = if dynamic {
            (next_f() - 0.5) * 2.0 * speed
        } else {
            0.0
        };
        let vz = if dynamic {
            (next_f() - 0.5) * 2.0 * speed
        } else {
            0.0
        };
        let prefab = if resource {
            "berrybush"
        } else if dynamic {
            "beefalo"
        } else {
            "evergreen"
        };
        let resource_charges = if resource {
            (i % 3 + 1) as u16
        } else {
            0
        };
        if sleeping {
            world.spawn_entity_sleeping(
                prefab,
                rx,
                rz,
                vx,
                vz,
                mask,
                dynamic,
                100.0,
                resource_charges,
                5 + (i % 4) as u64,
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

    (world, query_radius, query_stride)
}

fn random_u64(seed: &mut u64) -> u64 {
    let mut value = *seed;
    value ^= value << 13;
    value ^= value >> 7;
    value ^= value << 17;
    *seed = value;
    value
}

fn run_spatial_compare(cli: &Cli) {
    let (world, _, _) = build_scenario_world(cli.scenario, cli.entities, cli.seed);
    let slots: Vec<u32> = (0..world.slot_count() as u32).collect();
    let mut flat = FlatSpatialGrid::new();
    let flat_rebuild_start = Instant::now();
    flat.rebuild(
        &slots,
        &world.pos_x,
        &world.pos_z,
        &world.native_masks,
        &world.alive,
    );
    let flat_rebuild_us = flat_rebuild_start.elapsed().as_micros() as u64;

    let mut hash = SpatialGrid2D::new(8.0);
    let hash_rebuild_start = Instant::now();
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
    let hash_rebuild_us = hash_rebuild_start.elapsed().as_micros() as u64;

    let (extent, max_radius) = match cli.scenario {
        Scenario::Sparse => (1800.0f32, 120.0f32),
        Scenario::DenseZone => (96.0f32, 24.0f32),
        Scenario::CrossZoneMotion => (640.0f32, 90.0f32),
    };
    let mut state = cli.seed ^ 0xd1b5_4a32_d192_ed03;
    let mut queries = Vec::with_capacity(cli.queries);
    for _ in 0..cli.queries {
        let cx = (random_u64(&mut state) as u32 as f32 / u32::MAX as f32 - 0.5) * extent * 2.0;
        let cz = (random_u64(&mut state) as u32 as f32 / u32::MAX as f32 - 0.5) * extent * 2.0;
        let radius = random_u64(&mut state) as u32 as f32 / u32::MAX as f32 * max_radius;
        queries.push((cx, cz, radius));
    }

    let mut flat_results = Vec::with_capacity(cli.queries);
    let mut result = Vec::with_capacity(64);
    let flat_query_start = Instant::now();
    for &(cx, cz, radius) in &queries {
        flat.query_radius(cx, cz, radius, 0, 0, &mut result);
        result.sort_unstable();
        flat_results.push(result.clone());
    }
    let flat_query_us = flat_query_start.elapsed().as_micros() as u64;

    let mut hash_matches_flat = true;
    let mut hash_results = Vec::with_capacity(cli.queries);
    let hash_query_start = Instant::now();
    for (query_index, &(cx, cz, radius)) in queries.iter().enumerate() {
        hash.query_radius_into(cx, cz, radius, 0, 0, &mut result);
        result.sort_unstable();
        if result != flat_results[query_index] {
            hash_matches_flat = false;
        }
        hash_results.push(result.clone());
    }
    let hash_query_us = hash_query_start.elapsed().as_micros() as u64;

    let parity_queries_checked = if cli.entities >= 20_000 {
        cli.queries.min(256)
    } else {
        cli.queries
    };
    let parity_tag = NativeComponentKind::Transform.bit();
    let mut flat_matches_naive = true;
    let mut hash_matches_naive = hash_matches_flat;
    for query_index in 0..parity_queries_checked {
        let (cx, cz, radius) = queries[query_index];
        let radius_squared = (radius as f64).powi(2);
        let mut expected: Vec<u32> = (0..world.slot_count())
            .filter(|&slot| {
                if world.alive[slot] == 0
                    || world.native_masks[slot] & parity_tag != parity_tag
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
        if flat_results[query_index] != expected {
            flat_matches_naive = false;
        }
        if hash_results[query_index] != expected {
            hash_matches_naive = false;
        }
    }
    if !hash_matches_flat || !flat_matches_naive || !hash_matches_naive {
        eprintln!(
            "spatial parity failure: flat_matches_naive={flat_matches_naive} hash_matches_naive={hash_matches_naive}"
        );
        std::process::exit(1);
    }

    let flat_total_us = flat_rebuild_us.saturating_add(flat_query_us);
    let hash_total_us = hash_rebuild_us.saturating_add(hash_query_us);
    let winner = if flat_total_us < hash_total_us {
        "flat"
    } else if hash_total_us < flat_total_us {
        "hash"
    } else {
        "tie"
    };
    let report = SpatialCompareReport {
        scenario: cli.scenario,
        entities: cli.entities,
        queries: cli.queries,
        parity_queries_checked,
        flat_matches_naive,
        hash_matches_naive,
        flat_rebuild_us,
        flat_query_us,
        flat_total_us,
        hash_rebuild_us,
        hash_query_us,
        hash_total_us,
        winner,
    };
    if cli.json {
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
    } else {
        println!(
            "spatial-compare scenario={:?} entities={} queries={} parity={} winner={} flat={}us hash={}us",
            report.scenario,
            report.entities,
            report.queries,
            report.parity_queries_checked,
            report.winner,
            report.flat_total_us,
            report.hash_total_us
        );
    }
}

fn main() {
    let cli = Cli::parse();
    if cli.spatial_compare {
        run_spatial_compare(&cli);
        return;
    }

    let budget = ThreadBudget::new(cli.threads);
    let pool = match build_thread_pool(budget) {
        Ok(p) => p,
        Err(err) => {
            eprintln!("opendst-bench thread pool error: {err}");
            std::process::exit(1);
        }
    };
    let threads_used = pool.current_num_threads();
    let (mut world, query_radius, query_stride) =
        build_scenario_world(cli.scenario, cli.entities, cli.seed);
    let engine = SimEngine::new();
    let dt = 1.0 / 30.0;

    let wall_start = Instant::now();
    let mut tick_samples = Vec::with_capacity(cli.ticks);
    let mut tick_times = Vec::with_capacity(cli.ticks);
    let mut tick_digests = if cli.trace_digests {
        Some(Vec::with_capacity(cli.ticks))
    } else {
        None
    };
    let mut slowest_tick_us = 0u64;
    let mut slowest_tick_phases = TickPhaseTimings::default();
    let mut last_outcome: Option<TickOutcome> = None;

    for _ in 0..cli.ticks {
        let out = engine.step_tick(&mut world, dt, &[], &pool, query_radius, query_stride);
        tick_times.push(out.timings.total_us);
        if out.timings.total_us >= slowest_tick_us {
            slowest_tick_us = out.timings.total_us;
            slowest_tick_phases = out.timings;
        }
        let digest = out.digest.to_hex();
        if let Some(ref mut digests) = tick_digests {
            digests.push(digest.clone());
        }
        tick_samples.push(TickSample {
            tick: out.tick,
            alive_entities: out.alive_entities,
            total_entities: out.total_entities,
            active_entities: out.active_entities,
            visible_entities: out.visible_entities,
            dynamic_entities: out.dynamic_entities,
            query_count: out.query_count,
            candidate_pairs: out.candidate_pairs,
            event_count: out.event_count,
            structural_mutations: out.structural_mutations,
            intents_generated: out.intents_generated,
            intents_committed: out.intents_committed,
            intents_rejected: out.intents_rejected,
            bytes_accessed_est: out.bytes_accessed_est,
            timings: out.timings,
            digest,
        });
        last_outcome = Some(out);
    }

    let total_elapsed_us = wall_start.elapsed().as_micros() as u64;
    let total_ms = total_elapsed_us as f64 / 1000.0;
    tick_times.sort_unstable();
    let avg_tick_us = if tick_times.is_empty() {
        0.0
    } else {
        tick_times.iter().sum::<u64>() as f64 / tick_times.len() as f64
    };
    let world_digest = last_outcome
        .as_ref()
        .map(|out| out.digest.to_hex())
        .unwrap_or_else(|| compute_world_digest(&world).to_hex());
    let total_entities = last_outcome
        .as_ref()
        .map(|out| out.total_entities)
        .unwrap_or_else(|| world.alive_count());
    let active_entities = last_outcome
        .as_ref()
        .map(|out| out.active_entities)
        .unwrap_or_else(|| world.active_count());
    let visible_entities = last_outcome.as_ref().map_or_else(
        || {
            (0..world.slot_count())
                .filter(|&slot| {
                    world.alive[slot] != 0
                        && (-128.0..=128.0).contains(&world.pos_x[slot])
                        && (-128.0..=128.0).contains(&world.pos_z[slot])
                })
                .count()
        },
        |out| out.visible_entities,
    );
    let query_count = last_outcome.as_ref().map_or(0, |out| out.query_count);
    let candidate_pairs = last_outcome.as_ref().map_or(0, |out| out.candidate_pairs);
    let event_count = last_outcome.as_ref().map_or(0, |out| out.event_count);
    let structural_mutations = last_outcome
        .as_ref()
        .map_or(0, |out| out.structural_mutations);
    let intents_committed = last_outcome
        .as_ref()
        .map_or(0, |out| out.intents_committed);
    let intents_rejected = last_outcome
        .as_ref()
        .map_or(0, |out| out.intents_rejected);
    let bytes_accessed_est = last_outcome
        .as_ref()
        .map_or(0, |out| out.bytes_accessed_est);

    let report = BenchReport {
        version: env!("CARGO_PKG_VERSION"),
        scenario: cli.scenario,
        entities: cli.entities,
        ticks: cli.ticks,
        threads_requested: cli.threads,
        threads_used,
        seed: cli.seed,
        total_elapsed_us,
        total_ms,
        avg_tick_us,
        p50_tick_us: percentile_sorted(&tick_times, 0.50),
        p95_tick_us: percentile_sorted(&tick_times, 0.95),
        p99_tick_us: percentile_sorted(&tick_times, 0.99),
        max_tick_us: *tick_times.last().unwrap_or(&0),
        total_entities,
        active_entities,
        visible_entities,
        query_count,
        candidate_pairs,
        event_count,
        structural_mutations,
        intents_committed,
        intents_rejected,
        bytes_accessed_est,
        world_digest: world_digest.clone(),
        final_digest: world_digest,
        final_query_count: query_count,
        final_candidate_pairs: candidate_pairs,
        final_event_count: event_count,
        slowest_tick_phases,
        tick_digests,
        tick_samples,
    };

    if cli.json {
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
    } else {
        println!(
            "opendst-bench v{} | scenario={:?} entities={} ticks={} threads={} avg={:.1}us p95={}us p99={}us digest={}",
            report.version,
            report.scenario,
            report.entities,
            report.ticks,
            report.threads_used,
            report.avg_tick_us,
            report.p95_tick_us,
            report.p99_tick_us,
            report.final_digest
        );
    }
}
