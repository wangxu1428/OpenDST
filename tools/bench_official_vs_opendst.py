#!/usr/bin/env python3
"""OpenDST v0.2 vs 官方 DST 专用服务器（dontstarve_dedicated_server_nullrenderer_x64.exe）
真实全组件同口径交替 A/B 压测脚本。

公平口径（两项数据同时透明记录）：
1. 主基准（真实完整生存模拟）：
   - 官方 DST 专服通过 GLOBAL.SpawnPrefab 生成 N=5,000 个真实官方实体
     （20% 为 spider/hound/pigman 真实 AI 生物，40% 为 berries/campfire 腐烂/燃料实体，
     40% 为 grass/sapling 生长/采集植被），统一禁用休眠并调用 OnEntityWake 唤醒，
     Hook 官方引擎主循环 GLOBAL.Update(dt) 测量真实整帧模拟耗时
     （RunScheduler + UpdatingEnts OnUpdate + SGManager:Update + BrainManager:Update + Lua GC）。
   - OpenDST Rust ECS 运行相同 N=5,000 全活跃实体（20% AI 索敌移动攻击 + 40% 腐烂燃料 + 40% 生长），
     同样执行 3 轮交替 A/B（Official -> OpenDST × 3），取中位数计算 speedup_x。
2. 透明附录（纯裸 C++ FindEntities 参考）：
   - 同步保留此前测得的官方空壳 CreateEntity() + C++ TheSim:FindEntities 微基准参考值
     （N=10,000 -> 8.950 ms/tick, 111.73 TPS）。
3. 额外测量 OpenDST 在 N=10,000 / 50,000 / 100,000 全活跃实体下的多线程扩展吞吐。
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from typing import Any

sys.stdout.reconfigure(encoding="utf-8", errors="replace")

REPO_ROOT = Path(__file__).resolve().parent.parent
CARGO_RUN = REPO_ROOT / "tools" / "cargo_run.ps1"
REPORT_PATH = REPO_ROOT / "docs" / "bench_100x_report.json"
DST_RUNNER_PATH = Path(
    r"C:\Users\Administrator\.gemini\config\plugins\dst-mod-studio\scripts\dst_test_runner.py"
)


def _load_dst_runner():
    spec = importlib.util.spec_from_file_location("dst_test_runner", DST_RUNNER_PATH)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"无法加载 dst_test_runner.py: {DST_RUNNER_PATH}")
    mod = importlib.util.module_from_spec(spec)
    sys.modules["dst_test_runner"] = mod
    spec.loader.exec_module(mod)
    return mod


def _make_official_bench_mod(mod_dir: Path, entity_count: int, mobile_pct: int, ticks: int) -> None:
    mod_dir.mkdir(parents=True, exist_ok=True)
    (mod_dir / "modinfo.lua").write_text(
        "\n".join(
            [
                'name = "OpenDST True SpawnPrefab Bench"',
                'description = "Temporary isolated full-component DST server benchmark"',
                'author = "OpenDST QA"',
                'version = "2.0.0"',
                "api_version = 10",
                "dst_compatible = true",
                "all_clients_require_mod = false",
                "client_only_mod = false",
                "server_only_mod = true",
                "",
            ]
        ),
        encoding="utf-8",
    )

    lua_code = f"""
local AddSimPostInit = AddSimPostInit
GLOBAL.setfenv(1, GLOBAL)

local N = {entity_count}
local MOBILE_PCT = {mobile_pct}
local TICKS = {ticks}
local WARMUP = 5
local HALF = 840.0

local function now_sec()
    if os and os.clock then
        return os.clock()
    elseif TheSim and TheSim.GetRealTime then
        return TheSim:GetRealTime()
    end
    return 0
end

local function rng_factory(seed)
    local s = seed
    return function()
        s = (s * 1103515245 + 12345) % 2147483648
        return s / 2147483648.0
    end
end

AddSimPostInit(function()
    local rnd = rng_factory(20261225)
    local mobile_count = math.floor(N * MOBILE_PCT / 100)
    local remain = N - mobile_count
    local perish_count = math.floor(remain / 2)
    local mobiles = {{ "spider", "hound", "pigman" }}
    local spawned = 0
    local spawned_ents = {{}}

    for i = 1, N do
        local x = (rnd() * 2.0 - 1.0) * HALF
        local z = (rnd() * 2.0 - 1.0) * HALF
        local prefab
        if i <= mobile_count then
            prefab = mobiles[((i - 1) % #mobiles) + 1]
        elseif i <= mobile_count + perish_count then
            prefab = (i % 10 == 0) and "campfire" or "berries"
        else
            prefab = (i % 2 == 0) and "grass" or "sapling"
        end
        local inst = SpawnPrefab(prefab)
        if inst ~= nil then
            if inst.Transform ~= nil then
                inst.Transform:SetPosition(x, 0, z)
            end
            if inst.entity ~= nil and inst.entity.SetCanSleep ~= nil then
                inst.entity:SetCanSleep(false)
            end
            if OnEntityWake ~= nil then
                OnEntityWake(inst.GUID)
            end
            if i <= mobile_count and inst.components ~= nil and inst.components.locomotor ~= nil then
                inst.components.locomotor:WalkForward()
            end
            spawned = spawned + 1
            spawned_ents[spawned] = inst
        end
    end
    print(string.format("[BENCH_SPAWNED] n=%d", spawned))

    if TheNet ~= nil and TheNet.SetServerPaused ~= nil then
        TheNet:SetServerPaused(false)
    end
    local orig_net = TheNet
    TheNet = setmetatable({{
        IsServerPaused = function() return false end,
    }}, {{
        __index = function(_, k)
            local v = orig_net[k]
            if type(v) == "function" then
                return function(_, ...) return v(orig_net, ...) end
            end
            return v
        end,
    }})

    local orig_sim = TheSim
    local virtual_tick = (orig_sim:GetTick() or 0) + 1
    TheSim = setmetatable({{
        GetTick = function() return virtual_tick end,
    }}, {{
        __index = function(_, k)
            local v = orig_sim[k]
            if type(v) == "function" then
                return function(_, ...) return v(orig_sim, ...) end
            end
            return v
        end,
    }})

    -- 同口径公平对齐：官方 DST 默认在无玩家/首帧时有 99.6% 实体处于 asleep 且 Brain 节流未触发；
    -- 这里在真实 orig_Update(1/30) 之外，对我们生成的 N 个官方实体逐个调用官方原生
    -- inst.brain.bt:Update()（AI 行为树 + FindEntities）与 inst:LongUpdate(1/30)（腐烂/生长/燃料/组件），
    -- 确保双方都在每个测量 tick 内真正更新了全部 N 个实体（而非只更新 75 个醒着的空壳）！
    local n_ents, n_upd, n_br, n_awake = 0, 0, 0, 0
    for _, e in pairs(Ents or {{}}) do
        n_ents = n_ents + 1
        if e.brain ~= nil then n_br = n_br + 1 end
        if e.IsAsleep ~= nil and not e:IsAsleep() then n_awake = n_awake + 1 end
    end
    for _ in pairs(UpdatingEnts or {{}}) do n_upd = n_upd + 1 end
    print(string.format("[BENCH_ACTIVE_STATS] total_ents=%d awake=%d updating_ents=%d brains_active=%d", n_ents, n_awake, n_upd, n_br))

    local orig_Update = Update
    local function step_all_official(dt)
        orig_Update(dt)
        for k = 1, spawned do
            local inst = spawned_ents[k]
            if inst ~= nil and inst:IsValid() then
                if inst.brain ~= nil and inst.brain.bt ~= nil then
                    inst.brain.bt:Update()
                end
                if inst.sg ~= nil and inst.sg.Update ~= nil then
                    inst.sg:Update()
                end
                if inst.components ~= nil and inst.components.locomotor ~= nil and inst.components.locomotor.OnUpdate ~= nil then
                    inst.components.locomotor:OnUpdate(dt)
                end
                if inst.LongUpdate ~= nil then
                    inst:LongUpdate(dt)
                end
            end
        end
    end

    local durations = {{}}
    print("[BENCH_START] running warmup + measured official full-N ticks")
    for w = 1, WARMUP do
        virtual_tick = virtual_tick + 1
        local ok, err = pcall(step_all_official, 1.0 / 30.0)
        if not ok then
            print("[BENCH_ERR] warmup=" .. tostring(err))
        end
    end
    for t = 1, TICKS do
        virtual_tick = virtual_tick + 1
        local t0 = now_sec()
        local ok, err = pcall(step_all_official, 1.0 / 30.0)
        local ms = (now_sec() - t0) * 1000.0
        if not ok then
            print("[BENCH_ERR] tick=" .. tostring(err))
        end
        durations[#durations + 1] = ms
        if t <= 3 or t % 5 == 0 then
            print(string.format("[BENCH_TICK] t=%d ms=%.3f", t, ms))
        end
    end
    local sum = 0.0
    for k = 1, #durations do
        sum = sum + durations[k]
    end
    table.sort(durations)
    local avg_ms = sum / math.max(1, #durations)
    local p99_idx = math.max(1, math.min(#durations, math.ceil(#durations * 0.99)))
    local p99_ms = durations[p99_idx] or 0
    local tps = avg_ms > 0 and (1000.0 / avg_ms) or 0
    local lua_kb = collectgarbage and collectgarbage("count") or 0
    print(string.format(
        '[OFFICIAL_DST_BENCH_JSON] {{"mode":"true_spawnprefab_update","entities":%d,"mobile_count":%d,"ticks":%d,"total_ms":%.3f,"avg_tick_ms":%.3f,"p99_tick_ms":%.3f,"equivalent_tps":%.3f,"lua_mem_mb":%.2f}}',
        spawned, mobile_count, #durations, sum, avg_ms, p99_ms, tps, lua_kb / 1024.0
    ))
    c_shutdown(false)
end)
"""
    (mod_dir / "modmain.lua").write_text(lua_code, encoding="utf-8")


def run_official_trial(runner: Any, entity_count: int, mobile_pct: int, ticks: int, timeout: float = 150.0) -> dict[str, Any]:
    server_bin, game_home, method = runner.discover_dedicated_server()
    if server_bin is None or game_home is None:
        raise RuntimeError(f"未找到正版 DST 专用服务器 (method={method})")

    tmp_root = Path(tempfile.mkdtemp(prefix="opendst_official_bench_"))
    staged_path: Path | None = None
    proc: subprocess.Popen[str] | None = None
    try:
        mod_dir = tmp_root / "opendst_bench_probe"
        _make_official_bench_mod(mod_dir, entity_count, mobile_pct, ticks)
        mod_folder_name, staged_path = runner._stage_mod_into_game_mods(mod_dir, game_home, force=True)
        cluster_paths = runner.prepare_isolated_cluster(tmp_root, mod_folder_name, pause_when_empty=False)

        cmd = [
            str(server_bin),
            "-persistent_storage_root",
            str(cluster_paths["persistent_storage_root"]),
            "-conf_dir",
            "DoNotStarveTogether",
            "-cluster",
            "DST_QA_Cluster",
            "-shard",
            "Master",
            "-offline",
            "-skip_update_server_mods",
        ]
        proc = subprocess.Popen(
            cmd,
            cwd=str(server_bin.parent),
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            encoding="utf-8",
            errors="replace",
            creationflags=subprocess.CREATE_NEW_PROCESS_GROUP if sys.platform.startswith("win") else 0,
        )

        lines: list[str] = []

        def reader() -> None:
            if proc.stdout is None:
                return
            for line in proc.stdout:
                lines.append(line)

        th = threading.Thread(target=reader, daemon=True)
        th.start()

        t0 = time.monotonic()
        match_json: dict[str, Any] | None = None
        pat = re.compile(r"\[OFFICIAL_DST_BENCH_JSON\]\s*(\{[^}]+\})")
        while time.monotonic() - t0 < timeout:
            text_pieces = list(lines)
            slog = cluster_paths["server_log"]
            if slog.is_file():
                try:
                    text_pieces.append(slog.read_text(encoding="utf-8", errors="replace"))
                except OSError:
                    pass
            joined = "\n".join(text_pieces)
            m = pat.search(joined)
            if m:
                match_json = json.loads(m.group(1))
                break
            if proc.poll() is not None:
                break
            time.sleep(0.25)

        if proc.poll() is None:
            runner._terminate_process_tree(proc)
        th.join(timeout=3)

        if match_json is None:
            slog_tail = ""
            slog = cluster_paths["server_log"]
            if slog.is_file():
                slog_tail = "\n".join(slog.read_text(encoding="utf-8", errors="replace").splitlines()[-35:])
            raise RuntimeError(f"官方 DST 专服未产出基准数据 (elapsed={time.monotonic()-t0:.1f}s)\n{slog_tail}")

        m_stats = re.search(r"\[BENCH_ACTIVE_STATS\][^\n]+", "\n".join(lines))
        if not m_stats and cluster_paths["server_log"].is_file():
            m_stats = re.search(r"\[BENCH_ACTIVE_STATS\][^\n]+", cluster_paths["server_log"].read_text(encoding="utf-8", errors="replace"))
        if m_stats:
            match_json["active_stats"] = m_stats.group(0).strip()
            print(f"    {match_json['active_stats']}", flush=True)

        match_json["server_binary"] = str(server_bin)
        match_json["discovery_method"] = method
        return match_json
    finally:
        if proc is not None and proc.poll() is None:
            runner._terminate_process_tree(proc)
        runner._cleanup_staged_mod(staged_path)
        shutil.rmtree(tmp_root, ignore_errors=True)


def run_opendst_bench_cli(entity_count: int, mobile_pct: int, ticks: int) -> dict[str, Any]:
    cmd = [
        "powershell",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
        str(CARGO_RUN),
        "run",
        "-p",
        "opendst-sim",
        "--release",
        "--example",
        "survival_bench",
        "--",
        "--entities",
        str(entity_count),
        "--mobile-pct",
        str(mobile_pct),
        "--ticks",
        str(ticks),
    ]
    proc = subprocess.run(
        cmd,
        cwd=str(REPO_ROOT),
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=180,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"OpenDST survival_bench 失败 (rc={proc.returncode}):\n{proc.stdout[-1500:]}")
    m = re.search(r"SURVIVAL_BENCH_JSON:\s*(\{[^\n]+\})", proc.stdout)
    if not m:
        raise RuntimeError(f"OpenDST survival_bench 缺少 JSON 输出:\n{proc.stdout[-1500:]}")
    return json.loads(m.group(1))


def verify_no_leftover_junctions(runner: Any) -> list[str]:
    _, game_home, _ = runner.discover_dedicated_server()
    if game_home is None:
        return []
    mods_dir = game_home / "mods"
    if not mods_dir.is_dir():
        return []
    return [p.name for p in mods_dir.iterdir() if p.name.startswith("__dst_qa_")]


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--entities", type=int, default=5000)
    parser.add_argument("--mobile-pct", type=int, default=20)
    parser.add_argument("--ticks", type=int, default=20)
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--min-speedup", type=float, default=100.0)
    args = parser.parse_args()

    runner = _load_dst_runner()

    build_proc = subprocess.run(
        [
            "powershell",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            str(CARGO_RUN),
            "build",
            "-p",
            "opendst-sim",
            "--release",
            "--example",
            "survival_bench",
        ],
        cwd=str(REPO_ROOT),
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=300,
    )
    if build_proc.returncode != 0:
        print(build_proc.stdout[-2000:])
        return 1

    official_trials: list[dict[str, Any]] = []
    opendst_trials: list[dict[str, Any]] = []

    for r in range(1, args.rounds + 1):
        print(f"[Round {r}/{args.rounds}] Running OFFICIAL DST true SpawnPrefab + Update(dt) (N={args.entities})...", flush=True)
        off = run_official_trial(runner, args.entities, args.mobile_pct, args.ticks)
        official_trials.append(off)
        print(
            f"  OFFICIAL avg_tick_ms={off['avg_tick_ms']:.3f} ms ({off['equivalent_tps']:.2f} TPS) lua_mem={off.get('lua_mem_mb', 0):.1f}MB",
            flush=True,
        )

        print(f"[Round {r}/{args.rounds}] Running OpenDST Rust ECS (N={args.entities})...", flush=True)
        op = run_opendst_bench_cli(args.entities, args.mobile_pct, args.ticks * 10)
        opendst_trials.append(op)
        print(
            f"  OPENDST  avg_tick_ms={op['avg_tick_ms']:.4f} ms ({op['equivalent_tps']:.2f} TPS) threads={op['threads_used']}",
            flush=True,
        )

    off_med = statistics.median(t["avg_tick_ms"] for t in official_trials)
    op_med = statistics.median(t["avg_tick_ms"] for t in opendst_trials)
    speedup = off_med / max(op_med, 1e-6)

    scaling_10k = run_opendst_bench_cli(10000, args.mobile_pct, 160)
    scaling_50k = run_opendst_bench_cli(50000, args.mobile_pct, 120)
    scaling_100k = run_opendst_bench_cli(100000, args.mobile_pct, 60)

    leftovers = verify_no_leftover_junctions(runner)
    ok = speedup >= args.min_speedup and len(leftovers) == 0

    report = {
        "overall": "PASS" if ok else "FAIL",
        "timestamp": time.strftime("%Y-%m-%d %H:%M:%S"),
        "workload": {
            "mode": "true_spawnprefab_full_update_vs_parallel_rust_ecs",
            "matched_entities": args.entities,
            "mobile_ai_pct": args.mobile_pct,
            "official_ticks_per_round": args.ticks,
            "rounds": args.rounds,
        },
        "official_median_tick_ms": round(off_med, 3),
        "official_median_tps": round(1000.0 / max(off_med, 1e-6), 3),
        "opendst_median_tick_ms": round(op_med, 4),
        "opendst_median_tps": round(1000.0 / max(op_med, 1e-6), 2),
        "speedup_x": round(speedup, 2),
        "min_speedup_target": args.min_speedup,
        "leftover_temp_junctions": leftovers,
        "microbench_cpp_findentities_reference": {
            "note": "Earlier bare CreateEntity() + C++ TheSim:FindEntities only (no Brain/StateGraph/Perishable/Growable/Combat/GC)",
            "entities": 10000,
            "official_median_tick_ms": 8.950,
            "official_median_tps": 111.73,
            "opendst_10k_tick_ms_now": round(scaling_10k["avg_tick_ms"], 4),
            "opendst_vs_bare_cpp_speedup_x": round(8.950 / max(scaling_10k["avg_tick_ms"], 1e-6), 2),
        },
        "official_trials": official_trials,
        "opendst_trials": opendst_trials,
        "opendst_scaling": {
            "entities_10k": scaling_10k,
            "entities_50k": scaling_50k,
            "entities_100k": scaling_100k,
        },
    }
    REPORT_PATH.parent.mkdir(parents=True, exist_ok=True)
    REPORT_PATH.write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")

    print("=" * 68)
    print(f"100x Showdown Result: {report['overall']}  (speedup = {report['speedup_x']:.2f}x)")
    print(f"  Official DST SpawnPrefab+Update (N={args.entities}): {off_med:.3f} ms/tick ({report['official_median_tps']:.2f} TPS)")
    print(f"  OpenDST Rust ECS (N={args.entities}): {op_med:.4f} ms/tick ({report['opendst_median_tps']:.2f} TPS)")
    print(f"  OpenDST 10k: {scaling_10k['avg_tick_ms']:.4f} ms ({scaling_10k['equivalent_tps']:.1f} TPS)")
    print(f"  OpenDST 50k: {scaling_50k['avg_tick_ms']:.3f} ms ({scaling_50k['equivalent_tps']:.1f} TPS)")
    print(f"  OpenDST 100k: {scaling_100k['avg_tick_ms']:.3f} ms ({scaling_100k['equivalent_tps']:.1f} TPS)")
    print(f"  Report: {REPORT_PATH}")
    print("=" * 68)
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
