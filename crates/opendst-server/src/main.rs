//! Pure-Rust headless OpenDST v0.4 dedicated server.
//!
//! Runs standalone on headless Linux without GPU, windowing, scripting runtime,
//! or mandatory Steam DST installation. Passing `--dst-dir` additionally verifies
//! read-only VFS asset mounting.

use std::path::PathBuf;

use clap::Parser;
use opendst_sim::{ShardManager, ShardTickReport, ThreadBudget};
use opendst_vfs::{DstInstallation, VirtualFs};
use opendst_world::{NativeComponentKind, NativeComponentMask, ShardKind, WorldConfig, WorldId};
use serde::Serialize;

#[derive(Debug, Parser)]
#[command(
    name = "opendst-server",
    version,
    about = "OpenDST v0.4 pure-Rust headless dedicated server"
)]
struct Cli {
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

fn main() {
    env_logger::init();
    let cli = Cli::parse();
    let report = match run_boot(&cli) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("opendst-server error: {err}");
            std::process::exit(1);
        }
    };
    if cli.check_boot || true {
        match serde_json::to_string_pretty(&report) {
            Ok(json) => println!("{json}"),
            Err(err) => {
                eprintln!("opendst-server serialization error: {err}");
                std::process::exit(1);
            }
        }
    }
}
