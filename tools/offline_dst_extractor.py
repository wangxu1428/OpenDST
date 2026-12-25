#!/usr/bin/env python3
"""Strict dev-time offline vanilla DST metadata extractor (Python 3.12 stdlib only).

Reads the user's locally installed Steam DST `data/databundles/scripts.zip` read-only
and extracts ONLY static numeric/boolean/structural metadata into gitignored
`.cache/dst_oracle/`:
  - world_tiles.json
  - tuning_constants.json
  - prefab_catalog.json
  - vanilla_parity_checklist.json

Zero Klei source code is copied verbatim into the repository. This tool is strictly
offline/dev-time and is NEVER imported, linked, or executed by OpenDST binaries.

License: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import collections
import json
import os
import re
import sys
import tempfile
import zipfile
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Set, Tuple

LUA_COMMENT_RE = re.compile(
    r"(--\[(=*)\[[\s\S]*?\]\2\])"
    r"|(--[^\n]*)"
    r"|(\"(?:\\.|[^\"\\])*\")"
    r"|('(?:\\.|[^'\\])*')"
)

WORLD_TILES_HEAD_RE = re.compile(r"\bWORLD_TILES\s*=\s*\{")
TUNING_HEAD_RE = re.compile(r"\bTUNING\s*=\s*\{")
KV_ENTRY_RE = re.compile(r"^\s*([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.+?)\s*,?\s*$")
NUM_RE = re.compile(r"^-?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?$")
BOOL_RE = re.compile(r"^(true|false)$")
PREFAB_NAME_RE = re.compile(r"""\bPrefab\s*\(\s*["']([^"']+)["']""")
ADD_TAG_RE = re.compile(r"""\bAddTag\s*\(\s*["']([^"']+)["']""")
ADD_COMPONENT_RE = re.compile(r"""\bAddComponent\s*\(\s*["']([^"']+)["']""")
ENTITY_ADD_RE = re.compile(r"""\b(?:[A-Za-z_][A-Za-z0-9_]*\.)?[Ee]ntity\s*:\s*Add([A-Z][A-Za-z0-9_]*)\s*\(""")

VANILLA_SUBSYSTEMS: Tuple[Tuple[str, str], ...] = (
    ("worldgen", "Biome/room/task generation, topology, rivers, roads, setpieces"),
    ("tiles_and_biomes", "Tile IDs, turf placement, ocean boundaries, passability"),
    ("prefab_lifecycle", "Spawn/remove/save/load/sleep/wake entity lifecycle"),
    ("crafting_and_recipes", "Tech trees, ingredients, prototypes, stations, skins"),
    ("combat_and_health", "Attack periods, damage types, armor, stun, death/drop"),
    ("hunger_sanity_temperature", "Vitals drain, food values, wetness, freezing/overheating"),
    ("seasons_and_weather", "Autumn/Winter/Spring/Summer lengths, rain, lightning, smog"),
    ("day_night_dusk_cycle", "Phase transitions, light radius, Charlie darkness"),
    ("ai_and_stategraphs", "Brain behaviors, locomotion, pathing, state timeouts"),
    ("inventory_and_containers", "Stacks, spoilage, equip slots, chests, backpack"),
    ("farming_and_cooking", "Crockpot recipes, farm nutrients, moisture, stress"),
    ("bosses_and_raids", "Seasonal boss spawns, hound waves, phase attacks"),
    ("caves_and_shards", "Forest/Caves shard migration and linked world state"),
    ("persistence_and_rollback", "Snapshots, atomic writes, crash recovery, rollback"),
    ("multiplayer_sync", "Interest management, deltas, RPC validation, reconnect"),
)


def strip_lua_comments(src: str) -> str:
    def _repl(m: re.Match[str]) -> str:
        if m.group(1) or m.group(3):
            return "\n" * m.group(0).count("\n")
        return m.group(0)

    return LUA_COMMENT_RE.sub(_repl, src)


def _extract_balanced_brace_body(src: str, open_brace_idx: int) -> Optional[str]:
    depth = 0
    in_str: Optional[str] = None
    i = open_brace_idx
    n = len(src)
    while i < n:
        ch = src[i]
        if in_str is not None:
            if ch == "\\":
                i += 2
                continue
            if ch == in_str:
                in_str = None
        else:
            if ch in ("'", '"'):
                in_str = ch
            elif ch == "{":
                depth += 1
            elif ch == "}":
                depth -= 1
                if depth == 0:
                    return src[open_brace_idx + 1 : i]
        i += 1
    return None


def _steam_library_roots() -> List[Path]:
    roots: List[Path] = []
    vdf_candidates: List[Path] = []
    for env_key, rel in (
        ("PROGRAMFILES(X86)", Path("Steam") / "steamapps" / "libraryfolders.vdf"),
        ("LOCALAPPDATA", Path("Steam") / "steamapps" / "libraryfolders.vdf"),
    ):
        base = os.environ.get(env_key)
        if base:
            vdf_candidates.append(Path(base) / rel)
    home = Path.home()
    vdf_candidates.extend([
        home / ".local" / "share" / "Steam" / "steamapps" / "libraryfolders.vdf",
        home / ".steam" / "steam" / "steamapps" / "libraryfolders.vdf",
    ])
    for vdf in vdf_candidates:
        if not vdf.is_file():
            continue
        try:
            text = vdf.read_text(encoding="utf-8", errors="ignore")
            for m in re.finditer(r'"path"\s*"([^"]+)"', text):
                p = Path(m.group(1).replace("\\\\", "\\")) / "steamapps" / "common" / "Don't Starve Together"
                roots.append(p)
        except OSError:
            pass
    roots.extend([
        Path(r"D:\steam\steamapps\common\Don't Starve Together"),
        Path(r"C:\Program Files (x86)\Steam\steamapps\common\Don't Starve Together"),
        Path(r"D:\SteamLibrary\steamapps\common\Don't Starve Together"),
        Path(r"E:\SteamLibrary\steamapps\common\Don't Starve Together"),
    ])
    return roots


def locate_scripts_zip(dst_dir: Optional[Path] = None, scripts_zip: Optional[Path] = None) -> Path:
    if scripts_zip is not None:
        if not scripts_zip.is_file():
            raise FileNotFoundError(f"scripts.zip not found at: {scripts_zip}")
        return scripts_zip
    if dst_dir is not None:
        cand = dst_dir / "data" / "databundles" / "scripts.zip"
        if not cand.is_file():
            raise FileNotFoundError(f"scripts.zip not found under --dst-dir: {cand}")
        return cand
    for root in _steam_library_roots():
        cand = root / "data" / "databundles" / "scripts.zip"
        if cand.is_file():
            return cand
    raise FileNotFoundError("Could not auto-locate Steam DST data/databundles/scripts.zip; pass --dst-dir or --scripts-zip")


def extract_world_tiles(zf: zipfile.ZipFile) -> Dict[str, Any]:
    names = {n.lower(): n for n in zf.namelist()}
    target = names.get("scripts/constants.lua")
    if target is None:
        return {"source": "scripts/constants.lua", "present": False, "count": 0, "tiles": {}}
    clean = strip_lua_comments(zf.read(target).decode("utf-8", errors="replace"))

    def _parse_tile_table(pattern: re.Pattern[str]) -> Tuple[Dict[str, int], List[str]]:
        best_tiles: Dict[str, int] = {}
        best_dyn: List[str] = []
        for m in pattern.finditer(clean):
            body = _extract_balanced_brace_body(clean, m.end() - 1)
            if body is None:
                continue
            tiles: Dict[str, int] = {}
            dyn: List[str] = []
            for raw_line in body.splitlines():
                km = KV_ENTRY_RE.match(raw_line)
                if not km:
                    continue
                k, v = km.group(1), km.group(2).strip().rstrip(",").strip()
                if re.fullmatch(r"-?\d+", v):
                    tiles[k] = int(v)
                else:
                    dyn.append(k)
            if len(tiles) + len(dyn) > len(best_tiles) + len(best_dyn):
                best_tiles, best_dyn = tiles, dyn
        return best_tiles, best_dyn

    tiles, dynamic_keys = _parse_tile_table(WORLD_TILES_HEAD_RE)
    source = target
    fallback_used = False
    if len(tiles) <= 1:
        g_tiles, g_dyn = _parse_tile_table(re.compile(r"\bGROUND\s*=\s*\{"))
        if len(g_tiles) > len(tiles):
            merged = dict(g_tiles)
            merged.update(tiles)
            tiles = merged
            dynamic_keys = sorted(set(dynamic_keys) | set(g_dyn))
            source = f"{target} (GROUND + WORLD_TILES)"
            fallback_used = True

    return {
        "source": source,
        "present": True,
        "fallback_ground_table": fallback_used,
        "count": len(tiles),
        "dynamic_keys": sorted(dynamic_keys),
        "tiles": dict(sorted(tiles.items(), key=lambda kv: (kv[1], kv[0]))),
    }


def _classify_dynamic_value(expr: str) -> str:
    low = expr.strip().lower()
    if low.startswith("function"):
        return "function"
    if low.startswith("{"):
        return "table_expr"
    if any(op in low for op in ("+", "-", "*", "/", "%", "^", "(", ")")):
        return "formula"
    return "reference"


def extract_tuning_constants(zf: zipfile.ZipFile) -> Dict[str, Any]:
    names = {n.lower(): n for n in zf.namelist()}
    target = names.get("scripts/tuning.lua")
    if target is None:
        return {"source": "scripts/tuning.lua", "present": False, "static_count": 0, "dynamic_count": 0, "static_values": {}, "dynamic_entries": []}
    clean = strip_lua_comments(zf.read(target).decode("utf-8", errors="replace"))
    # Pick the largest TUNING = { ... } table (skips empty `TUNING = {}` forward declaration).
    body: Optional[str] = None
    for m in TUNING_HEAD_RE.finditer(clean):
        cand = _extract_balanced_brace_body(clean, m.end() - 1)
        if cand is not None and (body is None or len(cand) > len(body)):
            body = cand
    if body is None:
        return {"source": target, "present": True, "static_count": 0, "dynamic_count": 0, "static_values": {}, "dynamic_entries": [], "note": "TUNING table not found"}

    static_values: Dict[str, Any] = {}
    dynamic_entries: List[Dict[str, str]] = []
    # Walk top-level key=value entries by tracking brace depth.
    depth = 0
    lines = body.splitlines()
    for raw_line in lines:
        if depth == 0:
            km = KV_ENTRY_RE.match(raw_line)
            if km:
                key = km.group(1)
                val = km.group(2).strip().rstrip(",").strip()
                if NUM_RE.fullmatch(val):
                    static_values[key] = int(val) if re.fullmatch(r"-?\d+", val) else float(val)
                elif BOOL_RE.fullmatch(val):
                    static_values[key] = val == "true"
                else:
                    dynamic_entries.append({"key": key, "kind": _classify_dynamic_value(val)})
        # Update brace depth ignoring string literals
        in_str: Optional[str] = None
        i = 0
        while i < len(raw_line):
            ch = raw_line[i]
            if in_str is not None:
                if ch == "\\":
                    i += 2
                    continue
                if ch == in_str:
                    in_str = None
            else:
                if ch in ("'", '"'):
                    in_str = ch
                elif ch == "{":
                    depth += 1
                elif ch == "}":
                    depth = max(0, depth - 1)
            i += 1

    return {
        "source": target,
        "present": True,
        "static_count": len(static_values),
        "dynamic_count": len(dynamic_entries),
        "static_values": dict(sorted(static_values.items())),
        "dynamic_entries": sorted(dynamic_entries, key=lambda e: e["key"]),
    }


def extract_prefab_catalog(zf: zipfile.ZipFile) -> Dict[str, Any]:
    prefab_files = sorted(
        n for n in zf.namelist()
        if n.lower().startswith("scripts/prefabs/") and n.lower().endswith(".lua")
    )
    tag_counts: collections.Counter[str] = collections.Counter()
    comp_counts: collections.Counter[str] = collections.Counter()
    entity_add_counts: collections.Counter[str] = collections.Counter()
    prefab_names: Set[str] = set()
    file_summaries: List[Dict[str, Any]] = []

    for fname in prefab_files:
        clean = strip_lua_comments(zf.read(fname).decode("utf-8", errors="replace"))
        pnames = sorted(set(PREFAB_NAME_RE.findall(clean)))
        tags = ADD_TAG_RE.findall(clean)
        comps = ADD_COMPONENT_RE.findall(clean)
        eadds = ENTITY_ADD_RE.findall(clean)
        prefab_names.update(pnames)
        tag_counts.update(tags)
        comp_counts.update(comps)
        entity_add_counts.update(eadds)
        file_summaries.append({
            "file": Path(fname).stem,
            "prefab_names": pnames,
            "add_tag_count": len(tags),
            "add_component_count": len(comps),
            "entity_add_count": len(eadds),
        })

    return {
        "prefab_file_count": len(prefab_files),
        "unique_prefab_name_count": len(prefab_names),
        "unique_tag_count": len(tag_counts),
        "unique_component_count": len(comp_counts),
        "unique_entity_add_count": len(entity_add_counts),
        "top_tags": dict(tag_counts.most_common(100)),
        "top_components": dict(comp_counts.most_common(100)),
        "entity_add_counts": dict(entity_add_counts.most_common()),
        "prefab_names": sorted(prefab_names),
        "files": file_summaries,
    }


def build_parity_checklist(tiles: Dict[str, Any], tuning: Dict[str, Any], prefabs: Dict[str, Any]) -> Dict[str, Any]:
    items = [
        {
            "subsystem": name,
            "description": desc,
            "status": "unverified",
            "rust_test": None,
            "oracle_ref": None,
            "notes": "Engine milestone pass does NOT imply vanilla parity; attach explicit Rust oracle test to mark verified.",
        }
        for name, desc in VANILLA_SUBSYSTEMS
    ]
    return {
        "schema_version": 1,
        "generated_utc": datetime.now(timezone.utc).isoformat(),
        "policy": "v0.4 §0: separate engine capability milestones (N0-N5) from vanilla gameplay parity.",
        "reference_counts": {
            "world_tiles": tiles.get("count", 0),
            "tuning_static_constants": tuning.get("static_count", 0),
            "tuning_dynamic_entries": tuning.get("dynamic_count", 0),
            "prefab_files": prefabs.get("prefab_file_count", 0),
            "unique_components": prefabs.get("unique_component_count", 0),
        },
        "subsystems": items,
    }


def extract_all(scripts_zip: Path, out_dir: Path, summary_only: bool = False) -> Dict[str, Any]:
    with zipfile.ZipFile(scripts_zip, "r") as zf:
        tiles = extract_world_tiles(zf)
        tuning = extract_tuning_constants(zf)
        prefabs = extract_prefab_catalog(zf)
    checklist = build_parity_checklist(tiles, tuning, prefabs)

    summary = {
        "scripts_zip": str(scripts_zip),
        "out_dir": str(out_dir),
        "summary_only": summary_only,
        "world_tiles_count": tiles["count"],
        "tuning_static_count": tuning["static_count"],
        "tuning_dynamic_count": tuning["dynamic_count"],
        "prefab_file_count": prefabs["prefab_file_count"],
        "unique_prefab_name_count": prefabs["unique_prefab_name_count"],
        "unique_tag_count": prefabs["unique_tag_count"],
        "unique_component_count": prefabs["unique_component_count"],
        "unique_entity_add_count": prefabs["unique_entity_add_count"],
        "parity_subsystems_total": len(checklist["subsystems"]),
        "parity_subsystems_unverified": sum(1 for x in checklist["subsystems"] if x["status"] == "unverified"),
    }

    if not summary_only:
        out_dir.mkdir(parents=True, exist_ok=True)
        for name, data in (
            ("world_tiles.json", tiles),
            ("tuning_constants.json", tuning),
            ("prefab_catalog.json", prefabs),
            ("vanilla_parity_checklist.json", checklist),
        ):
            (out_dir / name).write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    return summary


def _make_synthetic_scripts_zip(zip_path: Path) -> None:
    constants_lua = """
-- Synthetic test constants
WORLD_TILES = {
    INVALID = 65535,
    ROAD = 2,
    GRASS = 6,
    FOREST = 7,
    DYNAMIC_REF = OTHER_VAL,
}
"""
    tuning_lua = """
TUNING = {
    WILSON_HEALTH = 150,
    DAY_TIME = 30,
    GRAVITY = 9.81,
    IS_FAST = true,
    SEG_TIME = total_day_time / 16,
    NESTED = {
        A = 1,
        B = 2,
    },
    CALC_FN = function(x) return x + 1 end,
}
"""
    prefab_lua = """
local function fn()
    local inst = CreateEntity()
    inst.entity:AddTransform()
    inst.entity:AddAnimState()
    inst:AddTag("character")
    inst:AddTag("player")
    inst:AddComponent("health")
    inst:AddComponent("inventory")
    return inst
end
return Prefab("mock_wilson", fn)
"""
    with zipfile.ZipFile(zip_path, "w") as zf:
        zf.writestr("scripts/constants.lua", constants_lua)
        zf.writestr("scripts/tuning.lua", tuning_lua)
        zf.writestr("scripts/prefabs/mock_wilson.lua", prefab_lua)


def run_self_test() -> int:
    print("[self-test] Running offline_dst_extractor.py tests...")
    failures: List[str] = []

    def check(name: str, ok: bool, detail: str = "") -> None:
        if ok:
            print(f"  PASS: {name}")
        else:
            msg = f"  FAIL: {name}" + (f" ({detail})" if detail else "")
            print(msg)
            failures.append(msg)

    with tempfile.TemporaryDirectory(prefix="dst_extract_test_") as td:
        base = Path(td)
        fake_zip = base / "scripts.zip"
        out_dir = base / "oracle"
        _make_synthetic_scripts_zip(fake_zip)

        summary = extract_all(fake_zip, out_dir, summary_only=False)
        check("tiles_count", summary["world_tiles_count"] == 4, str(summary))
        check("tuning_static_dynamic_split", summary["tuning_static_count"] == 4 and summary["tuning_dynamic_count"] == 3, str(summary))
        check("prefab_counts", summary["unique_prefab_name_count"] == 1 and summary["unique_component_count"] == 2 and summary["unique_entity_add_count"] == 2, str(summary))

        expected_files = ("world_tiles.json", "tuning_constants.json", "prefab_catalog.json", "vanilla_parity_checklist.json")
        check("all_4_json_created", all((out_dir / f).is_file() for f in expected_files))

        tuning_doc = json.loads((out_dir / "tuning_constants.json").read_text(encoding="utf-8"))
        kinds = {e["key"]: e["kind"] for e in tuning_doc["dynamic_entries"]}
        check("dynamic_kinds_flagged", kinds == {"CALC_FN": "function", "NESTED": "table_expr", "SEG_TIME": "formula"}, str(kinds))

        cl_doc = json.loads((out_dir / "vanilla_parity_checklist.json").read_text(encoding="utf-8"))
        check("checklist_all_unverified", all(s["status"] == "unverified" for s in cl_doc["subsystems"]))

        # summary-only writes nothing
        sum_out = base / "should_not_exist"
        extract_all(fake_zip, sum_out, summary_only=True)
        check("summary_only_no_write", not sum_out.exists())

    if failures:
        print(f"[self-test] FAILED ({len(failures)} failures)")
        return 1
    print("[self-test] ALL CHECKS PASSED (7/7)")
    return 0


def main(argv: Optional[Sequence[str]] = None) -> int:
    default_out = Path(__file__).resolve().parent.parent / ".cache" / "dst_oracle"
    parser = argparse.ArgumentParser(description="Strict dev-time offline Steam DST metadata extractor")
    parser.add_argument("--dst-dir", type=Path, default=None, help="Steam Don't Starve Together install root")
    parser.add_argument("--scripts-zip", type=Path, default=None, help="Direct path to data/databundles/scripts.zip")
    parser.add_argument("--out-dir", type=Path, default=default_out, help="Output directory (default: .cache/dst_oracle)")
    parser.add_argument("--summary-only", action="store_true", help="Print extraction summary without writing JSON files")
    parser.add_argument("--self-test", action="store_true", help="Run synthetic scripts.zip self-tests")
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    try:
        zpath = locate_scripts_zip(dst_dir=args.dst_dir, scripts_zip=args.scripts_zip)
        summary = extract_all(zpath, args.out_dir, summary_only=args.summary_only)
    except Exception as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1

    print(json.dumps(summary, indent=2, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
