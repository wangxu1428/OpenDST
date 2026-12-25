use clap::Parser;
use opendst_engine::shard::{ShardManager, ShardTickReport};
use opendst_engine::world::{ShardKind, WorldConfig, WorldId};
use opendst_lua::{LuaRuntime, OfficialCoreSummary, ScriptProvider};
use opendst_vfs::{DstInstallation, VirtualFs};
use serde::Serialize;
use std::collections::HashMap;
use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Parser)]
#[command(name = "opendst-server", about = "OpenDST headless server")]
struct Cli {
    #[arg(long)]
    check_boot: bool,
    #[arg(long, default_value_t = 5)]
    ticks: usize,
    #[arg(long)]
    dst_dir: Option<PathBuf>,
}

#[derive(Serialize)]
struct ShardReport {
    world_id: WorldId,
    shard_kind: ShardKind,
    name: String,
    official_core: OfficialCoreSummary,
    last_tick: Option<ShardTickReport>,
}

#[derive(Serialize)]
struct BootReport {
    dst_root: String,
    shard_count: usize,
    ticks_executed: usize,
    shards: Vec<ShardReport>,
}

fn main() {
    env_logger::init();
    let cli = Cli::parse();
    if cli.check_boot {
        match check_boot(&cli) {
            Ok(report) => match serde_json::to_string_pretty(&report) {
                Ok(json) => println!("{json}"),
                Err(error) => {
                    eprintln!("opendst-server could not serialize boot report: {error}");
                    std::process::exit(1);
                }
            },
            Err(error) => {
                eprintln!("opendst-server --check-boot failed: {error}");
                std::process::exit(1);
            }
        }
    } else {
        println!(
            "OpenDST headless server (protocol {}). Use --check-boot to validate DST, Lua, and Master/Caves boot.",
            opendst_net::net_protocol_version()
        );
    }
}

fn check_boot(cli: &Cli) -> Result<BootReport, Box<dyn Error>> {
    let install = match &cli.dst_dir {
        Some(dir) => DstInstallation::from_root(dir.clone())?,
        None => DstInstallation::discover()?,
    };
    let dst_root = install.root.to_string_lossy().into_owned();
    log::info!("opendst-server check-boot using DST root: {dst_root}");
    let vfs = Arc::new(VirtualFs::open(install)?);
    let provider: Arc<dyn ScriptProvider> = vfs.clone();

    let mut shard_manager = ShardManager::new();
    let master_id = shard_manager.add_shard(WorldConfig {
        shard_kind: ShardKind::Master,
        name: "Master".to_string(),
        seed: 1001,
    });
    let caves_id = shard_manager.add_shard(WorldConfig {
        shard_kind: ShardKind::Caves,
        name: "Caves".to_string(),
        seed: 1002,
    });

    let master_lua = LuaRuntime::new(Arc::clone(&provider))?;
    let master_core = master_lua.boot_official_core()?;
    let caves_lua = LuaRuntime::new(Arc::clone(&provider))?;
    let caves_core = caves_lua.boot_official_core()?;

    let mut last_reports = Vec::new();
    for _ in 0..cli.ticks {
        last_reports = shard_manager.step_all_parallel(1.0 / 30.0);
    }

    let mut ticks_by_world: HashMap<WorldId, ShardTickReport> = last_reports
        .into_iter()
        .map(|report| (report.world_id, report))
        .collect();
    let master_tick = ticks_by_world.remove(&master_id);
    let caves_tick = ticks_by_world.remove(&caves_id);

    Ok(BootReport {
        dst_root,
        shard_count: shard_manager.shard_count(),
        ticks_executed: cli.ticks,
        shards: vec![
            ShardReport {
                world_id: master_id,
                shard_kind: ShardKind::Master,
                name: "Master".to_string(),
                official_core: master_core,
                last_tick: master_tick,
            },
            ShardReport {
                world_id: caves_id,
                shard_kind: ShardKind::Caves,
                name: "Caves".to_string(),
                official_core: caves_core,
                last_tick: caves_tick,
            },
        ],
    })
}
