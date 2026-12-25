use clap::{Parser, ValueEnum};
use opendst_engine::shard::{ShardManager, ShardTickReport};
use opendst_engine::world::{ShardKind, WorldConfig, WorldId};
use opendst_lua::{
    LuaRuntime, OfficialCoreSummary, ScriptProvider, WorldGenConfig, WorldGenPreset,
};
use opendst_vfs::{DstInstallation, VirtualFs};
use serde::Serialize;
use std::collections::HashMap;
use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Clone, Copy, ValueEnum)]
enum GenerateWorldArg {
    Forest,
    Cave,
    Both,
}

#[derive(Debug, Parser)]
#[command(name = "opendst-server", about = "OpenDST headless server")]
struct Cli {
    #[arg(long)]
    check_boot: bool,
    #[arg(long, default_value_t = 5)]
    ticks: usize,
    #[arg(long)]
    dst_dir: Option<PathBuf>,
    /// Run unmodified Steam DST `scripts/worldgen_main.lua` to generate Forest/Caves saves.
    #[arg(long, value_enum)]
    generate_world: Option<GenerateWorldArg>,
    /// RNG seed for `--generate-world`.
    #[arg(long, default_value_t = 123456)]
    seed: u32,
    /// Output directory for generated `.lua` save files (`m1_forest.lua`, `m1_cave.lua`).
    #[arg(long, default_value = "saves/worldgen")]
    out_dir: PathBuf,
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

#[derive(Serialize)]
struct GeneratedWorldSummary {
    preset: String,
    width: u32,
    height: u32,
    entity_count: usize,
    distinct_prefabs: usize,
    session_identifier: String,
    elapsed_ms: u64,
    save_path: String,
}

#[derive(Serialize)]
struct GenerateWorldReport {
    dst_root: String,
    seed: u32,
    worlds: Vec<GeneratedWorldSummary>,
}

fn main() {
    env_logger::init();
    let cli = Cli::parse();
    if let Some(target) = cli.generate_world {
        match generate_worlds(&cli, target) {
            Ok(report) => match serde_json::to_string_pretty(&report) {
                Ok(json) => println!("{json}"),
                Err(error) => {
                    eprintln!("opendst-server could not serialize worldgen report: {error}");
                    std::process::exit(1);
                }
            },
            Err(error) => {
                eprintln!("opendst-server --generate-world failed: {error}");
                std::process::exit(1);
            }
        }
    } else if cli.check_boot {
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
            "OpenDST headless server (protocol {}). Use --check-boot or --generate-world <forest|cave|both>.",
            opendst_net::net_protocol_version()
        );
    }
}

fn generate_worlds(
    cli: &Cli,
    target: GenerateWorldArg,
) -> Result<GenerateWorldReport, Box<dyn Error>> {
    let install = match &cli.dst_dir {
        Some(dir) => DstInstallation::from_root(dir.clone())?,
        None => DstInstallation::discover()?,
    };
    let dst_root = install.root.to_string_lossy().into_owned();
    log::info!("opendst-server generate-world using DST root: {dst_root}");
    std::fs::create_dir_all(&cli.out_dir)?;

    let vfs = Arc::new(VirtualFs::open(install)?);
    let provider: Arc<dyn ScriptProvider> = vfs;
    let out_dir = cli.out_dir.clone();
    let seed = cli.seed;

    let presets: Vec<WorldGenPreset> = match target {
        GenerateWorldArg::Forest => vec![WorldGenPreset::Forest],
        GenerateWorldArg::Cave => vec![WorldGenPreset::Caves],
        GenerateWorldArg::Both => vec![WorldGenPreset::Forest, WorldGenPreset::Caves],
    };

    let run_one = |preset: WorldGenPreset| -> Result<GeneratedWorldSummary, String> {
        let cfg = match preset {
            WorldGenPreset::Forest => WorldGenConfig::forest(seed),
            WorldGenPreset::Caves => WorldGenConfig::caves(seed),
        };
        let t0 = Instant::now();
        let runtime = LuaRuntime::new(Arc::clone(&provider))
            .map_err(|e| format!("{}: LuaRuntime init failed: {e}", preset.as_str()))?;
        let output = runtime
            .generate_world(&cfg)
            .map_err(|e| format!("{}: worldgen_main.lua failed: {e}", preset.as_str()))?;
        let lua_save = output
            .to_lua_save_string()
            .map_err(|e| format!("{}: Lua save serialization failed: {e}", preset.as_str()))?;
        let file_name = match preset {
            WorldGenPreset::Forest => "m1_forest.lua",
            WorldGenPreset::Caves => "m1_cave.lua",
        };
        let save_path = out_dir.join(file_name);
        std::fs::write(&save_path, lua_save)
            .map_err(|e| format!("{}: failed to write {}: {e}", preset.as_str(), save_path.display()))?;
        let elapsed_ms = t0.elapsed().as_millis() as u64;
        Ok(GeneratedWorldSummary {
            preset: preset.as_str().to_string(),
            width: output.width,
            height: output.height,
            entity_count: output.entity_count,
            distinct_prefabs: output.distinct_prefabs,
            session_identifier: output.session_identifier,
            elapsed_ms,
            save_path: save_path.to_string_lossy().into_owned(),
        })
    };

    let results: Vec<Result<GeneratedWorldSummary, String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = presets
            .into_iter()
            .map(|preset| scope.spawn(move || run_one(preset)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|_| Err("worldgen worker thread panicked".into())))
            .collect()
    });

    let mut worlds = Vec::with_capacity(results.len());
    for res in results {
        worlds.push(res.map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?);
    }

    Ok(GenerateWorldReport {
        dst_root,
        seed,
        worlds,
    })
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
