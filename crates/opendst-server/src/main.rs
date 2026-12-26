//! Pure-Rust headless OpenDST v0.4 dedicated server.
//!
//! Runs standalone on headless Linux without GPU, windowing, scripting runtime,
//! or mandatory Steam DST installation. Passing `--dst-dir` additionally verifies
//! read-only VFS asset mounting.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use clap::{Parser, ValueEnum};
use opendst_net::{
    decode_packet, encode_packet, AoiConfig, AoiDeltaFrame, AoiSelfState, BoundedOutboundQueue,
    ClientCommandPacket, ClientReconnect, ClientSessionState, ClientTransport, ClientAoiTracker,
    ClientHello, DeliveryMode, EntityNetSnapshot, InputValidator, LinkImpairmentConfig,
    NetCommandKind, PacketKind, PeerId, QuantizedEntityNetState, RaidStatusSnapshot,
    ServerReconnectAck, PlayerHudSnapshot, SaveAck, ServerTransport, ServerWelcome, SessionToken,
    SimulatedNetworkHub, TransportEvent, UdpClientTransport, UdpServerTransport,
};
use opendst_persistence::{
    capture_snapshot, combined_snapshot_digest, encode_snapshot, load_day1_save_verified,
    load_multi_shard_verified, migrate_v1_to_v2, restore_snapshot, rollback_v2_to_v1_metadata,
    verify_and_recover_dir, write_multi_shard_atomic,
    BoundedSnapshotWriter, BoundedSurvivalSaveWriter, MultiShardSnapshot,
    LEGACY_PERSISTENCE_SCHEMA_VERSION, PERSISTENCE_SCHEMA_VERSION,
};
use opendst_sim::{
    build_thread_pool, compute_world_digest, ShardManager, ShardTickReport, SimEngine,
    CraftRecipe, Day1World, SimCommand, SurvivalCommand, SurvivalScenario, ThreadBudget,
    TickOutcome,
};
use opendst_vfs::{DstInstallation, VirtualFs};
use opendst_world::{
    EntityId, NativeComponentKind, NativeComponentMask, ShardKind, WorldConfig, WorldId,
    WorldState,
};
use rayon::prelude::*;
use serde::Serialize;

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
    /// Restore the Day-1 world from save-dir before serving.
    #[arg(long)]
    resume_day1: bool,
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

fn day1_save_path(save_dir: &Path) -> PathBuf {
    save_dir.join("day1_save.odsv")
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
        max_health: player.effective_max_health(),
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

fn day1_entity_candidates(world: &Day1World) -> Vec<EntityNetSnapshot> {
    world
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
        .collect()
}

fn send_day1_snapshots(
    server: &mut dyn ServerTransport,
    peer_id: PeerId,
    peer: &mut LivePeer,
    world: &Day1World,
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
    if let Some(player) = world.players.iter().find(|player| player.player_slot == peer.player_slot) {
        let self_state = AoiSelfState {
            x_q16: QuantizedEntityNetState::from_world_pos(player.x, player.z).0,
            z_q16: QuantizedEntityNetState::from_world_pos(player.x, player.z).1,
            hp_pct: ((player.health / player.effective_max_health())
                .clamp(0.0, 1.0)
                * 100.0) as u8,
            hunger_pct: ((player.hunger / opendst_sim::survival::tuning::WILSON_HUNGER)
                .clamp(0.0, 1.0)
                * 100.0) as u8,
            sanity_pct: ((player.sanity / opendst_sim::survival::tuning::WILSON_SANITY)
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
    send_day1_snapshots(server, peer_id, peer, world)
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
    let address = cli
        .serve
        .as_deref()
        .ok_or_else(|| "live server requires --serve".to_owned())?;
    let scenario = cli.scenario.as_deref().unwrap_or("day1_survival");
    if scenario != "day1_survival"
        && scenario != "v06_survival"
        && scenario != "v07_world"
        && scenario != "v08_raid_coop"
    {
        return Err(format!(
            "unsupported live scenario {scenario:?}; expected day1_survival, v06_survival, v07_world, or v08_raid_coop"
        ));
    }
    if cli.resume_day1 && cli.save_dir.is_none() {
        return Err("--resume-day1 requires --save-dir".into());
    }
    let world = if cli.resume_day1 {
        load_day1_world(cli.save_dir.as_deref().expect("checked above"))?
    } else if scenario == "v08_raid_coop" {
        Day1World::new_v08_raid_coop(cli.seed)
    } else if scenario == "v07_world" {
        Day1World::new_v07_world(cli.seed)
    } else if scenario == "v06_survival" {
        Day1World::new_v06_clearing(cli.seed)
    } else {
        Day1World::new_day1_clearing(cli.seed)
    };
    let server = UdpServerTransport::bind(address)
        .map_err(|error| format!("failed to bind UDP server at {address}: {error}"))?;
    let local_addr = server.local_addr().map_err(|error| error.to_string())?;
    eprintln!("opendst-server listening on {local_addr}");
    if let Some(ready) = ready {
        ready
            .send(local_addr)
            .map_err(|error| format!("failed to publish live UDP address: {error}"))?;
    }
    run_live_day1_server_transport(cli, server, world)
}

fn run_live_day1_server_transport(
    cli: &Cli,
    mut server: UdpServerTransport,
    mut world: Day1World,
) -> Result<(), String> {
    let save_writer = BoundedSurvivalSaveWriter::new();
    let mut pending_save_completions: HashMap<u64, Vec<PeerId>> = HashMap::new();
    let mut peers: HashMap<PeerId, LivePeer> = HashMap::new();
    let mut commands: Vec<(u32, u32, u32, SurvivalCommand)> = Vec::new();
    let mut save_requested_by = Vec::new();
    let mut next_tick = Instant::now();
    loop {
        for completion in save_writer.drain_completions() {
            let Some(requests) = pending_save_completions.remove(&completion.server_tick) else { continue; };
            if !completion.saved_ok {
                let reason = completion.error.as_deref().unwrap_or("unknown error");
                log::error!("Day-1 save request failed at tick {}: {reason}", completion.server_tick);
            }
            let ack = SaveAck {
                server_tick: completion.server_tick as u32,
                saved_ok: completion.saved_ok,
                world_digest: completion.world_digest,
            };
            send_day1_save_ack(&mut server, &mut peers, &requests, ack);
        }
        if cli.max_ticks.is_some_and(|limit| world.tick >= limit) && pending_save_completions.is_empty() {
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
                        if let Err(err) = send_day1_snapshots(&mut server, peer_id, &mut peer, &world) {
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
                            if !world.players.iter().any(|player| player.player_slot == slot) {
                                world.ensure_player(slot);
                            }
                            let mut peer = new_live_peer(slot);
                            let was_empty = peers.is_empty();
                            if let Err(err) = send_day1_welcome(&mut server, peer_id, &mut peer, &world) {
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
                                send_day1_welcome(&mut server, peer_id, peer, &world)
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
                                            if let Err(err) = send_day1_snapshots(&mut server, peer_id, peer, &world) {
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
                            | PacketKind::RaidStatusSnapshot => {}
                        }
                    }
                    if let Some(err) = peer_send_err {
                        eprintln!("opendst-server: isolating failing peer {peer_id:?}: {err}");
                        peers.remove(&peer_id);
                        save_requested_by.retain(|requested| *requested != peer_id);
                        for requests in pending_save_completions.values_mut() {
                            requests.retain(|requested| *requested != peer_id);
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
            peers.remove(&peer_id);
            save_requested_by.retain(|requested| *requested != peer_id);
            for requests in pending_save_completions.values_mut() { requests.retain(|requested| *requested != peer_id); }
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
            let save_error = if requests.is_empty() {
                None
            } else if let Some(save_dir) = cli.save_dir.as_deref() {
                match save_writer.enqueue(day1_save_path(save_dir), &world) {
                    Ok(()) => { pending_save_completions.insert(world.tick, requests.clone()); None }
                    Err(error) => Some(error.to_string()),
                }
            } else {
                Some("server started without --save-dir; refusing to write save into current working directory".to_string())
            };
            let mut failed_peers = Vec::new();
            for (&peer_id, peer) in &mut peers {
                if let Err(error) = send_day1_snapshots(&mut server, peer_id, peer, &world) {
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

fn main() {
    env_logger::init();
    let cli = Cli::parse();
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

        // Verify Schema v6 on disk!
        let save_path = save_dir.join("day1_save.odsv");
        let raw = fs::read(&save_path).expect("read v08 ODSV v6 file");
        assert_eq!(&raw[..4], b"ODSV");
        assert_eq!(u32::from_le_bytes(raw[4..8].try_into().unwrap()), 6);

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
}
