//! Pure-Rust headless OpenDST v0.4 dedicated server.
//!
//! Runs standalone on headless Linux without GPU, windowing, scripting runtime,
//! or mandatory Steam DST installation. Passing `--dst-dir` additionally verifies
//! read-only VFS asset mounting.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use clap::{Parser, ValueEnum};

mod hybrid_mp;
use opendst_net::lan_discovery::{
    truncate_utf8_bytes, LanBeaconInfo, LanBeaconResponder, LAN_MAX_SCENARIO_NAME_BYTES,
    LAN_MAX_SERVER_NAME_BYTES,
};
use opendst_net::{
    decode_packet, encode_packet, AoiConfig, AoiDeltaFrame, AoiSelfState, BoundedOutboundQueue,
    CaveStatusSnapshot, ClientAoiTracker, ClientCommandPacket, ClientHello, ClientReconnect,
    ClientSessionState, ClientShardJoin, ClientTransport, DeliveryMode, EntityNetSnapshot,
    InputValidator, LinkImpairmentConfig, NetCommandKind, PacketKind, PeerId, Phase2WorldSnapshot,
    PlayerHudSnapshot, QuantizedEntityNetState, RaidStatusSnapshot, SaveAck, ServerReconnectAck,
    ServerTransport, ServerWelcome, SessionToken, ShardRedirect, ShardTransferAck,
    SimulatedNetworkHub, TransportEvent, UdpClientTransport, UdpServerTransport, V10ParitySnapshot,
};
use opendst_persistence::{
    capture_snapshot, combined_snapshot_digest, encode_snapshot, load_day1_save_verified,
    load_day1_save_verified_with_status, load_multi_shard_verified, migrate_v1_to_v2,
    restore_snapshot, rollback_v2_to_v1_metadata, verify_and_recover_dir,
    write_multi_shard_atomic, BoundedSnapshotWriter, MultiShardSnapshot, SaveCompletion,
    LEGACY_PERSISTENCE_SCHEMA_VERSION, MAX_ODSV_SAVE_BYTES, PERSISTENCE_SCHEMA_VERSION,
};
use opendst_sim::{
    build_thread_pool, compute_world_digest, v09_player_id_to_slot, CraftRecipe, Day1World,
    DigestHasher, ShardManager, ShardTickReport, ShardWalRecord, ShardWalState, SimCommand,
    SimEngine, SurvivalCommand, SurvivalScenario, ThreadBudget, TickOutcome,
};
use opendst_vfs::{DstInstallation, VirtualFs};
use opendst_world::{
    generate_world, EntityId, GeneratedWorld, NativeComponentKind, NativeComponentMask, ShardKind,
    WorldConfig, WorldGenConfig, WorldId, WorldState,
};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Parser)]
#[command(
    name = "opendst-server",
    version,
    about = "OpenDST v0.4 pure-Rust headless dedicated server"
)]
struct Cli {
    /// Serve the Day-1 survival world over UDP at this address.
    #[arg(long)]
    serve: Option<String>,
    /// Live server scenario.
    #[arg(long, default_value = "day1_survival")]
    scenario: Option<String>,
    /// Allow debug/scenario climate override commands (`ScenarioAdvanceClimate`) on `v07_world`.
    #[arg(long, default_value_t = false)]
    allow_scenario_commands: bool,
    /// Directory for Day-1 save and resume data.
    #[arg(long)]
    save_dir: Option<PathBuf>,
    /// Restore the Day-1 / shard world from save-dir before serving.
    #[arg(long, alias = "resume-shard")]
    resume_day1: bool,
    /// Stage 5 (`v0.9`) dual-shard role (`master` or `caves`).
    #[arg(long, value_enum)]
    shard_role: Option<ShardRole>,
    /// Stage 5 (`v0.9`) numeric shard ID (default 0 for master, 1 for caves).
    #[arg(long)]
    shard_id: Option<u16>,
    /// Stage 5 (`v0.9`) shard IPC address (`127.0.0.1:<port>`; master binds, caves connects).
    #[arg(long)]
    shard_ipc: Option<String>,
    /// Stage 5 (`v0.9`) peer shard client-facing UDP address (`127.0.0.1:<port>`).
    #[arg(long)]
    peer_shard: Option<String>,
    /// Optional hex authentication token for shard IPC (mandatory for non-loopback IPC).
    #[arg(long)]
    shard_token: Option<String>,
    /// Scale Day-1 world time while retaining the 30 Hz network tick.
    #[arg(long, default_value_t = 1.0)]
    time_scale: f32,
    /// Stop after the world reaches this simulation tick.
    #[arg(long)]
    max_ticks: Option<u64>,
    /// Run a standalone headless boot check and print a deterministic JSON report.
    #[arg(long)]
    check_boot: bool,
    /// Number of simulation ticks to advance.
    #[arg(long, default_value_t = 10)]
    ticks: usize,
    /// Shared worker thread budget (0 = auto).
    #[arg(long, default_value_t = 0)]
    threads: usize,
    /// Optional Steam DST install directory to verify read-only VFS asset mounting.
    #[arg(long, alias = "dst-root")]
    dst_dir: Option<PathBuf>,
    /// Run the deterministic multi-world soak for this many simulation ticks.
    #[arg(long)]
    soak_ticks: Option<u64>,
    /// Number of worlds to create for a new soak (ignored when resuming).
    #[arg(long, default_value_t = 2)]
    worlds: usize,
    /// Seed used to initialize new soak worlds and the simulated network.
    #[arg(long, default_value_t = 1337)]
    seed: u64,
    /// Directory for periodic multi-shard snapshots.
    #[arg(long)]
    snapshot_dir: Option<PathBuf>,
    /// Write the final multi-shard snapshot to this path.
    #[arg(long)]
    snapshot_out: Option<PathBuf>,
    /// Restore a verified multi-shard snapshot before running the soak.
    #[arg(long)]
    resume_from: Option<PathBuf>,
    /// Corrupt a generated recovery fixture, then verify recovery in snapshot-dir.
    #[arg(long)]
    verify_corrupt_recovery: bool,
    /// Run the transport, protocol, validation, AOI, queue, and reconnect verification.
    #[arg(long)]
    net_verify: bool,
    /// Network transport mode used by --net-verify.
    #[arg(long, value_enum, default_value_t = NetMode::Host)]
    mode: NetMode,
    /// Verification workload size.
    #[arg(long, value_enum, default_value_t = Profile::Clean)]
    profile: Profile,
    /// Emit JSON for the extended verification reports.
    #[arg(long)]
    json: bool,
    /// Verify persistence schema v1->v2 migration and v2->v1 rollback parity.
    #[arg(long)]
    verify_schema_migration: bool,
    /// Enable non-blocking UDP LAN discovery beacon responder during --serve.
    #[arg(long, default_value_t = false)]
    lan_beacon: bool,
    /// UDP bind address for the LAN discovery beacon responder.
    #[arg(long, default_value = "0.0.0.0:11009")]
    lan_bind: String,
    /// Human-readable server name advertised in LAN discovery beacons.
    #[arg(long, default_value = "OpenDST Server")]
    server_name: String,
    /// Periodic verified auto-save interval in seconds during --serve (0 disables).
    #[arg(long, default_value_t = 0.0)]
    auto_save_secs: f32,
    /// Roll back day1_save.odsv from verified backup slot 1..=3 and print JSON report.
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=3))]
    rollback_save: Option<u8>,
    /// Run unmodified official DST Lua simulation for --hybrid-ticks and emit JSON telemetry.
    #[arg(long, default_value_t = false)]
    hybrid_lua_day: bool,
    /// Optional Steam DST installation directory for --hybrid-lua-day.
    #[arg(long)]
    steam_dst_dir: Option<PathBuf>,
    /// Number of 30 Hz simulation ticks to advance under --hybrid-lua-day (default 1 full DST day = 14400).
    #[arg(long, default_value_t = 14_400)]
    hybrid_ticks: u64,
    /// Deterministic worldgen seed for --hybrid-lua-day.
    #[arg(long)]
    hybrid_seed: Option<u32>,
    /// Optional path to write --hybrid-lua-day telemetry JSON output.
    #[arg(long)]
    hybrid_json_out: Option<PathBuf>,
    /// Run M4.5 Phase A multi-client sync + Forest<->Caves<->Forest live migration E2E.
    #[arg(long, default_value_t = false)]
    hybrid_mp_e2e: bool,
    /// Run M4.5 Phase A real O(1) FlatSpatialGrid vs O(N) linear scan benchmark.
    #[arg(long, default_value_t = false)]
    hybrid_bench_spatial: bool,
    /// Optional Steam DST installation directory for M4.5 hybrid commands.
    #[arg(long)]
    data_root: Option<PathBuf>,
    /// Query count for --hybrid-bench-spatial.
    #[arg(long, default_value_t = 3000)]
    queries: usize,
    /// Optional JSON output path for M4.5 hybrid commands.
    #[arg(long)]
    json_out: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ShardRole {
    Master,
    Caves,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum NetMode {
    #[value(name = "host_play_loopback")]
    Host,
    #[value(name = "dedicated_server")]
    Dedicated,
}

impl NetMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Host => "host_play_loopback",
            Self::Dedicated => "dedicated_server",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Profile {
    #[value(name = "clean")]
    Clean,
    #[value(name = "lossy_jitter")]
    LossyJitter,
    #[value(name = "slow_client_backpressure")]
    SlowClientBackpressure,
    #[value(name = "disconnect_reconnect")]
    DisconnectReconnect,
    #[value(name = "concurrent_conflict")]
    ConcurrentConflict,
}

impl Profile {
    fn command_count(self) -> usize {
        match self {
            Self::Clean | Self::LossyJitter | Self::DisconnectReconnect => 8,
            Self::SlowClientBackpressure => 24,
            Self::ConcurrentConflict => 2,
        }
    }

    fn entity_count(self) -> usize {
        match self {
            Self::Clean | Self::LossyJitter | Self::DisconnectReconnect => 16,
            Self::SlowClientBackpressure | Self::ConcurrentConflict => 64,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::LossyJitter => "lossy_jitter",
            Self::SlowClientBackpressure => "slow_client_backpressure",
            Self::DisconnectReconnect => "disconnect_reconnect",
            Self::ConcurrentConflict => "concurrent_conflict",
        }
    }
}

#[derive(Serialize)]
struct VfsMountSummary {
    dst_root: String,
    asset_entries: usize,
    anim_zips: usize,
    tile_textures: usize,
}

#[derive(Serialize)]
struct ShardBootReport {
    world_id: WorldId,
    shard_kind: ShardKind,
    name: String,
    alive_entities: usize,
    digest: String,
    last_tick: Option<ShardTickReport>,
}

#[derive(Serialize)]
struct BootReport {
    version: &'static str,
    runtime: &'static str,
    thread_budget: usize,
    ticks_executed: usize,
    shard_count: usize,
    net_protocol_version: u16,
    persistence_schema_version: u32,
    vfs: Option<VfsMountSummary>,
    shards: Vec<ShardBootReport>,
}

#[derive(Serialize)]
struct SoakShardMetric {
    id: String,
    digest: String,
}

#[derive(Serialize)]
struct SleepWakeMetrics {
    expected_timers: usize,
    expired_timers: usize,
    missed_expiries: usize,
}

#[derive(Serialize)]
struct MultiWorldMetrics {
    worlds: usize,
    slowest_world_id: String,
    slowest_world_timeout_ms: f64,
    deadline_miss_rate_pct: f64,
}

#[derive(Serialize)]
struct SoakReport {
    ticks_executed: u64,
    world_digest: String,
    shards: Vec<SoakShardMetric>,
    deadline_miss_rate_pct: f64,
    sleep_wake: SleepWakeMetrics,
    multi_world: MultiWorldMetrics,
}

#[derive(Serialize)]
struct NetClientMetric {
    id: String,
    world_digest: String,
    rx_kbps: f64,
    tx_kbps: f64,
}

#[derive(Serialize)]
struct TickLatencyMetrics {
    p50: f64,
    p95: f64,
    p99: f64,
    max: f64,
}

#[derive(Serialize)]
struct NetVerifyReport {
    mode: &'static str,
    profile: &'static str,
    server_digest: String,
    authoritative_world_digest: String,
    clients: Vec<NetClientMetric>,
    duplicate_commits: usize,
    conflict_winners: usize,
    bounded_queue: bool,
    slow_client_queue_peak: usize,
    reconnect_converged: bool,
    tick_latency_us: TickLatencyMetrics,
}

#[derive(Serialize)]
struct RecoveryReportOutput {
    corrupted_rejected: bool,
    last_good_preserved: bool,
    pre_corrupt_digest: String,
    recovered_digest: String,
}

#[derive(Serialize)]
struct SchemaMigrationReport {
    schema_from: String,
    schema_to: String,
    migration_ok: bool,
    rollback_ok: bool,
    pre_migration_digest: String,
    migrated_v2_digest: String,
    post_rollback_digest: String,
    v1_encoded_bytes: usize,
    v2_encoded_bytes: usize,
}

fn seed_shard(manager: &mut ShardManager, id: WorldId, count: usize, speed_scale: f32) {
    let world = manager.shard_mut(id).expect("shard must exist");
    let mask = NativeComponentMask::from_kind(NativeComponentKind::Transform);
    let mut s = world.config().seed ^ 0x517c_c1b7_2722_0a95;
    let mut next_u64 = || {
        s = s
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        s
    };
    for i in 0..count {
        let rx = ((next_u64() & 0xFFFF) as f32 / 65535.0 - 0.5) * 160.0;
        let rz = ((next_u64() & 0xFFFF) as f32 / 65535.0 - 0.5) * 160.0;
        let dynamic = i % 3 == 0;
        let vx = if dynamic {
            (((next_u64() & 0xFFFF) as f32 / 65535.0) - 0.5) * 10.0 * speed_scale
        } else {
            0.0
        };
        let vz = if dynamic {
            (((next_u64() & 0xFFFF) as f32 / 65535.0) - 0.5) * 10.0 * speed_scale
        } else {
            0.0
        };
        let prefab = if dynamic { "rabbit" } else { "evergreen" };
        world.spawn_entity_full(prefab, rx, rz, vx, vz, mask, dynamic, 100.0, 1);
    }
}

fn run_boot(cli: &Cli) -> Result<BootReport, String> {
    let vfs = if let Some(ref root) = cli.dst_dir {
        let install = DstInstallation::from_root(root)
            .map_err(|e| format!("failed to validate DST install {}: {e}", root.display()))?;
        let fs = VirtualFs::open(install)
            .map_err(|e| format!("failed to mount read-only VFS {}: {e}", root.display()))?;
        Some(VfsMountSummary {
            dst_root: root.display().to_string(),
            asset_entries: fs.entry_count(),
            anim_zips: fs.list_anim_zips().len(),
            tile_textures: fs.list_tile_textures().len(),
        })
    } else {
        None
    };

    let mut manager = ShardManager::new(ThreadBudget::new(cli.threads))
        .map_err(|e| format!("failed to initialize shard manager: {e}"))?;
    let master_id = manager.add_shard(WorldConfig {
        shard_kind: ShardKind::Master,
        name: "master".into(),
        seed: 1001,
    });
    let caves_id = manager.add_shard(WorldConfig {
        shard_kind: ShardKind::Caves,
        name: "caves".into(),
        seed: 2002,
    });

    seed_shard(&mut manager, master_id, 256, 1.0);
    seed_shard(&mut manager, caves_id, 128, 0.8);

    let mut last_reports: Vec<ShardTickReport> = Vec::new();
    for _ in 0..cli.ticks {
        last_reports = manager.step_all_parallel(1.0 / 30.0);
    }

    let shards = manager
        .shards()
        .iter()
        .map(|world| {
            let last_tick = last_reports
                .iter()
                .find(|r| r.world_id == world.world_id())
                .cloned();
            let digest = last_tick
                .as_ref()
                .map(|r| r.digest.to_hex())
                .unwrap_or_else(|| opendst_sim::compute_world_digest(world).to_hex());
            ShardBootReport {
                world_id: world.world_id(),
                shard_kind: world.shard_kind(),
                name: world.config().name.clone(),
                alive_entities: world.alive_count(),
                digest,
                last_tick,
            }
        })
        .collect();

    Ok(BootReport {
        version: env!("CARGO_PKG_VERSION"),
        runtime: "native-rust-v0.4",
        thread_budget: manager.resolved_threads(),
        ticks_executed: cli.ticks,
        shard_count: manager.shard_count(),
        net_protocol_version: opendst_net::net_protocol_version(),
        persistence_schema_version: opendst_persistence::PERSISTENCE_SCHEMA_VERSION,
        vfs,
        shards,
    })
}

fn make_soak_worlds(cli: &Cli) -> Result<Vec<WorldState>, String> {
    if cli.worlds == 0 {
        return Err("--worlds must be at least 1".into());
    }
    let transform = NativeComponentMask::from_kind(NativeComponentKind::Transform);
    let mut worlds = Vec::with_capacity(cli.worlds);
    for index in 0..cli.worlds {
        let kind = if index == 0 { ShardKind::Master } else { ShardKind::Caves };
        let world_id = WorldId(index as u32);
        let name = match index {
            0 => "master".to_owned(),
            1 => "caves".to_owned(),
            _ => format!("shard_{index}"),
        };
        let config = WorldConfig {
            shard_kind: kind,
            name,
            seed: cli.seed.wrapping_add(index as u64),
        };
        let mut world = WorldState::with_capacity(world_id, config, 256);
        let offset = (cli.seed & 0xFFFF) as f32 / 65_535.0;
        for timer_index in 0..100usize {
            let x = (timer_index % 256) as f32 - 128.0 + offset;
            let z = ((timer_index / 256) % 256) as f32 - 128.0;
            let entity = world.spawn_entity_full(
                "soak_timer",
                x,
                z,
                0.0,
                0.0,
                transform,
                false,
                100.0,
                0,
            );
            let wake_tick = 1 + (timer_index as u64 * 99_999 / 99);
            world.set_sleeping(entity, true, wake_tick);
        }
        for index in 0..56usize {
            let (prefab, dynamic, charges) = match index % 3 {
                0 => ("rabbit", true, 0),
                1 => ("evergreen", false, 0),
                _ => ("berrybush", false, 10),
            };
            world.spawn_entity_full(
                prefab,
                (index % 16) as f32 - 8.0,
                (index / 16) as f32 - 2.0,
                if dynamic { 0.5 } else { 0.0 },
                0.0,
                transform,
                dynamic,
                100.0,
                charges,
            );
        }
        worlds.push(world);
    }
    Ok(worlds)
}

fn capture_multi_snapshot(worlds: &[WorldState]) -> MultiShardSnapshot {
    MultiShardSnapshot {
        schema_version: PERSISTENCE_SCHEMA_VERSION,
        shards: worlds.iter().map(capture_snapshot).collect(),
    }
}

fn enqueue_boundary_snapshots(
    writer: &BoundedSnapshotWriter,
    base_dir: &Path,
    tick_label: &str,
    worlds: &[WorldState],
) -> Result<usize, String> {
    let mut enqueued = 0;
    for world in worlds {
        let path = base_dir
            .join(tick_label)
            .join(format!("shard_{}.odss", world.world_id().0));
        writer
            .enqueue(path, capture_snapshot(world))
            .map_err(|error| format!("failed to enqueue snapshot for world {}: {error}", world.world_id().0))?;
        enqueued += 1;
    }
    Ok(enqueued)
}

fn run_soak<F>(
    cli: &Cli,
    requested_ticks: u64,
    pool: &rayon::ThreadPool,
    step_world: &F,
) -> Result<SoakReport, String>
where
    F: Fn(&mut WorldState) -> TickOutcome + Sync,
{
    let mut worlds = if let Some(path) = &cli.resume_from {
        let snapshot = load_multi_shard_verified(path)
            .map_err(|error| format!("failed to load verified cluster {}: {error}", path.display()))?;
        snapshot
            .shards
            .iter()
            .map(restore_snapshot)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("failed to restore cluster worlds: {error}"))?
    } else {
        make_soak_worlds(cli)?
    };
    if worlds.is_empty() {
        return Err("soak requires at least one world".into());
    }

    let split_at = requested_ticks / 2;
    let should_check_split = requested_ticks > 1
        && (cli.snapshot_dir.is_some() || cli.snapshot_out.is_some() || cli.resume_from.is_some());
    let mut split_snapshot = None;
    let snapshot_writer = if cli.snapshot_dir.is_some() || cli.snapshot_out.is_some() {
        let checkpoint_boundaries = 8usize;
        Some(BoundedSnapshotWriter::new(
            worlds.len().saturating_mul(checkpoint_boundaries).max(1),
        ))
    } else {
        None
    };
    let mut measured_steps = 0usize;
    let mut deadline_misses = 0usize;
    let mut world_total_us = vec![0u128; worlds.len()];
    let mut world_max_us = vec![0u128; worlds.len()];
    let _start = Instant::now();
    let interval = requested_ticks.div_ceil(8).max(1);
    for completed in 1..=requested_ticks {
        let measured = pool.install(|| {
            worlds
                .par_iter_mut()
                .enumerate()
                .map(|(index, world)| {
                    let started = Instant::now();
                    let outcome = step_world(world);
                    (index, outcome, started.elapsed().as_micros())
                })
                .collect::<Vec<_>>()
        });
        for (index, outcome, elapsed_us) in measured {
            measured_steps += 1;
            if elapsed_us > 33_333 {
                deadline_misses += 1;
            }
            world_total_us[index] = world_total_us[index].saturating_add(elapsed_us);
            world_max_us[index] = world_max_us[index].max(elapsed_us);
            if outcome.digest.to_hex().is_empty() {
                return Err("simulation produced an empty digest".into());
            }
        }
        if should_check_split && completed == split_at {
            split_snapshot = Some(capture_multi_snapshot(&worlds));
        }
        if let (Some(writer), Some(dir)) = (&snapshot_writer, &cli.snapshot_dir) {
            if completed < requested_ticks && completed % interval == 0 {
                let _ = enqueue_boundary_snapshots(
                    writer,
                    dir,
                    &format!("periodic_{completed:012}"),
                    &worlds,
                )?;
            }
        }
    }

    if let Some(checkpoint) = split_snapshot.as_ref() {
        let mut resumed = checkpoint
            .shards
            .iter()
            .map(restore_snapshot)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("failed to restore split checkpoint: {error}"))?;
        for _ in split_at..requested_ticks {
            pool.install(|| {
                resumed.par_iter_mut().for_each(|world| {
                    step_world(world);
                });
            });
        }
        let split_matches = resumed.iter().zip(&worlds).all(|(left, right)| {
            compute_world_digest(left) == compute_world_digest(right)
        });
        if !split_matches {
            return Err("split snapshot resume diverged from uninterrupted simulation".into());
        }
    }

    let final_snapshot = capture_multi_snapshot(&worlds);
    if let Some(writer) = &snapshot_writer {
        if let Some(dir) = &cli.snapshot_dir {
            let _ = enqueue_boundary_snapshots(
                writer,
                dir,
                "periodic_final",
                &worlds,
            )?;
        } else if let Some(path) = &cli.snapshot_out {
            let _ = enqueue_boundary_snapshots(
                writer,
                path,
                "periodic_final",
                &worlds,
            )?;
        }
        writer
            .flush_all()
            .map_err(|error| format!("failed to flush background snapshots: {error}"))?;
    }

    if let Some(dir) = cli.snapshot_dir.as_ref().filter(|_| !cli.verify_corrupt_recovery) {
        write_multi_shard_atomic(dir, &final_snapshot)
            .map_err(|error| format!("failed to commit final snapshot directory {}: {error}", dir.display()))?;
    }
    if let Some(path) = &cli.snapshot_out {
        if cli.snapshot_dir.as_ref() != Some(path) {
            write_multi_shard_atomic(path, &final_snapshot)
                .map_err(|error| format!("failed to write final snapshot {}: {error}", path.display()))?;
        }
    }

    if cli.verify_corrupt_recovery {
        let dir = cli
            .snapshot_dir
            .as_deref()
            .ok_or_else(|| "--verify-corrupt-recovery requires --snapshot-dir".to_owned())?;
        let report = verify_and_recover_dir(dir)
            .map_err(|error| format!("snapshot recovery verification failed in {}: {error}", dir.display()))?;
        if !report.corrupted_rejected || !report.last_good_preserved {
            return Err(format!(
                "snapshot recovery failed: corrupted_rejected={}, last_good_preserved={}",
                report.corrupted_rejected, report.last_good_preserved
            ));
        }
        eprintln!(
            "recovery verified: pre_corrupt_digest={} recovered_digest={} corrupted_rejected={} last_good_preserved={}",
            report.pre_corrupt_digest,
            report.recovered_digest,
            report.corrupted_rejected,
            report.last_good_preserved,
        );
    }

    let mut expected_timers = 0usize;
    let mut expired_timers = 0usize;
    let mut missed_expiries = 0usize;
    for world in &worlds {
        for slot in 0..world.slot_count() {
            if world.alive[slot] == 0 || world.prefab_name(world.prefab_ids[slot]) != Some("soak_timer") {
                continue;
            }
            let wake_tick = 1 + (slot as u64 * 99_999 / 99);
            if wake_tick <= world.tick() {
                expected_timers += 1;
                if world.sleeping[slot] == 0 {
                    expired_timers += 1;
                } else {
                    missed_expiries += 1;
                }
            }
        }
    }

    let deadline_miss_rate_pct = if measured_steps == 0 {
        0.0
    } else {
        deadline_misses as f64 * 100.0 / measured_steps as f64
    };
    let slowest_index = world_total_us
        .iter()
        .enumerate()
        .max_by_key(|(_, elapsed)| **elapsed)
        .map(|(index, _)| index)
        .unwrap_or(0);
    let shards = worlds
        .iter()
        .map(|world| SoakShardMetric {
            id: world.config().name.clone(),
            digest: compute_world_digest(world).to_hex(),
        })
        .collect();

    Ok(SoakReport {
        ticks_executed: requested_ticks,
        world_digest: combined_snapshot_digest(&final_snapshot).to_hex(),
        shards,
        deadline_miss_rate_pct,
        sleep_wake: SleepWakeMetrics {
            expected_timers,
            expired_timers,
            missed_expiries,
        },
        multi_world: MultiWorldMetrics {
            worlds: worlds.len(),
            slowest_world_id: worlds[slowest_index].config().name.clone(),
            slowest_world_timeout_ms: world_max_us[slowest_index] as f64 / 1_000.0,
            deadline_miss_rate_pct,
        },
    })
}

fn receive_server_message(
    server: &mut dyn ServerTransport,
    timeout: Duration,
) -> Result<Option<(PeerId, Vec<u8>)>, String> {
    let deadline = Instant::now() + timeout;
    loop {
        for event in server.poll_events().map_err(|error| error.to_string())? {
            if let TransportEvent::Message { peer, payload } = event {
                return Ok(Some((peer, payload)));
            }
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(1));
    }
}

fn receive_client_message(
    client: &mut dyn ClientTransport,
    timeout: Duration,
) -> Result<Option<Vec<u8>>, String> {
    let deadline = Instant::now() + timeout;
    loop {
        for event in client.poll_events().map_err(|error| error.to_string())? {
            if let TransportEvent::Message { payload, .. } = event {
                return Ok(Some(payload));
            }
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(1));
    }
}

fn decode_expected_packet(bytes: &[u8], expected: PacketKind) -> Result<(u32, Vec<u8>), String> {
    let (header, payload) = decode_packet(bytes).map_err(|error| error.to_string())?;
    if header.kind != expected {
        return Err(format!("expected {expected:?} packet, received {:?}", header.kind));
    }
    Ok((header.tick, payload.to_vec()))
}

fn send_client_until_server(
    server: &mut dyn ServerTransport,
    client: &mut dyn ClientTransport,
    packet: &[u8],
    expected: PacketKind,
    tx_bytes: &mut u64,
) -> Result<(PeerId, u32, Vec<u8>), String> {
    for _ in 0..8 {
        client
            .send(DeliveryMode::ReliableOrdered, packet)
            .map_err(|error| error.to_string())?;
        *tx_bytes = tx_bytes.saturating_add(packet.len() as u64);
        if let Some((peer, incoming)) =
            receive_server_message(server, Duration::from_millis(80))?
        {
            let (tick, body) = decode_expected_packet(&incoming, expected)?;
            return Ok((peer, tick, body));
        }
    }
    Err(format!("client packet delivery timed out for {expected:?}"))
}

fn queue_and_send_server_packet(
    server: &mut dyn ServerTransport,
    client: &mut dyn ClientTransport,
    run: &mut NetClientRun,
    peer: PeerId,
    packet: &[u8],
    mode: DeliveryMode,
    expected: PacketKind,
    tick: u32,
) -> Result<Vec<u8>, String> {
    match mode {
        DeliveryMode::ReliableOrdered => run
            .queue
            .enqueue_reliable(packet.to_vec(), tick)
            .map_err(|error| format!("server reliable queue rejected {} bytes", error.payload.len()))?,
        DeliveryMode::Unreliable => run.queue.enqueue_snapshot(packet.to_vec()),
    }
    run.queue_peak = run.queue_peak.max(run.queue.queue_depth());
    send_prequeued_server_packet(server, client, run, peer, packet, mode, expected)
}

fn send_prequeued_server_packet(
    server: &mut dyn ServerTransport,
    client: &mut dyn ClientTransport,
    run: &mut NetClientRun,
    peer: PeerId,
    packet: &[u8],
    mode: DeliveryMode,
    expected: PacketKind,
) -> Result<Vec<u8>, String> {
    for attempt in 0..8 {
        if attempt == 0 {
            run.queue
                .flush_next(server, peer)
                .map_err(|error| error.to_string())?;
        } else {
            server
                .send(peer, mode, packet)
                .map_err(|error| error.to_string())?;
        }
        if let Some(incoming) = receive_client_message(client, Duration::from_millis(80))? {
            if let Ok((_, body)) = decode_expected_packet(&incoming, expected) {
                run.rx_bytes = run.rx_bytes.saturating_add(incoming.len() as u64);
                return Ok(body);
            }
        }
    }
    Err(format!("server packet delivery timed out for {expected:?}"))
}

struct NetClientRun {
    id: usize,
    peer: PeerId,
    session: ClientSessionState,
    validator: InputValidator,
    queue: BoundedOutboundQueue,
    tracker: ClientAoiTracker,
    client_replica: BTreeMap<u32, QuantizedEntityNetState>,
    tx_bytes: u64,
    rx_bytes: u64,
    queue_peak: usize,
    duplicate_rejected: usize,
    duplicate_commits: usize,
    conflict_command: Option<SimCommand>,
}

fn compute_aoi_replica_digest(entities: &BTreeMap<u32, QuantizedEntityNetState>) -> String {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    let mix = |h1: &mut u64, h2: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h1 ^= u64::from(b);
            *h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
            *h2 = h2.wrapping_mul(0x0000_0100_0000_01b3) ^ u64::from(b);
        }
    };
    mix(&mut h1, &mut h2, &(entities.len() as u64).to_le_bytes());
    for (&id, st) in entities {
        mix(&mut h1, &mut h2, &id.to_le_bytes());
        mix(&mut h1, &mut h2, &st.entity_id.to_le_bytes());
        mix(&mut h1, &mut h2, &st.x_q16.to_le_bytes());
        mix(&mut h1, &mut h2, &st.z_q16.to_le_bytes());
        mix(&mut h1, &mut h2, &st.prefab_id.to_le_bytes());
        mix(&mut h1, &mut h2, &[st.sg_and_facing, st.hp_pct]);
    }
    format!("{h1:016x}{h2:016x}")
}

fn compute_authoritative_aoi_digest(world: &WorldState) -> String {
    let radius_sq = AoiConfig::default().radius * AoiConfig::default().radius;
    let mut map = BTreeMap::new();
    for cand in candidates_from_world(world) {
        let q = QuantizedEntityNetState::from(cand);
        let dx = q.x_q16 as f32 / 16.0;
        let dz = q.z_q16 as f32 / 16.0;
        if dx * dx + dz * dz <= radius_sq {
            map.insert(q.entity_id, q);
        }
    }
    compute_aoi_replica_digest(&map)
}

fn setup_net_client(
    server: &mut dyn ServerTransport,
    client: &mut dyn ClientTransport,
    client_index: usize,
    profile: Profile,
    seed: u64,
    resource_id: EntityId,
    actor_id: EntityId,
) -> Result<NetClientRun, String> {
    let mut tx_bytes = 0u64;
    let hello = ClientHello {
        name: format!("client-{client_index}"),
    };
    let hello_packet = encode_packet(PacketKind::ClientHello, 1, 0, &hello.encode())
        .map_err(|error| error.to_string())?;
    let (peer, _, hello_body) = send_client_until_server(
        server,
        client,
        &hello_packet,
        PacketKind::ClientHello,
        &mut tx_bytes,
    )?;
    ClientHello::decode(&hello_body).map_err(|error| error.to_string())?;

    let welcome = ServerWelcome {
        client_id: client_index as u32 + 1,
        player_slot: client_index as u32,
        world_seed: seed,
        world_w: 256,
        world_h: 256,
    };
    let welcome_packet = encode_packet(PacketKind::ServerWelcome, 1, 0, &welcome.encode())
        .map_err(|error| error.to_string())?;
    let mut run = NetClientRun {
        id: client_index,
        peer,
        session: ClientSessionState::new(
            SessionToken(seed ^ 0x4e45_545f_5345_5353 ^ client_index as u64),
            welcome.player_slot,
            welcome.client_id,
            16,
        ),
        validator: InputValidator::new(16),
        queue: BoundedOutboundQueue::new(8, 8, 3),
        tracker: ClientAoiTracker::new(AoiConfig::default()),
        client_replica: BTreeMap::new(),
        tx_bytes,
        rx_bytes: 0,
        queue_peak: 0,
        duplicate_rejected: 0,
        duplicate_commits: 0,
        conflict_command: None,
    };
    let welcome_body = queue_and_send_server_packet(
        server,
        client,
        &mut run,
        peer,
        &welcome_packet,
        DeliveryMode::ReliableOrdered,
        PacketKind::ServerWelcome,
        0,
    )?;
    let decoded_welcome = ServerWelcome::decode(&welcome_body).map_err(|error| error.to_string())?;
    if decoded_welcome.client_id != client_index as u32 + 1 {
        return Err("welcome packet returned an unexpected client ID".into());
    }

    let command_count = profile.command_count();
    let mut last_command = None;
    for sequence in 0..command_count {
        let client_tick = if profile == Profile::ConcurrentConflict {
            1
        } else {
            sequence as u32 + 1
        };
        let kind = if profile == Profile::ConcurrentConflict {
            NetCommandKind::HarvestResource {
                target_raw: resource_id.to_raw(),
                amount: 1,
            }
        } else {
            NetCommandKind::ChatPing {
                code: (client_index * 100 + sequence) as u16,
            }
        };
        let command = ClientCommandPacket {
            client_seq: sequence as u32,
            client_tick,
            kind,
        };
        let packet = encode_packet(
            PacketKind::ClientCommand,
            sequence as u16,
            command.client_tick,
            &command.encode(),
        )
        .map_err(|error| error.to_string())?;
        let (command_peer, tick, body) = send_client_until_server(
            server,
            client,
            &packet,
            PacketKind::ClientCommand,
            &mut run.tx_bytes,
        )?;
        run.queue.record_received(packet.len());
        if command_peer != run.peer {
            return Err("command arrived from an unexpected client peer".into());
        }
        let decoded = ClientCommandPacket::decode(&body).map_err(|error| error.to_string())?;
        let validator_result = run.validator.validate(decoded.clone(), tick);
        let session_result = run.session.validate_command(decoded.clone(), tick);
        if validator_result.is_err() || session_result.is_err() {
            return Err("generated valid command was rejected by production validation".into());
        }
        if let NetCommandKind::HarvestResource { target_raw, amount } = decoded.kind {
            run.conflict_command = Some(SimCommand::ConsumeResource {
                entity: EntityId::from_raw(target_raw),
                amount,
                actor: actor_id,
            });
        }
        last_command = Some(decoded);
    }

    if let Some(command) = last_command {
        let replay = encode_packet(
            PacketKind::ClientCommand,
            command.client_seq as u16,
            command.client_tick,
            &command.encode(),
        )
        .map_err(|error| error.to_string())?;
        let (replay_peer, tick, body) = send_client_until_server(
            server,
            client,
            &replay,
            PacketKind::ClientCommand,
            &mut run.tx_bytes,
        )?;
        let replay = ClientCommandPacket::decode(&body).map_err(|error| error.to_string())?;
        let rejected = run.validator.validate(replay.clone(), tick).is_err()
            && run.session.validate_command(replay, tick).is_err();
        if replay_peer != run.peer || !rejected {
            run.duplicate_commits += 1;
            return Err("duplicate command was not rejected for its original client".into());
        }
        run.duplicate_rejected += 1;
    }
    Ok(run)
}

fn candidates_from_world(world: &WorldState) -> Vec<EntityNetSnapshot> {
    (0..world.slot_count())
        .filter_map(|slot| {
            if world.alive[slot] == 0 {
                return None;
            }
            let id = world.entity_id_at(slot)?;
            let (x_q16, z_q16) =
                opendst_net::QuantizedEntityNetState::from_world_pos(world.pos_x[slot], world.pos_z[slot]);
            Some(EntityNetSnapshot {
                entity_id: id.index(),
                x_q16,
                z_q16,
                prefab_id: world.prefab_ids[slot].min(u16::MAX as u32) as u16,
                sg_and_facing: 0,
                hp_pct: world.health[slot].clamp(0.0, 100.0) as u8,
            })
        })
        .collect()
}

fn send_aoi_update(
    server: &mut dyn ServerTransport,
    client: &mut dyn ClientTransport,
    run: &mut NetClientRun,
    world: &WorldState,
    tick: u32,
    profile: Profile,
) -> Result<(), String> {
    if run.queue.take_baseline_invalidated() {
        run.tracker.invalidate_baseline();
    }
    let candidates = candidates_from_world(world);
    let frames = run.tracker.build_delta_chunks(
        tick,
        run.validator.sequence_watermark().unwrap_or(0),
        0.0,
        0.0,
        AoiSelfState {
            x_q16: 0,
            z_q16: 0,
            hp_pct: 100,
            hunger_pct: 100,
            sanity_pct: 100,
            temp_c_i8: 20,
        },
        &candidates,
    );
    let frames = frames
        .into_iter()
        .flat_map(|frame| {
            let body = frame.encode();
            let packet = encode_packet(
                PacketKind::AoiEntityDelta,
                frame.chunk_index as u16,
                frame.server_tick,
                &body,
            )
            .expect("AOI frame fits protocol MTU");
            std::iter::once((frame, packet))
        })
        .collect::<Vec<_>>();

    for (frame, packet) in frames {
        let burst = if profile == Profile::SlowClientBackpressure && run.id == 3 && tick == 120 {
            24
        } else {
            1
        };
        let mut queued = Vec::with_capacity(burst);
        for index in 0..burst {
            let outgoing = if burst == 1 {
                packet.clone()
            } else {
                encode_packet(
                    PacketKind::AoiEntityDelta,
                    tick.wrapping_add(index as u32) as u16,
                    tick,
                    &frame.encode(),
                )
                .map_err(|error| error.to_string())?
            };
            run.queue.enqueue_snapshot(outgoing.clone());
            run.queue_peak = run.queue_peak.max(run.queue.queue_depth());
            queued.push(outgoing);
        }
        let keep_from = queued.len().saturating_sub(run.queue.max_snapshot_depth());
        for outgoing in queued.into_iter().skip(keep_from) {
            let body = send_prequeued_server_packet(
                server,
                client,
                run,
                run.peer,
                &outgoing,
                DeliveryMode::Unreliable,
                PacketKind::AoiEntityDelta,
            )?;
            let received = AoiDeltaFrame::decode(&body).map_err(|error| error.to_string())?;
            if received.is_full_resync && received.chunk_index == 0 {
                run.client_replica.clear();
            }
            for entity in &received.upserts {
                run.client_replica.insert(entity.entity_id, *entity);
            }
            for removed_id in &received.removes {
                run.client_replica.remove(removed_id);
            }
            run.tracker.acknowledge_chunk(tick, received.chunk_index);
        }
    }
    Ok(())
}

fn reconnect_client(
    server: &mut dyn ServerTransport,
    client: &mut dyn ClientTransport,
    run: &mut NetClientRun,
    current_tick: u32,
) -> Result<bool, String> {
    let request = ClientReconnect {
        session_token: run.session.session_token.0,
        last_received_tick: current_tick,
    };
    let packet = encode_packet(
        PacketKind::ClientReconnect,
        0,
        current_tick,
        &request.encode(),
    )
    .map_err(|error| error.to_string())?;
    let (peer, _, body) = send_client_until_server(
        server,
        client,
        &packet,
        PacketKind::ClientReconnect,
        &mut run.tx_bytes,
    )?;
    run.queue.record_received(packet.len());
    let request = ClientReconnect::decode(&body).map_err(|error| error.to_string())?;
    let ack = run
        .session
        .reconnect(request, current_tick, current_tick.saturating_sub(1));
    let ack_packet = encode_packet(
        PacketKind::ServerReconnectAck,
        0,
        current_tick,
        &ack.encode(),
    )
    .map_err(|error| error.to_string())?;
    let body = queue_and_send_server_packet(
        server,
        client,
        run,
        peer,
        &ack_packet,
        DeliveryMode::ReliableOrdered,
        PacketKind::ServerReconnectAck,
        current_tick,
    )?;
    let decoded = ServerReconnectAck::decode(&body).map_err(|error| error.to_string())?;
    run.peer = peer;
    Ok(decoded.accepted
        && decoded.session_token == run.session.session_token.0
        && decoded.resume_tick == current_tick)
}

struct NetScenario {
    world: WorldState,
    runs: Vec<NetClientRun>,
    server_digest: String,
    tick_latencies_us: Vec<f64>,
    conflict_winners: usize,
    reconnect_converged: bool,
}

fn net_world(seed: u64, profile: Profile) -> (WorldState, Vec<EntityId>, EntityId) {
    let mut world = WorldState::new(
        WorldId(0),
        WorldConfig {
            shard_kind: ShardKind::Master,
            name: "net-server".into(),
            seed,
        },
    );
    let transform = NativeComponentMask::from_kind(NativeComponentKind::Transform);
    let mut actors = Vec::with_capacity(4);
    for index in 0..4 {
        actors.push(world.spawn_entity_full(
            "wilson",
            index as f32 - 1.5,
            -2.0,
            0.15,
            0.0,
            transform,
            true,
            100.0,
            0,
        ));
    }
    let resource = world.spawn_entity_full(
        "berrybush",
        0.0,
        0.0,
        0.0,
        0.0,
        transform,
        false,
        100.0,
        1,
    );
    let wanted = profile.entity_count().max(5);
    while world.alive_count() < wanted {
        let index = world.alive_count();
        let dynamic = index % 3 == 0;
        world.spawn_entity_full(
            if dynamic { "rabbit" } else { "evergreen" },
            (index % 16) as f32 - 8.0,
            (index / 16) as f32 - 4.0,
            if dynamic { 0.2 } else { 0.0 },
            0.0,
            transform,
            dynamic,
            100.0,
            0,
        );
    }
    (world, actors, resource)
}

fn run_net_scenario<F, G>(
    server: &mut dyn ServerTransport,
    transports: &mut [Box<dyn ClientTransport>],
    cli: &Cli,
    step_world: &F,
    step_with_commands: &G,
) -> Result<NetScenario, String>
where
    F: Fn(&mut WorldState) -> TickOutcome + Sync,
    G: Fn(&mut WorldState, &[SimCommand]) -> TickOutcome + Sync,
{
    if transports.len() != 4 {
        return Err(format!("network verification requires 4 clients, got {}", transports.len()));
    }
    let (mut world, actors, resource) = net_world(cli.seed, cli.profile);
    let mut runs = Vec::with_capacity(transports.len());
    for index in 0..transports.len() {
        runs.push(setup_net_client(
            server,
            &mut *transports[index],
            index,
            cli.profile,
            cli.seed,
            resource,
            actors[index],
        )?);
    }

    let mut tick_latencies_us = Vec::with_capacity(120);
    let mut conflict_winners = 0usize;
    let mut server_digest = compute_world_digest(&world).to_hex();
    for tick in 1..=120u32 {
        let tick_start = Instant::now();
        let outcome = if tick == 1 && cli.profile == Profile::ConcurrentConflict {
            let commands: Vec<SimCommand> = runs
                .iter_mut()
                .filter_map(|run| run.conflict_command.take())
                .collect();
            let before = world.harvest_count.iter().map(|&count| count as usize).sum::<usize>();
            let outcome = step_with_commands(&mut world, &commands);
            let after = world.harvest_count.iter().map(|&count| count as usize).sum::<usize>();
            conflict_winners = after.saturating_sub(before);
            outcome
        } else {
            step_world(&mut world)
        };
        tick_latencies_us.push(tick_start.elapsed().as_micros().min(u64::MAX as u128) as f64);
        server_digest = outcome.digest.to_hex();
        for index in 0..runs.len() {
            send_aoi_update(
                server,
                &mut *transports[index],
                &mut runs[index],
                &world,
                outcome.tick as u32,
                cli.profile,
            )?;
        }
    }

    if cli.profile == Profile::ConcurrentConflict && conflict_winners != 1 {
        return Err(format!("concurrent conflict produced {conflict_winners} winners, expected one"));
    }
    if !runs.iter().all(|run| run.duplicate_rejected == 1) {
        return Err("not every client replay was rejected by input validation".into());
    }
    Ok(NetScenario {
        world,
        runs,
        server_digest,
        tick_latencies_us,
        conflict_winners,
        reconnect_converged: false,
    })
}

fn host_reconnect_all(
    server: &mut SimulatedNetworkHub,
    transports: &mut Vec<Box<dyn ClientTransport>>,
    runs: &mut [NetClientRun],
    world: &WorldState,
    tick: u32,
) -> Result<bool, String> {
    for transport in transports.iter_mut() {
        transport.disconnect().map_err(|error| error.to_string())?;
    }
    transports.clear();
    for _ in 0..runs.len() {
        let peer = server.connect_client();
        transports.push(Box::new(server.client_transport(peer)));
    }
    let mut converged = true;
    for (run, transport) in runs.iter_mut().zip(transports.iter_mut()) {
        let ok = reconnect_client(server, &mut **transport, run, tick)?;
        if ok {
            run.tracker.invalidate_baseline();
            run.client_replica.clear();
            send_aoi_update(server, &mut **transport, run, world, tick, Profile::Clean)?;
        }
        converged &= ok;
    }
    Ok(converged)
}

fn percentile(sorted: &[f64], percentile: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let index = ((sorted.len() as f64 * percentile).ceil() as usize)
        .saturating_sub(1)
        .min(sorted.len() - 1);
    sorted[index]
}

fn run_net_verify<F, G>(cli: &Cli, step_world: &F, step_with_commands: &G) -> Result<NetVerifyReport, String>
where
    F: Fn(&mut WorldState) -> TickOutcome + Sync,
    G: Fn(&mut WorldState, &[SimCommand]) -> TickOutcome + Sync,
{
    let started = Instant::now();
    let scenario = match cli.mode {
        NetMode::Host => {
            let impairment = if cli.profile == Profile::LossyJitter {
                LinkImpairmentConfig {
                    base_latency_ms: 2,
                    jitter_ms: 4,
                    packet_loss_pct: 3.0,
                    seed: cli.seed,
                    ..LinkImpairmentConfig::default()
                }
            } else {
                LinkImpairmentConfig {
                    seed: cli.seed,
                    ..LinkImpairmentConfig::default()
                }
            };
            let mut server = SimulatedNetworkHub::new(impairment);
            let mut transports: Vec<Box<dyn ClientTransport>> = (0..4)
                .map(|_| {
                    let peer = server.connect_client();
                    Box::new(server.client_transport(peer)) as Box<dyn ClientTransport>
                })
                .collect();
            let mut scenario = run_net_scenario(
                &mut server,
                &mut transports,
                cli,
                step_world,
                step_with_commands,
            )?;
            scenario.reconnect_converged = host_reconnect_all(
                &mut server,
                &mut transports,
                &mut scenario.runs,
                &scenario.world,
                120,
            )?;
            scenario
        }
        NetMode::Dedicated => {
            let mut server = UdpServerTransport::bind("127.0.0.1:0")
                .map_err(|error| format!("failed to bind UDP server transport: {error}"))?;
            let address = server.local_addr().map_err(|error| error.to_string())?;
            let mut transports: Vec<Box<dyn ClientTransport>> = (0..4)
                .map(|_| {
                    UdpClientTransport::connect(address)
                        .map(|client| Box::new(client) as Box<dyn ClientTransport>)
                        .map_err(|error| format!("failed to connect UDP client: {error}"))
                })
                .collect::<Result<_, _>>()?;
            let mut scenario = run_net_scenario(
                &mut server,
                &mut transports,
                cli,
                step_world,
                step_with_commands,
            )?;
            for transport in transports.iter_mut() {
                transport.disconnect().map_err(|error| error.to_string())?;
            }
            for run in &scenario.runs {
                ServerTransport::disconnect(&mut server, run.peer)
                    .map_err(|error| error.to_string())?;
            }
            transports.clear();
            for _ in 0..scenario.runs.len() {
                let client = UdpClientTransport::connect(address)
                    .map_err(|error| format!("failed to reconnect UDP client: {error}"))?;
                transports.push(Box::new(client));
            }
            let mut converged = true;
            for (run, transport) in scenario.runs.iter_mut().zip(transports.iter_mut()) {
                let ok = reconnect_client(&mut server, &mut **transport, run, 120)?;
                if ok {
                    run.tracker.invalidate_baseline();
                    run.client_replica.clear();
                    send_aoi_update(
                        &mut server,
                        &mut **transport,
                        run,
                        &scenario.world,
                        120,
                        Profile::Clean,
                    )?;
                }
                converged &= ok;
            }
            scenario.reconnect_converged = converged;
            scenario
        }
    };

    if !scenario.reconnect_converged {
        return Err("one or more client sessions did not converge after reconnect".into());
    }
    let elapsed_us = started.elapsed().as_micros().max(1).min(u64::MAX as u128) as u64;
    let authoritative_aoi_digest = compute_authoritative_aoi_digest(&scenario.world);
    let clients = scenario
        .runs
        .iter()
        .map(|run| NetClientMetric {
            id: format!("client-{}", run.id),
            world_digest: compute_aoi_replica_digest(&run.client_replica),
            rx_kbps: run.rx_bytes as f64 * 8_000.0 / elapsed_us as f64,
            tx_kbps: run.tx_bytes as f64 * 8_000.0 / elapsed_us as f64,
        })
        .collect();
    let duplicate_commits = scenario.runs.iter().map(|run| run.duplicate_commits).sum();
    let slow_client_queue_peak = if cli.profile == Profile::SlowClientBackpressure {
        scenario.runs.get(3).map_or(0, |run| run.queue_peak)
    } else {
        0
    };
    let bounded_queue = scenario.runs.iter().all(|run| {
        run.queue.max_snapshot_depth() <= 8 && run.queue_peak <= run.queue.max_snapshot_depth()
    });
    let mut latencies = scenario.tick_latencies_us;
    latencies.sort_by(f64::total_cmp);
    Ok(NetVerifyReport {
        mode: cli.mode.as_str(),
        profile: cli.profile.as_str(),
        server_digest: authoritative_aoi_digest,
        authoritative_world_digest: scenario.server_digest,
        clients,
        duplicate_commits,
        conflict_winners: scenario.conflict_winners,
        bounded_queue,
        slow_client_queue_peak,
        reconnect_converged: scenario.reconnect_converged,
        tick_latency_us: TickLatencyMetrics {
            p50: percentile(&latencies, 0.50),
            p95: percentile(&latencies, 0.95),
            p99: percentile(&latencies, 0.99),
            max: latencies.last().copied().unwrap_or(0.0),
        },
    })
}

fn run_verify_schema_migration(seed: u64) -> Result<SchemaMigrationReport, String> {
    let (world, _, _) = net_world(seed, Profile::Clean);
    let v2_initial = capture_snapshot(&world);
    let v1_initial = rollback_v2_to_v1_metadata(&v2_initial)
        .map_err(|e| format!("failed to synthesize v1 fixture: {e}"))?;
    let v1_bytes = serde_json::to_vec(&v1_initial)
        .map_err(|e| format!("failed to serialize v1 snapshot: {e}"))?;
    if encode_snapshot(&v1_initial).is_ok() {
        return Err("version guard failed: encode_snapshot accepted legacy v1 schema".into());
    }
    let pre_migration_digest = v1_initial.digest.to_hex();

    let migrated_v2 = migrate_v1_to_v2(&v1_initial)
        .map_err(|e| format!("failed to migrate v1->v2: {e}"))?;
    let (_, v2_bytes) = encode_snapshot(&migrated_v2)
        .map_err(|e| format!("failed to encode migrated v2 snapshot: {e}"))?;
    let migrated_v2_digest = migrated_v2.digest.to_hex();

    let rolled_back_v1 = rollback_v2_to_v1_metadata(&migrated_v2)
        .map_err(|e| format!("failed to rollback v2->v1: {e}"))?;
    let post_rollback_digest = rolled_back_v1.digest.to_hex();

    let migration_ok = migrated_v2.schema_version == PERSISTENCE_SCHEMA_VERSION
        && restore_snapshot(&migrated_v2).is_ok();
    let rollback_ok = rolled_back_v1.schema_version == LEGACY_PERSISTENCE_SCHEMA_VERSION
        && restore_snapshot(&rolled_back_v1).is_ok()
        && post_rollback_digest == pre_migration_digest;

    Ok(SchemaMigrationReport {
        schema_from: format!("v{LEGACY_PERSISTENCE_SCHEMA_VERSION}"),
        schema_to: format!("v{PERSISTENCE_SCHEMA_VERSION}"),
        migration_ok,
        rollback_ok,
        pre_migration_digest,
        migrated_v2_digest,
        post_rollback_digest,
        v1_encoded_bytes: v1_bytes.len(),
        v2_encoded_bytes: v2_bytes.len(),
    })
}

fn run_extended_soak(cli: &Cli) -> Result<SoakReport, String> {
    let pool = build_thread_pool(ThreadBudget::new(cli.threads))
        .map_err(|error| format!("failed to initialize bounded Rayon pool: {error}"))?;
    let engine = SimEngine::new();
    let step_world = |world: &mut WorldState| {
        engine.step_tick(world, 1.0 / 30.0, &[], &pool, 8.0, 4)
    };
    run_soak(
        cli,
        cli.soak_ticks.unwrap_or(cli.ticks as u64),
        &pool,
        &step_world,
    )
}

fn run_extended_net(cli: &Cli) -> Result<NetVerifyReport, String> {
    let pool = build_thread_pool(ThreadBudget::new(cli.threads))
        .map_err(|error| format!("failed to initialize bounded Rayon pool: {error}"))?;
    let engine = SimEngine::new();
    let step_world = |world: &mut WorldState| {
        engine.step_tick(world, 1.0 / 30.0, &[], &pool, 8.0, 4)
    };
    let step_with_commands = |world: &mut WorldState, commands: &[SimCommand]| {
        engine.step_tick(world, 1.0 / 30.0, commands, &pool, 8.0, 4)
    };
    run_net_verify(cli, &step_world, &step_with_commands)
}

const LIVE_TICK_INTERVAL: Duration = Duration::from_nanos(33_333_333);
const LIVE_PEER_IDLE_TIMEOUT: Duration = Duration::from_secs(15);
const LIVE_SESSION_SALT: u64 = 0x4e45_545f_5345_5353;

struct LivePeer {
    player_slot: u32,
    validator: InputValidator,
    tracker: ClientAoiTracker,
    outbound: BoundedOutboundQueue,
    last_seen: Instant,
}

fn live_session_token(seed: u64, player_slot: u32) -> u64 {
    seed ^ LIVE_SESSION_SALT ^ u64::from(player_slot)
}

fn new_live_peer(player_slot: u32) -> LivePeer {
    LivePeer {
        player_slot,
        validator: InputValidator::new(64),
        tracker: ClientAoiTracker::new(AoiConfig {
            radius: 96.0,
            max_entities_per_packet: 64,
            full_resync_interval_ticks: 90,
        }),
        outbound: BoundedOutboundQueue::new(8, 16, 10),
        last_seen: Instant::now(),
    }
}

const DAY1_BACKUP_SLOTS: u8 = 3;
const ARCHIPELAGO_MAP_DIM: u32 = 160;
static ATOMIC_TMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Debug, Clone, Serialize)]
struct RollbackSaveReport {
    ok: bool,
    rolled_back_from: String,
    slot: u8,
    world_tick: u64,
    world_digest: String,
}

fn day1_save_path(save_dir: &Path) -> PathBuf {
    save_dir.join("day1_save.odsv")
}

fn day1_backup_slot_path(save_path: &Path, slot: u8) -> PathBuf {
    let name = save_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("day1_save.odsv");
    save_path.with_file_name(format!("{name}.bak{slot}"))
}

fn read_bounded_save_file(path: &Path) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path)
        .map_err(|e| format!("failed to stat {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("not a regular file: {}", path.display()));
    }
    if meta.len() > MAX_ODSV_SAVE_BYTES {
        return Err(format!(
            "save file {} exceeds max size {} bytes ({} bytes)",
            path.display(),
            MAX_ODSV_SAVE_BYTES,
            meta.len()
        ));
    }
    std::fs::read(path).map_err(|e| format!("failed to read {}: {e}", path.display()))
}

fn atomic_write_file_synced(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create directory {}: {e}", parent.display()))?;
        }
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("save.tmp");
    let seq = ATOMIC_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_path = path.with_file_name(format!("{name}.tmp.{}.{seq}", std::process::id()));
    let write_res = (|| -> Result<(), String> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|e| format!("failed to create temp file {}: {e}", tmp_path.display()))?;
        file.write_all(bytes)
            .map_err(|e| format!("failed to write temp file {}: {e}", tmp_path.display()))?;
        file.sync_all()
            .map_err(|e| format!("failed to sync temp file {}: {e}", tmp_path.display()))?;
        drop(file);
        std::fs::rename(&tmp_path, path)
            .map_err(|e| format!("failed to atomically replace {}: {e}", path.display()))?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    write_res
}

const SERVER_SAVE_QUEUE_CAPACITY: usize = 4;

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Verify an exact in-memory ODSV byte slice via `opendst_persistence` without
/// re-reading the source file (eliminates TOCTOU) and without permitting `.bak` fallback.
fn verify_odsv_bytes(bytes: &[u8], parent_hint: Option<&Path>) -> Result<Day1World, String> {
    use std::io::Write;
    if bytes.len() as u64 > MAX_ODSV_SAVE_BYTES {
        return Err(format!(
            "save payload exceeds max size {} bytes ({} bytes)",
            MAX_ODSV_SAVE_BYTES,
            bytes.len()
        ));
    }
    let dir = parent_hint
        .filter(|p| !p.as_os_str().is_empty() && p.is_dir())
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir);
    let seq = ATOMIC_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_path = dir.join(format!(".odsv_verify.{}.{seq}", std::process::id()));
    let _guard = TempFileGuard(tmp_path.clone());
    {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|e| format!("failed to create verify temp file {}: {e}", tmp_path.display()))?;
        file.write_all(bytes)
            .map_err(|e| format!("failed to write verify temp file {}: {e}", tmp_path.display()))?;
    }
    match load_day1_save_verified_with_status(&tmp_path) {
        Ok((world, false)) => Ok(world),
        Ok((_, true)) => Err("unexpected secondary .bak fallback during byte verification".into()),
        Err(err) => Err(err.to_string()),
    }
}

fn rotate_and_write_day1_save(path: &Path, world: &Day1World) -> Result<[u8; 16], String> {
    if let Some(save_dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        if let Err(err) = rotate_verified_day1_backups(save_dir) {
            log::warn!(
                "backup rotation warning before save {}: {err}",
                path.display()
            );
        }
    }
    opendst_persistence::write_day1_save_atomic(path, world).map_err(|e| e.to_string())
}

enum ServerSaveMessage {
    WriteAsync(PathBuf, Day1World),
    WriteSync(
        PathBuf,
        Day1World,
        std::sync::mpsc::Sender<Result<[u8; 16], String>>,
    ),
    #[cfg(test)]
    Flush(std::sync::mpsc::Sender<()>),
    Stop,
}

/// Single-threaded bounded survival save writer that serializes verified backup
/// rotation together with both async (`enqueue`) and synchronous (`write_sync`)
/// saves, eliminating races between the main thread and background disk writes.
struct ServerSurvivalSaveWriter {
    sender: std::sync::mpsc::SyncSender<ServerSaveMessage>,
    completions: std::sync::mpsc::Receiver<SaveCompletion>,
    worker: Option<thread::JoinHandle<()>>,
}

impl ServerSurvivalSaveWriter {
    fn new() -> Self {
        let (sender, receiver) = std::sync::mpsc::sync_channel(SERVER_SAVE_QUEUE_CAPACITY);
        let (completion_sender, completions) = std::sync::mpsc::channel();
        let worker = thread::Builder::new()
            .name("opendst-survival-save-writer".into())
            .spawn(move || {
                while let Ok(message) = receiver.recv() {
                    match message {
                        ServerSaveMessage::WriteAsync(path, world) => {
                            let error = match rotate_and_write_day1_save(&path, &world) {
                                Ok(_) => None,
                                Err(err) => {
                                    log::error!(
                                        "async Day-1 save failed for {} at tick {}: {err}",
                                        path.display(),
                                        world.tick
                                    );
                                    Some(err)
                                }
                            };
                            let completion = SaveCompletion {
                                server_tick: world.tick,
                                saved_ok: error.is_none(),
                                world_digest: world.survival_digest(),
                                error,
                            };
                            if completion_sender.send(completion).is_err() {
                                break;
                            }
                        }
                        ServerSaveMessage::WriteSync(path, world, reply) => {
                            let result = rotate_and_write_day1_save(&path, &world);
                            let _ = reply.send(result);
                        }
                        #[cfg(test)]
                        ServerSaveMessage::Flush(reply) => {
                            let _ = reply.send(());
                        }
                        ServerSaveMessage::Stop => break,
                    }
                }
            })
            .expect("failed to start server survival save writer thread");
        Self {
            sender,
            completions,
            worker: Some(worker),
        }
    }

    fn enqueue(&self, path: impl AsRef<Path>, world: &Day1World) -> Result<(), String> {
        match self.sender.try_send(ServerSaveMessage::WriteAsync(
            path.as_ref().to_owned(),
            world.clone(),
        )) {
            Ok(()) => Ok(()),
            Err(std::sync::mpsc::TrySendError::Full(_)) => {
                Err("survival save writer queue is full".into())
            }
            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                Err("survival save writer worker stopped".into())
            }
        }
    }

    fn write_sync(
        &self,
        path: impl AsRef<Path>,
        world: &Day1World,
    ) -> Result<[u8; 16], String> {
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        self.sender
            .send(ServerSaveMessage::WriteSync(
                path.as_ref().to_owned(),
                world.clone(),
                reply_tx,
            ))
            .map_err(|_| "survival save writer worker stopped".to_string())?;
        reply_rx
            .recv()
            .map_err(|_| "survival save writer dropped sync reply".to_string())?
    }

    #[cfg(test)]
    fn flush_and_wait(&self) -> Result<(), String> {
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        self.sender
            .send(ServerSaveMessage::Flush(reply_tx))
            .map_err(|_| "survival save writer worker stopped".to_string())?;
        reply_rx
            .recv()
            .map_err(|_| "survival save writer dropped flush reply".to_string())
    }

    fn drain_completions(&self) -> Vec<SaveCompletion> {
        self.completions.try_iter().collect()
    }
}

impl Drop for ServerSurvivalSaveWriter {
    fn drop(&mut self) {
        let _ = self.sender.send(ServerSaveMessage::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn rotate_verified_day1_backups(save_dir: &Path) -> Result<(), String> {
    let save_path = day1_save_path(save_dir);
    if !save_path.is_file() {
        return Ok(());
    }
    // Read primary bytes ONCE and verify those exact bytes so a corrupt primary
    // (or a concurrent replacement between verify and read) can never overwrite backups.
    let current_bytes = read_bounded_save_file(&save_path)?;
    if let Err(err) = verify_odsv_bytes(&current_bytes, save_path.parent()) {
        log::warn!(
            "skipping backup rotation: primary {} failed verification ({err})",
            save_path.display()
        );
        return Ok(());
    }
    // Verify each existing backup slot ONCE before shifting it upward so a corrupt
    // `.bak1`/`.bak2` can never pollute older healthy backup slots.
    for src_slot in (1..DAY1_BACKUP_SLOTS).rev() {
        let src_path = day1_backup_slot_path(&save_path, src_slot);
        if !src_path.is_file() {
            continue;
        }
        let src_bytes = match read_bounded_save_file(&src_path) {
            Ok(bytes) => bytes,
            Err(err) => {
                log::warn!(
                    "skipping backup shift bak{src_slot}->bak{}: failed to read {} ({err})",
                    src_slot + 1,
                    src_path.display()
                );
                continue;
            }
        };
        if let Err(err) = verify_odsv_bytes(&src_bytes, src_path.parent()) {
            log::warn!(
                "skipping backup shift bak{src_slot}->bak{}: {} failed verification ({err})",
                src_slot + 1,
                src_path.display()
            );
            continue;
        }
        let dst_path = day1_backup_slot_path(&save_path, src_slot + 1);
        atomic_write_file_synced(&dst_path, &src_bytes)?;
    }
    let bak1_path = day1_backup_slot_path(&save_path, 1);
    atomic_write_file_synced(&bak1_path, &current_bytes)?;
    Ok(())
}

fn rollback_day1_save(save_dir: &Path, slot: u8) -> Result<RollbackSaveReport, String> {
    if !(1..=DAY1_BACKUP_SLOTS).contains(&slot) {
        return Err(format!(
            "invalid rollback slot {slot}; expected 1..={DAY1_BACKUP_SLOTS}"
        ));
    }
    let save_path = day1_save_path(save_dir);
    let backup_path = day1_backup_slot_path(&save_path, slot);
    if !backup_path.is_file() {
        return Err(format!(
            "backup slot {slot} not found: {}",
            backup_path.display()
        ));
    }
    let backup_bytes = read_bounded_save_file(&backup_path)?;
    let world = verify_odsv_bytes(&backup_bytes, backup_path.parent()).map_err(|e| {
        format!(
            "backup slot {slot} ({}) failed verification: {e}",
            backup_path.display()
        )
    })?;
    atomic_write_file_synced(&save_path, &backup_bytes)?;
    Ok(RollbackSaveReport {
        ok: true,
        rolled_back_from: backup_path.display().to_string(),
        slot,
        world_tick: world.tick,
        world_digest: world.survival_digest_hex(),
    })
}

fn is_supported_live_scenario(scenario: &str) -> bool {
    matches!(
        scenario,
        "day1_survival"
            | "v06_survival"
            | "v07_world"
            | "v08_raid_coop"
            | "v09_caves_master"
            | "v09_caves_under"
            | "v10_parity"
            | "v21_roster_bosses"
            | "v22_eco_ruins"
            | "v23_ocean_lunar"
            | "full_dst"
            | "archipelago"
    )
}

fn build_live_world(scenario: &str, seed: u64) -> (Day1World, Option<GeneratedWorld>) {
    match scenario {
        "archipelago" => {
            let generated = generate_world(&WorldGenConfig::archipelago(
                seed,
                ARCHIPELAGO_MAP_DIM,
                ARCHIPELAGO_MAP_DIM,
            ));
            (Day1World::new_full_dst(seed), Some(generated))
        }
        "full_dst" => (Day1World::new_full_dst(seed), None),
        "v23_ocean_lunar" => (Day1World::new_v23_ocean_lunar(seed), None),
        "v22_eco_ruins" => (Day1World::new_v22_eco_ruins(seed), None),
        "v21_roster_bosses" => (Day1World::new_v21_roster_bosses(seed), None),
        "v10_parity" => (Day1World::new_v10_parity(seed), None),
        "v09_caves_master" => (Day1World::new_v09_caves_master(seed), None),
        "v09_caves_under" => (Day1World::new_v09_caves_under(seed), None),
        "v08_raid_coop" => (Day1World::new_v08_raid_coop(seed), None),
        "v07_world" => (Day1World::new_v07_world(seed), None),
        "v06_survival" => (Day1World::new_v06_clearing(seed), None),
        _ => (Day1World::new_day1_clearing(seed), None),
    }
}

fn build_lan_beacon_info(
    cli: &Cli,
    game_port: u16,
    scenario_name: &str,
    world: &Day1World,
    peers_online: usize,
    caves_linked: bool,
) -> LanBeaconInfo {
    let max_players = if world.scenario == SurvivalScenario::V08RaidCoop {
        4
    } else {
        16
    };
    let season_id = if world.v07.is_some() {
        world.v07_hud_fields(0).season
    } else {
        0
    };
    LanBeaconInfo {
        game_port,
        server_name: truncate_utf8_bytes(&cli.server_name, LAN_MAX_SERVER_NAME_BYTES).to_owned(),
        scenario_name: truncate_utf8_bytes(scenario_name, LAN_MAX_SCENARIO_NAME_BYTES).to_owned(),
        players_online: u16::try_from(peers_online).unwrap_or(u16::MAX),
        max_players,
        world_day: world.clock.day,
        season_id,
        caves_linked,
        has_password: false,
    }
}

fn load_day1_world(save_dir: &Path) -> Result<Day1World, String> {
    let path = day1_save_path(save_dir);
    load_day1_save_verified(&path)
        .map_err(|error| format!("failed to load verified Day-1 save {}: {error}", path.display()))
}

fn queue_live_packet(
    server: &mut dyn ServerTransport,
    peer_id: PeerId,
    peer: &mut LivePeer,
    payload: Vec<u8>,
    mode: DeliveryMode,
    tick: u32,
) -> Result<(), String> {
    match mode {
        DeliveryMode::ReliableOrdered => peer
            .outbound
            .enqueue_reliable(payload, tick)
            .map_err(|error| format!("live reliable queue full for peer {peer_id:?} ({} bytes)", error.payload.len()))?,
        DeliveryMode::Unreliable => peer.outbound.enqueue_snapshot(payload),
    }
    while peer
        .outbound
        .flush_next(server, peer_id)
        .map_err(|error| error.to_string())?
    {}
    Ok(())
}

fn send_day1_save_ack(
    server: &mut dyn ServerTransport,
    peers: &mut HashMap<PeerId, LivePeer>,
    recipients: &[PeerId],
    ack: SaveAck,
) {
    let Ok(packet) = encode_packet(PacketKind::SaveAck, 0, ack.server_tick, &ack.encode()) else {
        log::error!("SaveAck encode failed");
        return;
    };
    for peer_id in recipients {
        let Some(peer) = peers.get_mut(peer_id) else { continue; };
        if let Err(error) = queue_live_packet(server, *peer_id, peer, packet.clone(), DeliveryMode::ReliableOrdered, ack.server_tick) {
            log::warn!("dropping peer {peer_id:?} after SaveAck send error: {error}");
            peers.remove(peer_id);
            let _ = server.disconnect(*peer_id);
        }
    }
}

fn day1_hud_snapshot(world: &Day1World, player_slot: u32) -> Option<PlayerHudSnapshot> {
    let player = world.players.iter().find(|player| player.player_slot == player_slot)?;
    let (prompt, target) = world.nearest_prompt(player_slot);
    let slots = player
        .slots
        .map(|slot| (slot.item as u8, slot.count));
    let (cookpot_slots, cookpot_progress_u8, cookpot_result) = world.cookpot_hud_state(player_slot);
    let (player_x_q16, player_z_q16) = QuantizedEntityNetState::from_world_pos(player.x, player.z);
    let v07 = world.v07_hud_fields(player_slot);
    Some(PlayerHudSnapshot {
        server_tick: world.tick as u32,
        player_entity_id: player.entity_id,
        player_x_q16,
        player_z_q16,
        health: player.health,
        max_health: world.player_effective_max_health(player),
        hunger: player.hunger,
        max_hunger: opendst_sim::survival::tuning::WILSON_HUNGER,
        sanity: player.sanity,
        max_sanity: opendst_sim::survival::tuning::WILSON_SANITY,
        day_count: world.clock.day,
        phase: world.current_phase() as u8,
        phase_progress_u16: (world.current_phase_progress() * u16::MAX as f32).round() as u16,
        charlie_warning: player.charlie_warning,
        in_light: player.in_light,
        alive: player.alive,
        hands_item: player.hands.item as u8,
        hands_uses: player.hands.uses,
        body_item: player.body_item as u8,
        body_uses: player.body_uses,
        tech_tier: world.tech_tier(player_slot) as u8,
        charlie_hits: player.charlie_hits,
        craftable_mask: world.craftable_mask(player_slot),
        prototyped_mask: player.prototyped_mask,
        prompt_kind: prompt as u8,
        prompt_target_id: target,
        slots,
        cookpot_slots,
        cookpot_progress_u8,
        cookpot_result,
        kills: player.kills,
        world_digest: world.survival_digest(),
        season: v07.season,
        season_day: v07.season_day,
        ambient_temp_c_x10: v07.ambient_temp_c_x10,
        player_temp_c_x10: v07.player_temp_c_x10,
        wetness_u8: v07.wetness_u8,
        rain_rate_u8: v07.rain_rate_u8,
        current_tile_id: v07.current_tile_id,
        head_item: v07.head_item,
        head_uses: v07.head_uses,
        backpack_item_count: v07.backpack_item_count,
        chest_item_count: v07.chest_item_count,
        farm_stage: v07.farm_stage,
        farm_growth_u8: v07.farm_growth_u8,
        biomes_visited_mask: v07.biomes_visited_mask,
    })
}

fn day1_raid_status_snapshot(world: &Day1World, player_slot: u32) -> Option<RaidStatusSnapshot> {
    let f = world.v08_hud_fields(player_slot)?;
    Some(RaidStatusSnapshot {
        server_tick: world.tick as u32,
        player_slot: f.player_slot,
        connected_players: f.connected_players,
        life_state: f.life_state,
        health_penalty_pct: f.health_penalty_pct,
        freeze_timer_ds: f.freeze_timer_ds,
        sleep_timer_ds: f.sleep_timer_ds,
        reviving_progress_u8: f.reviving_progress_u8,
        revival_count: f.revival_count,
        last_revive_method: f.last_revive_method,
        hound_wave_state: f.hound_wave_state,
        hound_wave_index: f.hound_wave_index,
        hounds_alive: f.hounds_alive,
        hounds_killed: f.hounds_killed,
        waves_cleared: f.waves_cleared,
        boss_kind: f.boss_kind,
        boss_entity_id: f.boss_entity_id,
        boss_hp: f.boss_hp,
        boss_max_hp: f.boss_max_hp,
        boss_phase: f.boss_phase,
        boss_state: f.boss_state,
        boss_killed: f.boss_killed,
        deerclops_eyeball_looted: f.deerclops_eyeball_looted,
        bearger_verified: f.bearger_verified,
        own_boss_damage_dealt: f.own_boss_damage_dealt,
        chest_container_id: f.chest_container_id,
        chest_version: f.chest_version,
        chest_slots: f.chest_slots,
        chest_conflicts_arbitrated: f.chest_conflicts_arbitrated,
        chest_items_duplicated: f.chest_items_duplicated,
        chest_conservation_ok: f.chest_conservation_ok,
        last_cas_op_id: f.last_cas_op_id,
        last_cas_accepted: f.last_cas_accepted,
        last_cas_conflict_reason: f.last_cas_conflict_reason,
    })
}

const SHARD_IPC_MAGIC: [u8; 4] = *b"ODSI";
// Wire header: magic (4B) + seq (8B LE) + HMAC-SHA256 (32B) = 44 bytes (zero plaintext token).
const SHARD_IPC_HEADER_LEN: usize = 44;
const SHARD_COMMIT_ACK_TTL: Duration = Duration::from_secs(10);
const SHARD_OUTBOUND_COMMITTED_TTL: Duration = Duration::from_secs(15);
const SHARD_COMMITTED_INBOUND_TTL: Duration = Duration::from_secs(60);
const SHARD_PEER_SAVE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Serialize, Deserialize)]
enum ShardIpcMessage {
    Hello {
        shard_id: u16,
        shard_kind: u8,
        serve_port: u16,
        world_digest: [u8; 16],
    },
    HelloAck {
        shard_id: u16,
        shard_kind: u8,
        serve_port: u16,
        world_digest: [u8; 16],
    },
    DigestSync {
        shard_id: u16,
        tick: u64,
        world_digest: [u8; 16],
    },
    TransferPrepare {
        transfer_id: u64,
        payload: opendst_sim::caves::PlayerMigrationPayload,
    },
    TransferPrepared {
        transfer_id: u64,
        accepted: bool,
        reason: Option<String>,
    },
    TransferCommitAck {
        transfer_id: u64,
        player_id: u64,
        migration_epoch: u64,
        world_digest: [u8; 16],
    },
    TransferCommitConfirmed {
        transfer_id: u64,
    },
    TransferRollback {
        transfer_id: u64,
        reason: String,
    },
    WalReconcileQuery {
        transfer_id: u64,
        player_id: u64,
        migration_epoch: u64,
    },
    WalReconcileReply {
        transfer_id: u64,
        committed_in: bool,
    },
    PeerSaveRequest {
        request_id: u64,
    },
    PeerSaveAck {
        request_id: u64,
        saved_ok: bool,
        server_tick: u64,
        world_digest: [u8; 16],
    },
}

/// Pure-Rust FIPS 180-4 SHA-256 (zero external crate dependencies).
fn sha256(input: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(((input.len() + 9 + 63) / 64) * 64);
    padded.extend_from_slice(input);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());
    for block in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(block[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Pure-Rust RFC 2104 HMAC-SHA256.
fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k0 = [0u8; 64];
    if key.len() > 64 {
        let digest = sha256(key);
        k0[..32].copy_from_slice(&digest);
    } else {
        k0[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + data.len());
    for byte in k0 {
        inner.push(byte ^ 0x36);
    }
    inner.extend_from_slice(data);
    let inner_hash = sha256(&inner);

    let mut outer = [0u8; 96];
    for i in 0..64 {
        outer[i] = k0[i] ^ 0x5c;
    }
    outer[64..96].copy_from_slice(&inner_hash);
    sha256(&outer)
}

/// Constant-time 32-byte MAC comparison.
fn ct_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= std::hint::black_box(a[i] ^ b[i]);
    }
    std::hint::black_box(diff) == 0
}

fn ipc_compute_mac(auth_key: &[u8; 32], seq: u64, payload: &[u8]) -> [u8; 32] {
    let mut msg = Vec::with_capacity(12 + payload.len());
    msg.extend_from_slice(&SHARD_IPC_MAGIC);
    msg.extend_from_slice(&seq.to_le_bytes());
    msg.extend_from_slice(payload);
    hmac_sha256(auth_key, &msg)
}

#[cfg(windows)]
fn os_random_bytes_32() -> Result<[u8; 32], String> {
    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptGenRandom(
            h_algorithm: *mut std::ffi::c_void,
            pb_buffer: *mut u8,
            cb_buffer: u32,
            dw_flags: u32,
        ) -> i32;
    }
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    let mut buf = [0u8; 32];
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return Err(format!("BCryptGenRandom failed with NTSTATUS 0x{status:08x}"));
    }
    Ok(buf)
}

#[cfg(unix)]
fn os_random_bytes_32() -> Result<[u8; 32], String> {
    use std::io::Read;
    let mut f = std::fs::File::open("/dev/urandom")
        .map_err(|e| format!("failed to open /dev/urandom: {e}"))?;
    let mut buf = [0u8; 32];
    f.read_exact(&mut buf)
        .map_err(|e| format!("failed to read 32 bytes from /dev/urandom: {e}"))?;
    Ok(buf)
}

fn derive_shard_auth_key(cli: &Cli) -> Result<[u8; 32], String> {
    if let Some(tok) = cli.shard_token.as_deref() {
        let trimmed = tok.trim();
        if trimmed.is_empty() {
            return Err("--shard-token must not be empty".into());
        }
        let mut material = Vec::with_capacity(32 + trimmed.len());
        material.extend_from_slice(b"opendst-v09-shard-ipc-key-v2:");
        material.extend_from_slice(trimmed.as_bytes());
        Ok(sha256(&material))
    } else {
        let entropy = os_random_bytes_32()?;
        let mut material = Vec::with_capacity(64);
        material.extend_from_slice(b"opendst-v09-shard-ipc-ephemeral-v2:");
        material.extend_from_slice(&entropy);
        Ok(sha256(&material))
    }
}

#[derive(Default)]
struct IpcReplayWindow {
    highest_seq: u64,
    seen_mask: u128,
}

impl IpcReplayWindow {
    fn check_and_accept(&mut self, seq: u64) -> bool {
        if seq == 0 {
            return false;
        }
        if seq > self.highest_seq {
            let shift = seq - self.highest_seq;
            if shift >= 128 {
                self.seen_mask = 1;
            } else {
                self.seen_mask = (self.seen_mask << shift) | 1;
            }
            self.highest_seq = seq;
            true
        } else {
            let diff = self.highest_seq - seq;
            if diff >= 128 {
                return false;
            }
            let bit = 1u128 << diff;
            if (self.seen_mask & bit) != 0 {
                return false;
            }
            self.seen_mask |= bit;
            true
        }
    }
}

struct ShardIpcLink {
    role: ShardRole,
    socket: UdpSocket,
    auth_key: [u8; 32],
    local_only: bool,
    peer_ipc_addr: Option<SocketAddr>,
    next_tx_seq: std::sync::atomic::AtomicU64,
    replay_window: IpcReplayWindow,
    last_hello_sent: Instant,
    last_digest_sent: Instant,
    last_sent_digest: [u8; 16],
}

impl ShardIpcLink {
    fn open(role: ShardRole, ipc_addr_str: &str, cli: &Cli) -> Result<Self, String> {
        let ipc_addr: SocketAddr = ipc_addr_str
            .parse()
            .map_err(|e| format!("invalid --shard-ipc address {ipc_addr_str:?}: {e}"))?;
        let local_only = ipc_addr.ip().is_loopback();
        if !local_only && cli.shard_token.is_none() {
            return Err("non-loopback --shard-ipc requires explicit --shard-token".into());
        }
        let auth_key = derive_shard_auth_key(cli)?;
        let (socket, peer_ipc_addr) = match role {
            ShardRole::Master => {
                let s = UdpSocket::bind(ipc_addr)
                    .map_err(|e| format!("failed to bind master shard IPC at {ipc_addr}: {e}"))?;
                (s, None)
            }
            ShardRole::Caves => {
                let bind_ip: IpAddr = if local_only {
                    if ipc_addr.is_ipv6() {
                        IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)
                    } else {
                        IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
                    }
                } else if ipc_addr.is_ipv6() {
                    IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED)
                } else {
                    IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)
                };
                let s = UdpSocket::bind(SocketAddr::new(bind_ip, 0))
                    .map_err(|e| format!("failed to bind caves ephemeral IPC socket: {e}"))?;
                (s, Some(ipc_addr))
            }
        };
        socket
            .set_nonblocking(true)
            .map_err(|e| format!("failed to set shard IPC nonblocking: {e}"))?;
        Ok(Self {
            role,
            socket,
            auth_key,
            local_only,
            peer_ipc_addr,
            next_tx_seq: std::sync::atomic::AtomicU64::new(1),
            replay_window: IpcReplayWindow::default(),
            last_hello_sent: Instant::now() - Duration::from_secs(10),
            last_digest_sent: Instant::now() - Duration::from_secs(10),
            last_sent_digest: [0u8; 16],
        })
    }

    fn encode_frame(&self, seq: u64, msg: &ShardIpcMessage) -> Result<Vec<u8>, String> {
        let payload = serde_json::to_vec(msg).map_err(|e| e.to_string())?;
        let mac = ipc_compute_mac(&self.auth_key, seq, &payload);
        let mut frame = Vec::with_capacity(SHARD_IPC_HEADER_LEN + payload.len());
        frame.extend_from_slice(&SHARD_IPC_MAGIC);
        frame.extend_from_slice(&seq.to_le_bytes());
        frame.extend_from_slice(&mac);
        frame.extend_from_slice(&payload);
        Ok(frame)
    }

    fn send_to(&self, addr: SocketAddr, msg: &ShardIpcMessage) -> Result<(), String> {
        let seq = self
            .next_tx_seq
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let frame = self.encode_frame(seq, msg)?;
        self.socket
            .send_to(&frame, addr)
            .map_err(|e| format!("shard IPC send_to({addr}) failed: {e}"))?;
        Ok(())
    }

    fn send_peer(&self, msg: &ShardIpcMessage) -> Result<(), String> {
        let addr = self
            .peer_ipc_addr
            .ok_or_else(|| "shard IPC peer_ipc_addr is not pinned yet".to_string())?;
        self.send_to(addr, msg)
    }

    fn poll(&mut self) -> Vec<(SocketAddr, ShardIpcMessage)> {
        let mut out = Vec::new();
        let mut buf = [0u8; 65536];
        while let Ok((len, src)) = self.socket.recv_from(&mut buf) {
            if self.local_only && !src.ip().is_loopback() {
                log::warn!("rejecting non-loopback shard IPC packet from {src}");
                continue;
            }
            if let Some(pinned) = self.peer_ipc_addr {
                if src != pinned {
                    log::warn!("rejecting shard IPC packet from unpinned peer {src} (pinned {pinned})");
                    continue;
                }
            }
            if len < SHARD_IPC_HEADER_LEN || buf[..4] != SHARD_IPC_MAGIC {
                continue;
            }
            let seq = u64::from_le_bytes(buf[4..12].try_into().unwrap());
            if seq == 0 {
                log::warn!("rejecting shard IPC packet with zero seq from {src}");
                continue;
            }
            let got_mac: [u8; 32] = buf[12..44].try_into().unwrap();
            let body = &buf[SHARD_IPC_HEADER_LEN..len];
            let expected_mac = ipc_compute_mac(&self.auth_key, seq, body);
            if !ct_eq_32(&got_mac, &expected_mac) {
                log::warn!("rejecting shard IPC packet with invalid HMAC from {src}");
                continue;
            }
            if !self.replay_window.check_and_accept(seq) {
                log::warn!("rejecting replayed/stale shard IPC packet seq={seq} from {src}");
                continue;
            }
            let Ok(msg) = serde_json::from_slice::<ShardIpcMessage>(body) else {
                log::warn!("rejecting malformed shard IPC JSON body from {src}");
                continue;
            };
            if self.peer_ipc_addr.is_none() {
                if matches!(msg, ShardIpcMessage::Hello { .. }) {
                    self.peer_ipc_addr = Some(src);
                } else {
                    log::warn!("rejecting non-Hello shard IPC message from unpinned peer {src}");
                    continue;
                }
            }
            out.push((src, msg));
        }
        out
    }
}

struct OutboundTransfer {
    peer_id: PeerId,
    payload: opendst_sim::caves::PlayerMigrationPayload,
    started_at: Instant,
    last_prepare_sent: Instant,
    prepared_ok: bool,
    prepared_at: Option<Instant>,
    redirect: Option<ShardRedirect>,
    last_redirect_sent: Instant,
}

struct PendingCommitAck {
    player_id: u64,
    migration_epoch: u64,
    world_digest: [u8; 16],
    started_at: Instant,
    last_sent: Instant,
}

struct CommittedInboundTransfer {
    ack: ShardTransferAck,
    one_time_ticket: u64,
    peer_id: PeerId,
    committed_at: Instant,
}

struct PendingCoordinatedSave {
    requests: Vec<PeerId>,
    requires_peer: bool,
    peer_req_id: Option<u64>,
    local_done: Option<(bool, [u8; 16])>,
    peer_done: Option<bool>,
    started_at: Instant,
}

const SHARD_STAGING_INBOUND_TTL: Duration = Duration::from_secs(30);
const MAX_PEER_SAVE_CACHE: usize = 16;

struct LiveShardRuntime {
    local_serve_port: u16,
    ipc: Option<ShardIpcLink>,
    peer_public_addr: Option<SocketAddr>,
    peer_connected: bool,
    peer_world_digest: [u8; 16],
    peer_save_ack_ok: bool,
    next_transfer_id: u64,
    next_save_req_id: u64,
    outbound: HashMap<u64, OutboundTransfer>,
    staging_inbound: HashMap<u64, (opendst_sim::caves::PlayerMigrationPayload, Instant)>,
    committed_inbound: HashMap<u64, CommittedInboundTransfer>,
    pending_commit_acks: HashMap<u64, PendingCommitAck>,
    pending_wal_reconcile: HashMap<u64, (ShardWalRecord, Instant)>,
    pending_peer_save_ack: Option<(u64, Vec<u64>)>, // (save_tick, coalesced request_ids)
    completed_peer_saves: VecDeque<(u64, bool, u64, [u8; 16])>, // bounded cap 16: (request_id, saved_ok, server_tick, digest)
    in_flight_peer_save_reqs: BTreeMap<u64, Instant>, // bounded cap 16: request_id -> last_sent
}

impl LiveShardRuntime {
    fn new(
        cli: &Cli,
        local_serve_port: u16,
        scenario: SurvivalScenario,
        pending_reconcile: Vec<ShardWalRecord>,
    ) -> Result<Self, String> {
        let role = cli.shard_role.unwrap_or(match scenario {
            SurvivalScenario::V09CavesUnder => ShardRole::Caves,
            _ => ShardRole::Master,
        });
        let ipc = match cli.shard_ipc.as_deref() {
            Some(addr) => Some(ShardIpcLink::open(role, addr, cli)?),
            None => None,
        };
        let peer_public_addr = match cli.peer_shard.as_deref() {
            Some(addr) => {
                let parsed = addr
                    .parse::<SocketAddr>()
                    .map_err(|e| format!("invalid --peer-shard address {addr:?}: {e}"))?;
                if !parsed.is_ipv4() {
                    return Err(format!(
                        "unsupported IPv6 --peer-shard address {addr:?}; ShardRedirect requires an IPv4 address"
                    ));
                }
                Some(parsed)
            }
            None => None,
        };
        let next_transfer_id = match role {
            ShardRole::Master => 1,
            ShardRole::Caves => 1_000_001,
        };
        let stale_now = Instant::now() - Duration::from_secs(10);
        let mut pending_wal_reconcile = HashMap::new();
        for rec in pending_reconcile {
            pending_wal_reconcile.insert(rec.transfer_id, (rec, stale_now));
        }
        Ok(Self {
            local_serve_port,
            ipc,
            peer_public_addr,
            peer_connected: false,
            peer_world_digest: [0u8; 16],
            peer_save_ack_ok: false,
            next_transfer_id,
            next_save_req_id: 1,
            outbound: HashMap::new(),
            staging_inbound: HashMap::new(),
            committed_inbound: HashMap::new(),
            pending_commit_acks: HashMap::new(),
            pending_wal_reconcile,
            pending_peer_save_ack: None,
            completed_peer_saves: VecDeque::with_capacity(MAX_PEER_SAVE_CACHE),
            in_flight_peer_save_reqs: BTreeMap::new(),
        })
    }

    fn record_completed_peer_save(&mut self, request_id: u64, saved_ok: bool, server_tick: u64, digest: [u8; 16]) {
        if let Some(existing) = self.completed_peer_saves.iter_mut().find(|(id, ..)| *id == request_id) {
            *existing = (request_id, saved_ok, server_tick, digest);
            return;
        }
        while self.completed_peer_saves.len() >= MAX_PEER_SAVE_CACHE {
            self.completed_peer_saves.pop_front();
        }
        self.completed_peer_saves.push_back((request_id, saved_ok, server_tick, digest));
    }

    fn lookup_completed_peer_save(&self, request_id: u64) -> Option<(bool, u64, [u8; 16])> {
        self.completed_peer_saves
            .iter()
            .rev()
            .find(|(id, ..)| *id == request_id)
            .map(|&(_, saved_ok, server_tick, digest)| (saved_ok, server_tick, digest))
    }

    fn track_in_flight_peer_save(&mut self, request_id: u64, sent_at: Instant) {
        while self.in_flight_peer_save_reqs.len() >= MAX_PEER_SAVE_CACHE
            && !self.in_flight_peer_save_reqs.contains_key(&request_id)
        {
            if let Some(&oldest_key) = self.in_flight_peer_save_reqs.keys().next() {
                self.in_flight_peer_save_reqs.remove(&oldest_key);
            } else {
                break;
            }
        }
        self.in_flight_peer_save_reqs.insert(request_id, sent_at);
    }

    fn allocate_transfer_id(&mut self) -> u64 {
        let id = self.next_transfer_id;
        self.next_transfer_id = self.next_transfer_id.saturating_add(1);
        id
    }
}

#[derive(Serialize, Deserialize)]
struct MigrationWalFile {
    entries: Vec<ShardWalRecord>,
}

fn write_migration_wal_json(save_dir: &Path, world: &Day1World) -> Result<(), String> {
    let Some(v09) = &world.v09 else {
        return Ok(());
    };
    let bytes = serde_json::to_vec_pretty(&MigrationWalFile {
        entries: v09.wal_entries.clone(),
    })
    .map_err(|e| format!("failed to serialize migration_wal.json: {e}"))?;
    std::fs::create_dir_all(save_dir)
        .map_err(|e| format!("failed to create save dir {save_dir:?}: {e}"))?;
    let wal_path = save_dir.join("migration_wal.json");
    let tmp_path = save_dir.join(format!("migration_wal.{}.tmp", std::process::id()));
    let write_res = (|| -> Result<(), String> {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp_path)
            .map_err(|e| format!("failed to create {tmp_path:?}: {e}"))?;
        f.write_all(&bytes)
            .map_err(|e| format!("failed to write {tmp_path:?}: {e}"))?;
        f.sync_all()
            .map_err(|e| format!("failed to fsync {tmp_path:?}: {e}"))?;
        drop(f);
        std::fs::rename(&tmp_path, &wal_path)
            .map_err(|e| format!("failed to rename {tmp_path:?} -> {wal_path:?}: {e}"))?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

fn read_migration_wal_json(save_dir: &Path) -> Result<Option<Vec<ShardWalRecord>>, String> {
    let wal_path = save_dir.join("migration_wal.json");
    if !wal_path.is_file() {
        return Ok(None);
    }
    let bytes = std::fs::read(&wal_path)
        .map_err(|e| format!("failed to read {wal_path:?}: {e}"))?;
    let parsed: MigrationWalFile = serde_json::from_slice(&bytes)
        .map_err(|e| format!("failed to parse {wal_path:?}: {e}"))?;
    Ok(Some(parsed.entries))
}

fn persist_wal_logged(save_dir: Option<&Path>, world: &Day1World, context: &str) {
    if let Some(dir) = save_dir {
        if let Err(err) = write_migration_wal_json(dir, world) {
            log::error!("WAL persistence failed ({context}): {err}");
        }
    }
}

fn log_ipc_err(res: Result<(), String>, context: &str) {
    if let Err(err) = res {
        log::warn!("shard IPC send failed ({context}): {err}");
    }
}

fn day1_cave_status_snapshot(
    world: &Day1World,
    player_slot: u32,
    shard_rt: &LiveShardRuntime,
) -> Option<CaveStatusSnapshot> {
    let f = world.v09_hud_fields(player_slot)?;
    Some(CaveStatusSnapshot {
        server_tick: world.tick as u32,
        shard_id: f.shard_id,
        shard_kind: f.shard_kind,
        migration_epoch: f.migration_epoch,
        migrations_completed: f.migrations_completed,
        active_portal_id: f.active_portal_id,
        sinkhole_beam_active: f.sinkhole_beam_active,
        in_cave_light: f.in_cave_light,
        lantern_equipped: f.lantern_equipped,
        lantern_lit: f.lantern_lit,
        lantern_fuel_s: f.lantern_fuel_s,
        miner_hat_equipped: f.miner_hat_equipped,
        miner_hat_lit: f.miner_hat_lit,
        miner_hat_fuel_s: f.miner_hat_fuel_s,
        wormlight_remaining_s: f.wormlight_remaining_s,
        quake_phase: f.quake_phase,
        quake_count: f.quake_count,
        quake_drops_spawned: f.quake_drops_spawned,
        lightbulbs_picked: f.lightbulbs_picked,
        bats_alive: f.bats_alive,
        bats_killed: f.bats_killed,
        sanity_rate_x1000: f.sanity_rate_x1000,
        item_count_total: f.item_count_total,
        duplicate_item_uids: f.duplicate_item_uids,
        max_simultaneous_shards: f.max_simultaneous_shards,
        rollback_errors: f.rollback_errors,
        item_conservation_hash: f.item_conservation_hash,
        peer_world_digest: shard_rt.peer_world_digest,
        peer_save_ack_ok: shard_rt.peer_save_ack_ok,
        peer_connected: shard_rt.peer_connected,
    })
}

fn day1_phase2_world_snapshot(world: &Day1World, player_slot: u32) -> Option<Phase2WorldSnapshot> {
    let f = world.phase2_hud_fields(player_slot)?;
    Some(Phase2WorldSnapshot {
        server_tick: world.tick,
        full_character_id: f.full_character_id,
        active_boss_kind: f.active_boss_kind,
        active_boss_hp: f.active_boss_hp,
        active_boss_max_hp: f.active_boss_max_hp,
        active_boss_phase: f.active_boss_phase,
        bosses_defeated_mask: f.bosses_defeated_mask,
        beefalo_mounted: f.beefalo_mounted,
        beefalo_domestication_permille: f.beefalo_domestication_permille,
        cooked_dishes_count: f.cooked_dishes_count,
        giant_crops_harvested: f.giant_crops_harvested,
        nightmare_phase: f.nightmare_phase,
        ancient_altar_repaired: f.ancient_altar_repaired,
        on_boat: f.on_boat,
        boat_hull_hp: f.boat_hull_hp,
        boat_leaks: f.boat_leaks,
        moon_phase: f.moon_phase,
        enlightenment_pct: f.enlightenment_pct,
        fuelweaver_hp: f.fuelweaver_hp,
        champion_phase: f.champion_phase,
        champion_hp: f.champion_hp,
        deployed_structures_count: f.deployed_structures_count,
    })
}

fn day1_v10_parity_snapshot(world: &Day1World, player_slot: u32) -> Option<V10ParitySnapshot> {
    let f = world.v10_hud_fields(player_slot)?;
    Some(V10ParitySnapshot {
        server_tick: world.tick as u32,
        character_id: f.character_id,
        max_health: f.max_health,
        max_hunger: f.max_hunger,
        max_sanity: f.max_sanity,
        wolfgang_form: f.wolfgang_form,
        abigail_active: f.abigail_active,
        abigail_hp: f.abigail_hp,
        wx78_gears_eaten: f.wx78_gears_eaten,
        lighter_fuel_s: f.lighter_fuel_s,
        beard_days: f.beard_days,
        prototyped_mask_u64: f.prototyped_mask_u64,
        highest_tech_tier: f.highest_tech_tier,
        has_researchlab2: f.has_researchlab2,
        has_researchlab4: f.has_researchlab4,
        audio_events_emitted: f.audio_events_emitted,
        last_audio_event_kind: f.last_audio_event_kind,
        characters_verified_mask: f.characters_verified_mask,
        anim_state_transitions: f.anim_state_transitions,
        revealed_chunks_count: f.revealed_chunks_count,
        wickerbottom_book_uses: f.wickerbottom_book_uses,
        panflute_used: f.panflute_used,
        tent_blocked_wickerbottom: f.tent_blocked_wickerbottom,
        last_prototype_sanity_bonus_x10: f.last_prototype_sanity_bonus_x10,
    })
}

fn day1_entity_candidates(world: &Day1World) -> Vec<EntityNetSnapshot> {
    let mut out: Vec<EntityNetSnapshot> = world
        .iter_net_entities()
        .into_iter()
        .map(|entity| {
            let (x_q16, z_q16) = QuantizedEntityNetState::from_world_pos(entity.x, entity.z);
            EntityNetSnapshot {
                entity_id: entity.entity_id,
                x_q16,
                z_q16,
                prefab_id: entity.prefab_id,
                sg_and_facing: entity.sg_and_facing,
                hp_pct: entity.hp_pct,
            }
        })
        .collect();
    if let Some(p2) = world.phase2.as_ref() {
        use opendst_sim::bosses_ext::ExtendedBossKind;
        use opendst_sim::ecosystem::ClockworkKind;
        for boss in p2.extended_bosses.bosses.values() {
            if !boss.alive {
                continue;
            }
            let prefab_id = match boss.kind {
                ExtendedBossKind::Dragonfly => 118,
                ExtendedBossKind::MooseGoose => 119,
                ExtendedBossKind::Antlion => 120,
                ExtendedBossKind::BeeQueen => 121,
                ExtendedBossKind::AncientGuardian => 122,
                ExtendedBossKind::Klaus => 123,
                ExtendedBossKind::Toadstool => 124,
            };
            let (x_q16, z_q16) = QuantizedEntityNetState::from_world_pos(boss.x, boss.z);
            let hp_pct = ((boss.hp / boss.max_hp.max(1.0)).clamp(0.0, 1.0) * 100.0).round() as u8;
            out.push(EntityNetSnapshot {
                entity_id: boss.id,
                x_q16,
                z_q16,
                prefab_id,
                sg_and_facing: 0,
                hp_pct,
            });
        }
        for beef in &p2.ecosystem.beefalo_herd {
            if beef.health <= 0.0 {
                continue;
            }
            let (x_q16, z_q16) = QuantizedEntityNetState::from_world_pos(beef.pos.0, beef.pos.1);
            let hp_pct = ((beef.health / opendst_sim::ecosystem::tuning::BEEFALO_HEALTH)
                .clamp(0.0, 1.0)
                * 100.0)
                .round() as u8;
            out.push(EntityNetSnapshot {
                entity_id: 40_000u32.saturating_add(beef.id),
                x_q16,
                z_q16,
                prefab_id: 125,
                sg_and_facing: 0,
                hp_pct,
            });
        }
        for bunny in &p2.ecosystem.bunnymen {
            if bunny.health <= 0.0 {
                continue;
            }
            let (x_q16, z_q16) = QuantizedEntityNetState::from_world_pos(bunny.pos.0, bunny.pos.1);
            let hp_pct = ((bunny.health / opendst_sim::ecosystem::tuning::BUNNYMAN_HEALTH)
                .clamp(0.0, 1.0)
                * 100.0)
                .round() as u8;
            out.push(EntityNetSnapshot {
                entity_id: 41_000u32.saturating_add(bunny.id),
                x_q16,
                z_q16,
                prefab_id: 126,
                sg_and_facing: 0,
                hp_pct,
            });
        }
        for cw in &p2.ecosystem.clockworks {
            if cw.health <= 0.0 || cw.kind != ClockworkKind::Knight {
                continue;
            }
            let (x_q16, z_q16) = QuantizedEntityNetState::from_world_pos(cw.pos.0, cw.pos.1);
            let hp_pct = ((cw.health / opendst_sim::ecosystem::tuning::KNIGHT_HEALTH)
                .clamp(0.0, 1.0)
                * 100.0)
                .round() as u8;
            out.push(EntityNetSnapshot {
                entity_id: 42_000u32.saturating_add(cw.id),
                x_q16,
                z_q16,
                prefab_id: 127,
                sg_and_facing: 0,
                hp_pct,
            });
        }
        for (idx, tb) in p2.ecosystem.tallbirds.iter().enumerate() {
            if tb.parent_hp <= 0.0 {
                continue;
            }
            let (x_q16, z_q16) =
                QuantizedEntityNetState::from_world_pos(tb.nest_pos.0, tb.nest_pos.1);
            let hp_pct = ((tb.parent_hp / opendst_sim::ecosystem::tuning::TALLBIRD_HEALTH)
                .clamp(0.0, 1.0)
                * 100.0)
                .round() as u8;
            out.push(EntityNetSnapshot {
                entity_id: 43_000u32.saturating_add(idx as u32),
                x_q16,
                z_q16,
                prefab_id: 128,
                sg_and_facing: 0,
                hp_pct,
            });
        }
    }
    out
}

fn send_day1_snapshots(
    server: &mut dyn ServerTransport,
    peer_id: PeerId,
    peer: &mut LivePeer,
    world: &Day1World,
    shard_rt: &LiveShardRuntime,
) -> Result<(), String> {
    if peer.outbound.take_baseline_invalidated() {
        peer.tracker.invalidate_baseline();
    }
    let tick = world.tick as u32;
    if let Some(hud) = day1_hud_snapshot(world, peer.player_slot) {
        let packet = encode_packet(
            PacketKind::PlayerHudSnapshot,
            tick as u16,
            tick,
            &hud.encode(),
        )
        .map_err(|error| error.to_string())?;
        queue_live_packet(server, peer_id, peer, packet, DeliveryMode::Unreliable, tick)?;
    }
    if let Some(raid) = day1_raid_status_snapshot(world, peer.player_slot) {
        let packet = encode_packet(
            PacketKind::RaidStatusSnapshot,
            tick as u16,
            tick,
            &raid.encode(),
        )
        .map_err(|error| error.to_string())?;
        queue_live_packet(server, peer_id, peer, packet, DeliveryMode::Unreliable, tick)?;
    }
    if let Some(cave) = day1_cave_status_snapshot(world, peer.player_slot, shard_rt) {
        let packet = encode_packet(
            PacketKind::CaveStatusSnapshot,
            tick as u16,
            tick,
            &cave.encode(),
        )
        .map_err(|error| error.to_string())?;
        queue_live_packet(server, peer_id, peer, packet, DeliveryMode::Unreliable, tick)?;
    }
    if let Some(v10) = day1_v10_parity_snapshot(world, peer.player_slot) {
        let packet = encode_packet(
            PacketKind::V10ParitySnapshot,
            tick as u16,
            tick,
            &v10.encode(),
        )
        .map_err(|error| error.to_string())?;
        queue_live_packet(server, peer_id, peer, packet, DeliveryMode::Unreliable, tick)?;
    }
    if let Some(p2) = day1_phase2_world_snapshot(world, peer.player_slot) {
        let packet = encode_packet(
            PacketKind::Phase2WorldSnapshot,
            tick as u16,
            tick,
            &p2.encode(),
        )
        .map_err(|error| error.to_string())?;
        queue_live_packet(server, peer_id, peer, packet, DeliveryMode::Unreliable, tick)?;
    }
    if let Some(player) = world.players.iter().find(|player| player.player_slot == peer.player_slot) {
        let self_state = AoiSelfState {
            x_q16: QuantizedEntityNetState::from_world_pos(player.x, player.z).0,
            z_q16: QuantizedEntityNetState::from_world_pos(player.x, player.z).1,
            hp_pct: ((player.health / world.player_effective_max_health(player))
                .clamp(0.0, 1.0)
                * 100.0) as u8,
            hunger_pct: ((player.hunger / player.effective_max_hunger())
                .clamp(0.0, 1.0)
                * 100.0) as u8,
            sanity_pct: ((player.sanity / player.effective_max_sanity())
                .clamp(0.0, 1.0)
                * 100.0) as u8,
            temp_c_i8: player.temperature_c.round().clamp(-128.0, 127.0) as i8,
        };
        let frames = peer.tracker.build_delta_chunks(
            tick,
            peer.validator.sequence_watermark().unwrap_or(0),
            player.x,
            player.z,
            self_state,
            &day1_entity_candidates(world),
        );
        for frame in frames {
            let packet = encode_packet(
                PacketKind::AoiEntityDelta,
                frame.chunk_index as u16,
                tick,
                &frame.encode(),
            )
            .map_err(|error| error.to_string())?;
            queue_live_packet(server, peer_id, peer, packet, DeliveryMode::Unreliable, tick)?;
        }
    }
    Ok(())
}

fn send_day1_welcome(
    server: &mut dyn ServerTransport,
    peer_id: PeerId,
    peer: &mut LivePeer,
    world: &Day1World,
    shard_rt: &LiveShardRuntime,
) -> Result<(), String> {
    let (world_w, world_h) = world
        .v07
        .as_ref()
        .map_or((240, 240), |v07| (v07.map_width, v07.map_height));
    let welcome = ServerWelcome {
        client_id: peer.player_slot.saturating_add(1),
        player_slot: peer.player_slot,
        world_seed: world.seed,
        world_w,
        world_h,
    };
    let packet = encode_packet(
        PacketKind::ServerWelcome,
        0,
        world.tick as u32,
        &welcome.encode(),
    )
    .map_err(|error| error.to_string())?;
    queue_live_packet(
        server,
        peer_id,
        peer,
        packet,
        DeliveryMode::ReliableOrdered,
        world.tick as u32,
    )?;
    send_day1_snapshots(server, peer_id, peer, world, shard_rt)
}

fn map_day1_command(
    command: NetCommandKind,
    player_slot: u32,
    target_tick: u32,
    client_seq: u32,
    scenario: SurvivalScenario,
    allow_scenario_commands: bool,
) -> Option<SurvivalCommand> {
    match command {
        NetCommandKind::MoveIntent { x, z } => {
            Some(SurvivalCommand::MoveIntent { player_slot, x, z })
        }
        NetCommandKind::SmartAction => Some(SurvivalCommand::SmartAction { player_slot }),
        NetCommandKind::CraftRecipe { recipe_id: 1 } => Some(SurvivalCommand::CraftRecipe {
            player_slot,
            recipe: CraftRecipe::Axe,
        }),
        NetCommandKind::CraftRecipe { recipe_id: 2 } => Some(SurvivalCommand::CraftRecipe {
            player_slot,
            recipe: CraftRecipe::Campfire,
        }),
        NetCommandKind::CraftRecipe { recipe_id } => craft_recipe_from_code(recipe_id)
            .map(|recipe| SurvivalCommand::CraftRecipe { player_slot, recipe }),
        NetCommandKind::UseItem { slot } => Some(SurvivalCommand::UseSlot { player_slot, slot }),
        NetCommandKind::AttackNearest => Some(SurvivalCommand::AttackNearest { player_slot }),
        NetCommandKind::AttackEntity { target_raw } => u32::try_from(target_raw).ok().map(|entity_id| SurvivalCommand::AttackEntity { player_slot, entity_id }),
        NetCommandKind::CookpotInsert { slot } => Some(SurvivalCommand::CookpotInsert { player_slot, slot }),
        NetCommandKind::ContainerTransfer { container_id, slot, to_container } => {
            Some(SurvivalCommand::ContainerTransfer {
                player_slot,
                container_id,
                slot,
                to_container,
            })
        }
        NetCommandKind::FarmInteract { plot_id, action, item_slot } => {
            Some(SurvivalCommand::FarmInteract {
                player_slot,
                plot_id,
                action,
                item_slot,
            })
        }
        NetCommandKind::ScenarioAdvanceClimate { season, season_day, rain_rate_u8 } => {
            if scenario != SurvivalScenario::V07World || !allow_scenario_commands {
                log::warn!(
                    "rejecting ScenarioAdvanceClimate from player_slot={player_slot}: scenario={scenario:?}, allow_scenario_commands={allow_scenario_commands}"
                );
                return None;
            }
            Some(SurvivalCommand::ScenarioAdvanceClimate {
                player_slot,
                season,
                season_day,
                rain_rate_u8,
            })
        }
        NetCommandKind::ContainerCasOp {
            container_id,
            slot,
            op_kind,
            item_kind,
            count,
            expected_version,
            client_op_id,
        } => Some(SurvivalCommand::ContainerCasOp {
            player_slot,
            target_tick,
            client_seq,
            client_op_id,
            container_id,
            slot,
            op_kind,
            item_kind,
            count,
            expected_version,
        }),
        NetCommandKind::ReviveInteract { mode, target_id } => {
            Some(SurvivalCommand::ReviveInteract {
                player_slot,
                mode,
                target_id,
            })
        }
        NetCommandKind::ScenarioRaidTrigger { action, target_slot } => {
            if scenario != SurvivalScenario::V08RaidCoop || !allow_scenario_commands {
                log::warn!(
                    "rejecting ScenarioRaidTrigger from player_slot={player_slot}: scenario={scenario:?}, allow_scenario_commands={allow_scenario_commands}"
                );
                return None;
            }
            Some(SurvivalCommand::ScenarioRaidTrigger {
                player_slot,
                action,
                target_slot,
            })
        }
        NetCommandKind::UsePortal { portal_id } => {
            Some(SurvivalCommand::UsePortal { player_slot, portal_id })
        }
        NetCommandKind::CaveLightAction { action, slot } => {
            Some(SurvivalCommand::CaveLightAction { player_slot, action, slot })
        }
        NetCommandKind::SelectCharacter { character_id } => {
            if character_id > 5 {
                log::warn!("rejecting out-of-range SelectCharacter({character_id}) from player_slot={player_slot}");
                return None;
            }
            if target_tick > 1 && (scenario != SurvivalScenario::V10Parity || !allow_scenario_commands) {
                log::warn!(
                    "rejecting mid-session SelectCharacter({character_id}) from player_slot={player_slot}: scenario={scenario:?}, tick={target_tick}, allow_scenario_commands={allow_scenario_commands}"
                );
                return None;
            }
            Some(SurvivalCommand::SelectCharacter { player_slot, character_id })
        }
        NetCommandKind::UseCharacterPerk { action, param } => {
            if action > 3 {
                log::warn!("rejecting out-of-range UseCharacterPerk(action={action}) from player_slot={player_slot}");
                return None;
            }
            if action == 3 && (scenario != SurvivalScenario::V10Parity || !allow_scenario_commands) {
                log::warn!(
                    "rejecting gated UseCharacterPerk(action=3) from player_slot={player_slot}: scenario={scenario:?}, allow_scenario_commands={allow_scenario_commands}"
                );
                return None;
            }
            Some(SurvivalCommand::UseCharacterPerk { player_slot, action, param })
        }
        NetCommandKind::DeployStructureAt { recipe_id, x, z } => {
            if !x.is_finite() || !z.is_finite() || craft_recipe_from_code(recipe_id).is_none() {
                return None;
            }
            Some(SurvivalCommand::DeployStructureAt { player_slot, recipe_id, x, z })
        }
        NetCommandKind::SelectFullCharacter { character_id } => {
            let is_phase2 = matches!(
                scenario,
                SurvivalScenario::V21RosterBosses
                    | SurvivalScenario::V22EcoRuins
                    | SurvivalScenario::V23OceanLunar
                    | SurvivalScenario::FullDst
            );
            if !is_phase2 || character_id > 17 {
                return None;
            }
            if target_tick > 1 && !allow_scenario_commands {
                log::warn!(
                    "rejecting mid-session SelectFullCharacter({character_id}) from player_slot={player_slot}: scenario={scenario:?}, tick={target_tick}, allow_scenario_commands={allow_scenario_commands}"
                );
                return None;
            }
            Some(SurvivalCommand::SelectFullCharacter { player_slot, character_id })
        }
        NetCommandKind::UseExtendedPerk { action, param } => {
            if action > 8 {
                return None;
            }
            Some(SurvivalCommand::UseExtendedPerk { player_slot, action, param })
        }
        NetCommandKind::CookFullPot { ing0, ing1, ing2, ing3, portable } => {
            Some(SurvivalCommand::CookFullPot { player_slot, ing0, ing1, ing2, ing3, portable })
        }
        NetCommandKind::EcosystemAction { action, target_id, param } => {
            if action > 7 {
                return None;
            }
            Some(SurvivalCommand::EcosystemAction { player_slot, action, target_id, param })
        }
        NetCommandKind::FarmingRuinsAction { action, x_q, z_q, param } => {
            if action > 8 {
                return None;
            }
            if action == 8 && !allow_scenario_commands {
                log::warn!(
                    "rejecting nightmare probe FarmingRuinsAction(action=8) from player_slot={player_slot}: allow_scenario_commands=false"
                );
                return None;
            }
            Some(SurvivalCommand::FarmingRuinsAction { player_slot, action, x_q, z_q, param })
        }
        NetCommandKind::OceanBoatAction { action, dir_x_q, dir_z_q, param } => {
            if action > 7 {
                return None;
            }
            Some(SurvivalCommand::OceanBoatAction { player_slot, action, dir_x_q, dir_z_q, param })
        }
        NetCommandKind::LunarEndgameAction { action, param } => {
            if action > 7 {
                return None;
            }
            if action == 7 && !allow_scenario_commands {
                log::warn!(
                    "rejecting moon phase probe LunarEndgameAction(action=7) from player_slot={player_slot}: allow_scenario_commands=false"
                );
                return None;
            }
            Some(SurvivalCommand::LunarEndgameAction { player_slot, action, param })
        }
        NetCommandKind::HarvestResource { .. }
        | NetCommandKind::ChatPing { .. }
        | NetCommandKind::RequestSave => None,
    }
}

fn craft_recipe_from_code(code: u8) -> Option<CraftRecipe> {
    opendst_sim::craft_recipe_from_code(code)
}

fn run_live_day1_server(cli: &Cli) -> Result<(), String> {
    run_live_day1_server_inner(cli, None)
}

fn run_live_day1_server_inner(
    cli: &Cli,
    ready: Option<std::sync::mpsc::Sender<std::net::SocketAddr>>,
) -> Result<(), String> {
    run_live_day1_server_with_stop(cli, ready, None)
}

fn run_live_day1_server_with_stop(
    cli: &Cli,
    ready: Option<std::sync::mpsc::Sender<std::net::SocketAddr>>,
    stop_flag: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
) -> Result<(), String> {
    run_live_day1_server_with_options(cli, ready, None, stop_flag)
}

fn run_live_day1_server_with_options(
    cli: &Cli,
    ready: Option<std::sync::mpsc::Sender<std::net::SocketAddr>>,
    beacon_ready: Option<std::sync::mpsc::Sender<std::net::SocketAddr>>,
    stop_flag: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
) -> Result<(), String> {
    let address = cli
        .serve
        .as_deref()
        .ok_or_else(|| "live server requires --serve".to_owned())?;
    let scenario = cli.scenario.as_deref().unwrap_or("day1_survival");
    if !is_supported_live_scenario(scenario) {
        return Err(format!(
            "unsupported live scenario {scenario:?}; expected day1_survival, v06_survival, v07_world, v08_raid_coop, v09_caves_master, v09_caves_under, v10_parity, v21_roster_bosses, v22_eco_ruins, v23_ocean_lunar, full_dst, or archipelago"
        ));
    }
    if !cli.auto_save_secs.is_finite() || cli.auto_save_secs < 0.0 {
        return Err(format!(
            "--auto-save-secs must be finite and >= 0.0 (got {})",
            cli.auto_save_secs
        ));
    }
    if cli.auto_save_secs > 0.0 && cli.save_dir.is_none() {
        return Err("--auto-save-secs > 0 requires --save-dir".into());
    }
    if cli.resume_day1 && cli.save_dir.is_none() {
        return Err("--resume-day1 requires --save-dir".into());
    }
    let mut pending_reconcile = Vec::new();
    let (mut world, archipelago_meta) = if cli.resume_day1 {
        let dir = cli.save_dir.as_deref().expect("checked above");
        let mut loaded = load_day1_world(dir)?;
        let wal_replayed = match read_migration_wal_json(dir)? {
            Some(entries) => loaded.v09_merge_wal_entries(&entries),
            None => 0,
        };
        let has_peer_ipc = cli.shard_ipc.is_some();
        let (recovered, reconcile) = loaded.v09_prepare_boot_wal_recovery(has_peer_ipc);
        pending_reconcile = reconcile;
        if recovered > 0 || wal_replayed > 0 {
            write_migration_wal_json(dir, &loaded)?;
            if let Err(err) = rotate_verified_day1_backups(dir) {
                log::warn!("backup rotation warning before boot WAL save: {err}");
            }
            opendst_persistence::write_day1_save_atomic(day1_save_path(dir), &loaded)
                .map_err(|e| format!("failed to persist boot WAL recovery save: {e}"))?;
        }
        let gen = (scenario == "archipelago").then(|| {
            generate_world(&WorldGenConfig::archipelago(
                loaded.seed,
                ARCHIPELAGO_MAP_DIM,
                ARCHIPELAGO_MAP_DIM,
            ))
        });
        (loaded, gen)
    } else {
        build_live_world(scenario, cli.seed)
    };
    if let Some(ref gen) = archipelago_meta {
        let (w, h) = gen.map.get_size();
        let poi_count = gen.ocean_pois.bullkelp_beds.len()
            + gen.ocean_pois.salt_formations.len()
            + gen.ocean_pois.sea_stacks.len()
            + gen.ocean_pois.driftwood.len();
        eprintln!(
            "opendst-server archipelago generated: {w}x{h} digest={:032x} sinkholes={} lunar_island={} ocean_pois={poi_count}",
            gen.digest_128,
            gen.sinkholes.len(),
            gen.lunar_island.is_some(),
        );
    }
    if let (Some(sid), Some(v09)) = (cli.shard_id, world.v09.as_mut()) {
        v09.shard_id = sid;
    }
    let server = UdpServerTransport::bind(address)
        .map_err(|error| format!("failed to bind UDP server at {address}: {error}"))?;
    let local_addr = server.local_addr().map_err(|error| error.to_string())?;
    let shard_rt = LiveShardRuntime::new(cli, local_addr.port(), world.scenario, pending_reconcile)?;
    let lan_beacon = if cli.lan_beacon {
        let caves_linked = world.v09.is_some() && shard_rt.ipc.is_some() && shard_rt.peer_connected;
        let info = build_lan_beacon_info(cli, local_addr.port(), scenario, &world, 0, caves_linked);
        let responder = LanBeaconResponder::bind(&cli.lan_bind, info).map_err(|err| {
            format!(
                "failed to bind LAN discovery beacon at {}: {err}",
                cli.lan_bind
            )
        })?;
        let beacon_addr = responder.local_addr().map_err(|err| err.to_string())?;
        eprintln!("opendst-server LAN beacon listening on {beacon_addr}");
        if let Some(beacon_tx) = beacon_ready {
            beacon_tx
                .send(beacon_addr)
                .map_err(|err| format!("failed to publish LAN beacon address: {err}"))?;
        }
        Some(responder)
    } else {
        None
    };
    eprintln!("opendst-server listening on {local_addr}");
    if let Some(ready) = ready {
        ready
            .send(local_addr)
            .map_err(|error| format!("failed to publish live UDP address: {error}"))?;
    }
    run_live_day1_server_transport(
        cli,
        scenario,
        local_addr.port(),
        server,
        world,
        shard_rt,
        lan_beacon,
        stop_flag,
    )
}

fn run_live_day1_server_transport(
    cli: &Cli,
    scenario_name: &str,
    local_port: u16,
    mut server: UdpServerTransport,
    mut world: Day1World,
    mut shard_rt: LiveShardRuntime,
    mut lan_beacon: Option<LanBeaconResponder>,
    stop_flag: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
) -> Result<(), String> {
    let save_writer = ServerSurvivalSaveWriter::new();
    let mut pending_save_completions: HashMap<u64, PendingCoordinatedSave> = HashMap::new();
    let mut peers: HashMap<PeerId, LivePeer> = HashMap::new();
    let mut commands: Vec<(u32, u32, u32, SurvivalCommand)> = Vec::new();
    let mut save_requested_by = Vec::new();
    let mut next_tick = Instant::now();
    let auto_save_interval = (cli.auto_save_secs > 0.0)
        .then(|| Duration::from_secs_f32(cli.auto_save_secs));
    let mut last_auto_save = Instant::now();
    let mut last_auto_saved_tick: Option<u64> = None;
    let mut last_beacon_state: Option<(usize, u32, u8, bool)> = None;
    loop {
        if let Some(beacon) = lan_beacon.as_mut() {
            let season_id = if world.v07.is_some() {
                world.v07_hud_fields(0).season
            } else {
                0
            };
            let caves_linked =
                world.v09.is_some() && shard_rt.ipc.is_some() && shard_rt.peer_connected;
            let state_key = (peers.len(), world.clock.day, season_id, caves_linked);
            if last_beacon_state != Some(state_key) {
                beacon.set_info(build_lan_beacon_info(
                    cli,
                    local_port,
                    scenario_name,
                    &world,
                    peers.len(),
                    caves_linked,
                ));
                last_beacon_state = Some(state_key);
            }
            if let Err(err) = beacon.poll_and_respond() {
                log::warn!("LAN beacon poll error: {err}");
            }
        }
        for completion in save_writer.drain_completions() {
            if let Some((save_tick, req_ids)) = shard_rt.pending_peer_save_ack.take() {
                if completion.server_tick == save_tick {
                    persist_wal_logged(cli.save_dir.as_deref(), &world, "peer_save_completion");
                    for &req_id in &req_ids {
                        shard_rt.record_completed_peer_save(
                            req_id,
                            completion.saved_ok,
                            completion.server_tick,
                            completion.world_digest,
                        );
                    }
                    if let Some(ipc) = shard_rt.ipc.as_ref() {
                        for req_id in req_ids {
                            log_ipc_err(
                                ipc.send_peer(&ShardIpcMessage::PeerSaveAck {
                                    request_id: req_id,
                                    saved_ok: completion.saved_ok,
                                    server_tick: completion.server_tick,
                                    world_digest: completion.world_digest,
                                }),
                                "PeerSaveAck",
                            );
                        }
                    }
                } else {
                    shard_rt.pending_peer_save_ack = Some((save_tick, req_ids));
                }
            }
            if !completion.saved_ok {
                let reason = completion.error.as_deref().unwrap_or("unknown error");
                log::error!("Day-1 save request failed at tick {}: {reason}", completion.server_tick);
            } else {
                persist_wal_logged(cli.save_dir.as_deref(), &world, "local_save_completion");
            }
            let ready_to_ack = if let Some(entry) = pending_save_completions.get_mut(&completion.server_tick) {
                entry.local_done = Some((completion.saved_ok, completion.world_digest));
                !entry.requires_peer || entry.peer_done.is_some()
            } else {
                false
            };
            if ready_to_ack {
                if let Some(entry) = pending_save_completions.remove(&completion.server_tick) {
                    let (local_ok, digest) = entry.local_done.unwrap_or((false, world.survival_digest()));
                    let peer_ok = if entry.requires_peer {
                        entry.peer_done.unwrap_or(false)
                    } else {
                        true
                    };
                    let ack = SaveAck {
                        server_tick: completion.server_tick as u32,
                        saved_ok: local_ok && peer_ok,
                        world_digest: digest,
                    };
                    send_day1_save_ack(&mut server, &mut peers, &entry.requests, ack);
                }
            }
        }

        // Enforce bounded timeout fallback for coordinated dual-shard saves if peer fails/disconnects.
        let mut timed_out_saves = Vec::new();
        for (&save_tick, entry) in &mut pending_save_completions {
            if entry.requires_peer
                && entry.peer_done.is_none()
                && entry.started_at.elapsed() >= SHARD_PEER_SAVE_TIMEOUT
            {
                log::warn!(
                    "coordinated dual-shard save at tick {save_tick} timed out waiting for PeerSaveAck"
                );
                entry.peer_done = Some(false);
                if let Some(rid) = entry.peer_req_id {
                    shard_rt.in_flight_peer_save_reqs.remove(&rid);
                }
                shard_rt.peer_save_ack_ok = false;
                if entry.local_done.is_some() {
                    timed_out_saves.push(save_tick);
                }
            }
        }
        for save_tick in timed_out_saves {
            if let Some(entry) = pending_save_completions.remove(&save_tick) {
                let (_, digest) = entry.local_done.unwrap_or((false, world.survival_digest()));
                let ack = SaveAck {
                    server_tick: save_tick as u32,
                    saved_ok: false,
                    world_digest: digest,
                };
                send_day1_save_ack(&mut server, &mut peers, &entry.requests, ack);
            }
        }

        // Poll & drive Stage 5 (`v0.9`) dual-shard IPC even when 0 clients are attached.
        if shard_rt.ipc.is_some() {
            let now = Instant::now();
            let my_digest = world.survival_digest();
            let my_shard_id = world.v09.as_ref().map_or(0, |v| v.shard_id);
            let my_shard_kind = world
                .v09
                .as_ref()
                .map_or(0, |v| opendst_sim::caves::shard_kind_code(v.shard_kind));
            if let Some(ipc) = shard_rt.ipc.as_mut() {
                if ipc.role == ShardRole::Caves
                    && (!shard_rt.peer_connected
                        || ipc.last_hello_sent.elapsed() >= Duration::from_millis(500))
                {
                    if ipc.last_hello_sent.elapsed() >= Duration::from_millis(40) {
                        log_ipc_err(
                            ipc.send_peer(&ShardIpcMessage::Hello {
                                shard_id: my_shard_id,
                                shard_kind: my_shard_kind,
                                serve_port: shard_rt.local_serve_port,
                                world_digest: my_digest,
                            }),
                            "Hello",
                        );
                        ipc.last_hello_sent = now;
                    }
                }
                if shard_rt.peer_connected
                    && (ipc.last_sent_digest != my_digest
                        || ipc.last_digest_sent.elapsed() >= Duration::from_millis(250))
                {
                    log_ipc_err(
                        ipc.send_peer(&ShardIpcMessage::DigestSync {
                            shard_id: my_shard_id,
                            tick: world.tick,
                            world_digest: my_digest,
                        }),
                        "DigestSync",
                    );
                    ipc.last_sent_digest = my_digest;
                    ipc.last_digest_sent = now;
                }
            }

            // Drive boot WAL reconciliation queries once peer IPC is connected.
            if shard_rt.peer_connected {
                for (&tid, (rec, last_sent)) in &mut shard_rt.pending_wal_reconcile {
                    if last_sent.elapsed() >= Duration::from_millis(80) {
                        if let Some(ipc) = shard_rt.ipc.as_ref() {
                            log_ipc_err(
                                ipc.send_peer(&ShardIpcMessage::WalReconcileQuery {
                                    transfer_id: tid,
                                    player_id: rec.player_id,
                                    migration_epoch: rec.migration_epoch,
                                }),
                                "WalReconcileQuery",
                            );
                        }
                        *last_sent = now;
                    }
                }
            }

            // Retransmit pending TransferCommitAck until confirmed or bounded TTL expiry.
            let mut expired_commit_acks = Vec::new();
            for (&tid, ack) in &mut shard_rt.pending_commit_acks {
                if ack.started_at.elapsed() >= SHARD_COMMIT_ACK_TTL {
                    expired_commit_acks.push(tid);
                } else if ack.last_sent.elapsed() >= Duration::from_millis(120) {
                    if let Some(ipc) = shard_rt.ipc.as_ref() {
                        log_ipc_err(
                            ipc.send_peer(&ShardIpcMessage::TransferCommitAck {
                                transfer_id: tid,
                                player_id: ack.player_id,
                                migration_epoch: ack.migration_epoch,
                                world_digest: ack.world_digest,
                            }),
                            "TransferCommitAck retry",
                        );
                    }
                    ack.last_sent = now;
                }
            }
            for tid in expired_commit_acks {
                shard_rt.pending_commit_acks.remove(&tid);
            }

            // Expire old committed_inbound entries past bounded retention TTL.
            shard_rt
                .committed_inbound
                .retain(|_, rec| rec.committed_at.elapsed() < SHARD_COMMITTED_INBOUND_TTL);

            // Evict stale uncommitted staging_inbound entries past bounded 30s TTL so staged slots cannot leak.
            let expired_staging: Vec<u64> = shard_rt
                .staging_inbound
                .iter()
                .filter_map(|(&tid, (_, staged_at))| {
                    (staged_at.elapsed() >= SHARD_STAGING_INBOUND_TTL).then_some(tid)
                })
                .collect();
            for tid in expired_staging {
                if let Some((staged, _)) = shard_rt.staging_inbound.remove(&tid) {
                    world.v09_record_wal(ShardWalRecord {
                        transfer_id: tid,
                        player_id: staged.player_id,
                        migration_epoch: staged.migration_epoch,
                        source_shard: opendst_sim::caves::shard_kind_code(staged.source_shard) as u16,
                        target_shard: my_shard_id,
                        state: ShardWalState::RolledBack,
                        item_conservation_hash: staged.item_conservation_hash.to_hex(),
                        tick: world.tick,
                        payload: None,
                    });
                    persist_wal_logged(cli.save_dir.as_deref(), &world, "staging_ttl_eviction");
                }
            }

            // Retransmit all in-flight PeerSaveRequest entries if needed.
            for (&req_id, last_sent) in &mut shard_rt.in_flight_peer_save_reqs {
                if last_sent.elapsed() >= Duration::from_millis(120) {
                    if let Some(ipc) = shard_rt.ipc.as_ref() {
                        log_ipc_err(
                            ipc.send_peer(&ShardIpcMessage::PeerSaveRequest {
                                request_id: req_id,
                            }),
                            "PeerSaveRequest retry",
                        );
                    }
                    *last_sent = now;
                }
            }

            // Retransmit pending TransferPrepare, timeout-rollback cleanly, and expire stale CommittedOut entries.
            let mut timed_out_transfers = Vec::new();
            let mut expired_committed_outbound = Vec::new();
            for (&tid, ob) in &mut shard_rt.outbound {
                if !ob.prepared_ok {
                    if ob.started_at.elapsed() >= Duration::from_secs(3) {
                        timed_out_transfers.push(tid);
                    } else if ob.last_prepare_sent.elapsed() >= Duration::from_millis(100) {
                        if let Some(ipc) = shard_rt.ipc.as_ref() {
                            log_ipc_err(
                                ipc.send_peer(&ShardIpcMessage::TransferPrepare {
                                    transfer_id: tid,
                                    payload: ob.payload.clone(),
                                }),
                                "TransferPrepare retry",
                            );
                        }
                        ob.last_prepare_sent = now;
                    }
                } else if ob
                    .prepared_at
                    .is_some_and(|t| t.elapsed() >= SHARD_OUTBOUND_COMMITTED_TTL)
                {
                    expired_committed_outbound.push(tid);
                } else if let Some(redir) = ob.redirect {
                    if ob.last_redirect_sent.elapsed() >= Duration::from_millis(200) {
                        if let Some(peer) = peers.get_mut(&ob.peer_id) {
                            if let Ok(pkt) = encode_packet(
                                PacketKind::ShardRedirect,
                                tid as u16,
                                world.tick as u32,
                                &redir.encode(),
                            ) {
                                let _ = queue_live_packet(
                                    &mut server,
                                    ob.peer_id,
                                    peer,
                                    pkt,
                                    DeliveryMode::ReliableOrdered,
                                    world.tick as u32,
                                );
                            }
                        }
                        ob.last_redirect_sent = now;
                    }
                }
            }
            for tid in expired_committed_outbound {
                shard_rt.outbound.remove(&tid);
            }
            for tid in timed_out_transfers {
                if let Some(ob) = shard_rt.outbound.remove(&tid) {
                    if let Some(ipc) = shard_rt.ipc.as_ref() {
                        log_ipc_err(
                            ipc.send_peer(&ShardIpcMessage::TransferRollback {
                                transfer_id: tid,
                                reason: "source prepare timeout".into(),
                            }),
                            "TransferRollback on source prepare timeout",
                        );
                    }
                    if let Err(err) = world.v09_rollback_pending_out_player(
                        ob.payload.player_id,
                        Some(&ob.payload),
                    ) {
                        log::error!("timeout rollback failed for transfer {tid}: {err}");
                    }
                    world.v09_record_wal(ShardWalRecord {
                        transfer_id: tid,
                        player_id: ob.payload.player_id,
                        migration_epoch: ob.payload.migration_epoch,
                        source_shard: my_shard_id,
                        target_shard: opendst_sim::caves::shard_kind_code(ob.payload.target_shard) as u16,
                        state: ShardWalState::RolledBack,
                        item_conservation_hash: ob.payload.item_conservation_hash.to_hex(),
                        tick: world.tick,
                        payload: None,
                    });
                    persist_wal_logged(cli.save_dir.as_deref(), &world, "transfer_timeout_rollback");
                }
            }

            let incoming = shard_rt
                .ipc
                .as_mut()
                .map(ShardIpcLink::poll)
                .unwrap_or_default();
            for (src_addr, msg) in incoming {
                match msg {
                    ShardIpcMessage::Hello { world_digest, .. } => {
                        // Peer addr is already pinned inside ShardIpcLink::poll (never overwrite).
                        if let Some(ipc) = shard_rt.ipc.as_ref() {
                            log_ipc_err(
                                ipc.send_to(
                                    src_addr,
                                    &ShardIpcMessage::HelloAck {
                                        shard_id: my_shard_id,
                                        shard_kind: my_shard_kind,
                                        serve_port: shard_rt.local_serve_port,
                                        world_digest: my_digest,
                                    },
                                ),
                                "HelloAck",
                            );
                        }
                        shard_rt.peer_connected = true;
                        shard_rt.peer_world_digest = world_digest;
                    }
                    ShardIpcMessage::HelloAck { world_digest, .. } => {
                        shard_rt.peer_connected = true;
                        shard_rt.peer_world_digest = world_digest;
                    }
                    ShardIpcMessage::DigestSync { world_digest, .. } => {
                        shard_rt.peer_connected = true;
                        shard_rt.peer_world_digest = world_digest;
                    }
                    ShardIpcMessage::TransferPrepare { transfer_id, payload } => {
                        let local_shard_kind = world.v09.as_ref().map(|v| v.shard_kind);
                        let accepted = if shard_rt.staging_inbound.contains_key(&transfer_id)
                            || shard_rt.committed_inbound.contains_key(&transfer_id)
                        {
                            Ok(())
                        } else if local_shard_kind != Some(payload.target_shard) {
                            Err(format!(
                                "target_shard mismatch: payload targets {:?} but local is {:?}",
                                payload.target_shard, local_shard_kind
                            ))
                        } else if payload.one_time_ticket == 0 {
                            Err("one_time_ticket must be non-zero".into())
                        } else if let Err(e) = payload.verify_item_conservation() {
                            Err(format!("conservation failed: {e}"))
                        } else if let Some(player_slot) = v09_player_id_to_slot(payload.player_id) {
                            let already_active =
                                world.players.iter().any(|p| p.player_slot == player_slot);
                            let last_epoch = world
                                .v09
                                .as_ref()
                                .and_then(|v| v.migration_epoch_by_player.get(&payload.player_id).copied())
                                .unwrap_or(0);
                            if already_active {
                                Err("player already active on target shard".into())
                            } else if payload.migration_epoch <= last_epoch {
                                Err(format!(
                                    "stale epoch {} <= {last_epoch}",
                                    payload.migration_epoch
                                ))
                            } else {
                                world.v09_record_wal(ShardWalRecord {
                                    transfer_id,
                                    player_id: payload.player_id,
                                    migration_epoch: payload.migration_epoch,
                                    source_shard: opendst_sim::caves::shard_kind_code(
                                        payload.source_shard,
                                    ) as u16,
                                    target_shard: my_shard_id,
                                    state: ShardWalState::Staging,
                                    item_conservation_hash: payload
                                        .item_conservation_hash
                                        .to_hex(),
                                    tick: world.tick,
                                    payload: Some(payload.clone()),
                                });
                                persist_wal_logged(cli.save_dir.as_deref(), &world, "transfer_prepare_staging");
                                shard_rt.staging_inbound.insert(transfer_id, (payload, Instant::now()));
                                Ok(())
                            }
                        } else {
                            Err(format!("invalid player_id {}", payload.player_id))
                        };
                        if let Some(ipc) = shard_rt.ipc.as_ref() {
                            log_ipc_err(
                                ipc.send_to(
                                    src_addr,
                                    &ShardIpcMessage::TransferPrepared {
                                        transfer_id,
                                        accepted: accepted.is_ok(),
                                        reason: accepted.err(),
                                    },
                                ),
                                "TransferPrepared",
                            );
                        }
                    }
                    ShardIpcMessage::TransferPrepared {
                        transfer_id,
                        accepted,
                        reason,
                    } => {
                        if accepted {
                            if let Some(ob) = shard_rt.outbound.get_mut(&transfer_id) {
                                if !ob.prepared_ok {
                                    let target_shard_id =
                                        opendst_sim::caves::shard_kind_code(ob.payload.target_shard)
                                            as u16;
                                    world.v09_remove_migrated_player(
                                        ob.payload.player_id,
                                        target_shard_id,
                                    );
                                    if let Some(departed_slot) = v09_player_id_to_slot(ob.payload.player_id) {
                                        commands.retain(|&(_, pslot, _, _)| pslot != departed_slot);
                                    }
                                    world.v09_record_wal(ShardWalRecord {
                                        transfer_id,
                                        player_id: ob.payload.player_id,
                                        migration_epoch: ob.payload.migration_epoch,
                                        source_shard: my_shard_id,
                                        target_shard: target_shard_id,
                                        state: ShardWalState::CommittedOut,
                                        item_conservation_hash: ob
                                            .payload
                                            .item_conservation_hash
                                            .to_hex(),
                                        tick: world.tick,
                                        payload: None,
                                    });
                                    persist_wal_logged(cli.save_dir.as_deref(), &world, "transfer_committed_out");
                                    let Some(target_addr) = shard_rt.peer_public_addr else {
                                        log::error!("missing IPv4 --peer-shard for transfer {transfer_id}");
                                        continue;
                                    };
                                    let IpAddr::V4(v4) = target_addr.ip() else {
                                        log::error!("non-IPv4 --peer-shard rejected for transfer {transfer_id}");
                                        continue;
                                    };
                                    let target_ip = v4.octets();
                                    let mut hash_bytes = [0u8; 16];
                                    hash_bytes[..8]
                                        .copy_from_slice(&ob.payload.item_conservation_hash.lo.to_le_bytes());
                                    hash_bytes[8..]
                                        .copy_from_slice(&ob.payload.item_conservation_hash.hi.to_le_bytes());
                                    let redir = ShardRedirect {
                                        target_ip,
                                        target_port: target_addr.port(),
                                        target_shard_id,
                                        target_shard_kind: target_shard_id as u8,
                                        target_portal_id: ob.payload.target_portal_id,
                                        player_id: ob.payload.player_id,
                                        transfer_id,
                                        migration_epoch: ob.payload.migration_epoch,
                                        one_time_ticket: ob.payload.one_time_ticket,
                                        item_conservation_hash: hash_bytes,
                                    };
                                    let now_ok = Instant::now();
                                    ob.prepared_ok = true;
                                    ob.prepared_at = Some(now_ok);
                                    ob.redirect = Some(redir);
                                    ob.last_redirect_sent = now_ok;
                                    if let Some(peer) = peers.get_mut(&ob.peer_id) {
                                        if let Ok(pkt) = encode_packet(
                                            PacketKind::ShardRedirect,
                                            transfer_id as u16,
                                            world.tick as u32,
                                            &redir.encode(),
                                        ) {
                                            let _ = queue_live_packet(
                                                &mut server,
                                                ob.peer_id,
                                                peer,
                                                pkt,
                                                DeliveryMode::ReliableOrdered,
                                                world.tick as u32,
                                            );
                                        }
                                    }
                                }
                            }
                        } else if let Some(ob) = shard_rt.outbound.remove(&transfer_id) {
                            log::warn!(
                                "shard transfer {transfer_id} rejected by target: {:?}",
                                reason
                            );
                            if let Err(err) = world.v09_rollback_pending_out_player(
                                ob.payload.player_id,
                                Some(&ob.payload),
                            ) {
                                log::error!("rejection rollback failed for transfer {transfer_id}: {err}");
                            }
                            world.v09_record_wal(ShardWalRecord {
                                transfer_id,
                                player_id: ob.payload.player_id,
                                migration_epoch: ob.payload.migration_epoch,
                                source_shard: my_shard_id,
                                target_shard: opendst_sim::caves::shard_kind_code(
                                    ob.payload.target_shard,
                                ) as u16,
                                state: ShardWalState::RolledBack,
                                item_conservation_hash: ob
                                    .payload
                                    .item_conservation_hash
                                    .to_hex(),
                                tick: world.tick,
                                payload: None,
                            });
                            persist_wal_logged(cli.save_dir.as_deref(), &world, "transfer_rejected_rollback");
                        }
                    }
                    ShardIpcMessage::TransferCommitAck {
                        transfer_id,
                        player_id,
                        migration_epoch,
                        world_digest,
                    } => {
                        shard_rt.peer_world_digest = world_digest;
                        if let Some(v09) = world.v09.as_mut() {
                            v09.migration_epoch_by_player
                                .entry(player_id)
                                .and_modify(|e| *e = (*e).max(migration_epoch))
                                .or_insert(migration_epoch);
                        }
                        if let Some(ob) = shard_rt.outbound.remove(&transfer_id) {
                            peers.remove(&ob.peer_id);
                            let _ = server.disconnect(ob.peer_id);
                        }
                        if let Some(ipc) = shard_rt.ipc.as_ref() {
                            log_ipc_err(
                                ipc.send_to(
                                    src_addr,
                                    &ShardIpcMessage::TransferCommitConfirmed { transfer_id },
                                ),
                                "TransferCommitConfirmed",
                            );
                        }
                    }
                    ShardIpcMessage::TransferCommitConfirmed { transfer_id } => {
                        shard_rt.pending_commit_acks.remove(&transfer_id);
                    }
                    ShardIpcMessage::TransferRollback { transfer_id, reason } => {
                        if let Some((staged, _)) = shard_rt.staging_inbound.remove(&transfer_id) {
                            world.v09_record_wal(ShardWalRecord {
                                transfer_id,
                                player_id: staged.player_id,
                                migration_epoch: staged.migration_epoch,
                                source_shard: opendst_sim::caves::shard_kind_code(
                                    staged.source_shard,
                                ) as u16,
                                target_shard: my_shard_id,
                                state: ShardWalState::RolledBack,
                                item_conservation_hash: staged.item_conservation_hash.to_hex(),
                                tick: world.tick,
                                payload: None,
                            });
                            persist_wal_logged(cli.save_dir.as_deref(), &world, "staging_rollback");
                        }
                        let already_committed_out = world.v09.as_ref().is_some_and(|v| {
                            v.wal_entries.iter().any(|r| {
                                r.transfer_id == transfer_id
                                    && r.state == ShardWalState::CommittedOut
                            })
                        });
                        if let Some(ob) = shard_rt.outbound.get(&transfer_id) {
                            if ob.prepared_ok || already_committed_out {
                                log::warn!(
                                    "ignoring late TransferRollback for transfer_id={transfer_id} after CommittedOut (reason={reason:?})"
                                );
                                continue;
                            }
                        } else if already_committed_out {
                            log::warn!(
                                "ignoring late TransferRollback for already CommittedOut transfer_id={transfer_id} (reason={reason:?})"
                            );
                            continue;
                        }
                        if let Some(ob) = shard_rt.outbound.remove(&transfer_id) {
                            if let Err(err) = world.v09_rollback_pending_out_player(
                                ob.payload.player_id,
                                Some(&ob.payload),
                            ) {
                                log::error!("TransferRollback failed for transfer_id={transfer_id}: {err}");
                            }
                            world.v09_record_wal(ShardWalRecord {
                                transfer_id,
                                player_id: ob.payload.player_id,
                                migration_epoch: ob.payload.migration_epoch,
                                source_shard: my_shard_id,
                                target_shard: opendst_sim::caves::shard_kind_code(
                                    ob.payload.target_shard,
                                ) as u16,
                                state: ShardWalState::RolledBack,
                                item_conservation_hash: ob
                                    .payload
                                    .item_conservation_hash
                                    .to_hex(),
                                tick: world.tick,
                                payload: None,
                            });
                            persist_wal_logged(cli.save_dir.as_deref(), &world, "transfer_rollback");
                        }
                    }
                    ShardIpcMessage::WalReconcileQuery {
                        transfer_id,
                        player_id,
                        migration_epoch,
                    } => {
                        let wal_committed_in = world.v09.as_ref().is_some_and(|v| {
                            v.wal_entries.iter().any(|r| {
                                r.transfer_id == transfer_id
                                    && r.state == ShardWalState::CommittedIn
                            })
                        });
                        let active_at_epoch = v09_player_id_to_slot(player_id).is_some_and(|slot| {
                            world.players.iter().any(|p| p.player_slot == slot)
                                && world
                                    .v09
                                    .as_ref()
                                    .and_then(|v| v.migration_epoch_by_player.get(&player_id).copied())
                                    .unwrap_or(0)
                                    >= migration_epoch
                        });
                        let committed_in = wal_committed_in
                            || shard_rt.committed_inbound.contains_key(&transfer_id)
                            || active_at_epoch;
                        if !committed_in {
                            // Purge any uncommitted Staging entry so a late client cannot promote it
                            // after source rolls back!
                            if let Some((staged, _)) = shard_rt.staging_inbound.remove(&transfer_id) {
                                world.v09_record_wal(ShardWalRecord {
                                    transfer_id,
                                    player_id: staged.player_id,
                                    migration_epoch: staged.migration_epoch,
                                    source_shard: opendst_sim::caves::shard_kind_code(
                                        staged.source_shard,
                                    ) as u16,
                                    target_shard: my_shard_id,
                                    state: ShardWalState::RolledBack,
                                    item_conservation_hash: staged
                                        .item_conservation_hash
                                        .to_hex(),
                                    tick: world.tick,
                                    payload: None,
                                });
                                persist_wal_logged(
                                    cli.save_dir.as_deref(),
                                    &world,
                                    "wal_reconcile_purge_staging",
                                );
                            }
                        }
                        if let Some(ipc) = shard_rt.ipc.as_ref() {
                            log_ipc_err(
                                ipc.send_to(
                                    src_addr,
                                    &ShardIpcMessage::WalReconcileReply {
                                        transfer_id,
                                        committed_in,
                                    },
                                ),
                                "WalReconcileReply",
                            );
                        }
                    }
                    ShardIpcMessage::WalReconcileReply {
                        transfer_id,
                        committed_in,
                    } => {
                        if let Some((rec, _)) = shard_rt.pending_wal_reconcile.remove(&transfer_id) {
                            if committed_in {
                                if let Some(v09) = world.v09.as_mut() {
                                    v09.migration_epoch_by_player
                                        .entry(rec.player_id)
                                        .and_modify(|e| *e = (*e).max(rec.migration_epoch))
                                        .or_insert(rec.migration_epoch);
                                }
                                world.v09_remove_migrated_player(rec.player_id, rec.target_shard);
                                if let Some(slot) = v09_player_id_to_slot(rec.player_id) {
                                    commands.retain(|&(_, pslot, _, _)| pslot != slot);
                                }
                                world.v09_record_wal(ShardWalRecord {
                                    transfer_id: rec.transfer_id,
                                    player_id: rec.player_id,
                                    migration_epoch: rec.migration_epoch,
                                    source_shard: rec.source_shard,
                                    target_shard: rec.target_shard,
                                    state: ShardWalState::CommittedOut,
                                    item_conservation_hash: rec.item_conservation_hash,
                                    tick: world.tick,
                                    payload: None,
                                });
                            } else {
                                if let Err(err) = world.v09_rollback_pending_out_player(
                                    rec.player_id,
                                    rec.payload.as_ref(),
                                ) {
                                    log::error!(
                                        "WAL reconcile rollback failed for transfer_id={transfer_id}: {err}"
                                    );
                                }
                                world.v09_record_wal(ShardWalRecord {
                                    transfer_id: rec.transfer_id,
                                    player_id: rec.player_id,
                                    migration_epoch: rec.migration_epoch,
                                    source_shard: rec.source_shard,
                                    target_shard: rec.target_shard,
                                    state: ShardWalState::RolledBack,
                                    item_conservation_hash: rec.item_conservation_hash,
                                    tick: world.tick,
                                    payload: None,
                                });
                            }
                            if let Some(dir) = cli.save_dir.as_deref() {
                                persist_wal_logged(Some(dir), &world, "wal_reconcile_reply");
                                if let Err(err) =
                                    save_writer.write_sync(day1_save_path(dir), &world)
                                {
                                    log::error!(
                                        "WAL reconcile atomic save failed for transfer_id={transfer_id}: {err}"
                                    );
                                }
                            }
                        }
                    }
                    ShardIpcMessage::PeerSaveRequest { request_id } => {
                        if let Some((saved_ok, server_tick, digest)) =
                            shard_rt.lookup_completed_peer_save(request_id)
                        {
                            if let Some(ipc) = shard_rt.ipc.as_ref() {
                                log_ipc_err(
                                    ipc.send_to(
                                        src_addr,
                                        &ShardIpcMessage::PeerSaveAck {
                                            request_id,
                                            saved_ok,
                                            server_tick,
                                            world_digest: digest,
                                        },
                                    ),
                                    "PeerSaveAck cached duplicate",
                                );
                            }
                            continue;
                        }
                        if let Some(save_dir) = cli.save_dir.as_deref() {
                            if let Some((_, ref mut req_ids)) = shard_rt.pending_peer_save_ack {
                                if !req_ids.contains(&request_id) {
                                    req_ids.push(request_id);
                                }
                            } else {
                                persist_wal_logged(Some(save_dir), &world, "peer_save_request");
                                match save_writer.enqueue(day1_save_path(save_dir), &world) {
                                    Ok(()) => {
                                        shard_rt.pending_peer_save_ack =
                                            Some((world.tick, vec![request_id]));
                                    }
                                    Err(err) => {
                                        log::error!("peer save enqueue failed: {err}");
                                        if let Some(ipc) = shard_rt.ipc.as_ref() {
                                            log_ipc_err(
                                                ipc.send_to(
                                                    src_addr,
                                                    &ShardIpcMessage::PeerSaveAck {
                                                        request_id,
                                                        saved_ok: false,
                                                        server_tick: world.tick,
                                                        world_digest: my_digest,
                                                    },
                                                ),
                                                "PeerSaveAck enqueue err",
                                            );
                                        }
                                    }
                                }
                            }
                        } else if let Some(ipc) = shard_rt.ipc.as_ref() {
                            log_ipc_err(
                                ipc.send_to(
                                    src_addr,
                                    &ShardIpcMessage::PeerSaveAck {
                                        request_id,
                                        saved_ok: false,
                                        server_tick: world.tick,
                                        world_digest: my_digest,
                                    },
                                ),
                                "PeerSaveAck no save_dir",
                            );
                        }
                    }
                    ShardIpcMessage::PeerSaveAck {
                        request_id,
                        saved_ok,
                        world_digest,
                        ..
                    } => {
                        shard_rt.in_flight_peer_save_reqs.remove(&request_id);
                        shard_rt.peer_save_ack_ok = saved_ok;
                        shard_rt.peer_world_digest = world_digest;
                        for (&pid, peer) in &mut peers {
                            if let Some(cave) =
                                day1_cave_status_snapshot(&world, peer.player_slot, &shard_rt)
                            {
                                if let Ok(pkt) = encode_packet(
                                    PacketKind::CaveStatusSnapshot,
                                    world.tick as u16,
                                    world.tick as u32,
                                    &cave.encode(),
                                ) {
                                    let _ = queue_live_packet(
                                        &mut server,
                                        pid,
                                        peer,
                                        pkt,
                                        DeliveryMode::ReliableOrdered,
                                        world.tick as u32,
                                    );
                                }
                            }
                        }
                        let mut ready_ticks = Vec::new();
                        for (&save_tick, entry) in &mut pending_save_completions {
                            if entry.peer_req_id == Some(request_id) {
                                entry.peer_done = Some(saved_ok);
                                if entry.local_done.is_some() {
                                    ready_ticks.push(save_tick);
                                }
                            }
                        }
                        for save_tick in ready_ticks {
                            if let Some(entry) = pending_save_completions.remove(&save_tick) {
                                let (local_ok, digest) =
                                    entry.local_done.unwrap_or((false, world.survival_digest()));
                                let ack = SaveAck {
                                    server_tick: save_tick as u32,
                                    saved_ok: local_ok && saved_ok,
                                    world_digest: digest,
                                };
                                send_day1_save_ack(&mut server, &mut peers, &entry.requests, ack);
                            }
                        }
                    }
                }
            }
        }
        if stop_flag
            .as_ref()
            .is_some_and(|f| f.load(std::sync::atomic::Ordering::Relaxed))
            && pending_save_completions.is_empty()
            && shard_rt.pending_peer_save_ack.is_none()
        {
            return Ok(());
        }
        if cli.max_ticks.is_some_and(|limit| world.tick >= limit)
            && pending_save_completions.is_empty()
            && shard_rt.pending_peer_save_ack.is_none()
        {
            log::info!("Day-1 live server stopped at tick {}", world.tick);
            return Ok(());
        }
        let events = server.poll_events().map_err(|error| error.to_string())?;
        let mut disconnect = Vec::new();
        for event in events {
            match event {
                TransportEvent::Disconnected(peer_id) => {
                    if peers.remove(&peer_id).is_some() {
                        next_tick = Instant::now() + LIVE_TICK_INTERVAL;
                    }
                }
                TransportEvent::Connected(_) => {}
                TransportEvent::Message { peer: peer_id, payload } => {
                    let decoded = match decode_packet(&payload) {
                        Ok(decoded) => decoded,
                        Err(error) => {
                            log::debug!("discarding malformed UDP packet from {peer_id:?}: {error}");
                            if !peers.contains_key(&peer_id) {
                                let _ = server.disconnect(peer_id);
                            }
                            continue;
                        }
                    };
                    let (header, body) = decoded;
                    if header.kind == PacketKind::ClientShardJoin {
                        let Ok(join) = ClientShardJoin::decode(body) else {
                            let _ = server.disconnect(peer_id);
                            continue;
                        };
                        let my_shard_id = world.v09.as_ref().map_or(0, |v| v.shard_id);
                        let my_shard_kind = world
                            .v09
                            .as_ref()
                            .map_or(0, |v| opendst_sim::caves::shard_kind_code(v.shard_kind));
                        // Idempotent re-ack if client retries ClientShardJoin after promotion,
                        // including across a brand-new ephemeral UDP port (`peer_id`), validated by
                        // (transfer_id, player_id, migration_epoch, one_time_ticket).
                        if let Some(prev) = shard_rt.committed_inbound.get_mut(&join.transfer_id) {
                            let creds_ok = prev.ack.player_id == join.player_id
                                && prev.ack.migration_epoch == join.migration_epoch
                                && prev.one_time_ticket == join.one_time_ticket;
                            if !creds_ok {
                                let rej = ShardTransferAck {
                                    accepted: false,
                                    shard_id: my_shard_id,
                                    shard_kind: my_shard_kind,
                                    player_slot: 0,
                                    player_id: join.player_id,
                                    transfer_id: join.transfer_id,
                                    migration_epoch: join.migration_epoch,
                                    item_conservation_hash: [0u8; 16],
                                    world_digest: world.survival_digest(),
                                };
                                if let Ok(pkt) = encode_packet(
                                    PacketKind::ShardTransferAck,
                                    header.seq,
                                    world.tick as u32,
                                    &rej.encode(),
                                ) {
                                    let _ = server.send(peer_id, DeliveryMode::ReliableOrdered, &pkt);
                                }
                                let _ = server.disconnect(peer_id);
                                continue;
                            }
                            let prev_ack = prev.ack;
                            if let Some(peer) = peers.get_mut(&peer_id) {
                                peer.last_seen = Instant::now();
                                if let Ok(pkt) = encode_packet(
                                    PacketKind::ShardTransferAck,
                                    header.seq,
                                    world.tick as u32,
                                    &prev_ack.encode(),
                                ) {
                                    let _ = queue_live_packet(
                                        &mut server,
                                        peer_id,
                                        peer,
                                        pkt,
                                        DeliveryMode::ReliableOrdered,
                                        world.tick as u32,
                                    );
                                }
                            } else {
                                let old_peer_id = prev.peer_id;
                                prev.peer_id = peer_id;
                                if old_peer_id != peer_id {
                                    peers.remove(&old_peer_id);
                                    let _ = server.disconnect(old_peer_id);
                                }
                                let mut peer = new_live_peer(prev_ack.player_slot);
                                let was_empty = peers.is_empty();
                                server.mark_peer_authenticated(peer_id);
                                if let Ok(pkt) = encode_packet(
                                    PacketKind::ShardTransferAck,
                                    header.seq,
                                    world.tick as u32,
                                    &prev_ack.encode(),
                                ) {
                                    let _ = queue_live_packet(
                                        &mut server,
                                        peer_id,
                                        &mut peer,
                                        pkt,
                                        DeliveryMode::ReliableOrdered,
                                        world.tick as u32,
                                    );
                                }
                                let _ = send_day1_welcome(
                                    &mut server,
                                    peer_id,
                                    &mut peer,
                                    &world,
                                    &shard_rt,
                                );
                                peers.insert(peer_id, peer);
                                if was_empty {
                                    next_tick = Instant::now() + LIVE_TICK_INTERVAL;
                                }
                            }
                            continue;
                        }
                        let valid_staged = shard_rt.staging_inbound.get(&join.transfer_id).is_some_and(
                            |(p, _)| {
                                p.player_id == join.player_id
                                    && p.migration_epoch == join.migration_epoch
                                    && p.one_time_ticket == join.one_time_ticket
                            },
                        );
                        if !valid_staged {
                            let rej = ShardTransferAck {
                                accepted: false,
                                shard_id: my_shard_id,
                                shard_kind: my_shard_kind,
                                player_slot: 0,
                                player_id: join.player_id,
                                transfer_id: join.transfer_id,
                                migration_epoch: join.migration_epoch,
                                item_conservation_hash: [0u8; 16],
                                world_digest: world.survival_digest(),
                            };
                            if let Ok(pkt) = encode_packet(
                                PacketKind::ShardTransferAck,
                                header.seq,
                                world.tick as u32,
                                &rej.encode(),
                            ) {
                                let _ = server.send(peer_id, DeliveryMode::ReliableOrdered, &pkt);
                            }
                            let _ = server.disconnect(peer_id);
                            continue;
                        }
                        let (payload, _) = shard_rt
                            .staging_inbound
                            .remove(&join.transfer_id)
                            .expect("validated above");
                        match world.v09_import_player_migration_payload(
                            &payload,
                            payload.target_portal_id,
                        ) {
                            Ok(slot) => {
                                commands.retain(|&(_, pslot, _, _)| pslot != slot);
                                if let Some(v09) = world.v09.as_mut() {
                                    v09.pending_portal_requests.retain(|&(s, _)| s != slot);
                                }
                                world.v09_record_wal(ShardWalRecord {
                                    transfer_id: join.transfer_id,
                                    player_id: payload.player_id,
                                    migration_epoch: payload.migration_epoch,
                                    source_shard: opendst_sim::caves::shard_kind_code(
                                        payload.source_shard,
                                    ) as u16,
                                    target_shard: my_shard_id,
                                    state: ShardWalState::CommittedIn,
                                    item_conservation_hash: payload
                                        .item_conservation_hash
                                        .to_hex(),
                                    tick: world.tick,
                                    payload: None,
                                });
                                persist_wal_logged(cli.save_dir.as_deref(), &world, "transfer_committed_in");
                                if let Some(dir) = cli.save_dir.as_deref() {
                                    if let Err(err) =
                                        save_writer.write_sync(day1_save_path(dir), &world)
                                    {
                                        log::error!("durable CommittedIn atomic save failed: {err}");
                                    }
                                }
                                let mut hash_bytes = [0u8; 16];
                                hash_bytes[..8].copy_from_slice(
                                    &payload.item_conservation_hash.lo.to_le_bytes(),
                                );
                                hash_bytes[8..].copy_from_slice(
                                    &payload.item_conservation_hash.hi.to_le_bytes(),
                                );
                                let digest = world.survival_digest();
                                let ack = ShardTransferAck {
                                    accepted: true,
                                    shard_id: my_shard_id,
                                    shard_kind: my_shard_kind,
                                    player_slot: slot,
                                    player_id: payload.player_id,
                                    transfer_id: join.transfer_id,
                                    migration_epoch: payload.migration_epoch,
                                    item_conservation_hash: hash_bytes,
                                    world_digest: digest,
                                };
                                let now_in = Instant::now();
                                shard_rt.committed_inbound.insert(
                                    join.transfer_id,
                                    CommittedInboundTransfer {
                                        ack,
                                        one_time_ticket: payload.one_time_ticket,
                                        peer_id,
                                        committed_at: now_in,
                                    },
                                );
                                let mut peer = new_live_peer(slot);
                                let was_empty = peers.is_empty();
                                server.mark_peer_authenticated(peer_id);
                                if let Ok(pkt) = encode_packet(
                                    PacketKind::ShardTransferAck,
                                    header.seq,
                                    world.tick as u32,
                                    &ack.encode(),
                                ) {
                                    let _ = queue_live_packet(
                                        &mut server,
                                        peer_id,
                                        &mut peer,
                                        pkt,
                                        DeliveryMode::ReliableOrdered,
                                        world.tick as u32,
                                    );
                                }
                                let _ = send_day1_welcome(
                                    &mut server,
                                    peer_id,
                                    &mut peer,
                                    &world,
                                    &shard_rt,
                                );
                                peers.insert(peer_id, peer);
                                if was_empty {
                                    next_tick = Instant::now() + LIVE_TICK_INTERVAL;
                                }
                                if let Some(ipc) = shard_rt.ipc.as_ref() {
                                    log_ipc_err(
                                        ipc.send_peer(&ShardIpcMessage::TransferCommitAck {
                                            transfer_id: join.transfer_id,
                                            player_id: payload.player_id,
                                            migration_epoch: payload.migration_epoch,
                                            world_digest: digest,
                                        }),
                                        "TransferCommitAck",
                                    );
                                    shard_rt.pending_commit_acks.insert(
                                        join.transfer_id,
                                        PendingCommitAck {
                                            player_id: payload.player_id,
                                            migration_epoch: payload.migration_epoch,
                                            world_digest: digest,
                                            started_at: now_in,
                                            last_sent: now_in,
                                        },
                                    );
                                }
                            }
                            Err(err) => {
                                log::warn!("ClientShardJoin import failed: {err}");
                                let _ = server.disconnect(peer_id);
                            }
                        }
                        continue;
                    }
                    if header.kind == PacketKind::ClientReconnect && !peers.contains_key(&peer_id) {
                        let Ok(request) = ClientReconnect::decode(body) else {
                            let _ = server.disconnect(peer_id);
                            continue;
                        };
                        let slot = world.players.iter().find_map(|player| {
                            (live_session_token(world.seed, player.player_slot) == request.session_token)
                                .then_some(player.player_slot)
                        });
                        let Some(slot) = slot else {
                            let _ = server.disconnect(peer_id);
                            continue;
                        };
                        if peers.values().any(|peer| peer.player_slot == slot) {
                            let _ = server.disconnect(peer_id);
                            continue;
                        }
                        let mut peer = new_live_peer(slot);
                        let ack = ServerReconnectAck {
                            accepted: true,
                            session_token: request.session_token,
                            resume_tick: world.tick as u32,
                            full_resync_required: true,
                        };
                        let packet = match encode_packet(
                            PacketKind::ServerReconnectAck,
                            header.seq,
                            world.tick as u32,
                            &ack.encode(),
                        ) {
                            Ok(packet) => packet,
                            Err(err) => {
                                eprintln!("opendst-server: reconnect ack encode failed for {peer_id:?}: {err}");
                                peers.remove(&peer_id);
                                let _ = server.disconnect(peer_id);
                                continue;
                            }
                        };
                        if let Err(err) = queue_live_packet(
                            &mut server,
                            peer_id,
                            &mut peer,
                            packet,
                            DeliveryMode::ReliableOrdered,
                            world.tick as u32,
                        ) {
                            eprintln!("opendst-server: reconnect ack send failed for {peer_id:?}: {err}");
                            peers.remove(&peer_id);
                            let _ = server.disconnect(peer_id);
                            continue;
                        }
                        if let Err(err) = send_day1_snapshots(&mut server, peer_id, &mut peer, &world, &shard_rt) {
                            eprintln!("opendst-server: reconnect snapshot send failed for {peer_id:?}: {err}");
                            peers.remove(&peer_id);
                            let _ = server.disconnect(peer_id);
                            continue;
                        }
                        peer.last_seen = Instant::now();
                        let was_empty = peers.is_empty();
                        server.mark_peer_authenticated(peer_id);
                        peers.insert(peer_id, peer);
                        if was_empty {
                            next_tick = Instant::now() + Duration::from_millis(150);
                        }
                        continue;
                    }
                    if header.kind == PacketKind::ClientHello {
                        if !peers.contains_key(&peer_id) {
                            if ClientHello::decode(body).is_err() {
                                let _ = server.disconnect(peer_id);
                                continue;
                            }
                            let mut slot = 0u32;
                            while peers.values().any(|peer| peer.player_slot == slot) {
                                slot = slot.saturating_add(1);
                            }
                            if world.scenario == SurvivalScenario::V08RaidCoop && slot >= 4 {
                                let _ = server.disconnect(peer_id);
                                continue;
                            }
                            if world.v09.is_some() {
                                if !world.players.iter().any(|player| player.player_slot == slot) {
                                    let _ = server.disconnect(peer_id);
                                    continue;
                                }
                            } else if !world.players.iter().any(|player| player.player_slot == slot) {
                                world.ensure_player(slot);
                            }
                            let mut peer = new_live_peer(slot);
                            let was_empty = peers.is_empty();
                            if let Err(err) = send_day1_welcome(&mut server, peer_id, &mut peer, &world, &shard_rt) {
                                eprintln!("opendst-server: welcome send failed for {peer_id:?}: {err}");
                                peers.remove(&peer_id);
                                let _ = server.disconnect(peer_id);
                                continue;
                            }
                            server.mark_peer_authenticated(peer_id);
                            peers.insert(peer_id, peer);
                            if was_empty {
                                next_tick = Instant::now() + Duration::from_millis(150);
                            }
                        } else {
                            let welcome_res = if let Some(peer) = peers.get_mut(&peer_id) {
                                peer.last_seen = Instant::now();
                                send_day1_welcome(&mut server, peer_id, peer, &world, &shard_rt)
                            } else {
                                Ok(())
                            };
                            if let Err(err) = welcome_res {
                                eprintln!("opendst-server: repeat welcome send failed for {peer_id:?}: {err}");
                                peers.remove(&peer_id);
                                let _ = server.disconnect(peer_id);
                                continue;
                            }
                        }
                        continue;
                    }
                    let mut peer_send_err: Option<String> = None;
                    {
                        let Some(peer) = peers.get_mut(&peer_id) else {
                            let _ = server.disconnect(peer_id);
                            continue;
                        };
                        peer.last_seen = Instant::now();
                        peer.outbound.record_received(payload.len());
                        match header.kind {
                            PacketKind::Ping => {
                                match encode_packet(PacketKind::Pong, header.seq, header.tick, body) {
                                    Ok(packet) => {
                                        if let Err(err) = queue_live_packet(
                                            &mut server,
                                            peer_id,
                                            peer,
                                            packet,
                                            DeliveryMode::Unreliable,
                                            header.tick,
                                        ) {
                                            peer_send_err = Some(format!("pong send failed: {err}"));
                                        }
                                    }
                                    Err(err) => {
                                        peer_send_err = Some(format!("pong encode failed: {err}"));
                                    }
                                }
                            }
                            PacketKind::ClientCommand => {
                                let Ok(command) = ClientCommandPacket::decode(body) else {
                                    continue;
                                };
                                let authoritative_tick = world.tick as u32;
                                let Ok(validated) = peer.validator.validate(command, authoritative_tick) else {
                                    continue;
                                };
                                if world.v09_is_player_pending_out(peer.player_slot) {
                                    // Atomically ignore all incoming commands while locked PendingOut.
                                    continue;
                                }
                                if matches!(validated.kind, NetCommandKind::RequestSave) {
                                    if !save_requested_by.contains(&peer_id) {
                                        save_requested_by.push(peer_id);
                                    }
                                } else {
                                    // Always stamp server-authoritative tick for canonical ordering & CAS.
                                    let target_tick = authoritative_tick;
                                    let client_seq = validated.client_seq;
                                    if let Some(mapped) = map_day1_command(
                                        validated.kind,
                                        peer.player_slot,
                                        target_tick,
                                        client_seq,
                                        world.scenario,
                                        cli.allow_scenario_commands,
                                    ) {
                                        commands.push((target_tick, peer.player_slot, client_seq, mapped));
                                    }
                                }
                            }
                            PacketKind::AoiDeltaSnapshot => {
                                if let Ok(ack) = opendst_net::AoiDeltaSnapshot::decode(body) {
                                    peer.tracker.acknowledge_all_chunks(ack.server_tick);
                                }
                            }
                            PacketKind::ClientReconnect => {
                                let Ok(request) = ClientReconnect::decode(body) else {
                                    continue;
                                };
                                let accepted = request.session_token
                                    == live_session_token(world.seed, peer.player_slot);
                                let ack = ServerReconnectAck {
                                    accepted,
                                    session_token: live_session_token(world.seed, peer.player_slot),
                                    resume_tick: world.tick as u32,
                                    full_resync_required: true,
                                };
                                match encode_packet(
                                    PacketKind::ServerReconnectAck,
                                    header.seq,
                                    world.tick as u32,
                                    &ack.encode(),
                                ) {
                                    Ok(packet) => {
                                        if let Err(err) = queue_live_packet(
                                            &mut server,
                                            peer_id,
                                            peer,
                                            packet,
                                            DeliveryMode::ReliableOrdered,
                                            world.tick as u32,
                                        ) {
                                            peer_send_err = Some(format!("reconnect ack send failed: {err}"));
                                        } else if accepted {
                                            peer.tracker.invalidate_baseline();
                                            if let Err(err) = send_day1_snapshots(&mut server, peer_id, peer, &world, &shard_rt) {
                                                peer_send_err = Some(format!("reconnect snapshot send failed: {err}"));
                                            }
                                        }
                                    }
                                    Err(err) => {
                                        peer_send_err = Some(format!("reconnect ack encode failed: {err}"));
                                    }
                                }
                            }
                            PacketKind::Disconnect => disconnect.push(peer_id),
                            PacketKind::Pong
                            | PacketKind::ClientInput
                            | PacketKind::ClientHello
                            | PacketKind::ServerWelcome
                            | PacketKind::ServerReconnectAck
                            | PacketKind::AoiEntityDelta
                            | PacketKind::PlayerHudSnapshot
                            | PacketKind::SaveAck
                            | PacketKind::RaidStatusSnapshot
                            | PacketKind::ShardRedirect
                            | PacketKind::ClientShardJoin
                            | PacketKind::ShardTransferAck
                            | PacketKind::CaveStatusSnapshot
                            | PacketKind::V10ParitySnapshot
                            | PacketKind::Phase2WorldSnapshot => {}
                        }
                    }
                    if let Some(err) = peer_send_err {
                        eprintln!("opendst-server: isolating failing peer {peer_id:?}: {err}");
                        peers.remove(&peer_id);
                        save_requested_by.retain(|requested| *requested != peer_id);
                        for entry in pending_save_completions.values_mut() {
                            entry.requests.retain(|requested| *requested != peer_id);
                        }
                        let _ = server.disconnect(peer_id);
                        continue;
                    }
                }
            }
        }
        for (&peer_id, peer) in &peers {
            if peer.last_seen.elapsed() >= LIVE_PEER_IDLE_TIMEOUT {
                disconnect.push(peer_id);
            }
        }
        disconnect.sort_unstable();
        disconnect.dedup();
        for peer_id in disconnect {
            if let Some(removed) = peers.remove(&peer_id) {
                commands.retain(|&(_, pslot, _, _)| pslot != removed.player_slot);
            }
            save_requested_by.retain(|requested| *requested != peer_id);
            for entry in pending_save_completions.values_mut() {
                entry.requests.retain(|requested| *requested != peer_id);
            }
            next_tick = Instant::now() + LIVE_TICK_INTERVAL;
            let _ = server.disconnect(peer_id);
        }
        if peers.is_empty() {
            next_tick = Instant::now() + LIVE_TICK_INTERVAL;
            thread::sleep(Duration::from_millis(2));
            continue;
        }
        let now = Instant::now();
        if now >= next_tick {
            if cli.max_ticks.is_some_and(|limit| world.tick >= limit) {
                next_tick = Instant::now() + LIVE_TICK_INTERVAL;
                thread::sleep(Duration::from_millis(2));
                continue;
            }
            let requests = std::mem::take(&mut save_requested_by);
            commands.sort_by_key(|(target_tick, player_slot, client_seq, _)| {
                (*target_tick, *player_slot, *client_seq)
            });
            let tick_commands: Vec<SurvivalCommand> =
                commands.drain(..).map(|(_, _, _, cmd)| cmd).collect();
            world.step_tick(1.0 / 30.0, cli.time_scale, &tick_commands);

            // Process Stage 5 (`v0.9`) portal migration triggers via two-phase WAL IPC.
            for (pslot, portal_id) in world.v09_take_pending_portal_requests() {
                if !shard_rt.peer_connected || shard_rt.ipc.is_none() || shard_rt.peer_public_addr.is_none() {
                    continue;
                }
                let Some((target_shard_id, target_portal_id, target_kind)) =
                    world.v09_portal_target(portal_id)
                else {
                    continue;
                };
                let Some((&peer_id, _)) = peers.iter().find(|(_, p)| p.player_slot == pslot) else {
                    continue;
                };
                let player_id = u64::from(pslot) + 1;
                if shard_rt
                    .outbound
                    .values()
                    .any(|o| o.payload.player_id == player_id)
                {
                    continue;
                }
                let transfer_id = shard_rt.allocate_transfer_id();
                let mut th = DigestHasher::new();
                th.write_u64(world.seed);
                th.write_u64(transfer_id);
                th.write_u64(world.tick);
                th.write_u64(player_id);
                let ticket = th.finish().lo.max(1);
                if let Ok(payload) = world.v09_export_player_migration_payload(
                    pslot,
                    transfer_id,
                    target_kind,
                    target_portal_id,
                    ticket,
                ) {
                    commands.retain(|&(_, s, _, _)| s != pslot);
                    let my_shard_id = world.v09.as_ref().map_or(0, |v| v.shard_id);
                    world.v09_record_wal(ShardWalRecord {
                        transfer_id,
                        player_id: payload.player_id,
                        migration_epoch: payload.migration_epoch,
                        source_shard: my_shard_id,
                        target_shard: target_shard_id,
                        state: ShardWalState::PendingOut,
                        item_conservation_hash: payload.item_conservation_hash.to_hex(),
                        tick: world.tick,
                        payload: Some(payload.clone()),
                    });
                    persist_wal_logged(cli.save_dir.as_deref(), &world, "transfer_pending_out");
                    if let Some(ipc) = shard_rt.ipc.as_ref() {
                        log_ipc_err(
                            ipc.send_peer(&ShardIpcMessage::TransferPrepare {
                                transfer_id,
                                payload: payload.clone(),
                            }),
                            "TransferPrepare",
                        );
                    }
                    let now_inst = Instant::now();
                    shard_rt.outbound.insert(
                        transfer_id,
                        OutboundTransfer {
                            peer_id,
                            payload,
                            started_at: now_inst,
                            last_prepare_sent: now_inst,
                            prepared_ok: false,
                            prepared_at: None,
                            redirect: None,
                            last_redirect_sent: now_inst,
                        },
                    );
                }
            }

            let is_peer_save_request = !requests.is_empty();
            let auto_save_due = !is_peer_save_request
                && auto_save_interval.is_some_and(|interval| {
                    last_auto_save.elapsed() >= interval
                        && last_auto_saved_tick != Some(world.tick)
                        && pending_save_completions.is_empty()
                        && shard_rt.pending_peer_save_ack.is_none()
                });
            let save_error = if !is_peer_save_request && !auto_save_due {
                None
            } else if let Some(save_dir) = cli.save_dir.as_deref() {
                last_auto_save = Instant::now();
                last_auto_saved_tick = Some(world.tick);
                persist_wal_logged(
                    Some(save_dir),
                    &world,
                    if auto_save_due { "auto_save" } else { "request_save" },
                );
                let dual_shard_mode =
                    is_peer_save_request && world.v09.is_some() && shard_rt.ipc.is_some();
                let mut peer_req_id = None;
                let mut peer_done = None;
                if dual_shard_mode {
                    if shard_rt.peer_connected {
                        let req_id = shard_rt.next_save_req_id;
                        shard_rt.next_save_req_id = shard_rt.next_save_req_id.saturating_add(1);
                        shard_rt.peer_save_ack_ok = false;
                        shard_rt.track_in_flight_peer_save(req_id, Instant::now());
                        peer_req_id = Some(req_id);
                        if let Some(ipc) = shard_rt.ipc.as_ref() {
                            log_ipc_err(
                                ipc.send_peer(&ShardIpcMessage::PeerSaveRequest {
                                    request_id: req_id,
                                }),
                                "PeerSaveRequest",
                            );
                        }
                    } else {
                        shard_rt.peer_save_ack_ok = false;
                        peer_done = Some(false);
                    }
                }
                match save_writer.enqueue(day1_save_path(save_dir), &world) {
                    Ok(()) => {
                        pending_save_completions.insert(
                            world.tick,
                            PendingCoordinatedSave {
                                requests: requests.clone(),
                                requires_peer: dual_shard_mode,
                                peer_req_id,
                                local_done: None,
                                peer_done,
                                started_at: Instant::now(),
                            },
                        );
                        None
                    }
                    Err(error) => Some(error.to_string()),
                }
            } else {
                Some("server started without --save-dir; refusing to write save into current working directory".to_string())
            };
            let mut failed_peers = Vec::new();
            for (&peer_id, peer) in &mut peers {
                if let Err(error) = send_day1_snapshots(&mut server, peer_id, peer, &world, &shard_rt) {
                    log::warn!("dropping peer {peer_id:?} after snapshot send error: {error}");
                    failed_peers.push(peer_id);
                }
            }
            if let Some(error) = save_error {
                log::error!("Day-1 save request failed: {error}");
                let ack = SaveAck {
                    server_tick: world.tick as u32,
                    saved_ok: false,
                    world_digest: world.survival_digest(),
                };
                send_day1_save_ack(&mut server, &mut peers, &requests, ack);
            }
            for peer_id in failed_peers {
                peers.remove(&peer_id);
                let _ = server.disconnect(peer_id);
            }
            next_tick = (next_tick + LIVE_TICK_INTERVAL).max(Instant::now());
        } else {
            thread::sleep(next_tick.saturating_duration_since(now).min(Duration::from_millis(2)));
        }
    }
}

fn run_hybrid_lua_day(cli: &Cli) -> Result<(), String> {
    use std::sync::Arc;

    let install = match cli.steam_dst_dir.as_deref() {
        Some(dir) => DstInstallation::from_root(dir),
        None => DstInstallation::discover(),
    }
    .map_err(|e| format!("failed to locate Steam DST installation: {e}"))?;
    let vfs = Arc::new(VirtualFs::open(install).map_err(|e| format!("failed to open VFS: {e}"))?);
    let seed = match cli.hybrid_seed {
        Some(s) => s,
        None => u32::try_from(cli.seed).map_err(|_| {
            format!(
                "--seed {} exceeds u32::MAX; pass --hybrid-seed <u32>",
                cli.seed
            )
        })?,
    };
    let wg_cfg = opendst_lua::WorldGenConfig::forest(seed);
    let srv_cfg = opendst_lua::DedicatedServerConfig {
        shard_kind: ShardKind::Master,
        shard_id: "1".to_string(),
        session_id: format!("HYBRID_{seed}"),
        world_save_lua: "hybrid_forest.lua".to_string(),
        world_name: "OpenDST-Hybrid-Day".to_string(),
        seed,
    };

    let mut host = opendst_lua::OfficialSimHost::boot_from_worldgen(Arc::clone(&vfs), &wg_cfg, &srv_cfg)
        .map_err(|e| format!("official sim boot failed: {e}"))?;
    let wilson_guid = host
        .spawn_player("wilson", "KU_HYBRID_WILSON", "Wilson")
        .map_err(|e| format!("spawn_player(wilson) failed: {e}"))?;

    let crafted_axe: bool = host
        .runtime()
        .lua()
        .load(
            r#"
            local guid = ...
            local p = Ents[guid]
            local twigs = SpawnPrefab("twigs")
            local flint = SpawnPrefab("flint")
            if twigs ~= nil then p.components.inventory:GiveItem(twigs) end
            if flint ~= nil then p.components.inventory:GiveItem(flint) end
            if p.components.builder:CanBuild("axe") then
                p.components.builder:DoBuild("axe")
            end
            local eq = p.components.inventory:GetEquippedItem(EQUIPSLOTS.HANDS)
            return p.components.inventory:Has("axe", 1) == true or (eq ~= nil and eq.prefab == "axe")
            "#,
        )
        .call(wilson_guid as i64)
        .map_err(|e| format!("axe craft step failed: {e}"))?;
    host.set_crafted_axe(crafted_axe);

    let pot_guid: u32 = host
        .runtime()
        .lua()
        .load(
            r#"
            local guid = ...
            local p = Ents[guid]
            local x, _, z = p.Transform:GetWorldPosition()
            local pot = SpawnPrefab("cookpot")
            pot.Transform:SetPosition(x + 2, 0, z)
            pot.components.container:GiveItem(SpawnPrefab("meat"))
            pot.components.container:GiveItem(SpawnPrefab("berries"))
            pot.components.container:GiveItem(SpawnPrefab("berries"))
            pot.components.container:GiveItem(SpawnPrefab("berries"))
            if pot.components.stewer:CanCook() then
                pot.components.stewer:StartCooking(p)
            end
            return pot.GUID
            "#,
        )
        .call::<i64>(wilson_guid as i64)
        .map_err(|e| format!("cookpot start failed: {e}"))? as u32;

    let mut telemetry = host
        .step_ticks(cli.hybrid_ticks, Some(wilson_guid))
        .map_err(|e| format!("step_ticks({}) failed: {e}", cli.hybrid_ticks))?;

    let cooked_food: Option<String> = host
        .runtime()
        .lua()
        .load(
            r#"
            local pot_guid = ...
            local pot = Ents[pot_guid]
            if pot ~= nil and pot.components ~= nil and pot.components.stewer ~= nil and pot.components.stewer:IsDone() then
                return tostring(pot.components.stewer.product or "")
            end
            return nil
            "#,
        )
        .call(pot_guid as i64)
        .map_err(|e| format!("cookpot check failed: {e}"))?;
    let cooked_food = cooked_food.filter(|s| !s.is_empty());
    host.set_cooked_food_prefab(cooked_food.clone());
    telemetry.cooked_food_prefab = cooked_food;

    let json = serde_json::to_string_pretty(&telemetry)
        .map_err(|e| format!("telemetry serialization failed: {e}"))?;
    if let Some(out_path) = cli.hybrid_json_out.as_deref() {
        std::fs::write(out_path, format!("{json}\n"))
            .map_err(|e| format!("failed to write {}: {e}", out_path.display()))?;
    }
    println!("{json}");
    Ok(())
}

fn main() {
    env_logger::init();
    let cli = Cli::parse();
    if cli.hybrid_mp_e2e {
        let data_root = cli
            .data_root
            .as_deref()
            .or(cli.steam_dst_dir.as_deref())
            .or(cli.dst_dir.as_deref());
        let seed = cli.hybrid_seed.unwrap_or(20261226);
        let json_out = cli.json_out.as_deref().or(cli.hybrid_json_out.as_deref());
        if let Err(error) = hybrid_mp::run_hybrid_mp_e2e_cli(data_root, seed, json_out) {
            eprintln!("opendst-server hybrid-mp-e2e error: {error}");
            std::process::exit(1);
        }
        return;
    }
    if cli.hybrid_bench_spatial {
        let data_root = cli
            .data_root
            .as_deref()
            .or(cli.steam_dst_dir.as_deref())
            .or(cli.dst_dir.as_deref());
        let seed = cli.hybrid_seed.unwrap_or(20261226);
        let json_out = cli.json_out.as_deref().or(cli.hybrid_json_out.as_deref());
        if let Err(error) =
            hybrid_mp::run_hybrid_bench_spatial_cli(data_root, seed, cli.queries, json_out)
        {
            eprintln!("opendst-server hybrid-bench-spatial error: {error}");
            std::process::exit(1);
        }
        return;
    }
    if cli.hybrid_lua_day {
        if let Err(error) = run_hybrid_lua_day(&cli) {
            eprintln!("opendst-server hybrid-lua-day error: {error}");
            std::process::exit(1);
        }
        return;
    }
    if let Some(slot) = cli.rollback_save {
        if cli.serve.is_some() {
            eprintln!("opendst-server error: --rollback-save cannot be combined with --serve");
            std::process::exit(1);
        }
        let Some(save_dir) = cli.save_dir.as_deref() else {
            eprintln!("opendst-server error: --rollback-save requires --save-dir");
            std::process::exit(1);
        };
        match rollback_day1_save(save_dir, slot) {
            Ok(report) => match serde_json::to_string_pretty(&report) {
                Ok(json) => println!("{json}"),
                Err(error) => {
                    eprintln!("opendst-server serialization error: {error}");
                    std::process::exit(1);
                }
            },
            Err(error) => {
                eprintln!("opendst-server error: {error}");
                std::process::exit(1);
            }
        }
        return;
    }
    if cli.serve.is_some() {
        if let Err(error) = run_live_day1_server(&cli) {
            eprintln!("opendst-server error: {error}");
            std::process::exit(1);
        }
        return;
    }
    if cli.verify_schema_migration {
        let report = match run_verify_schema_migration(cli.seed) {
            Ok(report) => report,
            Err(error) => {
                eprintln!("opendst-server error: {error}");
                std::process::exit(1);
            }
        };
        if cli.json {
            match serde_json::to_string_pretty(&report) {
                Ok(json) => println!("{json}"),
                Err(error) => {
                    eprintln!("opendst-server serialization error: {error}");
                    std::process::exit(1);
                }
            }
        } else {
            println!(
                "schema-migration: {}->{} migration_ok={} rollback_ok={} pre={} post={}",
                report.schema_from,
                report.schema_to,
                report.migration_ok,
                report.rollback_ok,
                report.pre_migration_digest,
                report.post_rollback_digest,
            );
        }
        if !report.migration_ok || !report.rollback_ok {
            std::process::exit(1);
        }
        return;
    }
    if cli.net_verify {
        let report = match run_extended_net(&cli) {
            Ok(report) => report,
            Err(error) => {
                eprintln!("opendst-server error: {error}");
                std::process::exit(1);
            }
        };
        if cli.json {
            match serde_json::to_string_pretty(&report) {
                Ok(json) => println!("{json}"),
                Err(error) => {
                    eprintln!("opendst-server serialization error: {error}");
                    std::process::exit(1);
                }
            }
        } else {
            println!(
                "net-verify: mode={} profile={} server_digest={} clients={} dup={} winners={} bounded_queue={} slow_peak={} reconnect_converged={} p99_us={:.1}",
                report.mode,
                report.profile,
                report.server_digest,
                report.clients.len(),
                report.duplicate_commits,
                report.conflict_winners,
                report.bounded_queue,
                report.slow_client_queue_peak,
                report.reconnect_converged,
                report.tick_latency_us.p99,
            );
        }
        return;
    }
    if cli.verify_corrupt_recovery && cli.soak_ticks.is_none() && cli.resume_from.is_none() {
        let dir = match cli.snapshot_dir.as_deref() {
            Some(dir) => dir,
            None => {
                eprintln!("opendst-server error: --verify-corrupt-recovery requires --snapshot-dir");
                std::process::exit(1);
            }
        };
        let recovery = match verify_and_recover_dir(dir) {
            Ok(report) => report,
            Err(error) => {
                eprintln!("opendst-server error: snapshot recovery verification failed in {}: {error}", dir.display());
                std::process::exit(1);
            }
        };
        let output = RecoveryReportOutput {
            corrupted_rejected: recovery.corrupted_rejected,
            last_good_preserved: recovery.last_good_preserved,
            pre_corrupt_digest: recovery.pre_corrupt_digest,
            recovered_digest: recovery.recovered_digest,
        };
        if cli.json {
            match serde_json::to_string_pretty(&output) {
                Ok(json) => println!("{json}"),
                Err(error) => {
                    eprintln!("opendst-server serialization error: {error}");
                    std::process::exit(1);
                }
            }
        } else {
            println!(
                "recovery: rejected={} last_good_preserved={} pre_corrupt_digest={} recovered_digest={}",
                output.corrupted_rejected,
                output.last_good_preserved,
                output.pre_corrupt_digest,
                output.recovered_digest,
            );
        }
        return;
    }
    if cli.soak_ticks.is_some()
        || cli.resume_from.is_some()
        || cli.snapshot_dir.is_some()
        || cli.snapshot_out.is_some()
        || cli.verify_corrupt_recovery
    {
        let report = match run_extended_soak(&cli) {
            Ok(report) => report,
            Err(error) => {
                eprintln!("opendst-server error: {error}");
                std::process::exit(1);
            }
        };
        if cli.json {
            match serde_json::to_string_pretty(&report) {
                Ok(json) => println!("{json}"),
                Err(error) => {
                    eprintln!("opendst-server serialization error: {error}");
                    std::process::exit(1);
                }
            }
        } else {
            println!(
                "soak: worlds={} ticks={} digest={} miss_pct={:.4} timers={}/{} missed={} slowest={}({:.3}ms)",
                report.multi_world.worlds,
                report.ticks_executed,
                report.world_digest,
                report.deadline_miss_rate_pct,
                report.sleep_wake.expired_timers,
                report.sleep_wake.expected_timers,
                report.sleep_wake.missed_expiries,
                report.multi_world.slowest_world_id,
                report.multi_world.slowest_world_timeout_ms,
            );
        }
        return;
    }
    let report = match run_boot(&cli) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("opendst-server error: {err}");
            std::process::exit(1);
        }
    };
    match serde_json::to_string_pretty(&report) {
        Ok(json) => println!("{json}"),
        Err(err) => {
            eprintln!("opendst-server serialization error: {err}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use std::fs;
    use std::sync::mpsc;

    fn test_cli(save_dir: PathBuf) -> Cli {
        Cli {
            serve: Some("127.0.0.1:0".into()),
            scenario: Some("day1_survival".into()),
            allow_scenario_commands: false,
            save_dir: Some(save_dir),
            resume_day1: false,
            shard_role: None,
            shard_id: None,
            shard_ipc: None,
            peer_shard: None,
            shard_token: None,
            time_scale: 1.0,
            max_ticks: Some(1),
            check_boot: false,
            ticks: 10,
            threads: 0,
            dst_dir: None,
            soak_ticks: None,
            worlds: 2,
            seed: 1337,
            snapshot_dir: None,
            snapshot_out: None,
            resume_from: None,
            verify_corrupt_recovery: false,
            net_verify: false,
            mode: NetMode::Host,
            profile: Profile::Clean,
            json: false,
            verify_schema_migration: false,
            lan_beacon: false,
            lan_bind: "0.0.0.0:11009".into(),
            server_name: "OpenDST Server".into(),
            auto_save_secs: 0.0,
            rollback_save: None,
            hybrid_lua_day: false,
            steam_dst_dir: None,
            hybrid_ticks: 14_400,
            hybrid_seed: None,
            hybrid_json_out: None,
            hybrid_mp_e2e: false,
            hybrid_bench_spatial: false,
            data_root: None,
            queries: 3000,
            json_out: None,
        }
    }

    #[test]
    fn live_day1_udp_handshake_commands_and_save_roundtrip() {
        let save_dir = std::env::temp_dir().join(format!(
            "opendst-server-live-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        fs::create_dir_all(&save_dir).expect("create live test save directory");
        let cli = test_cli(save_dir.clone());
        let (ready_tx, ready_rx) = mpsc::channel();
        let server_thread = thread::spawn(move || run_live_day1_server_inner(&cli, Some(ready_tx)));
        let address = ready_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("live server should publish its bound address");
        let mut client = UdpClientTransport::connect(address).expect("connect live UDP client");
        let hello = ClientHello { name: "wave2-test".into() };
        let hello_packet = encode_packet(PacketKind::ClientHello, 1, 0, &hello.encode()).unwrap();
        client.send(DeliveryMode::ReliableOrdered, &hello_packet).unwrap();
        let move_intent = ClientCommandPacket {
            client_seq: 2,
            client_tick: 0,
            kind: NetCommandKind::MoveIntent { x: 1.0, z: 0.0 },
        };
        let smart = ClientCommandPacket {
            client_seq: 3,
            client_tick: 0,
            kind: NetCommandKind::SmartAction,
        };
        let save = ClientCommandPacket {
            client_seq: 4,
            client_tick: 0,
            kind: NetCommandKind::RequestSave,
        };
        client
            .send(
                DeliveryMode::ReliableOrdered,
                &encode_packet(PacketKind::ClientCommand, 2, 0, &move_intent.encode()).unwrap(),
            )
            .unwrap();
        client
            .send(
                DeliveryMode::ReliableOrdered,
                &encode_packet(PacketKind::ClientCommand, 3, 0, &smart.encode()).unwrap(),
            )
            .unwrap();
        client
            .send(
                DeliveryMode::ReliableOrdered,
                &encode_packet(PacketKind::ClientCommand, 4, 0, &save.encode()).unwrap(),
            )
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut got_welcome = false;
        let mut got_hud = false;
        let mut got_aoi = false;
        let mut moved_x_q16 = 0;
        let mut save_ack = None;
        while Instant::now() < deadline && save_ack.is_none() {
            for event in client.poll_events().expect("poll live UDP client") {
                let TransportEvent::Message { payload, .. } = event else { continue };
                let (header, body) = decode_packet(&payload).expect("decode server packet");
                match header.kind {
                    PacketKind::ServerWelcome => {
                        let welcome = ServerWelcome::decode(body).expect("decode welcome");
                        assert_eq!(welcome.player_slot, 0);
                        assert_eq!(welcome.world_w, 240);
                        assert_eq!(welcome.world_h, 240);
                        got_welcome = true;
                    }
                    PacketKind::PlayerHudSnapshot => {
                        let hud = PlayerHudSnapshot::decode(body).expect("decode HUD snapshot");
                        moved_x_q16 = moved_x_q16.max(hud.player_x_q16);
                        got_hud = true;
                    }
                    PacketKind::AoiEntityDelta => {
                        AoiDeltaFrame::decode(body).expect("decode AOI delta");
                        got_aoi = true;
                    }
                    PacketKind::SaveAck => {
                        save_ack = Some(SaveAck::decode(body).expect("decode save ack"));
                    }
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(2));
        }
        let ack = save_ack.expect("live server should acknowledge RequestSave");
        assert!(got_welcome && got_hud && got_aoi);
        assert!(moved_x_q16 > 0, "MoveIntent should change the authoritative HUD position");
        assert!(ack.saved_ok);
        let saved = load_day1_save_verified(save_dir.join("day1_save.odsv")).expect("load saved Day-1 world");
        assert_eq!(saved.tick as u32, ack.server_tick);
        assert_eq!(saved.survival_digest(), ack.world_digest);
        let result = server_thread.join().expect("join live server thread");
        result.expect("live server should exit cleanly at max tick");
        fs::remove_dir_all(save_dir).expect("remove live test save directory");
    }

    #[test]
    fn live_v06_udp_scenario_hud_commands_and_save_roundtrip() {
        let save_dir = std::env::temp_dir().join(format!(
            "opendst-server-v06-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        fs::create_dir_all(&save_dir).expect("create v06 live test save directory");
        let mut cli = test_cli(save_dir.clone());
        cli.scenario = Some("v06_survival".into());
        cli.max_ticks = Some(2);
        let (ready_tx, ready_rx) = mpsc::channel();
        let server_thread = thread::spawn(move || run_live_day1_server_inner(&cli, Some(ready_tx)));
        let address = ready_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("v06 live server should publish its bound address");
        let mut client = UdpClientTransport::connect(address).expect("connect v06 UDP client");
        let hello = ClientHello { name: "v06-test".into() };
        client
            .send(
                DeliveryMode::ReliableOrdered,
                &encode_packet(PacketKind::ClientHello, 1, 0, &hello.encode()).unwrap(),
            )
            .unwrap();
        for (seq, kind) in [
            (2u32, NetCommandKind::AttackNearest),
            (3u32, NetCommandKind::CookpotInsert { slot: 0 }),
            (4u32, NetCommandKind::RequestSave),
        ] {
            let pkt = ClientCommandPacket { client_seq: seq, client_tick: 0, kind };
            client
                .send(
                    DeliveryMode::ReliableOrdered,
                    &encode_packet(PacketKind::ClientCommand, seq as u16, 0, &pkt.encode()).unwrap(),
                )
                .unwrap();
        }

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_v06_entity = false;
        let mut last_hud: Option<PlayerHudSnapshot> = None;
        let mut save_ack: Option<SaveAck> = None;
        while Instant::now() < deadline && save_ack.is_none() {
            for event in client.poll_events().expect("poll v06 UDP client") {
                let TransportEvent::Message { payload, .. } = event else { continue };
                let (header, body) = decode_packet(&payload).expect("decode v06 server packet");
                match header.kind {
                    PacketKind::PlayerHudSnapshot => {
                        last_hud = Some(PlayerHudSnapshot::decode(body).expect("decode v06 HUD"));
                    }
                    PacketKind::AoiEntityDelta => {
                        let frame = AoiDeltaFrame::decode(body).expect("decode v06 AOI");
                        if frame.upserts.iter().any(|e| matches!(e.prefab_id, 39 | 43 | 44 | 45 | 46)) {
                            saw_v06_entity = true;
                        }
                    }
                    PacketKind::SaveAck => {
                        save_ack = Some(SaveAck::decode(body).expect("decode v06 SaveAck"));
                    }
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(2));
        }
        let ack = save_ack.expect("v06 server should send SaveAck via BoundedSurvivalSaveWriter");
        let hud = last_hud.expect("v06 server should send PlayerHudSnapshot");
        assert!(ack.saved_ok);
        assert!(saw_v06_entity, "v06_survival clearing must replicate v0.6 rocks/mobs");
        assert_eq!(hud.charlie_hits, 0);
        let saved = load_day1_save_verified(save_dir.join("day1_save.odsv")).expect("load saved v0.6 world");
        assert_eq!(saved.tick as u32, ack.server_tick);
        assert_eq!(saved.survival_digest(), ack.world_digest);
        let result = server_thread.join().expect("join v06 live server thread");
        result.expect("v06 live server should exit cleanly at max tick");
        fs::remove_dir_all(save_dir).expect("remove v06 live test save directory");
    }

    #[test]
    fn live_v07_world_udp_climate_and_cold_restart_schema_v5_parity() {
        let save_dir = std::env::temp_dir().join(format!(
            "opendst-server-v07-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        fs::create_dir_all(&save_dir).expect("create v07 live test save directory");
        let mut cli = test_cli(save_dir.clone());
        cli.scenario = Some("v07_world".into());
        cli.allow_scenario_commands = true;
        cli.time_scale = 8.0;
        cli.max_ticks = Some(3);
        let (ready_tx, ready_rx) = mpsc::channel();
        let server_thread = thread::spawn(move || run_live_day1_server_inner(&cli, Some(ready_tx)));
        let address = ready_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("v07 live server should publish its bound address");

        let mut client = UdpClientTransport::connect(address).expect("connect v07 UDP client");
        let hello = ClientHello { name: "v07-test".into() };
        client
            .send(
                DeliveryMode::ReliableOrdered,
                &encode_packet(PacketKind::ClientHello, 1, 0, &hello.encode()).unwrap(),
            )
            .unwrap();
        for (seq, kind) in [
            (2u32, NetCommandKind::ScenarioAdvanceClimate { season: 1, season_day: 7, rain_rate_u8: 0 }),
            (3u32, NetCommandKind::FarmInteract { plot_id: 0, action: 1, item_slot: 0 }),
            (4u32, NetCommandKind::RequestSave),
        ] {
            let pkt = ClientCommandPacket { client_seq: seq, client_tick: 0, kind };
            client
                .send(
                    DeliveryMode::ReliableOrdered,
                    &encode_packet(PacketKind::ClientCommand, seq as u16, 0, &pkt.encode()).unwrap(),
                )
                .unwrap();
        }

        let deadline = Instant::now() + Duration::from_secs(4);
        let mut welcome: Option<ServerWelcome> = None;
        let mut last_hud: Option<PlayerHudSnapshot> = None;
        let mut save_ack: Option<SaveAck> = None;
        while Instant::now() < deadline && save_ack.is_none() {
            for event in client.poll_events().expect("poll v07 UDP client") {
                let TransportEvent::Message { payload, .. } = event else { continue };
                let (header, body) = decode_packet(&payload).expect("decode v07 server packet");
                match header.kind {
                    PacketKind::ServerWelcome => {
                        welcome = Some(ServerWelcome::decode(body).expect("decode v07 welcome"));
                    }
                    PacketKind::PlayerHudSnapshot => {
                        last_hud = Some(PlayerHudSnapshot::decode(body).expect("decode v07 HUD"));
                    }
                    PacketKind::SaveAck => {
                        save_ack = Some(SaveAck::decode(body).expect("decode v07 SaveAck"));
                    }
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(2));
        }
        let welcome = welcome.expect("v07 server must send ServerWelcome");
        assert_eq!((welcome.world_w, welcome.world_h), (128, 128));
        let ack = save_ack.expect("v07 server must acknowledge RequestSave");
        let hud1 = last_hud.expect("v07 server must send PlayerHudSnapshot");
        assert!(ack.saved_ok);
        assert_eq!(hud1.season, 1);
        assert_eq!(hud1.season_day, 7);
        server_thread.join().expect("join v07 run1").expect("v07 run1 ok");

        // Verify Schema v6 on disk and cold-restart with --resume-day1 on fresh port.
        let save_path = save_dir.join("day1_save.odsv");
        let raw = fs::read(&save_path).expect("read ODSV v6 file");
        assert_eq!(&raw[..4], b"ODSV");
        assert_eq!(
            u32::from_le_bytes(raw[4..8].try_into().unwrap()),
            opendst_persistence::SURVIVAL_PERSISTENCE_SCHEMA_VERSION
        );

        let mut cli2 = test_cli(save_dir.clone());
        cli2.scenario = Some("v07_world".into());
        cli2.resume_day1 = true;
        cli2.max_ticks = Some(u64::from(ack.server_tick) + 2);
        let (ready_tx2, ready_rx2) = mpsc::channel();
        let server_thread2 = thread::spawn(move || run_live_day1_server_inner(&cli2, Some(ready_tx2)));
        let address2 = ready_rx2
            .recv_timeout(Duration::from_secs(3))
            .expect("v07 resume server should publish its bound address");

        let mut client2 = UdpClientTransport::connect(address2).expect("connect v07 resume client");
        client2
            .send(
                DeliveryMode::ReliableOrdered,
                &encode_packet(PacketKind::ClientHello, 1, 0, &hello.encode()).unwrap(),
            )
            .unwrap();
        let deadline2 = Instant::now() + Duration::from_secs(3);
        let mut hud2: Option<PlayerHudSnapshot> = None;
        while Instant::now() < deadline2 && hud2.is_none() {
            for event in client2.poll_events().expect("poll v07 resume client") {
                let TransportEvent::Message { payload, .. } = event else { continue };
                let (header, body) = decode_packet(&payload).expect("decode resumed v07 packet");
                if header.kind == PacketKind::PlayerHudSnapshot {
                    let decoded = PlayerHudSnapshot::decode(body).expect("decode resumed v07 HUD");
                    if decoded.server_tick == ack.server_tick {
                        hud2 = Some(decoded);
                        break;
                    }
                }
            }
            thread::sleep(Duration::from_millis(2));
        }
        let hud2 = hud2.expect("resumed v07 server must send initial PlayerHudSnapshot at exact resumed tick");
        assert_eq!(hud2.world_digest, ack.world_digest, "cold restart must preserve bit-exact world_digest");
        assert_eq!(hud2.season, 1);
        assert_eq!(hud2.season_day, 7);
        server_thread2.join().expect("join v07 run2").expect("v07 run2 ok");
        fs::remove_dir_all(save_dir).expect("remove v07 live test save directory");
    }

    #[test]
    fn scenario_advance_climate_is_gated_by_flag_and_scenario() {
        let cli_default = Cli::try_parse_from(["opendst-server"]).expect("parse default CLI");
        assert!(
            !cli_default.allow_scenario_commands,
            "--allow-scenario-commands must default to false"
        );
        let cli_enabled = Cli::try_parse_from(["opendst-server", "--allow-scenario-commands"])
            .expect("parse CLI with --allow-scenario-commands");
        assert!(cli_enabled.allow_scenario_commands);

        let cmd = NetCommandKind::ScenarioAdvanceClimate {
            season: 1,
            season_day: 7,
            rain_rate_u8: 0,
        };
        assert_eq!(
            map_day1_command(cmd.clone(), 0, 1, 1, SurvivalScenario::V07World, false),
            None,
            "must reject ScenarioAdvanceClimate when allow_scenario_commands=false"
        );
        assert_eq!(
            map_day1_command(cmd.clone(), 0, 1, 1, SurvivalScenario::Day1Survival, false),
            None
        );
        assert_eq!(
            map_day1_command(cmd.clone(), 0, 1, 1, SurvivalScenario::Day1Survival, true),
            None,
            "must reject ScenarioAdvanceClimate in Day1Survival even with flag enabled"
        );
        assert_eq!(
            map_day1_command(cmd.clone(), 0, 1, 1, SurvivalScenario::V06Survival, false),
            None
        );
        assert_eq!(
            map_day1_command(cmd.clone(), 0, 1, 1, SurvivalScenario::V06Survival, true),
            None,
            "must reject ScenarioAdvanceClimate in V06Survival even with flag enabled"
        );
        assert_eq!(
            map_day1_command(cmd.clone(), 0, 1, 1, SurvivalScenario::V08RaidCoop, true),
            None,
            "must reject ScenarioAdvanceClimate in V08RaidCoop even with flag enabled"
        );
        assert_eq!(
            map_day1_command(cmd, 0, 1, 1, SurvivalScenario::V07World, true),
            Some(SurvivalCommand::ScenarioAdvanceClimate {
                player_slot: 0,
                season: 1,
                season_day: 7,
                rain_rate_u8: 0,
            }),
            "must accept ScenarioAdvanceClimate ONLY in V07World with allow_scenario_commands=true"
        );

        let raid_cmd = NetCommandKind::ScenarioRaidTrigger { action: 0, target_slot: 0 };
        assert_eq!(
            map_day1_command(raid_cmd.clone(), 0, 1, 1, SurvivalScenario::V08RaidCoop, false),
            None,
            "must reject ScenarioRaidTrigger when allow_scenario_commands=false"
        );
        for other in [
            SurvivalScenario::Day1Survival,
            SurvivalScenario::V06Survival,
            SurvivalScenario::V07World,
        ] {
            assert_eq!(
                map_day1_command(raid_cmd.clone(), 0, 1, 1, other, true),
                None,
                "must reject ScenarioRaidTrigger in {other:?} even with flag enabled"
            );
        }
        assert_eq!(
            map_day1_command(raid_cmd, 0, 1, 1, SurvivalScenario::V08RaidCoop, true),
            Some(SurvivalCommand::ScenarioRaidTrigger {
                player_slot: 0,
                action: 0,
                target_slot: 0,
            })
        );
    }

    #[test]
    fn live_v07_server_rejects_scenario_advance_climate_when_flag_disabled() {
        let save_dir = std::env::temp_dir().join(format!(
            "opendst-server-v07-gated-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        fs::create_dir_all(&save_dir).expect("create gated v07 test dir");
        let mut cli = test_cli(save_dir.clone());
        cli.scenario = Some("v07_world".into());
        cli.allow_scenario_commands = false;
        cli.max_ticks = Some(3);
        let (ready_tx, ready_rx) = mpsc::channel();
        let server_thread = thread::spawn(move || run_live_day1_server_inner(&cli, Some(ready_tx)));
        let address = ready_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("publish bound addr");

        let mut client = UdpClientTransport::connect(address).expect("connect UDP client");
        let hello = ClientHello { name: "v07-gated".into() };
        client
            .send(
                DeliveryMode::ReliableOrdered,
                &encode_packet(PacketKind::ClientHello, 1, 0, &hello.encode()).unwrap(),
            )
            .unwrap();
        for (seq, kind) in [
            (2u32, NetCommandKind::ScenarioAdvanceClimate { season: 1, season_day: 7, rain_rate_u8: 0 }),
            (3u32, NetCommandKind::RequestSave),
        ] {
            let pkt = ClientCommandPacket { client_seq: seq, client_tick: 0, kind };
            client
                .send(
                    DeliveryMode::ReliableOrdered,
                    &encode_packet(PacketKind::ClientCommand, seq as u16, 0, &pkt.encode()).unwrap(),
                )
                .unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut last_hud: Option<PlayerHudSnapshot> = None;
        let mut save_ack: Option<SaveAck> = None;
        while Instant::now() < deadline && save_ack.is_none() {
            for event in client.poll_events().expect("poll UDP client") {
                let TransportEvent::Message { payload, .. } = event else { continue };
                let (header, body) = decode_packet(&payload).expect("decode packet");
                match header.kind {
                    PacketKind::PlayerHudSnapshot => {
                        last_hud = Some(PlayerHudSnapshot::decode(body).expect("decode HUD"));
                    }
                    PacketKind::SaveAck => {
                        save_ack = Some(SaveAck::decode(body).expect("decode SaveAck"));
                    }
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(2));
        }
        let hud = last_hud.expect("must receive HUD");
        assert!(save_ack.is_some(), "must receive SaveAck");
        assert_eq!(hud.season, 0, "ScenarioAdvanceClimate must be rejected when flag is false");
        assert_eq!(hud.season_day, 1, "season_day must remain day 1 when ScenarioAdvanceClimate is gated");
        server_thread.join().expect("join server").expect("server exit ok");
        fs::remove_dir_all(save_dir).expect("remove gated test dir");
    }

    #[test]
    fn live_v08_raid_coop_two_udp_clients_cas_hound_boss_revival_and_cold_restart_parity() {
        let save_dir = std::env::temp_dir().join(format!(
            "opendst-server-v08-coop-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        fs::create_dir_all(&save_dir).expect("create v08 coop live test dir");
        let mut cli = test_cli(save_dir.clone());
        cli.scenario = Some("v08_raid_coop".into());
        cli.allow_scenario_commands = true;
        cli.time_scale = 8.0;
        cli.max_ticks = Some(260);
        let (ready_tx, ready_rx) = mpsc::channel();
        let server_thread = thread::spawn(move || run_live_day1_server_inner(&cli, Some(ready_tx)));
        let address = ready_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("v08 live server should publish bound address");

        // Connect 2 real UDP clients concurrently!
        let mut p1 = UdpClientTransport::connect(address).expect("connect P1 UDP");
        let mut p2 = UdpClientTransport::connect(address).expect("connect P2 UDP");
        let mut p1_seq = 1u32;
        let mut p2_seq = 1u32;
        let send_hello = |c: &mut UdpClientTransport, name: &str, seq: &mut u32| {
            let hello = ClientHello { name: name.into() };
            c.send(
                DeliveryMode::ReliableOrdered,
                &encode_packet(PacketKind::ClientHello, *seq as u16, 0, &hello.encode()).unwrap(),
            )
            .unwrap();
            *seq += 1;
        };
        let send_cmd = |c: &mut UdpClientTransport, seq: &mut u32, tick: u32, kind: NetCommandKind| {
            let pkt = ClientCommandPacket { client_seq: *seq, client_tick: tick, kind };
            c.send(
                DeliveryMode::ReliableOrdered,
                &encode_packet(PacketKind::ClientCommand, *seq as u16, tick, &pkt.encode()).unwrap(),
            )
            .unwrap();
            *seq += 1;
        };

        send_hello(&mut p1, "coop-p1", &mut p1_seq);
        send_hello(&mut p2, "coop-p2", &mut p2_seq);

        let mut p1_welcome: Option<ServerWelcome> = None;
        let mut p2_welcome: Option<ServerWelcome> = None;
        let mut p1_hud: Option<PlayerHudSnapshot> = None;
        let mut p2_hud: Option<PlayerHudSnapshot> = None;
        let mut p1_raid: Option<RaidStatusSnapshot> = None;
        let mut p2_raid: Option<RaidStatusSnapshot> = None;
        let mut p1_entities: BTreeMap<u32, QuantizedEntityNetState> = BTreeMap::new();
        let mut p2_entities: BTreeMap<u32, QuantizedEntityNetState> = BTreeMap::new();
        let mut save_ack: Option<SaveAck> = None;

        let poll_client = |c: &mut UdpClientTransport,
                           welcome: &mut Option<ServerWelcome>,
                           hud: &mut Option<PlayerHudSnapshot>,
                           raid: &mut Option<RaidStatusSnapshot>,
                           ents: &mut BTreeMap<u32, QuantizedEntityNetState>,
                           ack: &mut Option<SaveAck>| {
            for event in c.poll_events().expect("poll UDP client") {
                let TransportEvent::Message { payload, .. } = event else { continue };
                let (header, body) = decode_packet(&payload).expect("decode server packet");
                match header.kind {
                    PacketKind::ServerWelcome => {
                        *welcome = Some(ServerWelcome::decode(body).expect("decode ServerWelcome"));
                    }
                    PacketKind::PlayerHudSnapshot => {
                        *hud = Some(PlayerHudSnapshot::decode(body).expect("decode PlayerHudSnapshot"));
                    }
                    PacketKind::RaidStatusSnapshot => {
                        *raid = Some(RaidStatusSnapshot::decode(body).expect("decode RaidStatusSnapshot"));
                    }
                    PacketKind::AoiEntityDelta => {
                        let frame = AoiDeltaFrame::decode(body).expect("decode AoiDeltaFrame");
                        for r in frame.removes {
                            ents.remove(&r);
                        }
                        for u in frame.upserts {
                            ents.insert(u.entity_id, u);
                        }
                    }
                    PacketKind::SaveAck => {
                        *ack = Some(SaveAck::decode(body).expect("decode SaveAck"));
                    }
                    _ => {}
                }
            }
        };

        // Wait for both welcomes, raid snapshots, and mutual peer visibility.
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            poll_client(&mut p1, &mut p1_welcome, &mut p1_hud, &mut p1_raid, &mut p1_entities, &mut save_ack);
            poll_client(&mut p2, &mut p2_welcome, &mut p2_hud, &mut p2_raid, &mut p2_entities, &mut save_ack);
            if p1_welcome.is_some()
                && p2_welcome.is_some()
                && p1_raid.as_ref().is_some_and(|r| r.connected_players == 2)
                && p2_raid.as_ref().is_some_and(|r| r.connected_players == 2)
                && p1_hud.is_some()
                && p2_hud.is_some()
            {
                let p1_eid = p1_hud.as_ref().unwrap().player_entity_id;
                let p2_eid = p2_hud.as_ref().unwrap().player_entity_id;
                if p1_entities.contains_key(&p2_eid) && p2_entities.contains_key(&p1_eid) {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        let w1 = p1_welcome.clone().expect("P1 must receive ServerWelcome");
        let w2 = p2_welcome.clone().expect("P2 must receive ServerWelcome");
        assert_ne!(w1.player_slot, w2.player_slot, "P1 and P2 must receive distinct player slots");
        assert_eq!(p1_raid.as_ref().unwrap().connected_players, 2);

        // 1. Simultaneous CAS chest conflict on slot 0 using the same expected_version!
        let chest_ver = p1_raid.as_ref().unwrap().chest_version;
        let cas_tick = p1_raid.as_ref().unwrap().server_tick + 1;
        send_cmd(
            &mut p1,
            &mut p1_seq,
            cas_tick,
            NetCommandKind::ContainerCasOp {
                container_id: 1,
                slot: 0,
                op_kind: 1,
                item_kind: opendst_sim::ItemKind::Spear as u8,
                count: 1,
                expected_version: chest_ver,
                client_op_id: 1001,
            },
        );
        send_cmd(
            &mut p2,
            &mut p2_seq,
            cas_tick,
            NetCommandKind::ContainerCasOp {
                container_id: 1,
                slot: 0,
                op_kind: 1,
                item_kind: opendst_sim::ItemKind::Spear as u8,
                count: 1,
                expected_version: chest_ver,
                client_op_id: 2002,
            },
        );

        // 2. Trigger Hound wave & Deerclops spawn + Bearger StateGraph verification.
        send_cmd(&mut p1, &mut p1_seq, cas_tick, NetCommandKind::ScenarioRaidTrigger { action: 0, target_slot: 0 });
        send_cmd(&mut p1, &mut p1_seq, cas_tick, NetCommandKind::ScenarioRaidTrigger { action: 1, target_slot: 0 });
        send_cmd(&mut p1, &mut p1_seq, cas_tick, NetCommandKind::ScenarioRaidTrigger { action: 3, target_slot: 0 });

        let mut phase_step = 0u8; // 0: fight hounds+boss, 1: down & revive P2, 2: request save
        let loop_deadline = Instant::now() + Duration::from_secs(12);
        while Instant::now() < loop_deadline && save_ack.is_none() {
            poll_client(&mut p1, &mut p1_welcome, &mut p1_hud, &mut p1_raid, &mut p1_entities, &mut save_ack);
            poll_client(&mut p2, &mut p2_welcome, &mut p2_hud, &mut p2_raid, &mut p2_entities, &mut save_ack);

            let (Some(h1), Some(h2), Some(r1), Some(r2)) =
                (p1_hud.as_ref(), p2_hud.as_ref(), p1_raid.as_ref(), p2_raid.as_ref())
            else {
                thread::sleep(Duration::from_millis(5));
                continue;
            };
            let tick = r1.server_tick;

            if phase_step == 0 {
                // Find first alive hound or Deerclops and steer both players to attack!
                let target_hound = p1_entities
                    .values()
                    .find(|e| matches!(e.prefab_id, 47 | 72 | 73))
                    .copied();
                let target_boss = p1_entities.values().find(|e| e.prefab_id == 74).copied();
                let steer_and_hit = |c: &mut UdpClientTransport,
                                     seq: &mut u32,
                                     hud: &PlayerHudSnapshot,
                                     target: QuantizedEntityNetState| {
                    let (px, pz) = QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
                    let (tx, tz) = QuantizedEntityNetState::to_world_pos(target.x_q16, target.z_q16);
                    let dx = tx - px;
                    let dz = tz - pz;
                    let dist = (dx * dx + dz * dz).sqrt();
                    if dist > 2.2 {
                        send_cmd(c, seq, tick, NetCommandKind::MoveIntent { x: dx / dist, z: dz / dist });
                    } else {
                        send_cmd(c, seq, tick, NetCommandKind::MoveIntent { x: 0.0, z: 0.0 });
                        send_cmd(c, seq, tick, NetCommandKind::AttackEntity { target_raw: u64::from(target.entity_id) });
                    }
                };
                if r1.hounds_killed < 1 {
                    if let Some(h) = target_hound {
                        steer_and_hit(&mut p1, &mut p1_seq, h1, h);
                    }
                } else if let Some(b) = target_boss {
                    steer_and_hit(&mut p1, &mut p1_seq, h1, b);
                }
                if let Some(b) = target_boss {
                    steer_and_hit(&mut p2, &mut p2_seq, h2, b);
                }
                if r1.hounds_killed >= 1
                    && r1.own_boss_damage_dealt > 0.0
                    && r2.own_boss_damage_dealt > 0.0
                    && r1.chest_conflicts_arbitrated >= 1
                {
                    // Down P2 to Ghost and move P2 to ResurrectionStone (-6.0, 4.0) to revive!
                    send_cmd(
                        &mut p1,
                        &mut p1_seq,
                        tick,
                        NetCommandKind::ScenarioRaidTrigger { action: 4, target_slot: w2.player_slot as u8 },
                    );
                    phase_step = 1;
                }
            } else if phase_step == 1 {
                if r2.life_state == 1 {
                    let (px, pz) = QuantizedEntityNetState::to_world_pos(h2.player_x_q16, h2.player_z_q16);
                    let dx = -6.0 - px;
                    let dz = 4.0 - pz;
                    let dist = (dx * dx + dz * dz).sqrt();
                    if dist > 2.0 {
                        send_cmd(&mut p2, &mut p2_seq, tick, NetCommandKind::MoveIntent { x: dx / dist, z: dz / dist });
                    } else {
                        send_cmd(&mut p2, &mut p2_seq, tick, NetCommandKind::MoveIntent { x: 0.0, z: 0.0 });
                        send_cmd(&mut p2, &mut p2_seq, tick, NetCommandKind::ReviveInteract { mode: 1, target_id: 1 });
                    }
                } else if r1.revival_count >= 1 && r2.life_state == 0 {
                    send_cmd(&mut p1, &mut p1_seq, tick, NetCommandKind::MoveIntent { x: 0.0, z: 0.0 });
                    send_cmd(&mut p2, &mut p2_seq, tick, NetCommandKind::MoveIntent { x: 0.0, z: 0.0 });
                    send_cmd(&mut p1, &mut p1_seq, tick, NetCommandKind::RequestSave);
                    phase_step = 2;
                }
            }
            thread::sleep(Duration::from_millis(25));
        }

        let ack = save_ack.expect("v08 server must acknowledge RequestSave");
        let final_r1 = p1_raid.expect("P1 must have RaidStatusSnapshot");
        let final_r2 = p2_raid.expect("P2 must have RaidStatusSnapshot");
        assert!(ack.saved_ok);
        assert!(final_r1.chest_conflicts_arbitrated >= 1, "CAS conflict must be arbitrated");
        assert_eq!(final_r1.chest_items_duplicated, 0, "zero item duplication");
        assert!(final_r1.chest_conservation_ok, "strict item conservation");
        assert!(final_r1.hounds_killed >= 1, "at least one hound must be killed");
        assert!(final_r1.own_boss_damage_dealt > 0.0, "P1 must deal boss damage");
        assert!(final_r2.own_boss_damage_dealt > 0.0, "P2 must deal boss damage");
        assert!(final_r1.revival_count >= 1, "revival must complete");
        assert!(final_r1.bearger_verified, "Bearger StateGraph hook verified");

        // Disconnect clients and wait for server #1 (or let it hit max_ticks if still running?
        // Actually send Disconnect so peers become empty, wait: server #1 exits when world.tick >= max_ticks,
        // so let's keep P1 sending nothing until server #1 finishes max_ticks? No, we already saved at ack.server_tick!).
        // Keep P1 connected briefly until server #1 finishes or use a smaller max_ticks wait.
        let join_deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < join_deadline && !server_thread.is_finished() {
            let _ = p1.poll_events();
            let _ = p2.poll_events();
            thread::sleep(Duration::from_millis(10));
        }
        server_thread.join().expect("join v08 server#1").expect("v08 server#1 clean exit");

        // Verify Schema >= v6 (current ODSV v7) on disk!
        let save_path = save_dir.join("day1_save.odsv");
        let raw = fs::read(&save_path).expect("read v08 ODSV file");
        assert_eq!(&raw[..4], b"ODSV");
        let odsv_ver = u32::from_le_bytes(raw[4..8].try_into().unwrap());
        assert!(odsv_ver >= 6, "expected ODSV schema >= 6, got {odsv_ver}");
        assert_eq!(odsv_ver, opendst_persistence::SURVIVAL_PERSISTENCE_SCHEMA_VERSION);

        // Cold restart server #2 with --resume-day1 on a fresh port!
        let mut cli2 = test_cli(save_dir.clone());
        cli2.scenario = Some("v08_raid_coop".into());
        cli2.resume_day1 = true;
        cli2.max_ticks = Some(u64::from(ack.server_tick) + 2);
        let (ready_tx2, ready_rx2) = mpsc::channel();
        let server_thread2 = thread::spawn(move || run_live_day1_server_inner(&cli2, Some(ready_tx2)));
        let address2 = ready_rx2
            .recv_timeout(Duration::from_secs(3))
            .expect("v08 resume server should publish bound address");

        let mut reconn = UdpClientTransport::connect(address2).expect("connect v08 reconnect client");
        let mut rseq = 1u32;
        send_hello(&mut reconn, "coop-reconn", &mut rseq);
        let mut reconn_hud: Option<PlayerHudSnapshot> = None;
        let mut reconn_raid: Option<RaidStatusSnapshot> = None;
        let r_deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < r_deadline && (reconn_hud.is_none() || reconn_raid.is_none()) {
            for event in reconn.poll_events().expect("poll reconnect client") {
                let TransportEvent::Message { payload, .. } = event else { continue };
                let (header, body) = decode_packet(&payload).expect("decode resumed v08 packet");
                match header.kind {
                    PacketKind::PlayerHudSnapshot => {
                        let d = PlayerHudSnapshot::decode(body).expect("decode resumed HUD");
                        if d.server_tick == ack.server_tick {
                            reconn_hud = Some(d);
                        }
                    }
                    PacketKind::RaidStatusSnapshot => {
                        let d = RaidStatusSnapshot::decode(body).expect("decode resumed RaidStatus");
                        if d.server_tick == ack.server_tick {
                            reconn_raid = Some(d);
                        }
                    }
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        let rhud = reconn_hud.expect("resumed server must send exact-tick PlayerHudSnapshot");
        let rraid = reconn_raid.expect("resumed server must send exact-tick RaidStatusSnapshot");
        assert_eq!(rhud.world_digest, ack.world_digest, "bit-exact cold-restart world_digest parity");
        assert!(rraid.chest_version > chest_ver);
        assert!(rraid.revival_count >= 1);
        assert!(rraid.hounds_killed >= 1);
        assert!(rraid.own_boss_damage_dealt > 0.0);

        server_thread2.join().expect("join v08 server#2").expect("v08 server#2 clean exit");
        fs::remove_dir_all(save_dir).expect("remove v08 test save dir");
    }

    #[test]
    fn v08_forged_client_tick_zero_cannot_preempt_peer_in_canonical_cas_ordering() {
        // Prove that a peer sending forged client_tick = 0 cannot preempt peer slot 0
        // under server-authoritative (server_tick, player_slot, client_seq) sorting.
        let mut world = Day1World::new_v08_raid_coop(2086);
        world.ensure_player(1);
        world.tick = 120;
        let chest_ver = world.v08.as_ref().unwrap().shared_chest.version;
        let authoritative_tick = world.tick as u32;

        let mut v0 = opendst_net::InputValidator::new(16);
        let mut v1 = opendst_net::InputValidator::new(16);

        // Peer 1 sends client_tick = 0 BEFORE Peer 0 sends client_tick = 120!
        let p1_pkt = ClientCommandPacket {
            client_seq: 1,
            client_tick: 0,
            kind: NetCommandKind::ContainerCasOp {
                container_id: 1,
                slot: 0,
                op_kind: 1, // Withdraw Spear
                item_kind: opendst_sim::survival::ItemKind::Spear as u8,
                count: 1,
                expected_version: chest_ver,
                client_op_id: 2222,
            },
        };
        let p0_pkt = ClientCommandPacket {
            client_seq: 1,
            client_tick: authoritative_tick,
            kind: NetCommandKind::ContainerCasOp {
                container_id: 1,
                slot: 0,
                op_kind: 1, // Withdraw Spear
                item_kind: opendst_sim::survival::ItemKind::Spear as u8,
                count: 1,
                expected_version: chest_ver,
                client_op_id: 1111,
            },
        };

        let val1 = v1.validate(p1_pkt, authoritative_tick).unwrap();
        let val0 = v0.validate(p0_pkt, authoritative_tick).unwrap();
        assert_eq!(val1.client_tick, authoritative_tick);
        assert_eq!(val0.client_tick, authoritative_tick);

        let mut commands = Vec::new();
        for (slot, val) in [(1u32, val1), (0u32, val0)] {
            let target_tick = authoritative_tick;
            let client_seq = val.client_seq;
            let mapped = map_day1_command(
                val.kind,
                slot,
                target_tick,
                client_seq,
                world.scenario,
                false,
            )
            .unwrap();
            commands.push((target_tick, slot, client_seq, mapped));
        }

        commands.sort_by_key(|(target_tick, player_slot, client_seq, _)| {
            (*target_tick, *player_slot, *client_seq)
        });
        let tick_commands: Vec<SurvivalCommand> =
            commands.into_iter().map(|(_, _, _, cmd)| cmd).collect();
        world.step_tick(1.0 / 30.0, 1.0, &tick_commands);

        let v08 = world.v08.as_ref().unwrap();
        assert!(
            v08.last_cas_by_player.get(&0).is_some_and(|c| c.accepted && c.client_op_id == 1111),
            "peer slot 0 must win canonical CAS order"
        );
        assert!(
            v08.last_cas_by_player.get(&1).is_some_and(|c| !c.accepted && c.client_op_id == 2222),
            "peer slot 1 with forged client_tick=0 must NOT preempt peer slot 0"
        );
    }

    fn alloc_free_udp_addr() -> SocketAddr {
        let s = UdpSocket::bind("127.0.0.1:0").expect("bind ephemeral udp");
        s.local_addr().expect("local addr")
    }

    #[test]
    fn live_v09_dual_shard_udp_ipc_migration_save_cold_restart_and_crash_rollback() {
        use opendst_sim::ItemKind;

        let base_dir = std::env::temp_dir().join(format!(
            "opendst-v09-dual-shard-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        let master_dir = base_dir.join("master");
        let caves_dir = base_dir.join("caves");
        fs::create_dir_all(&master_dir).unwrap();
        fs::create_dir_all(&caves_dir).unwrap();

        let m1_addr = alloc_free_udp_addr();
        let c1_addr = alloc_free_udp_addr();
        let ipc1_addr = alloc_free_udp_addr();

        let shared_token_1 = "test-v09-phase1-secret-token-a1b2c3d4".to_string();
        let mut cli_m1 = test_cli(master_dir.clone());
        cli_m1.serve = Some(m1_addr.to_string());
        cli_m1.scenario = Some("v09_caves_master".into());
        cli_m1.shard_role = Some(ShardRole::Master);
        cli_m1.shard_id = Some(0);
        cli_m1.shard_ipc = Some(ipc1_addr.to_string());
        cli_m1.peer_shard = Some(c1_addr.to_string());
        cli_m1.shard_token = Some(shared_token_1.clone());
        cli_m1.time_scale = 8.0;
        cli_m1.max_ticks = None;

        let mut cli_c1 = test_cli(caves_dir.clone());
        cli_c1.serve = Some(c1_addr.to_string());
        cli_c1.scenario = Some("v09_caves_under".into());
        cli_c1.shard_role = Some(ShardRole::Caves);
        cli_c1.shard_id = Some(1);
        cli_c1.shard_ipc = Some(ipc1_addr.to_string());
        cli_c1.peer_shard = Some(m1_addr.to_string());
        cli_c1.shard_token = Some(shared_token_1);
        cli_c1.time_scale = 8.0;
        cli_c1.max_ticks = None;

        let stop1 = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop1_m = std::sync::Arc::clone(&stop1);
        let stop1_c = std::sync::Arc::clone(&stop1);
        let (m1_tx, m1_rx) = mpsc::channel();
        let (c1_tx, c1_rx) = mpsc::channel();
        let m1_thread = thread::spawn(move || run_live_day1_server_with_stop(&cli_m1, Some(m1_tx), Some(stop1_m)));
        let c1_thread = thread::spawn(move || run_live_day1_server_with_stop(&cli_c1, Some(c1_tx), Some(stop1_c)));
        let m1_bound = m1_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let c1_bound = c1_rx.recv_timeout(Duration::from_secs(3)).unwrap();

        let send_cmd = |client: &mut UdpClientTransport, seq: &mut u32, tick: u32, kind: NetCommandKind| {
            let cmd = ClientCommandPacket {
                client_seq: *seq,
                client_tick: tick,
                kind,
            };
            let pkt = encode_packet(PacketKind::ClientCommand, *seq as u16, tick, &cmd.encode()).unwrap();
            *seq += 1;
            client.send(DeliveryMode::ReliableOrdered, &pkt).unwrap();
        };

        // 1. Connect to Master #1, wait for peer IPC connected, walk to cave_entrance (6,0), UsePortal(1).
        let mut client = UdpClientTransport::connect(m1_bound).unwrap();
        let hello = encode_packet(PacketKind::ClientHello, 1, 0, &ClientHello { name: "v09-p0".into() }.encode()).unwrap();
        client.send(DeliveryMode::ReliableOrdered, &hello).unwrap();
        let mut seq = 1u32;
        let mut peer_ready = false;
        let mut redirect_to_caves: Option<ShardRedirect> = None;
        let mut last_hud: Option<PlayerHudSnapshot> = None;
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline && redirect_to_caves.is_none() {
            for ev in client.poll_events().unwrap() {
                if let TransportEvent::Message { payload, .. } = ev {
                    if let Ok((hdr, body)) = decode_packet(&payload) {
                        match hdr.kind {
                            PacketKind::PlayerHudSnapshot => {
                                if let Ok(h) = PlayerHudSnapshot::decode(body) {
                                    last_hud = Some(h);
                                }
                            }
                            PacketKind::CaveStatusSnapshot => {
                                if let Ok(c) = CaveStatusSnapshot::decode(body) {
                                    assert_eq!(c.duplicate_item_uids, 0);
                                    assert_eq!(c.max_simultaneous_shards, 1);
                                    if c.peer_connected {
                                        peer_ready = true;
                                    }
                                }
                            }
                            PacketKind::ShardRedirect => {
                                redirect_to_caves = Some(ShardRedirect::decode(body).unwrap());
                            }
                            _ => {}
                        }
                    }
                }
            }
            if peer_ready {
                if let Some(h) = &last_hud {
                    let (px, _) = QuantizedEntityNetState::to_world_pos(h.player_x_q16, h.player_z_q16);
                    if px < 4.5 {
                        send_cmd(&mut client, &mut seq, h.server_tick, NetCommandKind::MoveIntent { x: 1.0, z: 0.0 });
                    } else {
                        send_cmd(&mut client, &mut seq, h.server_tick, NetCommandKind::UsePortal { portal_id: 1 });
                    }
                }
            }
            thread::sleep(Duration::from_millis(12));
        }
        let redir_c = redirect_to_caves.expect("must receive ShardRedirect to Caves");
        assert_eq!(redir_c.target_port, c1_bound.port());
        assert_eq!(redir_c.target_shard_id, 1);
        assert_eq!(redir_c.migration_epoch, 1);
        let _ = client.disconnect();

        // 2. Connect to Caves #1 with ClientShardJoin, verify ShardTransferAck & zero-Charlie cave arrival,
        //    then return via cave_exit (portal_id=101) back to Master #1!
        let mut caves_cli = UdpClientTransport::connect(c1_bound).unwrap();
        let join_c = ClientShardJoin {
            player_id: redir_c.player_id,
            transfer_id: redir_c.transfer_id,
            migration_epoch: redir_c.migration_epoch,
            one_time_ticket: redir_c.one_time_ticket,
        };
        let join_pkt = encode_packet(PacketKind::ClientShardJoin, 1, 0, &join_c.encode()).unwrap();
        caves_cli.send(DeliveryMode::ReliableOrdered, &join_pkt).unwrap();

        let mut cseq = 1u32;
        let mut ack_c: Option<ShardTransferAck> = None;
        let mut redirect_to_master: Option<ShardRedirect> = None;
        let mut caves_hud: Option<PlayerHudSnapshot> = None;
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline && redirect_to_master.is_none() {
            for ev in caves_cli.poll_events().unwrap() {
                if let TransportEvent::Message { payload, .. } = ev {
                    if let Ok((hdr, body)) = decode_packet(&payload) {
                        match hdr.kind {
                            PacketKind::ShardTransferAck => {
                                ack_c = Some(ShardTransferAck::decode(body).unwrap());
                            }
                            PacketKind::PlayerHudSnapshot => {
                                if let Ok(h) = PlayerHudSnapshot::decode(body) {
                                    assert_eq!(h.charlie_hits, 0, "charlie_hits must stay 0 in caves");
                                    caves_hud = Some(h);
                                }
                            }
                            PacketKind::CaveStatusSnapshot => {
                                if let Ok(c) = CaveStatusSnapshot::decode(body) {
                                    assert_eq!(c.shard_id, 1);
                                    assert_eq!(c.duplicate_item_uids, 0);
                                    assert_eq!(c.max_simultaneous_shards, 1);
                                }
                            }
                            PacketKind::ShardRedirect => {
                                redirect_to_master = Some(ShardRedirect::decode(body).unwrap());
                            }
                            _ => {}
                        }
                    }
                }
            }
            if ack_c.is_some() {
                if let Some(h) = &caves_hud {
                    if h.server_tick >= 4 {
                        send_cmd(&mut caves_cli, &mut cseq, h.server_tick, NetCommandKind::UsePortal { portal_id: 101 });
                    }
                }
            }
            thread::sleep(Duration::from_millis(12));
        }
        let ack_c = ack_c.expect("must receive Caves ShardTransferAck");
        assert!(ack_c.accepted && ack_c.shard_id == 1 && ack_c.migration_epoch == 1);
        assert_eq!(ack_c.item_conservation_hash, redir_c.item_conservation_hash);
        let redir_m = redirect_to_master.expect("must receive ShardRedirect back to Master");
        assert_eq!(redir_m.target_port, m1_bound.port());
        assert_eq!(redir_m.target_shard_id, 0);
        assert_eq!(redir_m.migration_epoch, 2);
        let _ = caves_cli.disconnect();

        // 3. Rejoin Master #1 with ClientShardJoin, issue coordinated RequestSave, wait for BOTH SaveAck and peer_save_ack_ok!
        let mut master_cli = UdpClientTransport::connect(m1_bound).unwrap();
        let join_m = ClientShardJoin {
            player_id: redir_m.player_id,
            transfer_id: redir_m.transfer_id,
            migration_epoch: redir_m.migration_epoch,
            one_time_ticket: redir_m.one_time_ticket,
        };
        let join_m_pkt = encode_packet(PacketKind::ClientShardJoin, 1, 0, &join_m.encode()).unwrap();
        master_cli.send(DeliveryMode::ReliableOrdered, &join_m_pkt).unwrap();

        let mut mseq = 1u32;
        let mut ack_m: Option<ShardTransferAck> = None;
        let mut save_sent = false;
        let mut master_save_ack: Option<SaveAck> = None;
        let mut peer_save_ok = false;
        let mut saved_caves_digest = [0u8; 16];
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline && !(master_save_ack.is_some() && peer_save_ok) {
            for ev in master_cli.poll_events().unwrap() {
                if let TransportEvent::Message { payload, .. } = ev {
                    if let Ok((hdr, body)) = decode_packet(&payload) {
                        match hdr.kind {
                            PacketKind::ShardTransferAck => {
                                ack_m = Some(ShardTransferAck::decode(body).unwrap());
                            }
                            PacketKind::SaveAck => {
                                master_save_ack = Some(SaveAck::decode(body).unwrap());
                            }
                            PacketKind::CaveStatusSnapshot => {
                                if let Ok(c) = CaveStatusSnapshot::decode(body) {
                                    assert_eq!(c.duplicate_item_uids, 0);
                                    assert_eq!(c.max_simultaneous_shards, 1);
                                    if c.peer_save_ack_ok {
                                        peer_save_ok = true;
                                        saved_caves_digest = c.peer_world_digest;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            if ack_m.is_some() && !save_sent {
                send_cmd(&mut master_cli, &mut mseq, 50, NetCommandKind::RequestSave);
                save_sent = true;
            }
            thread::sleep(Duration::from_millis(12));
        }
        let ack_m = ack_m.expect("must receive Master return ShardTransferAck");
        assert!(ack_m.accepted && ack_m.shard_id == 0 && ack_m.migration_epoch == 2);
        let master_save_ack = master_save_ack.expect("must receive Master SaveAck");
        assert!(master_save_ack.saved_ok);
        assert!(peer_save_ok, "must receive coordinated Caves peer_save_ack_ok");
        assert_ne!(saved_caves_digest, [0u8; 16]);
        let _ = master_cli.disconnect();
        stop1.store(true, std::sync::atomic::Ordering::Relaxed);
        m1_thread.join().unwrap().unwrap();
        c1_thread.join().unwrap().unwrap();

        // Verify persisted Schema v8 (current) ODSV files and clean WAL files on disk right away.
        for dir in [&master_dir, &caves_dir] {
            let odsv = fs::read(day1_save_path(dir)).expect("odsv file exists");
            assert_eq!(&odsv[..4], b"ODSV");
            assert_eq!(
                u32::from_le_bytes(odsv[4..8].try_into().unwrap()),
                opendst_persistence::SURVIVAL_PERSISTENCE_SCHEMA_VERSION
            );
            let wal_txt = fs::read_to_string(dir.join("migration_wal.json")).expect("wal json exists");
            assert!(!wal_txt.contains("PendingOut"), "no stuck PendingOut in {dir:?}");
            assert!(!wal_txt.contains("Staging"), "no stuck Staging in {dir:?}");
        }

        // Verify saved digests directly from disk match live SaveAck and peer_world_digest.
        let disk_master = load_day1_world(&master_dir).unwrap();
        let disk_caves = load_day1_world(&caves_dir).unwrap();
        assert_eq!(disk_master.survival_digest(), master_save_ack.world_digest);
        assert_eq!(disk_caves.survival_digest(), saved_caves_digest);
        assert_eq!(disk_master.players.len(), 1);
        assert!(disk_caves.players.is_empty());
        assert_eq!(disk_master.players[0].slots[0].item, ItemKind::Twigs);

        // 4. Cold-restart BOTH Master #2 and Caves #2 on fresh ports with --resume-day1 and prove bit-exact parity!
        let m2_addr = alloc_free_udp_addr();
        let c2_addr = alloc_free_udp_addr();
        let ipc2_addr = alloc_free_udp_addr();
        let shared_token_2 = "test-v09-phase2-secret-token-e5f60718".to_string();
        let mut cli_m2 = test_cli(master_dir.clone());
        cli_m2.serve = Some(m2_addr.to_string());
        cli_m2.scenario = Some("v09_caves_master".into());
        cli_m2.resume_day1 = true;
        cli_m2.shard_role = Some(ShardRole::Master);
        cli_m2.shard_id = Some(0);
        cli_m2.shard_ipc = Some(ipc2_addr.to_string());
        cli_m2.peer_shard = Some(c2_addr.to_string());
        cli_m2.shard_token = Some(shared_token_2.clone());
        cli_m2.max_ticks = None;

        let mut cli_c2 = test_cli(caves_dir.clone());
        cli_c2.serve = Some(c2_addr.to_string());
        cli_c2.scenario = Some("v09_caves_under".into());
        cli_c2.resume_day1 = true;
        cli_c2.shard_role = Some(ShardRole::Caves);
        cli_c2.shard_id = Some(1);
        cli_c2.shard_ipc = Some(ipc2_addr.to_string());
        cli_c2.peer_shard = Some(m2_addr.to_string());
        cli_c2.shard_token = Some(shared_token_2);
        cli_c2.max_ticks = None;

        let stop2 = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop2_m = std::sync::Arc::clone(&stop2);
        let stop2_c = std::sync::Arc::clone(&stop2);
        let (m2_tx, m2_rx) = mpsc::channel();
        let (c2_tx, c2_rx) = mpsc::channel();
        let m2_thread = thread::spawn(move || run_live_day1_server_with_stop(&cli_m2, Some(m2_tx), Some(stop2_m)));
        let c2_thread = thread::spawn(move || run_live_day1_server_with_stop(&cli_c2, Some(c2_tx), Some(stop2_c)));
        let m2_bound = m2_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let _c2_bound = c2_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        // Allow Caves #2 -> Master #2 Hello handshake to sync peer_world_digest.
        thread::sleep(Duration::from_millis(120));

        let mut reconn = UdpClientTransport::connect(m2_bound).unwrap();
        let hello2 = encode_packet(PacketKind::ClientHello, 1, 0, &ClientHello { name: "v09-reconn".into() }.encode()).unwrap();
        reconn.send(DeliveryMode::ReliableOrdered, &hello2).unwrap();
        let mut r_hud: Option<PlayerHudSnapshot> = None;
        let mut r_cave: Option<CaveStatusSnapshot> = None;
        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline && !(r_hud.is_some() && r_cave.as_ref().is_some_and(|c| c.peer_connected)) {
            for ev in reconn.poll_events().unwrap() {
                if let TransportEvent::Message { payload, .. } = ev {
                    if let Ok((hdr, body)) = decode_packet(&payload) {
                        match hdr.kind {
                            PacketKind::PlayerHudSnapshot => r_hud = PlayerHudSnapshot::decode(body).ok(),
                            PacketKind::CaveStatusSnapshot => r_cave = CaveStatusSnapshot::decode(body).ok(),
                            _ => {}
                        }
                    }
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        let rhud = r_hud.expect("Master #2 must send PlayerHudSnapshot");
        let rcave = r_cave.expect("Master #2 must send CaveStatusSnapshot");
        assert_eq!(rhud.world_digest, master_save_ack.world_digest, "bit-exact Master cold-restart parity");
        assert_eq!(rcave.peer_world_digest, saved_caves_digest, "bit-exact Caves cold-restart parity");
        assert_eq!(rcave.migration_epoch, 2);
        assert_eq!(rcave.duplicate_item_uids, 0);
        assert_eq!(rcave.max_simultaneous_shards, 1);
        let _ = reconn.disconnect();

        // 5. Crash-rollback recovery verification: simulate crash mid-transfer (PendingOut on Master, Staging on Caves).
        let mut crash_m = Day1World::new_v09_caves_master(1337);
        let mut crash_c = Day1World::new_v09_caves_under(1337);
        let pre_count = crash_m.v09_player_item_count_total(0);
        let payload = crash_m
            .v09_export_player_migration_payload(0, 99, ShardKind::Caves, 101, 0x9999)
            .unwrap();
        crash_m.v09_remove_migrated_player(payload.player_id, 1);
        crash_m.v09_record_wal(ShardWalRecord {
            transfer_id: 99,
            player_id: payload.player_id,
            migration_epoch: payload.migration_epoch,
            source_shard: 0,
            target_shard: 1,
            state: ShardWalState::PendingOut,
            item_conservation_hash: payload.item_conservation_hash.to_hex(),
            tick: 10,
            payload: Some(payload.clone()),
        });
        crash_c.v09_record_wal(ShardWalRecord {
            transfer_id: 99,
            player_id: payload.player_id,
            migration_epoch: payload.migration_epoch,
            source_shard: 0,
            target_shard: 1,
            state: ShardWalState::Staging,
            item_conservation_hash: payload.item_conservation_hash.to_hex(),
            tick: 10,
            payload: Some(payload),
        });
        assert_eq!(crash_m.v09_recover_incomplete_wal(), 1);
        assert_eq!(crash_c.v09_recover_incomplete_wal(), 1);
        assert_eq!(crash_m.players.len(), 1, "PendingOut must roll back player onto Master");
        assert!(crash_c.players.is_empty(), "Uncommitted Staging must be purged on Caves");
        assert_eq!(crash_m.v09_player_item_count_total(0), pre_count, "Zero item loss on crash rollback");
        assert_eq!(crash_m.v09_duplicate_item_uid_count(), 0);

        stop2.store(true, std::sync::atomic::Ordering::Relaxed);
        m2_thread.join().unwrap().unwrap();
        c2_thread.join().unwrap().unwrap();
        let _ = fs::remove_dir_all(base_dir);
    }

    #[test]
    fn v09_ipc_crypto_vectors_and_security_hardening() {
        // RFC 4231 Test Case 1: Key = 0x0b * 20, Data = "Hi There"
        let mac1 = hmac_sha256(&[0x0bu8; 20], b"Hi There");
        let expected1: [u8; 32] = [
            0xb0, 0x34, 0x4c, 0x61, 0xd8, 0xdb, 0x38, 0x53,
            0x5c, 0xa8, 0xaf, 0xce, 0xaf, 0x0b, 0xf1, 0x2b,
            0x88, 0x1d, 0xc2, 0x00, 0xc9, 0x83, 0x3d, 0xa7,
            0x26, 0xe9, 0x37, 0x6c, 0x2e, 0x32, 0xcf, 0xf7,
        ];
        assert_eq!(mac1, expected1, "RFC 4231 Test Case 1 mismatch");

        // RFC 4231 Test Case 2: Key = "Jefe", Data = "what do ya want for nothing?"
        let mac2 = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        let expected2: [u8; 32] = [
            0x5b, 0xdc, 0xc1, 0x46, 0xbf, 0x60, 0x75, 0x4e,
            0x6a, 0x04, 0x24, 0x26, 0x08, 0x95, 0x75, 0xc7,
            0x5a, 0x00, 0x3f, 0x08, 0x9d, 0x27, 0x39, 0x83,
            0x9d, 0xec, 0x58, 0xb9, 0x64, 0xec, 0x38, 0x43,
        ];
        assert_eq!(mac2, expected2, "RFC 4231 Test Case 2 mismatch");

        // Ephemeral default tokens (when --shard-token is omitted) must be unpredictable OS entropy.
        let tmp = std::env::temp_dir().join(format!("opendst-v09-ipc-sec-{}", std::process::id()));
        let mut cli_no_tok = test_cli(tmp.clone());
        cli_no_tok.shard_token = None;
        let k1 = derive_shard_auth_key(&cli_no_tok).unwrap();
        let k2 = derive_shard_auth_key(&cli_no_tok).unwrap();
        assert_ne!(k1, k2, "ephemeral default IPC auth keys must be random per launch");

        // Setup live Master + legitimate Caves IPC sockets with explicit shared token.
        let secret = "super-secret-v09-ipc-token-9f8e7d6c";
        let ipc_addr = alloc_free_udp_addr();
        let mut cli_tok = test_cli(tmp.clone());
        cli_tok.shard_token = Some(secret.to_string());
        let mut master = ShardIpcLink::open(ShardRole::Master, &ipc_addr.to_string(), &cli_tok).unwrap();
        let caves = ShardIpcLink::open(ShardRole::Caves, &ipc_addr.to_string(), &cli_tok).unwrap();

        // send_peer before pin must return explicit Err (Finding 10).
        assert!(master
            .send_peer(&ShardIpcMessage::PeerSaveRequest { request_id: 1 })
            .is_err());

        // Wire frame MUST NEVER contain raw plaintext token bytes!
        let hello_msg = ShardIpcMessage::Hello {
            shard_id: 1,
            shard_kind: 1,
            serve_port: 22222,
            world_digest: [0x11; 16],
        };
        let frame_seq1 = caves.encode_frame(1, &hello_msg).unwrap();
        assert!(
            !frame_seq1
                .windows(secret.len())
                .any(|w| w == secret.as_bytes()),
            "raw --shard-token must never appear in plaintext on wire"
        );

        // 1. Forged MAC packet is strictly rejected & does NOT pin peer_ipc_addr.
        let mut forged = frame_seq1.clone();
        forged[20] ^= 0xFF;
        caves.socket.send_to(&forged, ipc_addr).unwrap();
        thread::sleep(Duration::from_millis(15));
        assert!(master.poll().is_empty(), "forged HMAC packet must be rejected");
        assert!(master.peer_ipc_addr.is_none());

        // 2. Non-Hello authenticated message from unpinned peer is strictly rejected.
        let pre_hello_frame = caves
            .encode_frame(1, &ShardIpcMessage::PeerSaveRequest { request_id: 99 })
            .unwrap();
        caves.socket.send_to(&pre_hello_frame, ipc_addr).unwrap();
        thread::sleep(Duration::from_millis(15));
        assert!(master.poll().is_empty(), "non-Hello from unpinned peer must be rejected");
        assert!(master.peer_ipc_addr.is_none());

        // 3. Valid Hello pins peer_ipc_addr on Master (use seq 2 since seq 1 already advanced replay window? No, seq 1 was valid HMAC so replay accepted seq 1 before rejecting non-Hello; use seq 2).
        let frame_seq2 = caves.encode_frame(2, &hello_msg).unwrap();
        caves.socket.send_to(&frame_seq2, ipc_addr).unwrap();
        thread::sleep(Duration::from_millis(15));
        let got = master.poll();
        assert_eq!(got.len(), 1);
        let pinned = master.peer_ipc_addr.expect("Master must pin Caves addr on valid Hello");
        assert_eq!(pinned, caves.socket.local_addr().unwrap());

        // 4. Replaying exact seq=2 packet is strictly rejected!
        caves.socket.send_to(&frame_seq2, ipc_addr).unwrap();
        thread::sleep(Duration::from_millis(15));
        assert!(master.poll().is_empty(), "replayed seq=2 packet must be rejected");

        // 5. Unauthorized second socket hijack attempt (EVEN WITH VALID SHARED KEY AND FRESH SEQ) is strictly rejected!
        let attacker = ShardIpcLink::open(ShardRole::Caves, &ipc_addr.to_string(), &cli_tok).unwrap();
        let hijack_frame = attacker.encode_frame(10, &hello_msg).unwrap();
        attacker.socket.send_to(&hijack_frame, ipc_addr).unwrap();
        thread::sleep(Duration::from_millis(15));
        assert!(master.poll().is_empty(), "unauthorized src_addr hijack must be rejected");
        assert_eq!(master.peer_ipc_addr, Some(pinned), "pinned peer_ipc_addr must never be overwritten");

        // 6. Advance to seq 200 on legitimate peer, then verify stale seq 50 (>128 behind) is rejected!
        let frame_seq200 = caves
            .encode_frame(200, &ShardIpcMessage::PeerSaveRequest { request_id: 2 })
            .unwrap();
        caves.socket.send_to(&frame_seq200, ipc_addr).unwrap();
        thread::sleep(Duration::from_millis(15));
        assert_eq!(master.poll().len(), 1);

        let frame_stale = caves
            .encode_frame(50, &ShardIpcMessage::PeerSaveRequest { request_id: 3 })
            .unwrap();
        caves.socket.send_to(&frame_stale, ipc_addr).unwrap();
        thread::sleep(Duration::from_millis(15));
        assert!(master.poll().is_empty(), "stale seq (>128 behind) must be rejected");

        // 7. WAL write error propagation (Finding 10): writing into a path whose parent is an existing file returns Err.
        let file_as_dir = std::env::temp_dir().join(format!("opendst-v09-wal-err-{}.txt", std::process::id()));
        fs::write(&file_as_dir, b"blocker").unwrap();
        let w = Day1World::new_v09_caves_master(1337);
        assert!(write_migration_wal_json(&file_as_dir, &w).is_err());
        let _ = fs::remove_file(&file_as_dir);
    }

    #[test]
    fn v09_dual_shard_crash_recovery_wal_reconciliation() {
        // Test BOTH crash windows on live dual-shard --resume-day1 reboot:
        // Case A: Target CommittedIn durably before Master learned -> Master reconciles to CommittedOut (ZERO split-brain!).
        // Case B: Target crashed while Staging (never CommittedIn) -> Master reconciles to clean in-place Rollback (ZERO item loss, ZERO rollback_errors!).
        let base_a = std::env::temp_dir().join(format!(
            "opendst-v09-reconcile-a-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        let master_dir_a = base_a.join("master");
        let caves_dir_a = base_a.join("caves");
        fs::create_dir_all(&master_dir_a).unwrap();
        fs::create_dir_all(&caves_dir_a).unwrap();

        let mut master_a = Day1World::new_v09_caves_master(1337);
        let mut caves_a = Day1World::new_v09_caves_under(1337);
        let payload_a = master_a
            .v09_export_player_migration_payload(0, 501, ShardKind::Caves, 101, 0xAAAA_1111)
            .unwrap();
        // Master crashes while still holding player + PendingOut WAL (never learned Caves committed!).
        master_a.v09_record_wal(ShardWalRecord {
            transfer_id: 501,
            player_id: payload_a.player_id,
            migration_epoch: payload_a.migration_epoch,
            source_shard: 0,
            target_shard: 1,
            state: ShardWalState::PendingOut,
            item_conservation_hash: payload_a.item_conservation_hash.to_hex(),
            tick: 12,
            payload: Some(payload_a.clone()),
        });
        // Caves committed player in and persisted CommittedIn WAL + save before crash.
        caves_a.v09_import_player_migration_payload(&payload_a, 101).unwrap();
        caves_a.v09_record_wal(ShardWalRecord {
            transfer_id: 501,
            player_id: payload_a.player_id,
            migration_epoch: payload_a.migration_epoch,
            source_shard: 0,
            target_shard: 1,
            state: ShardWalState::CommittedIn,
            item_conservation_hash: payload_a.item_conservation_hash.to_hex(),
            tick: 12,
            payload: None,
        });
        opendst_persistence::write_day1_save_atomic(day1_save_path(&master_dir_a), &master_a).unwrap();
        write_migration_wal_json(&master_dir_a, &master_a).unwrap();
        opendst_persistence::write_day1_save_atomic(day1_save_path(&caves_dir_a), &caves_a).unwrap();
        write_migration_wal_json(&caves_dir_a, &caves_a).unwrap();

        let m_addr = alloc_free_udp_addr();
        let c_addr = alloc_free_udp_addr();
        let ipc_addr = alloc_free_udp_addr();
        let tok_a = "reconcile-case-a-secret-token".to_string();

        let mut cli_m = test_cli(master_dir_a.clone());
        cli_m.serve = Some(m_addr.to_string());
        cli_m.scenario = Some("v09_caves_master".into());
        cli_m.resume_day1 = true;
        cli_m.shard_role = Some(ShardRole::Master);
        cli_m.shard_id = Some(0);
        cli_m.shard_ipc = Some(ipc_addr.to_string());
        cli_m.peer_shard = Some(c_addr.to_string());
        cli_m.shard_token = Some(tok_a.clone());
        cli_m.max_ticks = None;

        let mut cli_c = test_cli(caves_dir_a.clone());
        cli_c.serve = Some(c_addr.to_string());
        cli_c.scenario = Some("v09_caves_under".into());
        cli_c.resume_day1 = true;
        cli_c.shard_role = Some(ShardRole::Caves);
        cli_c.shard_id = Some(1);
        cli_c.shard_ipc = Some(ipc_addr.to_string());
        cli_c.peer_shard = Some(m_addr.to_string());
        cli_c.shard_token = Some(tok_a);
        cli_c.max_ticks = None;

        let stop_a = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (mtx, mrx) = mpsc::channel();
        let (ctx, crx) = mpsc::channel();
        let sm = std::sync::Arc::clone(&stop_a);
        let sc = std::sync::Arc::clone(&stop_a);
        let mt = thread::spawn(move || run_live_day1_server_with_stop(&cli_m, Some(mtx), Some(sm)));
        let ct = thread::spawn(move || run_live_day1_server_with_stop(&cli_c, Some(ctx), Some(sc)));
        let _ = mrx.recv_timeout(Duration::from_secs(3)).unwrap();
        let _ = crx.recv_timeout(Duration::from_secs(3)).unwrap();

        // Wait until Master's WAL on disk transitions from PendingOut -> CommittedOut.
        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline {
            if let Ok(Some(entries)) = read_migration_wal_json(&master_dir_a) {
                if entries
                    .iter()
                    .any(|r| r.transfer_id == 501 && r.state == ShardWalState::CommittedOut)
                {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(20));
        }
        stop_a.store(true, std::sync::atomic::Ordering::Relaxed);
        mt.join().unwrap().unwrap();
        ct.join().unwrap().unwrap();

        let rec_master_a = load_day1_world(&master_dir_a).unwrap();
        let rec_caves_a = load_day1_world(&caves_dir_a).unwrap();
        assert!(
            rec_master_a.players.is_empty(),
            "Case A: Master must finalize CommittedOut and remove player (zero split-brain!)"
        );
        assert_eq!(rec_caves_a.players.len(), 1, "Case A: Caves must remain sole home");
        assert!(rec_master_a.v09.as_ref().unwrap().pending_out_players.is_empty());
        let wal_a = read_migration_wal_json(&master_dir_a).unwrap().unwrap();
        assert!(wal_a
            .iter()
            .any(|r| r.transfer_id == 501 && r.state == ShardWalState::CommittedOut));
        let _ = fs::remove_dir_all(&base_a);

        // Case B: Target crashed before CommittedIn (only Staging) -> Master cleanly rolls back in place!
        let base_b = std::env::temp_dir().join(format!(
            "opendst-v09-reconcile-b-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        let master_dir_b = base_b.join("master");
        let caves_dir_b = base_b.join("caves");
        fs::create_dir_all(&master_dir_b).unwrap();
        fs::create_dir_all(&caves_dir_b).unwrap();

        let mut master_b = Day1World::new_v09_caves_master(1337);
        master_b.players[0].x = 4.25;
        master_b.players[0].z = -1.75;
        let pre_items_b = master_b.v09_player_item_count_total(0);
        let mut caves_b = Day1World::new_v09_caves_under(1337);
        let payload_b = master_b
            .v09_export_player_migration_payload(0, 602, ShardKind::Caves, 101, 0xBBBB_2222)
            .unwrap();
        master_b.v09_record_wal(ShardWalRecord {
            transfer_id: 602,
            player_id: payload_b.player_id,
            migration_epoch: payload_b.migration_epoch,
            source_shard: 0,
            target_shard: 1,
            state: ShardWalState::PendingOut,
            item_conservation_hash: payload_b.item_conservation_hash.to_hex(),
            tick: 15,
            payload: Some(payload_b.clone()),
        });
        caves_b.v09_record_wal(ShardWalRecord {
            transfer_id: 602,
            player_id: payload_b.player_id,
            migration_epoch: payload_b.migration_epoch,
            source_shard: 0,
            target_shard: 1,
            state: ShardWalState::Staging,
            item_conservation_hash: payload_b.item_conservation_hash.to_hex(),
            tick: 15,
            payload: Some(payload_b),
        });
        opendst_persistence::write_day1_save_atomic(day1_save_path(&master_dir_b), &master_b).unwrap();
        write_migration_wal_json(&master_dir_b, &master_b).unwrap();
        opendst_persistence::write_day1_save_atomic(day1_save_path(&caves_dir_b), &caves_b).unwrap();
        write_migration_wal_json(&caves_dir_b, &caves_b).unwrap();

        let mb_addr = alloc_free_udp_addr();
        let cb_addr = alloc_free_udp_addr();
        let ipcb_addr = alloc_free_udp_addr();
        let tok_b = "reconcile-case-b-secret-token".to_string();

        let mut cli_mb = test_cli(master_dir_b.clone());
        cli_mb.serve = Some(mb_addr.to_string());
        cli_mb.scenario = Some("v09_caves_master".into());
        cli_mb.resume_day1 = true;
        cli_mb.shard_role = Some(ShardRole::Master);
        cli_mb.shard_id = Some(0);
        cli_mb.shard_ipc = Some(ipcb_addr.to_string());
        cli_mb.peer_shard = Some(cb_addr.to_string());
        cli_mb.shard_token = Some(tok_b.clone());
        cli_mb.max_ticks = None;

        let mut cli_cb = test_cli(caves_dir_b.clone());
        cli_cb.serve = Some(cb_addr.to_string());
        cli_cb.scenario = Some("v09_caves_under".into());
        cli_cb.resume_day1 = true;
        cli_cb.shard_role = Some(ShardRole::Caves);
        cli_cb.shard_id = Some(1);
        cli_cb.shard_ipc = Some(ipcb_addr.to_string());
        cli_cb.peer_shard = Some(mb_addr.to_string());
        cli_cb.shard_token = Some(tok_b);
        cli_cb.max_ticks = None;

        let stop_b = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (mtx, mrx) = mpsc::channel();
        let (ctx, crx) = mpsc::channel();
        let sm = std::sync::Arc::clone(&stop_b);
        let sc = std::sync::Arc::clone(&stop_b);
        let mt = thread::spawn(move || run_live_day1_server_with_stop(&cli_mb, Some(mtx), Some(sm)));
        let ct = thread::spawn(move || run_live_day1_server_with_stop(&cli_cb, Some(ctx), Some(sc)));
        let _ = mrx.recv_timeout(Duration::from_secs(3)).unwrap();
        let _ = crx.recv_timeout(Duration::from_secs(3)).unwrap();

        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline {
            if let Ok(Some(entries)) = read_migration_wal_json(&master_dir_b) {
                if entries
                    .iter()
                    .any(|r| r.transfer_id == 602 && r.state == ShardWalState::RolledBack)
                {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(20));
        }
        stop_b.store(true, std::sync::atomic::Ordering::Relaxed);
        mt.join().unwrap().unwrap();
        ct.join().unwrap().unwrap();

        let rec_master_b = load_day1_world(&master_dir_b).unwrap();
        let rec_caves_b = load_day1_world(&caves_dir_b).unwrap();
        assert_eq!(rec_master_b.players.len(), 1, "Case B: Master must roll back player cleanly");
        assert!(rec_caves_b.players.is_empty(), "Case B: Caves must have purged Staging");
        assert!(rec_master_b.v09.as_ref().unwrap().pending_out_players.is_empty());
        assert_eq!(rec_master_b.players[0].x, 4.25, "exact pre-migration x preserved");
        assert_eq!(rec_master_b.players[0].z, -1.75, "exact pre-migration z preserved");
        assert_eq!(rec_master_b.v09_player_item_count_total(0), pre_items_b);
        assert_eq!(rec_master_b.v09.as_ref().unwrap().rollback_errors, 0);
        let wal_cb = read_migration_wal_json(&caves_dir_b).unwrap().unwrap();
        assert!(wal_cb
            .iter()
            .all(|r| r.state != ShardWalState::Staging && r.state != ShardWalState::PendingOut));
        let _ = fs::remove_dir_all(&base_b);
    }

    #[test]
    fn v09_late_transfer_rollback_after_committed_out_and_coordinated_save_ack_guards() {
        // Test Findings 4 & 6 with a live Master server + controlled authenticated peer IPC socket:
        // 1. Coordinated SaveAck waits for PeerSaveAck, returns saved_ok=false when peer reports failure!
        // 2. Late TransferRollback after CommittedOut (prepared_ok=true) is strictly ignored (zero split-brain)!
        let base = std::env::temp_dir().join(format!(
            "opendst-v09-guards-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        fs::create_dir_all(&base).unwrap();
        let m_addr = alloc_free_udp_addr();
        let fake_caves_pub = alloc_free_udp_addr();
        let ipc_addr = alloc_free_udp_addr();
        let tok = "guards-test-secret-token-7788".to_string();

        let mut cli_m = test_cli(base.clone());
        cli_m.serve = Some(m_addr.to_string());
        cli_m.scenario = Some("v09_caves_master".into());
        cli_m.shard_role = Some(ShardRole::Master);
        cli_m.shard_id = Some(0);
        cli_m.shard_ipc = Some(ipc_addr.to_string());
        cli_m.peer_shard = Some(fake_caves_pub.to_string());
        cli_m.shard_token = Some(tok.clone());
        cli_m.time_scale = 8.0;
        cli_m.max_ticks = None;

        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_m = std::sync::Arc::clone(&stop);
        let (mtx, mrx) = mpsc::channel();
        let mt = thread::spawn(move || run_live_day1_server_with_stop(&cli_m, Some(mtx), Some(stop_m)));
        let m_bound = mrx.recv_timeout(Duration::from_secs(3)).unwrap();

        let mut cli_peer = test_cli(base.clone());
        cli_peer.shard_token = Some(tok);
        let mut peer_ipc = ShardIpcLink::open(ShardRole::Caves, &ipc_addr.to_string(), &cli_peer).unwrap();
        peer_ipc
            .send_peer(&ShardIpcMessage::Hello {
                shard_id: 1,
                shard_kind: 1,
                serve_port: fake_caves_pub.port(),
                world_digest: [0x22; 16],
            })
            .unwrap();
        // Wait for HelloAck
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut hello_acked = false;
        while Instant::now() < deadline && !hello_acked {
            for (_, msg) in peer_ipc.poll() {
                if matches!(msg, ShardIpcMessage::HelloAck { .. }) {
                    hello_acked = true;
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(hello_acked);

        let mut client = UdpClientTransport::connect(m_bound).unwrap();
        let hello = encode_packet(PacketKind::ClientHello, 1, 0, &ClientHello { name: "g".into() }.encode()).unwrap();
        client.send(DeliveryMode::ReliableOrdered, &hello).unwrap();
        let mut seq = 1u32;
        let send_cmd = |c: &mut UdpClientTransport, s: &mut u32, tick: u32, kind: NetCommandKind| {
            let pkt = encode_packet(
                PacketKind::ClientCommand,
                *s as u16,
                tick,
                &ClientCommandPacket { client_seq: *s, client_tick: tick, kind }.encode(),
            )
            .unwrap();
            *s += 1;
            c.send(DeliveryMode::ReliableOrdered, &pkt).unwrap();
        };

        // Wait for initial HUD, then issue RequestSave and verify Master withholds SaveAck until PeerSaveAck arrives!
        let mut last_hud: Option<PlayerHudSnapshot> = None;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && last_hud.is_none() {
            for ev in client.poll_events().unwrap() {
                if let TransportEvent::Message { payload, .. } = ev {
                    if let Ok((hdr, body)) = decode_packet(&payload) {
                        if hdr.kind == PacketKind::PlayerHudSnapshot {
                            last_hud = PlayerHudSnapshot::decode(body).ok();
                        }
                    }
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        let h0 = last_hud.as_ref().unwrap().server_tick;
        send_cmd(&mut client, &mut seq, h0, NetCommandKind::RequestSave);

        let mut peer_save_req_id = None;
        let mut premature_save_ack = false;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && peer_save_req_id.is_none() {
            for (_, msg) in peer_ipc.poll() {
                if let ShardIpcMessage::PeerSaveRequest { request_id } = msg {
                    peer_save_req_id = Some(request_id);
                }
            }
            for ev in client.poll_events().unwrap() {
                if let TransportEvent::Message { payload, .. } = ev {
                    if let Ok((hdr, _)) = decode_packet(&payload) {
                        if hdr.kind == PacketKind::SaveAck {
                            premature_save_ack = true;
                        }
                    }
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        let req_id = peer_save_req_id.expect("Master must send PeerSaveRequest");
        // Wait 80ms while local disk write completes; Master MUST NOT emit SaveAck before PeerSaveAck!
        thread::sleep(Duration::from_millis(80));
        for ev in client.poll_events().unwrap() {
            if let TransportEvent::Message { payload, .. } = ev {
                if let Ok((hdr, _)) = decode_packet(&payload) {
                    if hdr.kind == PacketKind::SaveAck {
                        premature_save_ack = true;
                    }
                }
            }
        }
        assert!(!premature_save_ack, "Master must wait for PeerSaveAck before emitting SaveAck");

        // Reply with PeerSaveAck(saved_ok=false) -> Master MUST emit SaveAck(saved_ok=false)!
        peer_ipc
            .send_peer(&ShardIpcMessage::PeerSaveAck {
                request_id: req_id,
                saved_ok: false,
                server_tick: 1,
                world_digest: [0x22; 16],
            })
            .unwrap();
        let mut got_save_ack: Option<SaveAck> = None;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && got_save_ack.is_none() {
            for ev in client.poll_events().unwrap() {
                if let TransportEvent::Message { payload, .. } = ev {
                    if let Ok((hdr, body)) = decode_packet(&payload) {
                        if hdr.kind == PacketKind::SaveAck {
                            got_save_ack = SaveAck::decode(body).ok();
                        }
                    }
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        let sack = got_save_ack.expect("must receive coordinated SaveAck");
        assert!(!sack.saved_ok, "SaveAck must report saved_ok=false when peer save failed");

        // Now walk player to cave entrance and trigger TransferPrepare -> accept -> inject late TransferRollback!
        let mut prepared_tid = None;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && prepared_tid.is_none() {
            for ev in client.poll_events().unwrap() {
                if let TransportEvent::Message { payload, .. } = ev {
                    if let Ok((hdr, body)) = decode_packet(&payload) {
                        if hdr.kind == PacketKind::PlayerHudSnapshot {
                            last_hud = PlayerHudSnapshot::decode(body).ok();
                        }
                    }
                }
            }
            for (_, msg) in peer_ipc.poll() {
                if let ShardIpcMessage::TransferPrepare { transfer_id, .. } = msg {
                    prepared_tid = Some(transfer_id);
                }
            }
            if let Some(h) = &last_hud {
                let (px, _) = QuantizedEntityNetState::to_world_pos(h.player_x_q16, h.player_z_q16);
                if px < 4.5 {
                    send_cmd(&mut client, &mut seq, h.server_tick, NetCommandKind::MoveIntent { x: 1.0, z: 0.0 });
                } else {
                    send_cmd(&mut client, &mut seq, h.server_tick, NetCommandKind::UsePortal { portal_id: 1 });
                }
            }
            thread::sleep(Duration::from_millis(12));
        }
        let tid = prepared_tid.expect("Master must emit TransferPrepare");
        // Accept -> Master transitions to CommittedOut and removes player!
        peer_ipc
            .send_peer(&ShardIpcMessage::TransferPrepared {
                transfer_id: tid,
                accepted: true,
                reason: None,
            })
            .unwrap();
        let mut got_redir = false;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && !got_redir {
            for ev in client.poll_events().unwrap() {
                if let TransportEvent::Message { payload, .. } = ev {
                    if let Ok((hdr, _)) = decode_packet(&payload) {
                        if hdr.kind == PacketKind::ShardRedirect {
                            got_redir = true;
                        }
                    }
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(got_redir, "Master must reach CommittedOut and send ShardRedirect");

        // Inject late/out-of-order TransferRollback AFTER CommittedOut!
        peer_ipc
            .send_peer(&ShardIpcMessage::TransferRollback {
                transfer_id: tid,
                reason: "late stale rollback".into(),
            })
            .unwrap();
        thread::sleep(Duration::from_millis(80));
        // Confirm Master's WAL is STILL CommittedOut (never reverted to RolledBack) and player was NOT restored!
        let wal = read_migration_wal_json(&base).unwrap().unwrap();
        assert!(
            wal.iter()
                .any(|r| r.transfer_id == tid && r.state == ShardWalState::CommittedOut),
            "late TransferRollback after CommittedOut must not revert WAL"
        );
        // Trigger a PeerSaveRequest on Master to inspect Master's live world state on disk!
        peer_ipc
            .send_peer(&ShardIpcMessage::PeerSaveRequest { request_id: 888 })
            .unwrap();
        // Also immediately send a duplicate PeerSaveRequest with same request_id (Finding 6 coalesce/ack test).
        peer_ipc
            .send_peer(&ShardIpcMessage::PeerSaveRequest { request_id: 888 })
            .unwrap();
        let mut peer_save_acks = 0usize;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && peer_save_acks < 1 {
            for (_, msg) in peer_ipc.poll() {
                if matches!(msg, ShardIpcMessage::PeerSaveAck { request_id: 888, saved_ok: true, .. }) {
                    peer_save_acks += 1;
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(peer_save_acks >= 1);
        // Send another duplicate after completion -> must still re-ack from cache!
        peer_ipc
            .send_peer(&ShardIpcMessage::PeerSaveRequest { request_id: 888 })
            .unwrap();
        let mut cached_reack = false;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && !cached_reack {
            for (_, msg) in peer_ipc.poll() {
                if matches!(msg, ShardIpcMessage::PeerSaveAck { request_id: 888, saved_ok: true, .. }) {
                    cached_reack = true;
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(cached_reack, "retried PeerSaveRequest must be re-acked from cache");

        let _ = client.disconnect();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        mt.join().unwrap().unwrap();

        let saved_master = load_day1_world(&base).unwrap();
        assert!(
            saved_master.players.is_empty(),
            "late TransferRollback after CommittedOut must NEVER restore player onto Master (zero split-brain!)"
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn v09_ephemeral_port_join_retry_strict_prepare_and_ipv6_rejection() {
        // Finding 9: IPv6 --peer-shard must be explicitly rejected at startup.
        let base = std::env::temp_dir().join(format!(
            "opendst-v09-p2-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        fs::create_dir_all(&base).unwrap();
        let mut cli_v6 = test_cli(base.clone());
        cli_v6.peer_shard = Some("[::1]:29999".into());
        let err = LiveShardRuntime::new(&cli_v6, 20000, SurvivalScenario::V09CavesMaster, Vec::new())
            .err()
            .expect("IPv6 --peer-shard must fail explicitly");
        assert!(err.contains("IPv6"), "error should explicitly mention IPv6: {err}");

        // Finding 7 & 8: Live Caves shard validates TransferPrepare strictly and accepts
        // idempotent ClientShardJoin retry from a brand-new ephemeral UDP port!
        let c_addr = alloc_free_udp_addr();
        let ipc_addr = alloc_free_udp_addr();
        let fake_master_pub = alloc_free_udp_addr();
        let tok = "p2-retry-secret-token-3344".to_string();

        // Bind Master IPC side locally so Caves connects to us.
        let mut cli_m_ipc = test_cli(base.clone());
        cli_m_ipc.shard_token = Some(tok.clone());
        let mut master_ipc = ShardIpcLink::open(ShardRole::Master, &ipc_addr.to_string(), &cli_m_ipc).unwrap();

        let mut cli_c = test_cli(base.clone());
        cli_c.serve = Some(c_addr.to_string());
        cli_c.scenario = Some("v09_caves_under".into());
        cli_c.shard_role = Some(ShardRole::Caves);
        cli_c.shard_id = Some(1);
        cli_c.shard_ipc = Some(ipc_addr.to_string());
        cli_c.peer_shard = Some(fake_master_pub.to_string());
        cli_c.shard_token = Some(tok);
        cli_c.max_ticks = None;

        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_c = std::sync::Arc::clone(&stop);
        let (ctx, crx) = mpsc::channel();
        let ct = thread::spawn(move || run_live_day1_server_with_stop(&cli_c, Some(ctx), Some(stop_c)));
        let c_bound = crx.recv_timeout(Duration::from_secs(3)).unwrap();

        // Wait for Caves Hello to pin Caves IPC addr on Master IPC link.
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && master_ipc.peer_ipc_addr.is_none() {
            for (src, msg) in master_ipc.poll() {
                if matches!(msg, ShardIpcMessage::Hello { .. }) {
                    master_ipc
                        .send_to(
                            src,
                            &ShardIpcMessage::HelloAck {
                                shard_id: 0,
                                shard_kind: 0,
                                serve_port: fake_master_pub.port(),
                                world_digest: [0x33; 16],
                            },
                        )
                        .unwrap();
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(master_ipc.peer_ipc_addr.is_some());

        let mut src_world = Day1World::new_v09_caves_master(1337);
        let valid_payload = src_world
            .v09_export_player_migration_payload(0, 901, ShardKind::Caves, 101, 0xFACE_0901)
            .unwrap();

        let expect_prepared = |ipc: &mut ShardIpcLink, tid: u64, payload: opendst_sim::caves::PlayerMigrationPayload| -> bool {
            ipc.send_peer(&ShardIpcMessage::TransferPrepare {
                transfer_id: tid,
                payload,
            })
            .unwrap();
            let dl = Instant::now() + Duration::from_secs(2);
            while Instant::now() < dl {
                for (_, msg) in ipc.poll() {
                    if let ShardIpcMessage::TransferPrepared { transfer_id, accepted, .. } = msg {
                        if transfer_id == tid {
                            return accepted;
                        }
                    }
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!("timed out waiting for TransferPrepared({tid})");
        };

        // Finding 8: wrong target_shard rejected!
        let mut wrong_shard = valid_payload.clone();
        wrong_shard.target_shard = ShardKind::Master;
        wrong_shard.refresh_conservation_hash();
        assert!(!expect_prepared(&mut master_ipc, 9001, wrong_shard));

        // Finding 8: zero one_time_ticket rejected!
        let mut zero_ticket = valid_payload.clone();
        zero_ticket.one_time_ticket = 0;
        zero_ticket.refresh_conservation_hash();
        assert!(!expect_prepared(&mut master_ipc, 9002, zero_ticket));

        // Finding 8: player_id == 0 rejected!
        let mut zero_pid = valid_payload.clone();
        zero_pid.player_id = 0;
        zero_pid.refresh_conservation_hash();
        assert!(!expect_prepared(&mut master_ipc, 9003, zero_pid));

        // Valid prepare accepted!
        assert!(expect_prepared(&mut master_ipc, 901, valid_payload.clone()));

        // Client #1 joins from ephemeral UDP port A -> accepted!
        let join = ClientShardJoin {
            player_id: valid_payload.player_id,
            transfer_id: 901,
            migration_epoch: valid_payload.migration_epoch,
            one_time_ticket: valid_payload.one_time_ticket,
        };
        let mut cli_port_a = UdpClientTransport::connect(c_bound).unwrap();
        let pkt_a = encode_packet(PacketKind::ClientShardJoin, 1, 0, &join.encode()).unwrap();
        cli_port_a.send(DeliveryMode::ReliableOrdered, &pkt_a).unwrap();
        let mut ack_a: Option<ShardTransferAck> = None;
        let dl = Instant::now() + Duration::from_secs(2);
        while Instant::now() < dl && ack_a.is_none() {
            for ev in cli_port_a.poll_events().unwrap() {
                if let TransportEvent::Message { payload, .. } = ev {
                    if let Ok((hdr, body)) = decode_packet(&payload) {
                        if hdr.kind == PacketKind::ShardTransferAck {
                            ack_a = ShardTransferAck::decode(body).ok();
                        }
                    }
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(ack_a.expect("port A ack").accepted);

        // Verify TransferCommitAck is retransmitted until Master sends TransferCommitConfirmed (Finding 7)!
        let mut commit_ack_count = 0usize;
        let dl = Instant::now() + Duration::from_secs(2);
        while Instant::now() < dl && commit_ack_count < 2 {
            for (_, msg) in master_ipc.poll() {
                if matches!(msg, ShardIpcMessage::TransferCommitAck { transfer_id: 901, .. }) {
                    commit_ack_count += 1;
                }
            }
            thread::sleep(Duration::from_millis(15));
        }
        assert!(commit_ack_count >= 2, "target must retransmit TransferCommitAck until confirmed");
        master_ipc
            .send_peer(&ShardIpcMessage::TransferCommitConfirmed { transfer_id: 901 })
            .unwrap();

        // Wrong ticket retry from new ephemeral port must be REJECTED!
        let mut cli_bad = UdpClientTransport::connect(c_bound).unwrap();
        let bad_join = ClientShardJoin {
            one_time_ticket: valid_payload.one_time_ticket ^ 1,
            ..join
        };
        let pkt_bad = encode_packet(PacketKind::ClientShardJoin, 1, 0, &bad_join.encode()).unwrap();
        cli_bad.send(DeliveryMode::ReliableOrdered, &pkt_bad).unwrap();
        let mut ack_bad: Option<ShardTransferAck> = None;
        let dl = Instant::now() + Duration::from_secs(2);
        while Instant::now() < dl && ack_bad.is_none() {
            for ev in cli_bad.poll_events().unwrap() {
                if let TransportEvent::Message { payload, .. } = ev {
                    if let Ok((hdr, body)) = decode_packet(&payload) {
                        if hdr.kind == PacketKind::ShardTransferAck {
                            ack_bad = ShardTransferAck::decode(body).ok();
                        }
                    }
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!ack_bad.expect("wrong ticket must get rejected ack").accepted);
        let _ = cli_bad.disconnect();

        // Finding 7: Idempotent ClientShardJoin retry from BRAND-NEW ephemeral UDP port B with valid creds MUST succeed!
        let mut cli_port_b = UdpClientTransport::connect(c_bound).unwrap();
        let pkt_b = encode_packet(PacketKind::ClientShardJoin, 1, 0, &join.encode()).unwrap();
        cli_port_b.send(DeliveryMode::ReliableOrdered, &pkt_b).unwrap();
        let mut ack_b: Option<ShardTransferAck> = None;
        let mut cave_b: Option<CaveStatusSnapshot> = None;
        let dl = Instant::now() + Duration::from_secs(2);
        while Instant::now() < dl && !(ack_b.is_some() && cave_b.is_some()) {
            for ev in cli_port_b.poll_events().unwrap() {
                if let TransportEvent::Message { payload, .. } = ev {
                    if let Ok((hdr, body)) = decode_packet(&payload) {
                        match hdr.kind {
                            PacketKind::ShardTransferAck => ack_b = ShardTransferAck::decode(body).ok(),
                            PacketKind::CaveStatusSnapshot => cave_b = CaveStatusSnapshot::decode(body).ok(),
                            _ => {}
                        }
                    }
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(ack_b.expect("port B retry ack").accepted);
        assert_eq!(
            cave_b.expect("port B welcome cave snapshot").migrations_completed,
            1,
            "idempotent retry must NOT double-import player"
        );

        let _ = cli_port_a.disconnect();
        let _ = cli_port_b.disconnect();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        ct.join().unwrap().unwrap();
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn v09_r2_polish_caves_unspecified_bind_and_bounded_peer_save_maps() {
        // 1. Non-loopback Caves IPC link binds UNSPECIFIED (0.0.0.0) when !local_only.
        let mut cli = test_cli(std::env::temp_dir().join("opendst-r2-polish-dummy"));
        cli.shard_token = Some("r2-polish-secret".into());
        let link = ShardIpcLink::open(ShardRole::Caves, "192.0.2.10:42999", &cli)
            .expect("non-loopback caves IPC link must open on UNSPECIFIED");
        assert!(!link.local_only);
        assert_eq!(
            link.socket.local_addr().unwrap().ip(),
            IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)
        );
        // Loopback Caves IPC link still binds LOCALHOST.
        let link_local = ShardIpcLink::open(ShardRole::Caves, "127.0.0.1:42998", &cli)
            .expect("loopback caves IPC link must open on LOCALHOST");
        assert!(link_local.local_only);
        assert_eq!(
            link_local.socket.local_addr().unwrap().ip(),
            IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
        );

        // 2. Bounded completed_peer_saves & in_flight_peer_save_reqs maps (cap 16).
        let mut rt = LiveShardRuntime::new(&cli, 20000, SurvivalScenario::V09CavesMaster, Vec::new()).unwrap();
        for id in 1u64..=24 {
            rt.record_completed_peer_save(id, true, id * 10, [id as u8; 16]);
            rt.track_in_flight_peer_save(id, Instant::now());
        }
        assert_eq!(rt.completed_peer_saves.len(), MAX_PEER_SAVE_CACHE);
        assert_eq!(rt.in_flight_peer_save_reqs.len(), MAX_PEER_SAVE_CACHE);
        assert!(rt.lookup_completed_peer_save(1).is_none());
        assert_eq!(rt.lookup_completed_peer_save(24), Some((true, 240, [24u8; 16])));
    }

    #[test]
    fn v10_parity_live_udp_six_characters_stations_audio_and_cold_restart_parity() {
        use std::fs;
        use std::sync::atomic::AtomicBool;
        use std::sync::{mpsc, Arc};

        let base = std::env::temp_dir().join(format!("opendst-v10-parity-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let mut cli1 = test_cli(base.clone());
        cli1.serve = Some("127.0.0.1:0".into());
        cli1.scenario = Some("v10_parity".into());
        cli1.allow_scenario_commands = true;
        cli1.max_ticks = None;
        cli1.seed = 1337;
        cli1.time_scale = 8.0;

        let stop1 = Arc::new(AtomicBool::new(false));
        let (tx1, rx1) = mpsc::channel();
        let stop1_t = Arc::clone(&stop1);
        let t1 = thread::spawn(move || run_live_day1_server_with_stop(&cli1, Some(tx1), Some(stop1_t)));
        let addr1 = rx1.recv_timeout(Duration::from_secs(5)).unwrap();

        let mut client = UdpClientTransport::connect(addr1).unwrap();
        let hello = encode_packet(
            PacketKind::ClientHello,
            1,
            0,
            &ClientHello { name: "v10-parity-1".into() }.encode(),
        ).unwrap();
        client.send(DeliveryMode::ReliableOrdered, &hello).unwrap();

        let mut seq = 1u32;
        let send_cmd = |cli: &mut UdpClientTransport, seq: &mut u32, kind: NetCommandKind| {
            let s = *seq;
            *seq += 1;
            let pkt = encode_packet(
                PacketKind::ClientCommand,
                s as u16,
                s,
                &ClientCommandPacket { client_seq: s, client_tick: s, kind }.encode(),
            ).unwrap();
            cli.send(DeliveryMode::ReliableOrdered, &pkt).unwrap();
        };

        let pump = |cli: &mut UdpClientTransport, wait: Duration| -> (Option<V10ParitySnapshot>, Option<SaveAck>) {
            let dl = Instant::now() + wait;
            let mut v10: Option<V10ParitySnapshot> = None;
            let mut ack: Option<SaveAck> = None;
            while Instant::now() < dl {
                for ev in cli.poll_events().unwrap() {
                    if let TransportEvent::Message { payload, .. } = ev {
                        if let Ok((hdr, body)) = decode_packet(&payload) {
                            match hdr.kind {
                                PacketKind::V10ParitySnapshot => {
                                    if let Ok(s) = V10ParitySnapshot::decode(body) {
                                        if v10.as_ref().is_none_or(|c| s.server_tick >= c.server_tick) {
                                            v10 = Some(s);
                                        }
                                    }
                                }
                                PacketKind::SaveAck => ack = SaveAck::decode(body).ok(),
                                _ => {}
                            }
                        }
                    }
                }
                thread::sleep(Duration::from_millis(12));
            }
            (v10, ack)
        };

        let (initial, _) = pump(&mut client, Duration::from_millis(250));
        let init_v10 = initial.expect("server must send V10ParitySnapshot");
        assert!(init_v10.revealed_chunks_count > 0);

        // Pick up Zone A starter clearing materials (12 stacks, leaving 3 open inventory slots)
        // in clean bursts, then build ResearchLab2 (Alchemy Engine), prototype SCIENCE_TWO,
        // build ResearchLab4 (Prestihatitator), and prototype MAGIC_ONE (NightSword) over live UDP!
        for _ in 0..4 {
            for _ in 0..3 {
                send_cmd(&mut client, &mut seq, NetCommandKind::SmartAction);
            }
            let _ = pump(&mut client, Duration::from_millis(80));
        }
        // Craft ElectricalDoodad x2 -> ResearchLab2 (26) -> TopHat (28) -> ResearchLab4 (27) -> NightSword (33)
        for rid in [25u8, 25, 26] {
            send_cmd(&mut client, &mut seq, NetCommandKind::CraftRecipe { recipe_id: rid });
        }
        let _ = pump(&mut client, Duration::from_millis(120));
        for rid in [28u8, 27, 32] {
            send_cmd(&mut client, &mut seq, NetCommandKind::CraftRecipe { recipe_id: rid });
        }
        let _ = pump(&mut client, Duration::from_millis(120));
        send_cmd(&mut client, &mut seq, NetCommandKind::CraftRecipe { recipe_id: 33 });
        let _ = pump(&mut client, Duration::from_millis(120));

        // Cycle through all 6 playable characters + perks over live UDP (batched cleanly per tick).
        for (cid, action, param) in [
            (0u8, 3u8, 3u8), // Wilson gated day-skip beard growth probe
            (1, 0, 0),       // Willow authentic Lighter + fire immunity
            (2, 3, 4),       // Wolfgang gated Mighty form probe
            (3, 0, 0),       // Wendy authentic Abigail summon
            (4, 0, 0),       // WX-78 authentic eat Gears from inventory
            (5, 0, 0),       // Wickerbottom authentic BookHorticulture read
        ] {
            send_cmd(&mut client, &mut seq, NetCommandKind::SelectCharacter { character_id: cid });
            send_cmd(&mut client, &mut seq, NetCommandKind::UseCharacterPerk { action, param });
            let _ = pump(&mut client, Duration::from_millis(80));
        }
        // Trigger movement for anim_state transitions + minimap chunk reveal.
        send_cmd(&mut client, &mut seq, NetCommandKind::MoveIntent { x: 1.0, z: 0.0 });
        let (mid_v10, _) = pump(&mut client, Duration::from_millis(250));
        send_cmd(&mut client, &mut seq, NetCommandKind::MoveIntent { x: 0.0, z: 0.0 });
        let mid = mid_v10.expect("mid V10ParitySnapshot");
        assert!(mid.has_researchlab2, "Alchemy Engine (researchlab2) must be built over live UDP");
        assert!(mid.has_researchlab4, "Prestihatitator (researchlab4) must be built over live UDP");
        assert_eq!(mid.highest_tech_tier, 3, "highest tech tier must reach MagicOne (3)");
        assert_eq!(mid.characters_verified_mask, 0x3F, "all 6 characters verified over live UDP");
        assert!(mid.audio_events_emitted >= 8, "audio events must be emitted");
        assert!(mid.wickerbottom_book_uses >= 1, "Wickerbottom book perk active");
        assert!(mid.anim_state_transitions >= 1, "anim state transitions tracked");

        // Request atomic Schema v8 save & capture SaveAck digest.
        send_cmd(&mut client, &mut seq, NetCommandKind::RequestSave);
        let (pre_v10, save_ack) = pump(&mut client, Duration::from_millis(450));
        let ack = save_ack.expect("SaveAck must arrive");
        assert!(ack.saved_ok);
        let pre_snap = pre_v10.expect("pre-save V10ParitySnapshot");

        let _ = client.disconnect();
        stop1.store(true, std::sync::atomic::Ordering::Relaxed);
        t1.join().unwrap().unwrap();

        // Verify current ODSV Schema v9 header on disk (v8 remains loadable for backward compatibility).
        let save_bytes = fs::read(day1_save_path(&base)).unwrap();
        assert_eq!(&save_bytes[..4], b"ODSV");
        assert_eq!(
            u32::from_le_bytes(save_bytes[4..8].try_into().unwrap()),
            opendst_persistence::SURVIVAL_PERSISTENCE_SCHEMA_VERSION
        );

        // Cold restart Server #2 with --resume-day1 and verify bit-exact world_digest + V10ParitySnapshot parity!
        let mut cli2 = test_cli(base.clone());
        cli2.serve = Some("127.0.0.1:0".into());
        cli2.scenario = Some("v10_parity".into());
        cli2.max_ticks = None;
        cli2.resume_day1 = true;
        cli2.seed = 1337;
        cli2.time_scale = 8.0;

        let stop2 = Arc::new(AtomicBool::new(false));
        let (tx2, rx2) = mpsc::channel();
        let stop2_t = Arc::clone(&stop2);
        let t2 = thread::spawn(move || run_live_day1_server_with_stop(&cli2, Some(tx2), Some(stop2_t)));
        let addr2 = rx2.recv_timeout(Duration::from_secs(5)).unwrap();

        let mut client2 = UdpClientTransport::connect(addr2).unwrap();
        let hello2 = encode_packet(
            PacketKind::ClientHello,
            1,
            0,
            &ClientHello { name: "v10-parity-2".into() }.encode(),
        ).unwrap();
        client2.send(DeliveryMode::ReliableOrdered, &hello2).unwrap();
        let mut seq2 = 1u32;
        let (reconn_v10, _) = pump(&mut client2, Duration::from_millis(250));
        let post_snap = reconn_v10.expect("Server #2 must send V10ParitySnapshot");
        assert_eq!(post_snap.character_id, pre_snap.character_id);
        assert!(post_snap.has_researchlab2);
        assert!(post_snap.has_researchlab4);
        assert_eq!(post_snap.characters_verified_mask, 0x3F);
        assert_eq!(post_snap.wickerbottom_book_uses, pre_snap.wickerbottom_book_uses);
        assert_eq!(post_snap.revealed_chunks_count, pre_snap.revealed_chunks_count);
        assert_eq!(post_snap.prototyped_mask_u64, pre_snap.prototyped_mask_u64);

        // Verify disk reload digest matches SaveAck digest bit-for-bit.
        let reloaded = load_day1_save_verified(day1_save_path(&base)).unwrap();
        assert_eq!(reloaded.survival_digest(), ack.world_digest);

        send_cmd(&mut client2, &mut seq2, NetCommandKind::RequestSave);
        let (_, ack2) = pump(&mut client2, Duration::from_millis(350));
        assert!(ack2.expect("Server #2 SaveAck").saved_ok);

        let _ = client2.disconnect();
        stop2.store(true, std::sync::atomic::Ordering::Relaxed);
        t2.join().unwrap().unwrap();
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn v10_mid_session_select_character_and_probe_perk_are_strictly_gated() {
        let sel = NetCommandKind::SelectCharacter { character_id: 2 };
        // Initial selection at tick <= 1 is allowed even without --allow-scenario-commands.
        assert_eq!(
            map_day1_command(sel.clone(), 0, 1, 1, SurvivalScenario::V10Parity, false),
            Some(SurvivalCommand::SelectCharacter { player_slot: 0, character_id: 2 })
        );
        // Mid-session SelectCharacter (target_tick > 1) MUST be rejected when allow_scenario_commands=false,
        // even inside V10Parity!
        assert_eq!(
            map_day1_command(sel.clone(), 0, 2, 2, SurvivalScenario::V10Parity, false),
            None,
            "mid-session SelectCharacter must be rejected in V10Parity when allow_scenario_commands=false"
        );
        for other in [
            SurvivalScenario::Day1Survival,
            SurvivalScenario::V06Survival,
            SurvivalScenario::V07World,
            SurvivalScenario::V08RaidCoop,
            SurvivalScenario::V09CavesMaster,
            SurvivalScenario::V09CavesUnder,
        ] {
            assert_eq!(
                map_day1_command(sel.clone(), 0, 2, 2, other, true),
                None,
                "mid-session SelectCharacter must be rejected in {other:?} even with allow_scenario_commands=true"
            );
        }
        assert_eq!(
            map_day1_command(sel, 0, 2, 2, SurvivalScenario::V10Parity, true),
            Some(SurvivalCommand::SelectCharacter { player_slot: 0, character_id: 2 }),
            "mid-session SelectCharacter must be accepted ONLY in V10Parity with allow_scenario_commands=true"
        );

        // UseCharacterPerk(action=3) synthetic probes MUST require V10Parity && allow_scenario_commands.
        let probe = NetCommandKind::UseCharacterPerk { action: 3, param: 4 };
        assert_eq!(
            map_day1_command(probe.clone(), 0, 1, 1, SurvivalScenario::V10Parity, false),
            None,
            "UseCharacterPerk(action=3) must be rejected when allow_scenario_commands=false"
        );
        for other in [
            SurvivalScenario::Day1Survival,
            SurvivalScenario::V06Survival,
            SurvivalScenario::V07World,
            SurvivalScenario::V08RaidCoop,
            SurvivalScenario::V09CavesMaster,
            SurvivalScenario::V09CavesUnder,
        ] {
            assert_eq!(
                map_day1_command(probe.clone(), 0, 1, 1, other, true),
                None,
                "UseCharacterPerk(action=3) must be rejected in {other:?} even with allow_scenario_commands=true"
            );
        }
        assert_eq!(
            map_day1_command(probe, 0, 1, 1, SurvivalScenario::V10Parity, true),
            Some(SurvivalCommand::UseCharacterPerk { player_slot: 0, action: 3, param: 4 })
        );
        // Out-of-range action (> 3) is rejected.
        assert_eq!(
            map_day1_command(
                NetCommandKind::UseCharacterPerk { action: 4, param: 0 },
                0,
                1,
                1,
                SurvivalScenario::V10Parity,
                true
            ),
            None
        );
    }

    #[test]
    fn phase2_command_gating_and_full_dst_live_udp_roundtrip() {
        // Verify probe and mid-session character switch gating.
        let sel = NetCommandKind::SelectFullCharacter { character_id: 17 };
        assert_eq!(
            map_day1_command(sel.clone(), 0, 1, 1, SurvivalScenario::Day1Survival, true),
            None
        );
        assert_eq!(
            map_day1_command(sel.clone(), 0, 1, 1, SurvivalScenario::FullDst, false),
            Some(SurvivalCommand::SelectFullCharacter { player_slot: 0, character_id: 17 })
        );
        assert_eq!(
            map_day1_command(sel.clone(), 0, 2, 2, SurvivalScenario::FullDst, false),
            None
        );
        assert_eq!(
            map_day1_command(sel, 0, 2, 2, SurvivalScenario::FullDst, true),
            Some(SurvivalCommand::SelectFullCharacter { player_slot: 0, character_id: 17 })
        );
        assert_eq!(
            map_day1_command(
                NetCommandKind::FarmingRuinsAction { action: 8, x_q: 0, z_q: 0, param: 2 },
                0, 1, 1, SurvivalScenario::FullDst, false
            ),
            None
        );
        assert_eq!(
            map_day1_command(
                NetCommandKind::LunarEndgameAction { action: 7, param: 10 },
                0, 1, 1, SurvivalScenario::FullDst, false
            ),
            None
        );
        assert_eq!(
            map_day1_command(
                NetCommandKind::LunarEndgameAction { action: 7, param: 10 },
                0, 1, 1, SurvivalScenario::FullDst, true
            ),
            Some(SurvivalCommand::LunarEndgameAction { player_slot: 0, action: 7, param: 10 })
        );

        let save_dir = std::env::temp_dir().join(format!(
            "opendst-phase2-live-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&save_dir);
        let mut cli = test_cli(save_dir.clone());
        cli.serve = Some("127.0.0.1:0".into());
        cli.scenario = Some("full_dst".into());
        cli.allow_scenario_commands = true;
        cli.max_ticks = None;
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_bg = std::sync::Arc::clone(&stop);
        let handle = thread::spawn(move || run_live_day1_server_with_stop(&cli, Some(ready_tx), Some(stop_bg)));
        let addr = ready_rx.recv_timeout(Duration::from_secs(5)).expect("server ready");

        let mut client = UdpClientTransport::connect(addr).unwrap();
        let hello = encode_packet(
            PacketKind::ClientHello,
            1,
            0,
            &ClientHello { name: "P2".into() }.encode(),
        ).unwrap();
        client.send(DeliveryMode::ReliableOrdered, &hello).unwrap();

        let wait_snap = |cli: &mut UdpClientTransport, pred: &dyn Fn(&Phase2WorldSnapshot) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                for ev in cli.poll_events().unwrap() {
                    if let TransportEvent::Message { payload, .. } = ev {
                        if let Ok((hdr, body)) = decode_packet(&payload) {
                            if hdr.kind == PacketKind::Phase2WorldSnapshot {
                                if let Ok(s) = Phase2WorldSnapshot::decode(body) {
                                    if pred(&s) {
                                        return s;
                                    }
                                }
                            }
                        }
                    }
                }
                assert!(Instant::now() < deadline, "timed out waiting for Phase2WorldSnapshot");
                thread::sleep(Duration::from_millis(5));
            }
        };

        let init = wait_snap(&mut client, &|_| true);
        assert_eq!(init.active_boss_kind, 0); // Dragonfly spawned in FullDst
        assert!(init.fuelweaver_hp > 0.0);
        assert!(init.champion_hp > 0.0);

        let mut seq = 2u32;
        for kind in [
            NetCommandKind::SelectFullCharacter { character_id: 17 },
            NetCommandKind::CookFullPot { ing0: 0, ing1: 1, ing2: 2, ing3: 3, portable: true },
            NetCommandKind::LunarEndgameAction { action: 7, param: 10 }, // Full moon day
        ] {
            let pkt = encode_packet(
                PacketKind::ClientCommand,
                seq as u16,
                1,
                &ClientCommandPacket { client_seq: seq, client_tick: 1, kind }.encode(),
            ).unwrap();
            client.send(DeliveryMode::ReliableOrdered, &pkt).unwrap();
            seq += 1;
        }
        let updated = wait_snap(&mut client, &|s| {
            s.full_character_id == 17 && s.moon_phase == 2
        });
        assert_eq!(updated.full_character_id, 17);
        assert_eq!(updated.moon_phase, 2);
        // Wanda without CookPot or ingredients must NOT cook out of thin air.
        assert_eq!(updated.cooked_dishes_count, 0);

        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let res = handle.join().unwrap();
        assert!(res.is_ok(), "server exited with error: {res:?}");
        let _ = std::fs::remove_dir_all(&save_dir);
    }

    #[test]
    fn live_lan_beacon_discovery_roundtrip() {
        use opendst_net::lan_discovery::LanServerBrowser;

        let save_dir = std::env::temp_dir().join(format!(
            "opendst-server-lan-beacon-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        fs::create_dir_all(&save_dir).expect("create LAN test save dir");
        let mut cli = test_cli(save_dir.clone());
        cli.scenario = Some("archipelago".into());
        cli.max_ticks = None;
        cli.lan_beacon = true;
        cli.lan_bind = "127.0.0.1:0".into();
        cli.server_name = "OpenDST LAN Test".into();

        let (ready_tx, ready_rx) = mpsc::channel();
        let (beacon_tx, beacon_rx) = mpsc::channel();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_clone = stop.clone();
        let handle = thread::spawn(move || {
            run_live_day1_server_with_options(&cli, Some(ready_tx), Some(beacon_tx), Some(stop_clone))
        });

        let game_addr = ready_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("live server should publish game addr");
        let beacon_addr = beacon_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("live server should publish LAN beacon addr");

        let mut browser = LanServerBrowser::bind("127.0.0.1:0").expect("bind browser");
        let _nonce = browser.send_probe_to(beacon_addr).expect("send LAN probe");
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut discovered = Vec::new();
        while Instant::now() < deadline {
            let _ = browser.poll();
            discovered = browser.servers();
            if !discovered.is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }

        assert_eq!(discovered.len(), 1, "expected exactly 1 LAN server reply");
        let server = &discovered[0];
        assert_eq!(server.info.server_name, "OpenDST LAN Test");
        assert_eq!(server.info.scenario_name, "archipelago");
        assert_eq!(server.info.game_port, game_addr.port());
        assert_eq!(server.info.world_day, 1);
        assert_eq!(server.info.players_online, 0);
        assert_eq!(server.info.max_players, 16);
        assert!(!server.info.has_password);
        assert!(browser.stats().announces_received >= 1);

        let info_populated = build_lan_beacon_info(
            &Cli {
                server_name: "Populated".into(),
                ..test_cli(save_dir.clone())
            },
            game_addr.port(),
            "v08_raid_coop",
            &Day1World::new_v08_raid_coop(42),
            3,
            false,
        );
        assert_eq!(info_populated.players_online, 3);
        assert_eq!(info_populated.max_players, 4);

        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let res = handle.join().expect("server thread join");
        assert!(res.is_ok(), "server exited with error: {res:?}");
        let _ = fs::remove_dir_all(&save_dir);
    }

    #[test]
    fn autosave_rotation_and_verified_rollback_and_corrupt_rejection() {
        let save_dir = std::env::temp_dir().join(format!(
            "opendst-server-rollback-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        fs::create_dir_all(&save_dir).expect("create rollback test save dir");
        let save_path = day1_save_path(&save_dir);

        // Save 4 sequential world checkpoints -> primary=40, bak1=30, bak2=20, bak3=10.
        let mut digests = BTreeMap::new();
        for target_tick in [10u64, 20, 30, 40] {
            let mut world = Day1World::new_day1_clearing(777);
            for _ in 0..target_tick {
                world.step_tick(1.0 / 30.0, 1.0, &[]);
            }
            digests.insert(target_tick, world.survival_digest_hex());
            rotate_verified_day1_backups(&save_dir).expect("rotate verified backups");
            opendst_persistence::write_day1_save_atomic(&save_path, &world)
                .expect("write primary save");
        }

        let primary = load_day1_save_verified_with_status(&save_path).expect("load primary");
        assert!(!primary.1);
        assert_eq!(primary.0.tick, 40);
        for (slot, expected_tick) in [(1u8, 30u64), (2, 20), (3, 10)] {
            let bak = day1_backup_slot_path(&save_path, slot);
            let (w, used_bak) =
                load_day1_save_verified_with_status(&bak).expect("load rotating backup");
            assert!(!used_bak);
            assert_eq!(w.tick, expected_tick, "slot {slot} tick mismatch");
            assert_eq!(w.survival_digest_hex(), digests[&expected_tick]);
        }

        // Rollback slot 1 -> restores tick 30 bit-exact.
        let report = rollback_day1_save(&save_dir, 1).expect("rollback slot 1");
        assert!(report.ok);
        assert_eq!(report.slot, 1);
        assert_eq!(report.world_tick, 30);
        assert_eq!(report.world_digest, digests[&30]);
        let restored = load_day1_save_verified_with_status(&save_path).expect("load restored");
        assert!(!restored.1);
        assert_eq!(restored.0.tick, 30);
        assert_eq!(restored.0.survival_digest_hex(), digests[&30]);
        let intact_primary_bytes = fs::read(&save_path).expect("read intact primary");

        // Corrupt bak2 -> rollback must reject and leave primary save completely untouched.
        let bak2 = day1_backup_slot_path(&save_path, 2);
        let mut corrupt = fs::read(&bak2).expect("read bak2");
        corrupt[0] ^= 0xFF;
        fs::write(&bak2, &corrupt).expect("write corrupt bak2");
        assert!(rollback_day1_save(&save_dir, 2).is_err());
        assert_eq!(fs::read(&save_path).expect("re-read primary"), intact_primary_bytes);

        // Missing bak3 -> rollback must reject and leave primary save untouched.
        let bak3 = day1_backup_slot_path(&save_path, 3);
        fs::remove_file(&bak3).expect("remove bak3");
        assert!(rollback_day1_save(&save_dir, 3).is_err());
        assert_eq!(fs::read(&save_path).expect("re-read primary"), intact_primary_bytes);

        // Corrupt primary must NOT overwrite good bak1 on rotation.
        let bak1 = day1_backup_slot_path(&save_path, 1);
        let good_bak1_bytes = fs::read(&bak1).expect("read good bak1");
        let mut corrupt_primary = intact_primary_bytes.clone();
        corrupt_primary[1] ^= 0xAA;
        fs::write(&save_path, &corrupt_primary).expect("write corrupt primary");
        rotate_verified_day1_backups(&save_dir).expect("rotation skips corrupt primary safely");
        assert_eq!(fs::read(&bak1).expect("re-read bak1"), good_bak1_bytes);

        // CLI range validation rejects slot 0 and 4.
        assert!(Cli::try_parse_from(["opendst-server", "--save-dir", "x", "--rollback-save", "0"]).is_err());
        assert!(Cli::try_parse_from(["opendst-server", "--save-dir", "x", "--rollback-save", "4"]).is_err());

        // Live periodic --auto-save-secs produces primary + rotated bak1 on disk.
        let live_dir = save_dir.join("live_auto");
        fs::create_dir_all(&live_dir).expect("create live auto save dir");
        let mut live_cli = test_cli(live_dir.clone());
        live_cli.auto_save_secs = 0.05;
        live_cli.max_ticks = None;
        let (ready_tx, ready_rx) = mpsc::channel();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_clone = stop.clone();
        let handle = thread::spawn(move || {
            run_live_day1_server_with_options(&live_cli, Some(ready_tx), None, Some(stop_clone))
        });
        let addr = ready_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("live autosave server ready");
        let mut client = UdpClientTransport::connect(addr).expect("connect autosave client");
        let hello = encode_packet(
            PacketKind::ClientHello,
            1,
            0,
            &ClientHello {
                name: "autosave-client".into(),
            }
            .encode(),
        )
        .expect("encode ClientHello");
        client
            .send(DeliveryMode::ReliableOrdered, &hello)
            .expect("send ClientHello");
        let live_save = day1_save_path(&live_dir);
        let live_bak1 = day1_backup_slot_path(&live_save, 1);
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !(live_save.is_file() && live_bak1.is_file()) {
            let _ = client.poll_events();
            thread::sleep(Duration::from_millis(20));
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(handle.join().expect("autosave thread join").is_ok());
        assert!(live_save.is_file(), "expected live auto-save primary file");
        assert!(live_bak1.is_file(), "expected live auto-save rotated bak1 file");
        let (auto_p, used_bak_p) = load_day1_save_verified_with_status(&live_save).expect("verify live primary");
        let (auto_b1, used_bak_b1) = load_day1_save_verified_with_status(&live_bak1).expect("verify live bak1");
        assert!(!used_bak_p && !used_bak_b1);
        assert!(auto_p.tick > auto_b1.tick, "expected live auto-save tick progression");

        let _ = fs::remove_dir_all(&save_dir);
    }

    #[test]
    fn archipelago_scenario_boot_metadata_and_deterministic_soak() {
        use opendst_world::BiomeKind;

        assert!(is_supported_live_scenario("archipelago"));
        let (mut w1, g1) = build_live_world("archipelago", 2026);
        let (mut w2, g2) = build_live_world("archipelago", 2026);
        let g1 = g1.expect("archipelago must generate worldgen metadata");
        let g2 = g2.expect("archipelago must generate worldgen metadata");

        assert_eq!(g1.digest_128, g2.digest_128);
        assert_eq!(g1.spawn, g2.spawn);
        assert_eq!(g1.sinkholes, g2.sinkholes);
        assert_eq!(g1.lunar_island, g2.lunar_island);
        assert_eq!(g1.ocean_pois, g2.ocean_pois);

        assert!(g1.lunar_island.is_some(), "expected Lunar Island metadata");
        assert!(!g1.sinkholes.is_empty(), "expected cave sinkhole metadata");
        assert!(g1.biome_counts.get(&BiomeKind::LunarIsland).copied().unwrap_or(0) > 0);
        for ocean_biome in [
            BiomeKind::Ocean,
            BiomeKind::OceanSwell,
            BiomeKind::OceanRough,
            BiomeKind::OceanHazardous,
        ] {
            assert!(
                g1.biome_counts.get(&ocean_biome).copied().unwrap_or(0) > 0,
                "missing ocean biome {ocean_biome:?}"
            );
        }

        assert_eq!(w1.scenario, SurvivalScenario::FullDst);
        assert_eq!(w1.survival_digest(), w2.survival_digest());
        for _ in 0..30 {
            w1.step_tick(1.0 / 30.0, 1.0, &[]);
            w2.step_tick(1.0 / 30.0, 1.0, &[]);
        }
        assert_eq!(w1.survival_digest(), w2.survival_digest());
        assert!(w1.validate_invariants().is_ok());

        let save_dir = std::env::temp_dir().join(format!(
            "opendst-server-archipelago-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        let save_path = day1_save_path(&save_dir);
        opendst_persistence::write_day1_save_atomic(&save_path, &w1).expect("save archipelago");
        let (reloaded, used_bak) =
            load_day1_save_verified_with_status(&save_path).expect("reload archipelago");
        assert!(!used_bak);
        assert_eq!(reloaded.survival_digest(), w1.survival_digest());
        let _ = fs::remove_dir_all(&save_dir);
    }

    #[test]
    fn corrupt_bak1_never_pollutes_bak3_and_preserves_healthy_bak2() {
        let save_dir = std::env::temp_dir().join(format!(
            "opendst-server-corrupt-bak1-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        fs::create_dir_all(&save_dir).expect("create corrupt bak1 test dir");
        let save_path = day1_save_path(&save_dir);

        // Seed healthy primary (tick 30), healthy bak1 (tick 20), healthy bak2 (tick 10).
        let mut digests = BTreeMap::new();
        for target_tick in [10u64, 20, 30] {
            let mut world = Day1World::new_day1_clearing(888);
            for _ in 0..target_tick {
                world.step_tick(1.0 / 30.0, 1.0, &[]);
            }
            digests.insert(target_tick, world.survival_digest_hex());
            rotate_verified_day1_backups(&save_dir).expect("seed backup rotation");
            opendst_persistence::write_day1_save_atomic(&save_path, &world)
                .expect("seed primary save");
        }
        let bak1 = day1_backup_slot_path(&save_path, 1);
        let bak2 = day1_backup_slot_path(&save_path, 2);
        let bak3 = day1_backup_slot_path(&save_path, 3);
        assert!(!bak3.exists());
        let healthy_bak2_bytes = fs::read(&bak2).expect("read healthy bak2");

        // Corrupt bak1 while leaving primary (tick 30) and bak2 (tick 10) healthy.
        let mut corrupt_bak1 = fs::read(&bak1).expect("read bak1");
        corrupt_bak1[0] ^= 0xFF;
        fs::write(&bak1, &corrupt_bak1).expect("write corrupt bak1");

        // Rotate again: bak2->bak3 must succeed cleanly, corrupt bak1->bak2 must be skipped,
        // and primary (tick 30) becomes the new healthy bak1.
        rotate_verified_day1_backups(&save_dir).expect("rotate with corrupt bak1");

        let (b1, used1) = load_day1_save_verified_with_status(&bak1).expect("bak1 valid");
        assert!(!used1);
        assert_eq!(b1.tick, 30);
        assert_eq!(b1.survival_digest_hex(), digests[&30]);

        let (b2, used2) = load_day1_save_verified_with_status(&bak2).expect("bak2 preserved");
        assert!(!used2);
        assert_eq!(b2.tick, 10);
        assert_eq!(b2.survival_digest_hex(), digests[&10]);
        assert_eq!(fs::read(&bak2).expect("re-read bak2"), healthy_bak2_bytes);

        let (b3, used3) = load_day1_save_verified_with_status(&bak3).expect("bak3 unpolluted");
        assert!(!used3);
        assert_eq!(b3.tick, 10);
        assert_eq!(b3.survival_digest_hex(), digests[&10]);
        assert_ne!(fs::read(&bak3).expect("re-read bak3"), corrupt_bak1);

        let _ = fs::remove_dir_all(&save_dir);
    }

    #[test]
    fn save_writer_serializes_async_and_sync_writes_with_verified_rotation() {
        let save_dir = std::env::temp_dir().join(format!(
            "opendst-server-writer-serial-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        fs::create_dir_all(&save_dir).expect("create writer serial test dir");
        let save_path = day1_save_path(&save_dir);
        let writer = ServerSurvivalSaveWriter::new();

        let make_world = |ticks: u64| {
            let mut w = Day1World::new_day1_clearing(999);
            for _ in 0..ticks {
                w.step_tick(1.0 / 30.0, 1.0, &[]);
            }
            w
        };
        let w10 = make_world(10);
        let w20 = make_world(20);
        let w30 = make_world(30);
        let w40 = make_world(40);

        writer.enqueue(&save_path, &w10).expect("enqueue w10");
        writer.enqueue(&save_path, &w20).expect("enqueue w20");
        writer.write_sync(&save_path, &w30).expect("write_sync w30");
        writer.enqueue(&save_path, &w40).expect("enqueue w40");
        writer.flush_and_wait().expect("flush writer");

        let completions = writer.drain_completions();
        assert_eq!(completions.len(), 3);
        assert!(completions.iter().all(|c| c.saved_ok));
        assert_eq!(
            completions.iter().map(|c| c.server_tick).collect::<Vec<_>>(),
            vec![10, 20, 40]
        );

        let (primary, used_p) = load_day1_save_verified_with_status(&save_path).expect("primary");
        assert!(!used_p);
        assert_eq!(primary.tick, 40);
        for (slot, expected_tick) in [(1u8, 30u64), (2, 20), (3, 10)] {
            let bak = day1_backup_slot_path(&save_path, slot);
            let (w, used_b) = load_day1_save_verified_with_status(&bak).expect("backup slot");
            assert!(!used_b);
            assert_eq!(w.tick, expected_tick);
        }

        let _ = fs::remove_dir_all(&save_dir);
    }
}
