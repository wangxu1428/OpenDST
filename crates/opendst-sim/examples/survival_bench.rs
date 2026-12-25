//! OpenDST v0.2 同口径生存基准 Runner（供 `tools/bench_official_vs_opendst.py` 调用）。

use opendst_sim::systems::run_apples_to_apples_survival_bench;

fn parse_arg(args: &[String], flag: &str, default: usize) -> usize {
    for i in 0..args.len().saturating_sub(1) {
        if args[i] == flag {
            if let Ok(v) = args[i + 1].parse::<usize>() {
                return v;
            }
        }
    }
    default
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let entities = parse_arg(&args, "--entities", 10_000);
    let mobile_pct = parse_arg(&args, "--mobile-pct", 20);
    let ticks = parse_arg(&args, "--ticks", 120);

    let report = run_apples_to_apples_survival_bench(entities, mobile_pct, ticks);
    println!(
        "SURVIVAL_BENCH_JSON: {}",
        serde_json::to_string(&report).expect("serialize benchmark report")
    );
}
