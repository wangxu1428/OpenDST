#!/usr/bin/env python3
"""OpenDST v0.2 八门禁全链路验收与 100% 净室合规红队脚本（纯 Python 标准库）。"""

from __future__ import annotations

import argparse
import json
import os
import re
import struct
import subprocess
import sys
import time
from pathlib import Path
from typing import Any

sys.stdout.reconfigure(encoding="utf-8", errors="replace")

REPO_ROOT = Path(__file__).resolve().parent.parent
CARGO_RUN = REPO_ROOT / "tools" / "cargo_run.ps1"
VIEWER_EXE = REPO_ROOT / "target" / "release" / "opendst-viewer.exe"
SCREENSHOT_DIR = REPO_ROOT / "docs" / "screenshots"
REPORT_PATH = REPO_ROOT / "docs" / "verify_report.json"
BENCH_100X_PATH = REPO_ROOT / "docs" / "bench_100x_report.json"
MOD_AUDIT_PATH = REPO_ROOT / "docs" / "workshop_mod_audit.json"
NET_BENCH_PATH = REPO_ROOT / "docs" / "net_100p_50k_report.json"

FORBIDDEN_EXTS = {".tex", ".ktex", ".fev", ".fsb", ".scml", ".bin", ".ksh"}
FORBIDDEN_NAMES = {"scripts.zip", "anim_dynamic.zip", "images.zip", "shaders.zip", "fonts.zip", "bigportraits.zip"}
SECRET_PATTERNS = [
    re.compile(r"sk-[A-Za-z0-9_-]{20,}"),
    re.compile(r"ghp_[A-Za-z0-9]{20,}"),
    re.compile(r"AIza[0-9A-Za-z_-]{25,}"),
]
SKIP_DIRS = {"target", ".git", "__pycache__", "scratch_out", "tmp", "saves"}


def run_cmd(cmd: list[str], timeout: int = 300) -> tuple[int, str, float]:
    t0 = time.perf_counter()
    proc = subprocess.run(
        cmd,
        cwd=str(REPO_ROOT),
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
    )
    return proc.returncode, proc.stdout, time.perf_counter() - t0


def png_dimensions(path: Path) -> tuple[int, int] | None:
    try:
        with path.open("rb") as f:
            sig = f.read(24)
        if len(sig) < 24 or sig[:8] != b"\x89PNG\r\n\x1a\n":
            return None
        w, h = struct.unpack(">II", sig[16:24])
        return (w, h)
    except OSError:
        return None


def gate1_clean_room() -> dict[str, Any]:
    issues: list[str] = []
    scanned = 0
    for root, dirs, files in os.walk(REPO_ROOT):
        dirs[:] = [d for d in dirs if d not in SKIP_DIRS]
        for fn in files:
            p = Path(root) / fn
            rel = p.relative_to(REPO_ROOT).as_posix()
            scanned += 1
            if p.suffix.lower() in FORBIDDEN_EXTS or fn.lower() in FORBIDDEN_NAMES:
                issues.append(f"禁止携带 Klei 资产文件: {rel}")
                continue
            if p.suffix.lower() in {".rs", ".toml", ".md", ".py", ".wgsl", ".ps1", ".txt"}:
                try:
                    raw = p.read_bytes()
                except OSError as exc:
                    issues.append(f"无法读取 {rel}: {exc}")
                    continue
                if raw.startswith((b"KTEX", b"BILD", b"ANIM")):
                    issues.append(f"源码包含原始 Klei 二进制头: {rel}")
                text = raw.decode("utf-8", errors="ignore")
                for pat in SECRET_PATTERNS:
                    if pat.search(text):
                        issues.append(f"疑似明文密钥泄露: {rel}")

    lic_path = REPO_ROOT / "LICENSE"
    if not lic_path.is_file():
        issues.append("缺少 LICENSE")
    else:
        lic = lic_path.read_text(encoding="utf-8", errors="ignore")
        if "Non-Commercial" not in lic and "All Rights Reserved" not in lic:
            issues.append("LICENSE 缺少 Non-Commercial / All Rights Reserved")
        if "MIT License" in lic or "Permission is hereby granted, free of charge" in lic:
            issues.append("LICENSE 违反全仓禁 MIT 红线")

    return {
        "name": "Gate 1: Clean-Room & Non-Commercial Audit",
        "status": "PASS" if not issues else "FAIL",
        "scanned_files": scanned,
        "issues": issues,
    }


def gate2_workspace_tests() -> dict[str, Any]:
    rc, out, sec = run_cmd(
        ["powershell", "-ExecutionPolicy", "Bypass", "-File", str(CARGO_RUN), "test", "--workspace", "--release", "--", "--nocapture"],
        timeout=300,
    )
    passed = sum(int(m.group(1)) for m in re.finditer(r"test result: ok\. (\d+) passed;", out))
    failed = sum(int(m.group(1)) for m in re.finditer(r"(\d+) failed;", out))
    return {
        "name": "Gate 2: 6-Crate Workspace Release Tests",
        "status": "PASS" if rc == 0 and failed == 0 and passed >= 40 else "FAIL",
        "exit_code": rc,
        "elapsed_sec": round(sec, 2),
        "passed": passed,
        "failed": failed,
        "tail": out.splitlines()[-15:],
    }


def gate3_build_viewer() -> dict[str, Any]:
    rc, out, sec = run_cmd(
        ["powershell", "-ExecutionPolicy", "Bypass", "-File", str(CARGO_RUN), "build", "-p", "opendst-viewer", "--release"],
        timeout=300,
    )
    size = VIEWER_EXE.stat().st_size if VIEWER_EXE.is_file() else 0
    return {
        "name": "Gate 3: Build opendst-viewer (--release)",
        "status": "PASS" if rc == 0 and size > 0 else "FAIL",
        "exit_code": rc,
        "elapsed_sec": round(sec, 2),
        "binary_bytes": size,
        "tail": out.splitlines()[-10:],
    }


def gate4_bench_100x() -> dict[str, Any]:
    if not BENCH_100X_PATH.is_file():
        return {"name": "Gate 4: Official DST vs OpenDST Multi-Scale Showdown", "status": "FAIL", "error": "missing docs/bench_100x_report.json"}
    data = json.loads(BENCH_100X_PATH.read_text(encoding="utf-8"))
    speedup = float(data.get("speedup_x", 0.0))
    scaling = data.get("opendst_scaling", {})
    tps_100k = float(scaling.get("entities_100k", {}).get("equivalent_tps", 0.0))
    ok = speedup >= 100.0 and tps_100k >= 120.0 and not data.get("leftover_temp_junctions")
    return {
        "name": "Gate 4: Official DST vs OpenDST Multi-Scale Showdown",
        "status": "PASS" if ok else "FAIL",
        "matched_entities": data.get("workload", {}).get("matched_entities"),
        "official_median_tick_ms": data.get("official_median_tick_ms"),
        "opendst_median_tick_ms": data.get("opendst_median_tick_ms"),
        "speedup_x": speedup,
        "meets_100x_single_scale": speedup >= 100.0,
        "opendst_50k_tps": scaling.get("entities_50k", {}).get("equivalent_tps"),
        "opendst_100k_tps": tps_100k,
        "leftover_temp_junctions": data.get("leftover_temp_junctions", []),
    }


def gate5_workshop_mod_audit() -> dict[str, Any]:
    if not MOD_AUDIT_PATH.is_file():
        return {"name": "Gate 5: Local Steam Workshop Mod Audit", "status": "FAIL", "error": "missing docs/workshop_mod_audit.json"}
    data = json.loads(MOD_AUDIT_PATH.read_text(encoding="utf-8"))
    ok = (
        int(data.get("rust_panics", 1)) == 0
        and int(data.get("modinfo_parsed_ok", 0)) >= 85
        and float(data.get("runtime_overhead_pct", 100.0)) < 15.0
    )
    return {
        "name": "Gate 5: Local Steam Workshop Mod Audit",
        "status": "PASS" if ok else "FAIL",
        "total_discovered": data.get("total_discovered"),
        "modinfo_parsed_ok": data.get("modinfo_parsed_ok"),
        "client_only_skipped": data.get("client_only_skipped"),
        "tier_a_zero_tick": data.get("tier_a_zero_tick"),
        "tier_b_event_hooked": data.get("tier_b_event_hooked"),
        "tier_c_isolated": data.get("tier_c_isolated"),
        "total_tuning_writes": data.get("total_tuning_writes"),
        "total_recipes_added": data.get("total_recipes_added"),
        "runtime_overhead_pct": data.get("runtime_overhead_pct"),
        "rust_panics": data.get("rust_panics"),
    }


def gate6_net_100p_50k() -> dict[str, Any]:
    if not NET_BENCH_PATH.is_file():
        return {"name": "Gate 6: 100-Player x 50k-Entity Live UDP Bench", "status": "FAIL", "error": "missing docs/net_100p_50k_report.json"}
    data = json.loads(NET_BENCH_PATH.read_text(encoding="utf-8"))
    ok = (
        int(data.get("players_synced", 0)) == 100
        and int(data.get("crc_errors", 1)) == 0
        and float(data.get("equivalent_tps", 0.0)) >= 60.0
        and int(data.get("max_datagram_bytes", 9999)) <= 1400
    )
    return {
        "name": "Gate 6: 100-Player x 50k-Entity Live UDP Bench",
        "status": "PASS" if ok else "FAIL",
        "players_synced": data.get("players_synced"),
        "world_entities": data.get("world_entities"),
        "avg_tick_ms": data.get("avg_tick_ms"),
        "equivalent_tps": data.get("equivalent_tps"),
        "per_client_kbps": data.get("per_client_kbps"),
        "max_datagram_bytes": data.get("max_datagram_bytes"),
        "crc_errors": data.get("crc_errors"),
    }


def gate7_screenshots() -> dict[str, Any]:
    SCREENSHOT_DIR.mkdir(parents=True, exist_ok=True)
    m1_shots = [
        ("01_cluster1_base_day.png", ["--camera-mode", "base", "--time", "day", "--heading", "45"]),
        ("02_cluster1_base_dusk_rot.png", ["--camera-mode", "base", "--time", "dusk", "--heading", "135"]),
        ("03_cluster1_overview.png", ["--camera-mode", "overview", "--time", "day", "--heading", "45"]),
        ("04_showcase_anims.png", ["--camera-mode", "showcase", "--time", "day", "--heading", "45"]),
    ]
    results = []
    all_ok = True
    for fname, extra in m1_shots:
        out_p = SCREENSHOT_DIR / fname
        rc, out, sec = run_cmd([str(VIEWER_EXE), *extra, "--screenshot", str(out_p)], timeout=120)
        dims = png_dimensions(out_p)
        ok = rc == 0 and dims == (1280, 720) and out_p.stat().st_size > 20_000
        all_ok &= ok
        results.append({"file": fname, "ok": ok, "dims": dims, "bytes": out_p.stat().st_size if out_p.is_file() else 0, "sec": round(sec, 2)})

    rc_gp, out_gp, sec_gp = run_cmd([str(VIEWER_EXE), "--gameplay-screenshots", str(SCREENSHOT_DIR)], timeout=120)
    gp_names = [
        "05_playable_chop_gather.png",
        "06_night_campfire_charlie.png",
        "07_combat_crockpot_mods.png",
        "08_procedural_voronoi_biomes.png",
    ]
    for fname in gp_names:
        out_p = SCREENSHOT_DIR / fname
        dims = png_dimensions(out_p)
        ok = rc_gp == 0 and dims == (1280, 720) and out_p.stat().st_size > 20_000
        all_ok &= ok
        results.append({"file": fname, "ok": ok, "dims": dims, "bytes": out_p.stat().st_size if out_p.is_file() else 0})

    return {
        "name": "Gate 7: GPU Offscreen Screenshots (8/8 Views)",
        "status": "PASS" if all_ok else "FAIL",
        "shots": results,
    }


def gate8_gpu_bench() -> dict[str, Any]:
    rc, out, sec = run_cmd([str(VIEWER_EXE), "--bench-frames", "240", "--camera-mode", "base", "--time", "day"], timeout=120)
    bench = {}
    for line in out.splitlines():
        if line.strip().startswith("{") and '"mode":"benchmark"' in line:
            try:
                bench = json.loads(line.strip())
            except json.JSONDecodeError:
                pass
    fps = float(bench.get("avg_fps", 0.0))
    return {
        "name": "Gate 8: RTX 4060 Vulkan 240-Frame Benchmark",
        "status": "PASS" if rc == 0 and fps >= 300.0 else "FAIL",
        "exit_code": rc,
        "elapsed_sec": round(sec, 2),
        "bench": bench,
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--full", action="store_true")
    args = parser.parse_args()

    gates = [
        gate1_clean_room(),
        gate2_workspace_tests(),
        gate3_build_viewer(),
        gate4_bench_100x(),
        gate5_workshop_mod_audit(),
        gate6_net_100p_50k(),
    ]
    if args.full:
        gates.append(gate7_screenshots())
        gates.append(gate8_gpu_bench())

    overall = "PASS" if all(g["status"] == "PASS" for g in gates) else "FAIL"
    report = {
        "overall": overall,
        "timestamp": time.strftime("%Y-%m-%d %H:%M:%S"),
        "repo": str(REPO_ROOT),
        "gates": gates,
    }
    REPORT_PATH.parent.mkdir(parents=True, exist_ok=True)
    REPORT_PATH.write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")

    print("=" * 68)
    print(f"OpenDST v0.2 八门禁总览: {overall}  (报告: {REPORT_PATH})")
    print("=" * 68)
    for g in gates:
        print(f"[{g['status']}] {g['name']}")
    return 0 if overall == "PASS" else 1


if __name__ == "__main__":
    raise SystemExit(main())
