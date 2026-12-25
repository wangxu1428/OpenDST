#!/usr/bin/env python3
"""Strict dev-time offline vanilla DST metadata extractor (Python 3.12 stdlib only).

Reads the user's locally installed Steam DST `data/databundles/scripts.zip` read-only
and extracts ONLY static numeric/boolean/structural metadata into gitignored
`.cache/dst_oracle/`:
  - world_tiles.json
  - tuning_constants.json
  - tuning_evaluated.json
  - prefab_catalog.json
  - vanilla_parity_checklist.json

Zero Klei source code is copied verbatim into the repository. This tool is strictly
offline/dev-time and is NEVER imported, linked, or executed by OpenDST binaries.

License: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import ast
import collections
import json
import math
import os
import re
import sys
import tempfile
import zipfile
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Set, Tuple, Union

LUA_COMMENT_RE = re.compile(
    r"(--\[(=*)\[[\s\S]*?\]\2\])"
    r"|(--[^\n]*)"
    r"|(\"(?:\\.|[^\"\\])*\")"
    r"|('(?:\\.|[^'\\])*')"
)

WORLD_TILES_HEAD_RE = re.compile(r"\bWORLD_TILES\s*=\s*\{")
TUNING_HEAD_RE = re.compile(r"\bTUNING\s*=\s*\{")
KV_ENTRY_RE = re.compile(r"^\s*([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.+?)\s*,?\s*$")
LOCAL_SCALAR_RE = re.compile(r"^\s*local\s+([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.+?)\s*;?\s*$")
NUM_RE = re.compile(r"^-?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?$")
BOOL_RE = re.compile(r"^(true|false)$")
PREFAB_NAME_RE = re.compile(r"""\bPrefab\s*\(\s*["']([^"']+)["']""")
ADD_TAG_RE = re.compile(r"""\bAddTag\s*\(\s*["']([^"']+)["']""")
ADD_COMPONENT_RE = re.compile(r"""\bAddComponent\s*\(\s*["']([^"']+)["']""")
ENTITY_ADD_RE = re.compile(r"""\b(?:[A-Za-z_][A-Za-z0-9_]*\.)?[Ee]ntity\s*:\s*Add([A-Z][A-Za-z0-9_]*)\s*\(""")

MAX_EXPR_CHARS = 512
MAX_AST_NODES = 64
MAX_AST_DEPTH = 16

KEY_DAY1_TUNING_CONSTANTS: Tuple[str, ...] = (
    "SEG_TIME",
    "TOTAL_DAY_TIME",
    "WILSON_HEALTH",
    "WILSON_HUNGER",
    "WILSON_SANITY",
    "WILSON_HUNGER_RATE",
    "WILSON_RUN_SPEED",
    "STARVE_KILL_TIME",
    "AXE_USES",
    "EVERGREEN_CHOPS_SMALL",
    "EVERGREEN_CHOPS_NORMAL",
    "EVERGREEN_CHOPS_TALL",
    "CALORIES_TINY",
    "CALORIES_SMALL",
    "HEALING_TINY",
    "CAMPFIRE_FUEL_MAX",
    "CAMPFIRE_FUEL_START",
    "SMALL_FUEL",
    "MED_FUEL",
    "LARGE_FUEL",
    "SANITY_NIGHT_DARK",
    "SANITY_NIGHT_MID",
)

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


def _is_scalar_num(value: Any) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(float(value))


def safe_eval_scalar_expr(
    expr: str,
    local_env: Dict[str, Union[int, float]],
    tuning_env: Dict[str, Union[int, float]],
) -> Optional[Union[int, float]]:
    """Safely evaluate pure numeric scalar arithmetic using ast.parse (NEVER eval()).

    Allowed: numeric literals (int/float), +, -, *, /, unary +/-, parentheses,
    previously defined local scalar names, and single-level TUNING.<NAME> refs.
    """
    text = expr.strip().rstrip(",;").strip()
    if not text or len(text) > MAX_EXPR_CHARS:
        return None
    try:
        tree = ast.parse(text, mode="eval")
    except SyntaxError:
        return None

    node_count = sum(1 for _ in ast.walk(tree))
    if node_count > MAX_AST_NODES:
        return None

    def _eval(node: ast.AST, depth: int) -> Optional[Union[int, float]]:
        if depth > MAX_AST_DEPTH:
            return None
        if isinstance(node, ast.Expression):
            return _eval(node.body, depth + 1)
        if isinstance(node, ast.Constant):
            if _is_scalar_num(node.value):
                return node.value
            return None
        if isinstance(node, ast.UnaryOp):
            operand = _eval(node.operand, depth + 1)
            if operand is None:
                return None
            if isinstance(node.op, ast.UAdd):
                val = +operand
            elif isinstance(node.op, ast.USub):
                val = -operand
            else:
                return None
            return val if _is_scalar_num(val) else None
        if isinstance(node, ast.BinOp):
            left = _eval(node.left, depth + 1)
            right = _eval(node.right, depth + 1)
            if left is None or right is None:
                return None
            try:
                if isinstance(node.op, ast.Add):
                    val = left + right
                elif isinstance(node.op, ast.Sub):
                    val = left - right
                elif isinstance(node.op, ast.Mult):
                    val = left * right
                elif isinstance(node.op, ast.Div):
                    if right == 0:
                        return None
                    val = left / right
                else:
                    return None
            except (OverflowError, ZeroDivisionError, ValueError):
                return None
            return val if _is_scalar_num(val) else None
        if isinstance(node, ast.Name):
            val = local_env.get(node.id)
            return val if _is_scalar_num(val) else None
        if isinstance(node, ast.Attribute):
            if isinstance(node.value, ast.Name) and node.value.id == "TUNING":
                val = tuning_env.get(node.attr)
                return val if _is_scalar_num(val) else None
            return None
        return None

    result = _eval(tree, 0)
    if result is None or not _is_scalar_num(result):
        return None
    if isinstance(result, int):
        return result
    return float(result)


def _extract_enclosing_locals(preamble: str, tuning_indent: int) -> Dict[str, Union[int, float]]:
    """Evaluate pure scalar `local name = expr` declarations in scope before TUNING.

    When TUNING is inside a function body (indented), scopes scanning to the nearest
    enclosing top-level function header so unrelated helper-function locals are skipped.
    """
    scan_text = preamble
    if tuning_indent > 0:
        func_starts = [m.start() for m in re.finditer(r"^function\b", preamble, re.MULTILINE)]
        if func_starts:
            scan_text = preamble[func_starts[-1] :]
    local_env: Dict[str, Union[int, float]] = {}
    empty_tuning: Dict[str, Union[int, float]] = {}
    for raw_line in scan_text.splitlines():
        if not raw_line.strip():
            continue
        lead_ws = len(raw_line) - len(raw_line.lstrip(" \t"))
        if lead_ws > tuning_indent:
            continue
        m = LOCAL_SCALAR_RE.match(raw_line)
        if not m:
            continue
        name = m.group(1)
        expr = m.group(2).strip().rstrip(";").strip()
        val = safe_eval_scalar_expr(expr, local_env, empty_tuning)
        if val is not None:
            local_env[name] = val
    return local_env


def _classify_dynamic_value(expr: str) -> str:
    low = expr.strip().lower()
    if low.startswith("function"):
        return "function"
    if low.startswith("{"):
        return "table_expr"
    if any(op in low for op in ("+", "-", "*", "/", "%", "^", "(", ")")):
        return "formula"
    return "reference"


def _extract_tuning_bundle(zf: zipfile.ZipFile) -> Tuple[Dict[str, Any], Dict[str, Any]]:
    names = {n.lower(): n for n in zf.namelist()}
    target = names.get("scripts/tuning.lua")
    if target is None:
        empty_const = {"source": "scripts/tuning.lua", "present": False, "static_count": 0, "dynamic_count": 0, "static_values": {}, "dynamic_entries": []}
        empty_eval = {
            "source": "scripts/tuning.lua",
            "present": False,
            "evaluator": "python_ast_safe_arithmetic",
            "local_scalar_count": 0,
            "tuning_evaluated_count": 0,
            "day1_constants": {},
            "missing_day1_constants": list(KEY_DAY1_TUNING_CONSTANTS),
            "local_scalars": {},
            "evaluated_values": {},
        }
        return empty_const, empty_eval
    clean = strip_lua_comments(zf.read(target).decode("utf-8", errors="replace"))
    # Pick the largest TUNING = { ... } table (skips empty `TUNING = {}` forward declaration).
    body: Optional[str] = None
    body_start: int = 0
    for m in TUNING_HEAD_RE.finditer(clean):
        cand = _extract_balanced_brace_body(clean, m.end() - 1)
        if cand is not None and (body is None or len(cand) > len(body)):
            body = cand
            body_start = m.start()
    if body is None:
        empty_const = {"source": target, "present": True, "static_count": 0, "dynamic_count": 0, "static_values": {}, "dynamic_entries": [], "note": "TUNING table not found"}
        empty_eval = {
            "source": target,
            "present": True,
            "evaluator": "python_ast_safe_arithmetic",
            "local_scalar_count": 0,
            "tuning_evaluated_count": 0,
            "day1_constants": {},
            "missing_day1_constants": list(KEY_DAY1_TUNING_CONSTANTS),
            "local_scalars": {},
            "evaluated_values": {},
            "note": "TUNING table not found",
        }
        return empty_const, empty_eval

    line_start = clean.rfind("\n", 0, body_start) + 1
    tuning_indent = len(clean[line_start:body_start]) - len(clean[line_start:body_start].lstrip(" \t"))
    local_env = _extract_enclosing_locals(clean[:body_start], tuning_indent)
    tuning_env: Dict[str, Union[int, float]] = {}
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
                    parsed: Union[int, float] = int(val) if re.fullmatch(r"-?\d+", val) else float(val)
                    static_values[key] = parsed
                    if _is_scalar_num(parsed):
                        tuning_env[key] = parsed
                elif BOOL_RE.fullmatch(val):
                    static_values[key] = val == "true"
                else:
                    dynamic_entries.append({"key": key, "kind": _classify_dynamic_value(val)})
                    evaluated = safe_eval_scalar_expr(val, local_env, tuning_env)
                    if evaluated is not None:
                        tuning_env[key] = evaluated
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

    day1_constants = {k: tuning_env[k] for k in KEY_DAY1_TUNING_CONSTANTS if k in tuning_env}
    missing_day1 = [k for k in KEY_DAY1_TUNING_CONSTANTS if k not in tuning_env]

    tuning_const = {
        "source": target,
        "present": True,
        "static_count": len(static_values),
        "dynamic_count": len(dynamic_entries),
        "static_values": dict(sorted(static_values.items())),
        "dynamic_entries": sorted(dynamic_entries, key=lambda e: e["key"]),
    }
    tuning_eval = {
        "source": target,
        "present": True,
        "evaluator": "python_ast_safe_arithmetic",
        "local_scalar_count": len(local_env),
        "tuning_evaluated_count": len(tuning_env),
        "day1_constants": day1_constants,
        "missing_day1_constants": missing_day1,
        "local_scalars": dict(sorted(local_env.items())),
        "evaluated_values": dict(sorted(tuning_env.items())),
    }
    return tuning_const, tuning_eval


def extract_tuning_constants(zf: zipfile.ZipFile) -> Dict[str, Any]:
    tuning_const, _ = _extract_tuning_bundle(zf)
    return tuning_const


def extract_tuning_evaluated(zf: zipfile.ZipFile) -> Dict[str, Any]:
    _, tuning_eval = _extract_tuning_bundle(zf)
    return tuning_eval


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
        tuning, tuning_eval = _extract_tuning_bundle(zf)
        prefabs = extract_prefab_catalog(zf)
    checklist = build_parity_checklist(tiles, tuning, prefabs)

    summary = {
        "scripts_zip": str(scripts_zip),
        "out_dir": str(out_dir),
        "summary_only": summary_only,
        "world_tiles_count": tiles["count"],
        "tuning_static_count": tuning["static_count"],
        "tuning_dynamic_count": tuning["dynamic_count"],
        "tuning_local_scalar_count": tuning_eval["local_scalar_count"],
        "tuning_evaluated_count": tuning_eval["tuning_evaluated_count"],
        "tuning_day1_constants_present": len(tuning_eval["day1_constants"]),
        "tuning_day1_constants_missing": tuning_eval["missing_day1_constants"],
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
            ("tuning_evaluated.json", tuning_eval),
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
local seg_time = 30
local total_day_time = seg_time * 16
local dusk_segs = 4
local night_segs = 2
local dusk_time = seg_time * dusk_segs
local night_time = seg_time * night_segs
local calories_per_day = 75
local wilson_health = 150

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
    formula_lua = """
function Helper()
    local seg_time = 999
end
function MockTune()
    local seg_time = 30
    local dusk_time = seg_time * 4
    local night_time = seg_time * 2
    local calories_per_day = 75
    local total_day_time = seg_time * 16

    TUNING = {}
    TUNING = {
        SEG_TIME = seg_time,
        TOTAL_DAY_TIME = total_day_time,
        SMALL_FUEL = seg_time * .5,
        CAMPFIRE_FUEL_MAX = (night_time + dusk_time) * 1.5,
        CAMPFIRE_FUEL_START = (night_time + dusk_time) * .75,
        CALORIES_TINY = calories_per_day / 8,
        SANITY_NIGHT_DARK = -100 / (night_time * 2),
        DERIVED_FROM_TUNING = TUNING.SEG_TIME * 2,
        UNSAFE_CALL = os.system("echo bad"),
        UNSAFE_ZERO_DIV = 10 / 0,
        UNSAFE_POW = 2 ^ 10,
    }
end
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
    with zipfile.ZipFile(zip_path.with_name("formula_scripts.zip"), "w") as zf:
        zf.writestr("scripts/tuning.lua", formula_lua)


def run_self_test() -> int:
    print("[self-test] Running offline_dst_extractor.py tests...")
    failures: List[str] = []
    passed = 0

    def check(name: str, ok: bool, detail: str = "") -> None:
        nonlocal passed
        if ok:
            passed += 1
            print(f"  PASS: {name}")
        else:
            msg = f"  FAIL: {name}" + (f" ({detail})" if detail else "")
            print(msg)
            failures.append(msg)

    with tempfile.TemporaryDirectory(prefix="dst_extract_test_") as td:
        base = Path(td)
        fake_zip = base / "scripts.zip"
        formula_zip = base / "formula_scripts.zip"
        out_dir = base / "oracle"
        _make_synthetic_scripts_zip(fake_zip)

        summary = extract_all(fake_zip, out_dir, summary_only=False)
        check("tiles_count", summary["world_tiles_count"] == 4, str(summary))
        check("tuning_static_dynamic_split", summary["tuning_static_count"] == 4 and summary["tuning_dynamic_count"] == 3, str(summary))
        check("prefab_counts", summary["unique_prefab_name_count"] == 1 and summary["unique_component_count"] == 2 and summary["unique_entity_add_count"] == 2, str(summary))

        expected_files = ("world_tiles.json", "tuning_constants.json", "tuning_evaluated.json", "prefab_catalog.json", "vanilla_parity_checklist.json")
        check("all_5_json_created", all((out_dir / f).is_file() for f in expected_files))

        tuning_doc = json.loads((out_dir / "tuning_constants.json").read_text(encoding="utf-8"))
        kinds = {e["key"]: e["kind"] for e in tuning_doc["dynamic_entries"]}
        check("dynamic_kinds_flagged", kinds == {"CALC_FN": "function", "NESTED": "table_expr", "SEG_TIME": "formula"}, str(kinds))

        eval_doc = json.loads((out_dir / "tuning_evaluated.json").read_text(encoding="utf-8"))
        check("eval_from_synthetic_locals", eval_doc["evaluated_values"].get("SEG_TIME") == 30.0 and eval_doc["evaluated_values"].get("WILSON_HEALTH") == 150, str(eval_doc["evaluated_values"]))

        # Formula & safety tests
        with zipfile.ZipFile(formula_zip, "r") as zf:
            feval = extract_tuning_evaluated(zf)
        fvals = feval["evaluated_values"]
        check(
            "formula_eval_arithmetic_and_tuning_ref",
            fvals.get("SEG_TIME") == 30
            and fvals.get("TOTAL_DAY_TIME") == 480
            and fvals.get("SMALL_FUEL") == 15.0
            and fvals.get("CAMPFIRE_FUEL_MAX") == 270.0
            and fvals.get("CAMPFIRE_FUEL_START") == 135.0
            and abs(fvals.get("CALORIES_TINY", 0.0) - 9.375) < 1e-9
            and abs(fvals.get("SANITY_NIGHT_DARK", 0.0) - (-100.0 / 120.0)) < 1e-9
            and fvals.get("DERIVED_FROM_TUNING") == 60,
            str(fvals),
        )
        check(
            "formula_eval_skips_unsafe_and_zero_div",
            "UNSAFE_CALL" not in fvals and "UNSAFE_ZERO_DIV" not in fvals and "UNSAFE_POW" not in fvals,
            str(fvals),
        )
        eval_text = (out_dir / "tuning_evaluated.json").read_text(encoding="utf-8")
        check("eval_json_no_lua_source", "local " not in eval_text and "function(" not in eval_text and "--" not in eval_text)

        # Direct safe_eval_scalar_expr adversarial cases
        bad_exprs = [
            "__import__('os').system('echo x')",
            "os.system('echo x')",
            "1 / 0",
            "2 ** 10000",
            "10 % 3",
            "true",
            "'hello'",
            "unknown_var + 1",
            "OTHER.SEG_TIME",
            "TUNING.A.B",
            "1 + " * 200 + "1",
        ]
        bad_ok = all(safe_eval_scalar_expr(e, {"x": 1}, {"A": 2}) is None for e in bad_exprs)
        check("safe_eval_rejects_adversarial_exprs", bad_ok)

        cl_doc = json.loads((out_dir / "vanilla_parity_checklist.json").read_text(encoding="utf-8"))
        check("checklist_all_unverified", all(s["status"] == "unverified" for s in cl_doc["subsystems"]))

        # summary-only writes nothing
        sum_out = base / "should_not_exist"
        extract_all(fake_zip, sum_out, summary_only=True)
        check("summary_only_no_write", not sum_out.exists())

    total = passed + len(failures)
    if failures:
        print(f"[self-test] FAILED ({len(failures)}/{total} failures)")
        return 1
    print(f"[self-test] ALL CHECKS PASSED ({passed}/{total})")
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
