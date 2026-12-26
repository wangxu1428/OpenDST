// License: LicenseRef-Freeware-Non-Commercial
//! Headless CLI runners for Stage M4.5 Phase A:
//! - `--hybrid-mp-e2e`: real 2-client loopback TCP sync + seamless
//!   Forest (Master 1) <-> Caves (Secondary 2) <-> Forest live migration.
//! - `--hybrid-bench-spatial`: real O(1) `FlatSpatialGrid` vs O(N) linear scan
//!   spatial query benchmark on an unmodified Steam Forest world.

use std::path::Path;
use std::sync::Arc;

use opendst_vfs::{DstInstallation, VirtualFs};
use serde::Serialize;

fn open_vfs(data_root: Option<&Path>) -> Result<Arc<VirtualFs>, String> {
    let install = match data_root {
        Some(dir) => DstInstallation::from_root(dir),
        None => DstInstallation::discover(),
    }
    .map_err(|e| format!("failed to locate Steam DST installation: {e}"))?;
    VirtualFs::open(install)
        .map(Arc::new)
        .map_err(|e| format!("failed to open VFS: {e}"))
}

fn emit_json<T: Serialize>(report: &T, json_out: Option<&Path>) -> Result<(), String> {
    let json = serde_json::to_string_pretty(report)
        .map_err(|e| format!("JSON serialization failed: {e}"))?;
    if let Some(out_path) = json_out {
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
            }
        }
        std::fs::write(out_path, format!("{json}\n"))
            .map_err(|e| format!("failed to write {}: {e}", out_path.display()))?;
    }
    println!("{json}");
    Ok(())
}

pub fn run_hybrid_mp_e2e_cli(
    data_root: Option<&Path>,
    seed: u32,
    json_out: Option<&Path>,
) -> Result<(), String> {
    let vfs = open_vfs(data_root)?;
    let report = opendst_lua::mp_shard::run_hybrid_mp_e2e(vfs, seed)
        .map_err(|e| format!("hybrid-mp-e2e failed: {e}"))?;
    emit_json(&report, json_out)
}

pub fn run_hybrid_bench_spatial_cli(
    data_root: Option<&Path>,
    seed: u32,
    queries: usize,
    json_out: Option<&Path>,
) -> Result<(), String> {
    let vfs = open_vfs(data_root)?;
    let report = opendst_lua::mp_shard::run_spatial_benchmark(vfs, seed, queries)
        .map_err(|e| format!("hybrid-bench-spatial failed: {e}"))?;
    emit_json(&report, json_out)
}
