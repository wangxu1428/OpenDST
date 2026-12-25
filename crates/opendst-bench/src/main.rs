//! Production-path benchmark & deterministic replay CLI for OpenDST v0.4.

use std::time::Instant;

use clap::{Parser, ValueEnum};
use opendst_sim::{build_thread_pool, SimEngine, ThreadBudget, TickPhaseTimings};
use opendst_world::{NativeComponentKind, NativeComponentMask, ShardKind, WorldConfig, WorldId, WorldState};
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
}

#[derive(Serialize)]
struct TickSample {
    tick: u64,
    alive_entities: usize,
    dynamic_entities: usize,
    query_count: usize,
    candidate_pairs: u64,
    event_count: usize,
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

    let (extent, dynamic_mod, speed, query_radius, query_stride) = match scenario {
        Scenario::Sparse => (1800.0f32, 10usize, 8.0f32, 10.0f32, 4usize),
        Scenario::DenseZone => (96.0f32, 2usize, 18.0f32, 12.0f32, 2usize),
        Scenario::CrossZoneMotion => (640.0f32, 1usize, 96.0f32, 14.0f32, 2usize),
    };

    for i in 0..entities {
        let rx = (next_f() - 0.5) * extent;
        let rz = (next_f() - 0.5) * extent;
        let dynamic = i % dynamic_mod == 0;
        let vx = if dynamic { (next_f() - 0.5) * 2.0 * speed } else { 0.0 };
        let vz = if dynamic { (next_f() - 0.5) * 2.0 * speed } else { 0.0 };
        let prefab = if dynamic { "beefalo" } else { "evergreen" };
        world.spawn_entity_full(prefab, rx, rz, vx, vz, mask, dynamic, 100.0, 1);
    }

    (world, query_radius, query_stride)
}

fn main() {
    let cli = Cli::parse();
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

    let mut final_digest = String::new();
    let mut final_query_count = 0usize;
    let mut final_candidate_pairs = 0u64;
    let mut final_event_count = 0usize;

    for _ in 0..cli.ticks {
        let out = engine.step_tick(&mut world, dt, &[], &pool, query_radius, query_stride);
        tick_times.push(out.timings.total_us);
        if out.timings.total_us >= slowest_tick_us {
            slowest_tick_us = out.timings.total_us;
            slowest_tick_phases = out.timings;
        }
        final_digest = out.digest.to_hex();
        if let Some(ref mut digests) = tick_digests {
            digests.push(final_digest.clone());
        }
        final_query_count = out.query_count;
        final_candidate_pairs = out.candidate_pairs;
        final_event_count = out.event_count;
        tick_samples.push(TickSample {
            tick: out.tick,
            alive_entities: out.alive_entities,
            dynamic_entities: out.dynamic_entities,
            query_count: out.query_count,
            candidate_pairs: out.candidate_pairs,
            event_count: out.event_count,
            timings: out.timings,
            digest: final_digest.clone(),
        });
    }

    let total_elapsed_us = wall_start.elapsed().as_micros() as u64;
    let total_ms = total_elapsed_us as f64 / 1000.0;
    tick_times.sort_unstable();
    let avg_tick_us = if tick_times.is_empty() {
        0.0
    } else {
        tick_times.iter().sum::<u64>() as f64 / tick_times.len() as f64
    };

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
        world_digest: final_digest.clone(),
        final_digest,
        final_query_count,
        final_candidate_pairs,
        final_event_count,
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
