#!/usr/bin/env python3
"""OpenDST Oracle Parity Hub — developer CLI over `.cache/dst_oracle/`.

Pure Python 3.12 stdlib, zero external dependencies.

Subcommands:
  query <pattern>             Search tuning constants, world tiles, and prefabs.
  check-rust <file_or_dir>    Audit Rust consts and v*_tuning_entries against oracle.
  stage-pack <v06..v10>       Print curated verified DST constant bundles per stage.
  parity-summary              Summarize docs/ROADMAP.md + vanilla_parity_checklist.json.

Top-level test flag:
  --self-test                 Run offline unittest suite (mocks + real oracle if present).
"""

from __future__ import annotations

import argparse
import ast
import io
import json
import math
import operator
import re
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any, Callable, Sequence

DEFAULT_REPO_ROOT = Path(__file__).resolve().parent.parent
ORACLE_REL_DIR = Path(".cache") / "dst_oracle"
ROADMAP_REL_PATH = Path("docs") / "ROADMAP.md"

TUNING_FILE = "tuning_evaluated.json"
TILES_FILE = "world_tiles.json"
PREFABS_FILE = "prefab_catalog.json"
CHECKLIST_FILE = "vanilla_parity_checklist.json"

DEFAULT_TOL = 1e-5
STAGES = ("v06", "v07", "v08", "v09", "v10")

# Curated official DST keys per roadmap stage (verified dynamically against oracle).
STAGE_PACK_SPECS: dict[str, dict[str, Any]] = {
    "v06": {
        "title": "Stage 2 (v0.6-combat-ai-tech) — Gathering, Combat, Tech, Cookpot & Day-1 Baseline",
        "tuning_keys": [
            # Day-1 baseline (22)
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
            "SANITY_NIGHT_MID",
            "SANITY_NIGHT_DARK",
            # Tools, weapons, armor & mining
            "UNARMED_DAMAGE",
            "WILSON_ATTACK_PERIOD",
            "AXE_DAMAGE",
            "PICKAXE_USES",
            "ROCKS_MINE_LOW",
            "ROCKS_MINE_MED",
            "ROCKS_MINE",
            "HAMMER_USES",
            "HAMMER_DAMAGE",
            "SPEAR_USES",
            "SPEAR_DAMAGE",
            "TORCH_FUEL",
            "TORCH_DAMAGE",
            "ARMORGRASS",
            "ARMORGRASS_ABSORPTION",
            "ARMORWOOD",
            "ARMORWOOD_ABSORPTION",
            # Firepit & cooking/perish
            "FIREPIT_FUEL_START",
            "FIREPIT_FUEL_MAX",
            "BASE_COOK_TIME",
            "PERISH_ONE_DAY",
            "PERISH_SUPERFAST",
            "PERISH_FAST",
            "PERISH_MED",
            "PERISH_SLOW",
            "PERISH_PRESERVED",
            # Calories, healing, sanity & stacks
            "CALORIES_MEDSMALL",
            "CALORIES_MED",
            "CALORIES_LARGE",
            "CALORIES_HUGE",
            "CALORIES_SUPERHUGE",
            "HEALING_SMALL",
            "HEALING_MEDSMALL",
            "HEALING_MED",
            "HEALING_MEDLARGE",
            "HEALING_LARGE",
            "HEALING_HUGE",
            "SANITY_SUPERTINY",
            "SANITY_TINY",
            "SANITY_SMALL",
            "SANITY_MED",
            "SANITY_MEDLARGE",
            "SANITY_LARGE",
            "SANITY_HUGE",
            "STACK_SIZE_LARGEITEM",
            "STACK_SIZE_MEDITEM",
            "STACK_SIZE_SMALLITEM",
            # Stage 2 creatures
            "SPIDER_HEALTH",
            "SPIDER_DAMAGE",
            "SPIDER_ATTACK_PERIOD",
            "SPIDER_WALK_SPEED",
            "SPIDER_RUN_SPEED",
            "SPIDER_TARGET_DIST",
            "SPIDER_INVESTIGATETARGET_DIST",
            "SPIDERDEN_REGEN_TIME",
            "SPIDERDEN_RELEASE_TIME",
            "PIG_HEALTH",
            "PIG_DAMAGE",
            "PIG_ATTACK_PERIOD",
            "PIG_WALK_SPEED",
            "PIG_RUN_SPEED",
            "PIG_TARGET_DIST",
        ],
        "tile_keys": ["GRASS", "FOREST", "ROCKY", "ROAD", "DIRT", "IMPASSABLE"],
        "prefab_keys": [
            "wilson",
            "evergreens",
            "rock1",
            "scienceprototyper",
            "campfire",
            "firepit",
            "cookpot",
            "spear",
            "armorwood",
            "spider",
            "spiderden",
            "preparedfoods",
        ],
    },
    "v07": {
        "title": "Stage 3 (v0.7-worldgen-seasons) — Biomes, 4 Seasons, Temp, Wetness, Containers & Farming",
        "tuning_keys": [
            "AUTUMN_LENGTH",
            "WINTER_LENGTH",
            "SPRING_LENGTH",
            "SUMMER_LENGTH",
            "STARTING_TEMP",
            "OVERHEAT_TEMP",
            "MIN_ENTITY_TEMP",
            "MAX_ENTITY_TEMP",
            "FREEZING_KILL_TIME",
            "INSULATION_TINY",
            "INSULATION_SMALL",
            "INSULATION_MED",
            "INSULATION_MED_LARGE",
            "INSULATION_LARGE",
            "INSULATION_PER_BEARD_BIT",
            "MAX_WETNESS",
            "MOISTURE_WET_THRESHOLD",
            "WATERPROOFNESS_SMALL",
            "WATERPROOFNESS_SMALLMED",
            "WATERPROOFNESS_MED",
            "WATERPROOFNESS_LARGE",
            "WATERPROOFNESS_HUGE",
            "WATERPROOFNESS_ABSOLUTE",
            "WINTERHAT_PERISHTIME",
            "UMBRELLA_PERISHTIME",
            "UMBRELLA_USES",
            "UMBRELLA_DAMAGE",
            "HEATROCK_NUMUSES",
        ],
        "tile_keys": [
            "IMPASSABLE",
            "ROAD",
            "ROCKY",
            "DIRT",
            "SAVANNA",
            "GRASS",
            "FOREST",
            "MARSH",
            "DECIDUOUS",
            "DESERT_DIRT",
            "WOODFLOOR",
            "CARPET",
            "CHECKER",
            "OCEAN_COASTAL",
            "OCEAN_SWELL",
            "OCEAN_ROUGH",
        ],
        "prefab_keys": [
            "backpack",
            "treasurechest",
            "hats",
            "umbrella",
            "heatrock",
            "farm_plow",
            "slow_farmplot",
            "fast_farmplot",
        ],
    },
    "v08": {
        "title": "Stage 4 (v0.8-bosses-raids-multiplayer) — Hound Waves, Seasonal Bosses & Co-op Revival",
        "tuning_keys": [
            "DEERCLOPS_HEALTH",
            "DEERCLOPS_DAMAGE",
            "DEERCLOPS_DAMAGE_PLAYER_PERCENT",
            "DEERCLOPS_ATTACK_PERIOD",
            "DEERCLOPS_ATTACK_RANGE",
            "DEERCLOPS_AOE_RANGE",
            "BEARGER_HEALTH",
            "BEARGER_DAMAGE",
            "BEARGER_ATTACK_PERIOD",
            "BEARGER_ATTACK_RANGE",
            "BEARGER_CALM_WALK_SPEED",
            "BEARGER_ANGRY_WALK_SPEED",
            "HOUND_HEALTH",
            "HOUND_DAMAGE",
            "HOUND_ATTACK_PERIOD",
            "HOUND_SPEED",
            "HOUND_TARGET_DIST",
            "FIREHOUND_HEALTH",
            "FIREHOUND_DAMAGE",
            "FIREHOUND_ATTACK_PERIOD",
            "FIREHOUND_SPEED",
            "ICEHOUND_HEALTH",
            "ICEHOUND_DAMAGE",
            "ICEHOUND_ATTACK_PERIOD",
            "ICEHOUND_SPEED",
            "REVIVE_HEALTH_PENALTY",
            "REVIVE_HEALTH_PENALTY_AS_MULTIPLE_OF_EFFIGY",
        ],
        "tile_keys": ["GRASS", "FOREST", "SAVANNA", "ROCKY", "DECIDUOUS"],
        "prefab_keys": [
            "deerclops",
            "deerclops_eyeball",
            "bearger",
            "hound",
            "firehound",
            "icehound",
            "reviver",
            "resurrectionstone",
        ],
    },
    "v09": {
        "title": "Stage 5 (v0.9-caves-shards-scale) — Caves Shard, Darkness, Bats, Worms & Monkeys",
        "tuning_keys": [
            "LANTERN_LIGHTTIME",
            "MINERHAT_LIGHTTIME",
            "SANITY_NIGHT_DARK",
            "BAT_HEALTH",
            "BAT_DAMAGE",
            "BAT_ATTACK_PERIOD",
            "WORM_HEALTH",
            "WORM_DAMAGE",
            "WORM_ATTACK_PERIOD",
            "MONKEY_HEALTH",
            "MONKEY_MELEE_DAMAGE",
            "MONKEY_ATTACK_PERIOD",
            "MONKEY_MELEE_RANGE",
            "MONKEY_MOVE_SPEED",
            "CAVE_ENTRANCE_BATS_MAX_CHILDREN",
            "CAVE_ENTRANCE_BATS_REGEN_PERIOD",
            "CAVE_ENTRANCE_BATS_SPAWN_PERIOD",
            "CAVE_LIGHT_WAKE_TIME",
            "CAVE_BANANA_GROW_TIME",
            "CAVE_BANANA_TREE_REGROWTH_TIME",
        ],
        "tile_keys": ["CAVE", "FUNGUS", "SINKHOLE", "UNDERROCK", "MUD", "IMPASSABLE"],
        "prefab_keys": [
            "cave_entrance",
            "cave_exit",
            "lightbulb",
            "lantern",
            "hats",
            "bat",
            "worm",
            "monkey",
        ],
    },
    "v10": {
        "title": "Stage 6 (v1.0-vanilla-parity-release) — Multi-Character Stats & Core Stations",
        "tuning_keys": [
            "WILSON_HEALTH",
            "WILSON_HUNGER",
            "WILSON_SANITY",
            "WILSON_HUNGER_RATE",
            "WILSON_RUN_SPEED",
            "WILLOW_HEALTH",
            "WILLOW_HUNGER",
            "WILLOW_SANITY",
            "WILLOW_SANITY_MODIFIER",
            "WOLFGANG_HEALTH",
            "WOLFGANG_HEALTH_MIGHTY",
            "WOLFGANG_HEALTH_NORMAL",
            "WOLFGANG_HEALTH_WIMPY",
            "WOLFGANG_HUNGER",
            "WOLFGANG_HUNGER_RATE_MULT_MIGHTY",
            "WOLFGANG_HUNGER_RATE_MULT_NORMAL",
            "WOLFGANG_HUNGER_RATE_MULT_WIMPY",
            "WOLFGANG_SANITY",
            "WOLFGANG_SANITY_DRAIN",
            "WENDY_HEALTH",
            "WENDY_HUNGER",
            "WENDY_SANITY",
            "WENDY_DAMAGE_MULT",
            "WENDY_SANITY_MULT",
            "WX78_HEALTH",
            "WX78_HUNGER",
            "WX78_SANITY",
            "WICKERBOTTOM_HEALTH",
            "WICKERBOTTOM_HUNGER",
            "WICKERBOTTOM_SANITY",
        ],
        "tile_keys": ["GRASS", "FOREST", "SAVANNA", "ROCKY", "MARSH", "DECIDUOUS", "CAVE"],
        "prefab_keys": [
            "wilson",
            "willow",
            "wolfgang",
            "wendy",
            "wx78",
            "wickerbottom",
            "scienceprototyper",
        ],
    },
}

_BINARY_OPS: dict[type[ast.operator], Callable[[float, float], float]] = {
    ast.Add: operator.add,
    ast.Sub: operator.sub,
    ast.Mult: operator.mul,
    ast.Div: operator.truediv,
}
_UNARY_OPS: dict[type[ast.unaryop], Callable[[float], float]] = {
    ast.UAdd: operator.pos,
    ast.USub: operator.neg,
}

_NUMERIC_TYPE_RE = r"(?:f32|f64|i8|i16|i32|i64|i128|isize|u8|u16|u32|u64|u128|usize)"
_RUST_CONST_RE = re.compile(
    rf"\b(?:pub(?:\s*\([^)]*\))?\s+)?const\s+([A-Z][A-Z0-9_]*)\s*:\s*({_NUMERIC_TYPE_RE})\s*=\s*([^;]+);"
)
_RUST_TUNING_FN_RE = re.compile(
    r"\bfn\s+((?:engine|v\d+|[a-z0-9_]+)_tuning_entries)\s*\([^)]*\)[^{]*\{"
)
_RUST_TUPLE_ENTRY_RE = re.compile(r'\(\s*"([A-Z][A-Z0-9_]*)"\s*,\s*')
_RUST_NUM_SUFFIX_RE = re.compile(
    rf"(\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)(?:_?{_NUMERIC_TYPE_RE})\b"
)
_RUST_CAST_CALL_RE = re.compile(r"\b(?:f64|f32|i64|i32|u64|u32|usize|isize)::from\s*\(")
_RUST_AS_CAST_RE = re.compile(rf"\bas\s+{_NUMERIC_TYPE_RE}\b")

_STAGE_HEADING_RE = re.compile(r"^[-*]\s*\[([ xX])\]\s*\*\*(Stage\s+\d+[^*]*)\*\*")
_CHECKBOX_RE = re.compile(r"^\s*[-*]\s*\[([ xX])\]\s+(.*)$")


def _is_finite_number(val: Any) -> bool:
    return isinstance(val, (int, float)) and not isinstance(val, bool) and math.isfinite(float(val))


def _load_json(path: Path) -> dict[str, Any]:
    if not path.is_file():
        raise FileNotFoundError(f"Oracle file not found: {path}")
    data = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise ValueError(f"Expected JSON object in {path}, got {type(data).__name__}")
    return data


def _load_tuning_values(oracle_dir: Path) -> dict[str, float]:
    data = _load_json(oracle_dir / TUNING_FILE)
    raw = data.get("evaluated_values", {})
    if not isinstance(raw, dict):
        raise ValueError(f"Invalid evaluated_values in {oracle_dir / TUNING_FILE}")
    return {str(k): float(v) for k, v in raw.items() if _is_finite_number(v)}


def _load_tiles(oracle_dir: Path) -> dict[str, int]:
    data = _load_json(oracle_dir / TILES_FILE)
    raw = data.get("tiles", {})
    if not isinstance(raw, dict):
        raise ValueError(f"Invalid tiles in {oracle_dir / TILES_FILE}")
    return {str(k): int(v) for k, v in raw.items() if isinstance(v, (int, float)) and not isinstance(v, bool)}


def _load_prefabs(oracle_dir: Path) -> tuple[list[str], dict[str, dict[str, Any]]]:
    data = _load_json(oracle_dir / PREFABS_FILE)
    names = {str(n) for n in data.get("prefab_names", []) if isinstance(n, str)}
    meta: dict[str, dict[str, Any]] = {}
    for entry in data.get("files", []):
        if not isinstance(entry, dict):
            continue
        file_id = str(entry.get("file", ""))
        info = {
            "file": file_id,
            "add_tag_count": entry.get("add_tag_count", 0),
            "add_component_count": entry.get("add_component_count", 0),
            "entity_add_count": entry.get("entity_add_count", 0),
        }
        if file_id:
            names.add(file_id)
            meta.setdefault(file_id, {**info, "source": "file"})
        for pname in entry.get("prefab_names", []):
            if isinstance(pname, str):
                meta[pname] = {**info, "source": "prefab"}
    for n in names:
        meta.setdefault(n, {"source": "prefab"})
    return sorted(names), meta


def _fmt_num(val: float) -> str:
    if math.isfinite(val) and float(val).is_integer() and abs(val) < 1e15:
        return str(int(val))
    return f"{val:.6g}"


def _make_matcher(pattern: str, use_regex: bool) -> Callable[[str], bool]:
    if use_regex:
        rx = re.compile(pattern, re.IGNORECASE)
        return lambda s: bool(rx.search(s))
    needle = pattern.lower()
    return lambda s: needle in s.lower()


# ---------------------------------------------------------------------------
# Subcommand: query
# ---------------------------------------------------------------------------


def run_query(
    oracle_dir: Path,
    pattern: str,
    kind: str = "all",
    use_regex: bool = False,
    limit: int = 50,
) -> dict[str, Any]:
    matcher = _make_matcher(pattern, use_regex)
    cap = None if limit <= 0 else limit

    result: dict[str, Any] = {
        "pattern": pattern,
        "kind": kind,
        "regex": use_regex,
        "tuning": [],
        "tiles": [],
        "prefabs": [],
        "counts": {"tuning": 0, "tiles": 0, "prefabs": 0},
        "truncated": {"tuning": False, "tiles": False, "prefabs": False},
    }

    if kind in ("tuning", "all"):
        tuning = _load_tuning_values(oracle_dir)
        hits = [{"key": k, "value": tuning[k]} for k in sorted(tuning) if matcher(k)]
        result["counts"]["tuning"] = len(hits)
        if cap is not None and len(hits) > cap:
            result["truncated"]["tuning"] = True
            hits = hits[:cap]
        result["tuning"] = hits

    if kind in ("tiles", "all"):
        tiles = _load_tiles(oracle_dir)
        hits = [{"name": k, "id": tiles[k]} for k in sorted(tiles) if matcher(k)]
        result["counts"]["tiles"] = len(hits)
        if cap is not None and len(hits) > cap:
            result["truncated"]["tiles"] = True
            hits = hits[:cap]
        result["tiles"] = hits

    if kind in ("prefabs", "all"):
        names, meta = _load_prefabs(oracle_dir)
        hits = []
        for n in sorted(names):
            if matcher(n):
                item: dict[str, Any] = {"name": n}
                if n in meta:
                    item.update(meta[n])
                hits.append(item)
        result["counts"]["prefabs"] = len(hits)
        if cap is not None and len(hits) > cap:
            result["truncated"]["prefabs"] = True
            hits = hits[:cap]
        result["prefabs"] = hits

    return result


def _format_query_text(data: dict[str, Any]) -> str:
    lines: list[str] = []
    counts = data["counts"]
    total = counts["tuning"] + counts["tiles"] + counts["prefabs"]
    lines.append(
        f"Query {data['pattern']!r} (kind={data['kind']}, regex={data['regex']}): "
        f"{total} match(es) [tuning={counts['tuning']}, tiles={counts['tiles']}, prefabs={counts['prefabs']}]"
    )
    if data["tuning"]:
        lines.append("\n[tuning]")
        for item in data["tuning"]:
            lines.append(f"  {item['key']} = {_fmt_num(item['value'])}")
        if data["truncated"]["tuning"]:
            lines.append(f"  ... ({counts['tuning'] - len(data['tuning'])} more)")
    if data["tiles"]:
        lines.append("\n[tiles]")
        for item in data["tiles"]:
            lines.append(f"  {item['name']} = {item['id']}")
        if data["truncated"]["tiles"]:
            lines.append(f"  ... ({counts['tiles'] - len(data['tiles'])} more)")
    if data["prefabs"]:
        lines.append("\n[prefabs]")
        for item in data["prefabs"]:
            extra = ""
            if "file" in item:
                extra = (
                    f" (file={item['file']}, tags={item['add_tag_count']}, "
                    f"components={item['add_component_count']})"
                )
            lines.append(f"  {item['name']}{extra}")
        if data["truncated"]["prefabs"]:
            lines.append(f"  ... ({counts['prefabs'] - len(data['prefabs'])} more)")
    return "\n".join(lines)


# ---------------------------------------------------------------------------
# Subcommand: check-rust
# ---------------------------------------------------------------------------


def _strip_rust_comments_keep_lines(src: str) -> str:
    """Replace Rust comments with spaces while preserving newlines & strings."""
    out: list[str] = []
    i = 0
    n = len(src)
    in_str = False
    block_depth = 0

    while i < n:
        ch = src[i]
        nxt = src[i + 1] if i + 1 < n else ""

        if block_depth > 0:
            if ch == "/" and nxt == "*":
                block_depth += 1
                out.extend("  ")
                i += 2
            elif ch == "*" and nxt == "/":
                block_depth -= 1
                out.extend("  ")
                i += 2
            elif ch == "\n":
                out.append("\n")
                i += 1
            else:
                out.append(" ")
                i += 1
            continue

        if in_str:
            out.append(ch)
            if ch == "\\" and i + 1 < n:
                out.append(nxt)
                i += 2
                continue
            if ch == '"':
                in_str = False
            i += 1
            continue

        if ch == "/" and nxt == "/":
            while i < n and src[i] != "\n":
                out.append(" ")
                i += 1
            continue
        if ch == "/" and nxt == "*":
            block_depth = 1
            out.extend("  ")
            i += 2
            continue
        if ch == '"':
            in_str = True
            out.append(ch)
            i += 1
            continue

        out.append(ch)
        i += 1

    return "".join(out)


def _find_matching_delim(text: str, open_idx: int, open_ch: str, close_ch: str) -> int:
    depth = 0
    in_str = False
    i = open_idx
    n = len(text)
    while i < n:
        ch = text[i]
        if in_str:
            if ch == "\\" and i + 1 < n:
                i += 2
                continue
            if ch == '"':
                in_str = False
            i += 1
            continue
        if ch == '"':
            in_str = True
        elif ch == open_ch:
            depth += 1
        elif ch == close_ch:
            depth -= 1
            if depth == 0:
                return i
        i += 1
    return -1


def _normalize_rust_expr(expr: str) -> str:
    s = " ".join(expr.strip().split())
    # Strip trailing .0-safe numeric type suffixes and underscores inside numbers
    s = _RUST_NUM_SUFFIX_RE.sub(r"\1", s)
    s = re.sub(r"(?<=\d)_(?=\d)", "", s)
    s = _RUST_AS_CAST_RE.sub("", s)
    # Unwrap f64::from(<inner>), f32::from(<inner>), etc. iteratively
    while True:
        m = _RUST_CAST_CALL_RE.search(s)
        if not m:
            break
        open_idx = m.end() - 1
        close_idx = _find_matching_delim(s, open_idx, "(", ")")
        if close_idx == -1:
            break
        inner = s[open_idx + 1 : close_idx]
        s = s[: m.start()] + f"({inner})" + s[close_idx + 1 :]
    return s.strip()


def _eval_ast_node(node: ast.AST, env: dict[str, float]) -> float:
    if isinstance(node, ast.Constant) and _is_finite_number(node.value):
        return float(node.value)
    if isinstance(node, ast.Name):
        if node.id in env:
            return float(env[node.id])
        raise KeyError(node.id)
    if isinstance(node, ast.UnaryOp) and type(node.op) in _UNARY_OPS:
        return _UNARY_OPS[type(node.op)](_eval_ast_node(node.operand, env))
    if isinstance(node, ast.BinOp) and type(node.op) in _BINARY_OPS:
        left = _eval_ast_node(node.left, env)
        right = _eval_ast_node(node.right, env)
        return _BINARY_OPS[type(node.op)](left, right)
    raise ValueError(f"Unsupported AST node: {type(node).__name__}")


def _eval_rust_numeric_expr(expr: str, env: dict[str, float]) -> float | None:
    norm = _normalize_rust_expr(expr)
    if not norm:
        return None
    try:
        tree = ast.parse(norm, mode="eval")
        val = _eval_ast_node(tree.body, env)
        return val if math.isfinite(val) else None
    except (SyntaxError, KeyError, ValueError, ZeroDivisionError, OverflowError):
        return None


@dataclass(frozen=True)
class RustItem:
    source: str  # "const" or function name like "engine_tuning_entries"
    key: str
    raw_expr: str
    file: str
    line: int


def _extract_rust_items(path: Path, display_path: str) -> tuple[list[RustItem], list[RustItem]]:
    raw = path.read_text(encoding="utf-8", errors="replace")
    cleaned = _strip_rust_comments_keep_lines(raw)

    consts: list[RustItem] = []
    for m in _RUST_CONST_RE.finditer(cleaned):
        line_no = cleaned.count("\n", 0, m.start()) + 1
        consts.append(
            RustItem(
                source="const",
                key=m.group(1),
                raw_expr=m.group(3).strip(),
                file=display_path,
                line=line_no,
            )
        )

    entries: list[RustItem] = []
    for fn_match in _RUST_TUNING_FN_RE.finditer(cleaned):
        fn_name = fn_match.group(1)
        open_brace = fn_match.end() - 1
        close_brace = _find_matching_delim(cleaned, open_brace, "{", "}")
        if close_brace == -1:
            continue
        body_start = open_brace + 1
        body = cleaned[body_start:close_brace]
        for em in _RUST_TUPLE_ENTRY_RE.finditer(body):
            key = em.group(1)
            paren_open = body_start + em.start()
            paren_close = _find_matching_delim(cleaned, paren_open, "(", ")")
            if paren_close == -1:
                continue
            expr_start = body_start + em.end()
            raw_expr = cleaned[expr_start:paren_close].strip().rstrip(",").strip()
            line_no = cleaned.count("\n", 0, paren_open) + 1
            entries.append(
                RustItem(
                    source=fn_name,
                    key=key,
                    raw_expr=raw_expr,
                    file=display_path,
                    line=line_no,
                )
            )

    return consts, entries


def _collect_rust_files(target: Path) -> list[Path]:
    if target.is_file():
        return [target]
    if target.is_dir():
        return sorted(p for p in target.rglob("*.rs") if p.is_file())
    raise FileNotFoundError(f"Rust path not found: {target}")


def run_check_rust(
    oracle_dir: Path,
    rust_path: Path,
    tol: float = DEFAULT_TOL,
    all_consts: bool = False,
    repo_root: Path | None = None,
) -> dict[str, Any]:
    oracle = _load_tuning_values(oracle_dir)
    files = _collect_rust_files(rust_path)

    all_const_items: list[RustItem] = []
    all_entry_items: list[RustItem] = []
    base = repo_root.resolve() if repo_root else None

    for f in files:
        if base:
            try:
                disp = str(f.resolve().relative_to(base)).replace("\\", "/")
            except ValueError:
                disp = str(f).replace("\\", "/")
        else:
            disp = str(f).replace("\\", "/")
        cs, es = _extract_rust_items(f, disp)
        all_const_items.extend(cs)
        all_entry_items.extend(es)

    # Multi-pass resolution of Rust consts so derived consts resolve cleanly.
    const_env: dict[str, float] = {}
    const_values: dict[tuple[str, int, str], float] = {}
    for _ in range(5):
        progressed = False
        for item in all_const_items:
            ident = (item.file, item.line, item.key)
            if ident in const_values:
                continue
            val = _eval_rust_numeric_expr(item.raw_expr, const_env)
            if val is not None:
                const_values[ident] = val
                # Prefer first/unique definition; don't clobber different value silently.
                if item.key not in const_env:
                    const_env[item.key] = val
                progressed = True
        if not progressed:
            break

    matched: list[dict[str, Any]] = []
    mismatched: list[dict[str, Any]] = []
    missing_in_oracle: list[dict[str, Any]] = []
    unparseable: list[dict[str, Any]] = []

    def _compare(item: RustItem, val: float | None, report_missing: bool) -> None:
        loc = f"{item.file}:{item.line}"
        if item.key not in oracle:
            if report_missing:
                missing_in_oracle.append(
                    {
                        "source": item.source,
                        "key": item.key,
                        "raw_expr": item.raw_expr,
                        "rust_value": val,
                        "location": loc,
                    }
                )
            return
        if val is None:
            unparseable.append(
                {
                    "source": item.source,
                    "key": item.key,
                    "raw_expr": item.raw_expr,
                    "oracle_value": oracle[item.key],
                    "location": loc,
                }
            )
            return
        ora_val = oracle[item.key]
        ok = math.isclose(val, ora_val, rel_tol=tol, abs_tol=tol)
        delta = val - ora_val
        rec = {
            "source": item.source,
            "key": item.key,
            "rust_value": val,
            "oracle_value": ora_val,
            "delta": delta,
            "location": loc,
            "raw_expr": item.raw_expr,
        }
        if ok:
            matched.append(rec)
        else:
            mismatched.append(rec)

    # Check all *_tuning_entries items (always flag missing oracle keys here)
    for item in all_entry_items:
        local_env = dict(const_env)
        # Prefer const defined in the same file when duplicate const names exist.
        for c in all_const_items:
            if c.file == item.file:
                cid = (c.file, c.line, c.key)
                if cid in const_values:
                    local_env[c.key] = const_values[cid]
        val = _eval_rust_numeric_expr(item.raw_expr, local_env)
        _compare(item, val, report_missing=True)

    # Check top-level const items (oracle hits by default, or all uppercase consts with --all-consts)
    for item in all_const_items:
        cid = (item.file, item.line, item.key)
        val = const_values.get(cid)
        if item.key in oracle or all_consts:
            _compare(item, val, report_missing=all_consts)

    has_drift = bool(mismatched) or any(
        m["source"] != "const" for m in missing_in_oracle
    )

    return {
        "rust_path": str(rust_path).replace("\\", "/"),
        "files_scanned": len(files),
        "tolerance": tol,
        "status": "DRIFT" if has_drift else "OK",
        "counts": {
            "tuning_entries_found": len(all_entry_items),
            "consts_found": len(all_const_items),
            "matched": len(matched),
            "mismatched": len(mismatched),
            "missing_in_oracle": len(missing_in_oracle),
            "unparseable": len(unparseable),
        },
        "matched": matched,
        "mismatched": mismatched,
        "missing_in_oracle": missing_in_oracle,
        "unparseable": unparseable,
    }


def _format_check_rust_text(data: dict[str, Any]) -> str:
    c = data["counts"]
    lines = [
        f"check-rust {data['rust_path']}: {data['status']} "
        f"(files={data['files_scanned']}, tol={data['tolerance']:.1e})",
        f"  matched={c['matched']}, mismatched={c['mismatched']}, "
        f"missing_in_oracle={c['missing_in_oracle']}, unparseable={c['unparseable']} "
        f"(entries={c['tuning_entries_found']}, consts={c['consts_found']})",
    ]
    if data["mismatched"]:
        lines.append("\n[MISMATCH]")
        for m in data["mismatched"]:
            lines.append(
                f"  {m['location']} [{m['source']}] {m['key']}: "
                f"rust={_fmt_num(m['rust_value'])} vs oracle={_fmt_num(m['oracle_value'])} "
                f"(delta={m['delta']:+.6g}, expr={m['raw_expr']})"
            )
    if data["missing_in_oracle"]:
        lines.append("\n[MISSING IN ORACLE]")
        for m in data["missing_in_oracle"]:
            val_s = _fmt_num(m["rust_value"]) if m["rust_value"] is not None else "?"
            lines.append(
                f"  {m['location']} [{m['source']}] {m['key']} = {val_s} (expr={m['raw_expr']})"
            )
    if data["unparseable"]:
        lines.append("\n[UNPARSEABLE]")
        for m in data["unparseable"]:
            lines.append(
                f"  {m['location']} [{m['source']}] {m['key']}: expr={m['raw_expr']!r} "
                f"(oracle={_fmt_num(m['oracle_value'])})"
            )
    if not data["mismatched"] and not data["missing_in_oracle"] and not data["unparseable"]:
        lines.append("  All audited constants match official DST oracle values.")
    return "\n".join(lines)


# ---------------------------------------------------------------------------
# Subcommand: stage-pack
# ---------------------------------------------------------------------------


def run_stage_pack(oracle_dir: Path, stage: str) -> dict[str, Any]:
    if stage not in STAGE_PACK_SPECS:
        raise ValueError(f"Unknown stage {stage!r}; expected one of {', '.join(STAGES)}")
    spec = STAGE_PACK_SPECS[stage]
    tuning = _load_tuning_values(oracle_dir)
    tiles = _load_tiles(oracle_dir)
    prefab_names, prefab_meta = _load_prefabs(oracle_dir)
    prefab_set = set(prefab_names)

    tuning_out: dict[str, float] = {}
    missing_tuning: list[str] = []
    for key in spec["tuning_keys"]:
        if key in tuning:
            tuning_out[key] = tuning[key]
        else:
            missing_tuning.append(key)

    tiles_out: dict[str, int] = {}
    missing_tiles: list[str] = []
    for key in spec["tile_keys"]:
        if key in tiles:
            tiles_out[key] = tiles[key]
        else:
            missing_tiles.append(key)

    prefabs_out: list[dict[str, Any]] = []
    missing_prefabs: list[str] = []
    for key in spec["prefab_keys"]:
        if key in prefab_set:
            entry: dict[str, Any] = {"name": key, "present": True}
            if key in prefab_meta:
                entry["file"] = prefab_meta[key]["file"]
                entry["add_tag_count"] = prefab_meta[key]["add_tag_count"]
                entry["add_component_count"] = prefab_meta[key]["add_component_count"]
            prefabs_out.append(entry)
        else:
            missing_prefabs.append(key)

    return {
        "stage": stage,
        "title": spec["title"],
        "counts": {
            "tuning_verified": len(tuning_out),
            "tuning_missing": len(missing_tuning),
            "tiles_verified": len(tiles_out),
            "tiles_missing": len(missing_tiles),
            "prefabs_verified": len(prefabs_out),
            "prefabs_missing": len(missing_prefabs),
        },
        "tuning": tuning_out,
        "tiles": tiles_out,
        "prefabs": prefabs_out,
        "missing": {
            "tuning": missing_tuning,
            "tiles": missing_tiles,
            "prefabs": missing_prefabs,
        },
    }


def _format_stage_pack_markdown(data: dict[str, Any]) -> str:
    c = data["counts"]
    lines = [
        f"## {data['title']}",
        "",
        f"Verified: `{c['tuning_verified']}` tuning constants, "
        f"`{c['tiles_verified']}` world tiles, `{c['prefabs_verified']}` prefabs.",
        "",
        "### Tuning Constants",
        "",
        "| Key | Official DST Value |",
        "| --- | ---: |",
    ]
    for k, v in data["tuning"].items():
        lines.append(f"| `{k}` | `{_fmt_num(v)}` |")

    if data["tiles"]:
        lines.extend(
            [
                "",
                "### World Tiles (`GROUND`)",
                "",
                "| Tile Name | ID |",
                "| --- | ---: |",
            ]
        )
        for k, v in data["tiles"].items():
            lines.append(f"| `{k}` | `{v}` |")

    if data["prefabs"]:
        lines.extend(
            [
                "",
                "### Prefabs",
                "",
                "| Prefab | File | Tags | Components |",
                "| --- | --- | ---: | ---: |",
            ]
        )
        for p in data["prefabs"]:
            lines.append(
                f"| `{p['name']}` | `{p.get('file', '-')}` | "
                f"{p.get('add_tag_count', '-')} | {p.get('add_component_count', '-')} |"
            )

    miss = data["missing"]
    if miss["tuning"] or miss["tiles"] or miss["prefabs"]:
        lines.extend(["", "### Missing in Oracle"])
        if miss["tuning"]:
            lines.append(f"- Tuning: {', '.join(miss['tuning'])}")
        if miss["tiles"]:
            lines.append(f"- Tiles: {', '.join(miss['tiles'])}")
        if miss["prefabs"]:
            lines.append(f"- Prefabs: {', '.join(miss['prefabs'])}")

    return "\n".join(lines)


# ---------------------------------------------------------------------------
# Subcommand: parity-summary
# ---------------------------------------------------------------------------


def _parse_roadmap(roadmap_path: Path) -> dict[str, Any]:
    if not roadmap_path.is_file():
        return {"present": False, "path": str(roadmap_path), "total": 0, "checked": 0, "unchecked": 0, "stages": []}

    text = roadmap_path.read_text(encoding="utf-8", errors="replace")
    total = 0
    checked = 0
    stages: list[dict[str, Any]] = []
    cur_stage: dict[str, Any] | None = None

    for line in text.splitlines():
        sm = _STAGE_HEADING_RE.match(line)
        if sm:
            stage_done = sm.group(1).lower() == "x"
            stage_title = sm.group(2).strip()
            total += 1
            if stage_done:
                checked += 1
            cur_stage = {
                "stage": stage_title,
                "stage_checked": stage_done,
                "items_checked": 0,
                "items_unchecked": 0,
            }
            stages.append(cur_stage)
            continue

        cm = _CHECKBOX_RE.match(line)
        if cm:
            is_done = cm.group(1).lower() == "x"
            total += 1
            if is_done:
                checked += 1
            if cur_stage is not None:
                if is_done:
                    cur_stage["items_checked"] += 1
                else:
                    cur_stage["items_unchecked"] += 1

    return {
        "present": True,
        "path": str(roadmap_path).replace("\\", "/"),
        "total": total,
        "checked": checked,
        "unchecked": total - checked,
        "stages": stages,
    }


def run_parity_summary(oracle_dir: Path, roadmap_path: Path) -> dict[str, Any]:
    roadmap = _parse_roadmap(roadmap_path)
    checklist = _load_json(oracle_dir / CHECKLIST_FILE)
    ref_counts = checklist.get("reference_counts", {})
    subsystems = checklist.get("subsystems", [])

    status_counts: dict[str, int] = {}
    for sub in subsystems:
        if isinstance(sub, dict):
            st = str(sub.get("status", "unknown"))
            status_counts[st] = status_counts.get(st, 0) + 1

    live_counts: dict[str, int] = {}
    if (oracle_dir / TUNING_FILE).is_file():
        live_counts["tuning_evaluated"] = len(_load_tuning_values(oracle_dir))
    if (oracle_dir / TILES_FILE).is_file():
        live_counts["world_tiles"] = len(_load_tiles(oracle_dir))
    if (oracle_dir / PREFABS_FILE).is_file():
        pf = _load_json(oracle_dir / PREFABS_FILE)
        live_counts["prefab_files"] = int(pf.get("prefab_file_count", 0))
        live_counts["unique_prefabs"] = int(pf.get("unique_prefab_name_count", 0))
        live_counts["unique_components"] = int(pf.get("unique_component_count", 0))

    return {
        "roadmap": roadmap,
        "checklist": {
            "schema_version": checklist.get("schema_version"),
            "generated_utc": checklist.get("generated_utc"),
            "policy": checklist.get("policy"),
            "reference_counts": ref_counts,
            "live_oracle_counts": live_counts,
            "subsystem_total": len(subsystems),
            "status_counts": status_counts,
            "subsystems": [
                {
                    "subsystem": s.get("subsystem"),
                    "status": s.get("status"),
                    "rust_test": s.get("rust_test"),
                    "oracle_ref": s.get("oracle_ref"),
                }
                for s in subsystems
                if isinstance(s, dict)
            ],
        },
    }


def _format_parity_summary_text(data: dict[str, Any]) -> str:
    rm = data["roadmap"]
    cl = data["checklist"]
    lines = ["=== OpenDST Parity Summary ==="]

    if rm["present"]:
        pct = (100.0 * rm["checked"] / rm["total"]) if rm["total"] else 0.0
        lines.append(
            f"\n[ROADMAP] {rm['checked']}/{rm['total']} checkboxes done ({pct:.1f}%) — {rm['unchecked']} remaining"
        )
        for st in rm["stages"]:
            mark = "x" if st["stage_checked"] else " "
            done = st["items_checked"]
            tot = done + st["items_unchecked"]
            lines.append(f"  [{mark}] {st['stage']} ({done}/{tot} sub-items)")
    else:
        lines.append(f"\n[ROADMAP] Missing: {rm['path']}")

    lines.append("\n[Oracle Reference Counts]")
    for k, v in cl["reference_counts"].items():
        lines.append(f"  {k}: {v}")
    if cl["live_oracle_counts"]:
        lines.append("\n[Live Oracle Cache Counts]")
        for k, v in cl["live_oracle_counts"].items():
            lines.append(f"  {k}: {v}")

    sc = ", ".join(f"{k}={v}" for k, v in sorted(cl["status_counts"].items()))
    lines.append(f"\n[Vanilla Parity Subsystems] total={cl['subsystem_total']} ({sc})")
    for s in cl["subsystems"]:
        test_s = f" test={s['rust_test']}" if s.get("rust_test") else ""
        lines.append(f"  - {s['subsystem']}: {s['status']}{test_s}")

    return "\n".join(lines)


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="oracle_parity_hub.py",
        description="OpenDST developer CLI over .cache/dst_oracle/ (pure Python stdlib).",
    )
    parser.add_argument(
        "--repo",
        type=Path,
        default=DEFAULT_REPO_ROOT,
        help="Repository root (default: auto-detected parent of tools/).",
    )
    parser.add_argument(
        "--oracle-dir",
        type=Path,
        default=None,
        help="Override oracle cache directory (default: <repo>/.cache/dst_oracle).",
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Run offline unittest suite (mock fixtures + real oracle when present).",
    )

    sub = parser.add_subparsers(dest="command")

    p_q = sub.add_parser("query", help="Search tuning constants, world tiles, and prefabs.")
    p_q.add_argument("pattern", help="Case-insensitive substring or regex pattern.")
    p_q.add_argument(
        "--kind",
        choices=("tuning", "tiles", "prefabs", "all"),
        default="all",
        help="Oracle dataset to search (default: all).",
    )
    p_q.add_argument("--regex", action="store_true", help="Interpret pattern as a regex.")
    p_q.add_argument("--limit", type=int, default=50, help="Max results per kind (0 = unlimited).")
    p_q.add_argument("--json", action="store_true", help="Emit JSON output.")

    p_cr = sub.add_parser(
        "check-rust",
        help="Compare Rust consts and *_tuning_entries against tuning_evaluated.json.",
    )
    p_cr.add_argument("rust_path", type=Path, help="Rust .rs file or directory to audit.")
    p_cr.add_argument("--tol", type=float, default=DEFAULT_TOL, help=f"Numeric tolerance (default: {DEFAULT_TOL}).")
    p_cr.add_argument(
        "--all-consts",
        action="store_true",
        help="Also report uppercase numeric consts absent from the oracle.",
    )
    p_cr.add_argument("--json", action="store_true", help="Emit JSON output.")

    p_sp = sub.add_parser(
        "stage-pack",
        help="Print curated verified DST constant bundles for a roadmap stage.",
    )
    p_sp.add_argument("stage", choices=STAGES, help="Roadmap stage pack (v06..v10).")
    p_sp.add_argument(
        "--format",
        choices=("table", "json"),
        default="table",
        help="Output format (default: table).",
    )

    p_ps = sub.add_parser(
        "parity-summary",
        help="Summarize docs/ROADMAP.md checkboxes and vanilla_parity_checklist.json.",
    )
    p_ps.add_argument(
        "--roadmap",
        type=Path,
        default=None,
        help="Override ROADMAP.md path (default: <repo>/docs/ROADMAP.md).",
    )
    p_ps.add_argument("--json", action="store_true", help="Emit JSON output.")

    return parser


def main(argv: Sequence[str] | None = None) -> int:
    parser = _build_parser()
    args = parser.parse_args(argv)

    if args.self_test:
        return _run_self_tests()

    if not args.command:
        parser.print_help()
        return 2

    repo_root = args.repo.resolve()
    oracle_dir = (args.oracle_dir or (repo_root / ORACLE_REL_DIR)).resolve()

    try:
        if args.command == "query":
            data = run_query(
                oracle_dir=oracle_dir,
                pattern=args.pattern,
                kind=args.kind,
                use_regex=args.regex,
                limit=args.limit,
            )
            if args.json:
                print(json.dumps(data, indent=2, ensure_ascii=False))
            else:
                print(_format_query_text(data))
            return 0

        if args.command == "check-rust":
            data = run_check_rust(
                oracle_dir=oracle_dir,
                rust_path=args.rust_path,
                tol=args.tol,
                all_consts=args.all_consts,
                repo_root=repo_root,
            )
            if args.json:
                print(json.dumps(data, indent=2, ensure_ascii=False))
            else:
                print(_format_check_rust_text(data))
            return 1 if data["status"] == "DRIFT" else 0

        if args.command == "stage-pack":
            data = run_stage_pack(oracle_dir=oracle_dir, stage=args.stage)
            if args.format == "json":
                print(json.dumps(data, indent=2, ensure_ascii=False))
            else:
                print(_format_stage_pack_markdown(data))
            return 0

        if args.command == "parity-summary":
            roadmap_path = (args.roadmap or (repo_root / ROADMAP_REL_PATH)).resolve()
            data = run_parity_summary(oracle_dir=oracle_dir, roadmap_path=roadmap_path)
            if args.json:
                print(json.dumps(data, indent=2, ensure_ascii=False))
            else:
                print(_format_parity_summary_text(data))
            return 0

    except (FileNotFoundError, ValueError, re.error) as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 2

    parser.print_help()
    return 2


# ---------------------------------------------------------------------------
# Offline Self-Test Suite (--self-test)
# ---------------------------------------------------------------------------


def _write_mock_fixtures(root: Path) -> tuple[Path, Path]:
    oracle = root / ".cache" / "dst_oracle"
    oracle.mkdir(parents=True, exist_ok=True)
    docs = root / "docs"
    docs.mkdir(parents=True, exist_ok=True)

    tuning = {
        "source": "scripts/tuning.lua",
        "present": True,
        "evaluated_values": {
            "SEG_TIME": 30,
            "TOTAL_DAY_TIME": 480,
            "WILSON_HEALTH": 150,
            "WILSON_HUNGER_RATE": 75.0 / 480.0,
            "SPEAR_DAMAGE": 34.0,
            "ARMORWOOD": 315.0,
            "AUTUMN_LENGTH": 20,
            "DEERCLOPS_HEALTH": 4000,
            "LANTERN_LIGHTTIME": 468.0,
            "WX78_HEALTH": 100,
        },
    }
    (oracle / TUNING_FILE).write_text(json.dumps(tuning), encoding="utf-8")

    tiles = {
        "source": "scripts/constants.lua",
        "count": 4,
        "tiles": {"GRASS": 6, "FOREST": 7, "CAVE": 13, "ROAD": 2},
    }
    (oracle / TILES_FILE).write_text(json.dumps(tiles), encoding="utf-8")

    prefabs = {
        "prefab_file_count": 2,
        "unique_prefab_name_count": 3,
        "unique_component_count": 5,
        "prefab_names": ["spear", "spider", "spider_warrior"],
        "files": [
            {
                "file": "spear",
                "prefab_names": ["spear"],
                "add_tag_count": 3,
                "add_component_count": 6,
                "entity_add_count": 4,
            },
            {
                "file": "spider",
                "prefab_names": ["spider", "spider_warrior"],
                "add_tag_count": 7,
                "add_component_count": 12,
                "entity_add_count": 8,
            },
        ],
    }
    (oracle / PREFABS_FILE).write_text(json.dumps(prefabs), encoding="utf-8")

    checklist = {
        "schema_version": 1,
        "generated_utc": "2026-12-25T00:00:00+00:00",
        "policy": "mock policy",
        "reference_counts": {
            "world_tiles": 4,
            "tuning_static_constants": 10,
            "tuning_dynamic_entries": 2,
            "prefab_files": 2,
            "unique_components": 5,
        },
        "subsystems": [
            {"subsystem": "worldgen", "status": "unverified", "rust_test": None, "oracle_ref": None},
            {"subsystem": "combat_and_health", "status": "verified", "rust_test": "test_combat", "oracle_ref": "SPEAR_DAMAGE"},
        ],
    }
    (oracle / CHECKLIST_FILE).write_text(json.dumps(checklist), encoding="utf-8")

    roadmap = docs / "ROADMAP.md"
    roadmap.write_text(
        "\n".join(
            [
                "# Mock Roadmap",
                "- [x] **Stage 0 (`v0.4`) — Done**",
                "    - [x] N0 ok",
                "    - [x] N1 ok",
                "- [ ] **Stage 2 (`v0.6`) — WIP**",
                "    - [x] spec done",
                "    - [ ] e2e pending",
            ]
        ),
        encoding="utf-8",
    )
    return oracle, roadmap


class OracleParityHubTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        self.oracle, self.roadmap = _write_mock_fixtures(self.root)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def _capture_cli(self, argv: list[str]) -> tuple[int, str]:
        buf = io.StringIO()
        with redirect_stdout(buf):
            code = main(argv)
        return code, buf.getvalue()

    def test_query_substring_regex_and_kinds(self) -> None:
        code, out = self._capture_cli(["--oracle-dir", str(self.oracle), "query", "sp", "--json"])
        self.assertEqual(code, 0)
        data = json.loads(out)
        self.assertEqual(data["counts"]["tuning"], 1)  # SPEAR_DAMAGE
        self.assertEqual(data["counts"]["tiles"], 0)
        self.assertEqual(data["counts"]["prefabs"], 3)

        code_r, out_r = self._capture_cli(
            ["--oracle-dir", str(self.oracle), "query", r"^spider(_|$)", "--kind", "prefabs", "--regex", "--json"]
        )
        self.assertEqual(code_r, 0)
        self.assertEqual(json.loads(out_r)["counts"]["prefabs"], 2)

        code_t, out_t = self._capture_cli(
            ["--oracle-dir", str(self.oracle), "query", "cave", "--kind", "tiles", "--json"]
        )
        self.assertEqual(code_t, 0)
        self.assertEqual(json.loads(out_t)["tiles"][0]["id"], 13)

        code_lim, out_lim = self._capture_cli(
            ["--oracle-dir", str(self.oracle), "query", "e", "--kind", "tuning", "--limit", "2", "--json"]
        )
        self.assertEqual(code_lim, 0)
        dlim = json.loads(out_lim)
        self.assertEqual(len(dlim["tuning"]), 2)
        self.assertTrue(dlim["truncated"]["tuning"])

        # Bad regex returns non-zero exit code 2
        self.assertEqual(
            main(["--oracle-dir", str(self.oracle), "query", "[unclosed", "--regex"]),
            2,
        )

    def test_check_rust_clean_match_and_derived_exprs(self) -> None:
        rs = self.root / "crates" / "sim" / "src" / "clean.rs"
        rs.parent.mkdir(parents=True)
        rs.write_text(
            "\n".join(
                [
                    "// const WILSON_HEALTH: f32 = 999.0;",
                    "/* const SPEAR_DAMAGE: f32 = 1.0; */",
                    "pub const SEG_TIME: f32 = 30.0_f32;",
                    "pub const TOTAL_DAY_TIME: f32 = SEG_TIME * 16.0;",
                    "pub const WILSON_HEALTH: f32 = 150.0;",
                    "pub const WILSON_HUNGER_RATE: f32 = 75.0 / 480.0;",
                    "pub const DEERCLOPS_HEALTH: u32 = 4_000;",
                    "pub fn v06_tuning_entries() -> [(&'static str, f64); 3] {",
                    "    [",
                    '        ("SEG_TIME", f64::from(SEG_TIME)),',
                    '        ("TOTAL_DAY_TIME", f64::from(TOTAL_DAY_TIME)),',
                    '        ("WILSON_HUNGER_RATE", WILSON_HUNGER_RATE as f64),',
                    "    ]",
                    "}",
                ]
            ),
            encoding="utf-8",
        )
        code, out = self._capture_cli(
            ["--repo", str(self.root), "--oracle-dir", str(self.oracle), "check-rust", str(rs.parent), "--json"]
        )
        self.assertEqual(code, 0)
        data = json.loads(out)
        self.assertEqual(data["status"], "OK")
        self.assertEqual(data["counts"]["mismatched"], 0)
        self.assertEqual(data["counts"]["missing_in_oracle"], 0)
        self.assertEqual(data["counts"]["matched"], 8)  # 5 consts + 3 entries

    def test_check_rust_detects_mismatch_missing_and_unparseable(self) -> None:
        rs = self.root / "drift.rs"
        rs.write_text(
            "\n".join(
                [
                    "pub const WILSON_HEALTH: f32 = 151.0;",
                    "pub const CUSTOM_RADIUS: f32 = 12.0;",
                    "pub const SPEAR_DAMAGE: f32 = external_fn();",
                    "pub fn v07_tuning_entries() -> [(&'static str, f64); 2] {",
                    "    [",
                    '        ("WILSON_HEALTH", f64::from(WILSON_HEALTH)),',
                    '        ("BOGUS_ORACLE_KEY", 42.0),',
                    "    ]",
                    "}",
                ]
            ),
            encoding="utf-8",
        )
        code, out = self._capture_cli(
            ["--repo", str(self.root), "--oracle-dir", str(self.oracle), "check-rust", str(rs), "--json"]
        )
        self.assertEqual(code, 1)
        data = json.loads(out)
        self.assertEqual(data["status"], "DRIFT")
        self.assertEqual(data["counts"]["mismatched"], 2)
        self.assertEqual(data["counts"]["missing_in_oracle"], 1)
        self.assertEqual(data["counts"]["unparseable"], 1)
        self.assertTrue(data["mismatched"][0]["location"].endswith(":6") or data["mismatched"][0]["location"].endswith(":1"))
        self.assertEqual(data["missing_in_oracle"][0]["key"], "BOGUS_ORACLE_KEY")
        self.assertTrue(data["missing_in_oracle"][0]["location"].endswith(":7"))

        # --all-consts also flags CUSTOM_RADIUS
        _, out_all = self._capture_cli(
            ["--repo", str(self.root), "--oracle-dir", str(self.oracle), "check-rust", str(rs), "--all-consts", "--json"]
        )
        missing_keys = {m["key"] for m in json.loads(out_all)["missing_in_oracle"]}
        self.assertIn("CUSTOM_RADIUS", missing_keys)

    def test_stage_pack_table_and_json(self) -> None:
        code_j, out_j = self._capture_cli(
            ["--oracle-dir", str(self.oracle), "stage-pack", "v06", "--format", "json"]
        )
        self.assertEqual(code_j, 0)
        data = json.loads(out_j)
        self.assertEqual(data["stage"], "v06")
        self.assertEqual(data["tuning"]["SPEAR_DAMAGE"], 34.0)
        self.assertIn("SPIDER_HEALTH", data["missing"]["tuning"])

        code_m, out_m = self._capture_cli(
            ["--oracle-dir", str(self.oracle), "stage-pack", "v08", "--format", "table"]
        )
        self.assertEqual(code_m, 0)
        self.assertIn("DEERCLOPS_HEALTH", out_m)
        self.assertIn("4000", out_m)
        self.assertIn("Missing in Oracle", out_m)

    def test_parity_summary_mock(self) -> None:
        code, out = self._capture_cli(
            [
                "--oracle-dir",
                str(self.oracle),
                "parity-summary",
                "--roadmap",
                str(self.roadmap),
                "--json",
            ]
        )
        self.assertEqual(code, 0)
        data = json.loads(out)
        self.assertEqual(data["roadmap"]["total"], 6)
        self.assertEqual(data["roadmap"]["checked"], 4)
        self.assertEqual(data["roadmap"]["unchecked"], 2)
        self.assertEqual(data["checklist"]["subsystem_total"], 2)
        self.assertEqual(data["checklist"]["status_counts"]["verified"], 1)
        self.assertEqual(data["checklist"]["status_counts"]["unverified"], 1)


class RealOracleIntegrationTests(unittest.TestCase):
    @unittest.skipUnless(
        (DEFAULT_REPO_ROOT / ORACLE_REL_DIR / TUNING_FILE).is_file(),
        "Real .cache/dst_oracle/ not present",
    )
    def test_real_stage_packs_have_zero_missing_keys(self) -> None:
        oracle_dir = DEFAULT_REPO_ROOT / ORACLE_REL_DIR
        for st in STAGES:
            pack = run_stage_pack(oracle_dir, st)
            self.assertEqual(pack["missing"]["tuning"], [], f"{st} missing tuning: {pack['missing']['tuning']}")
            self.assertEqual(pack["missing"]["tiles"], [], f"{st} missing tiles: {pack['missing']['tiles']}")
            self.assertEqual(pack["missing"]["prefabs"], [], f"{st} missing prefabs: {pack['missing']['prefabs']}")

    @unittest.skipUnless(
        (DEFAULT_REPO_ROOT / ORACLE_REL_DIR / TUNING_FILE).is_file(),
        "Real .cache/dst_oracle/ not present",
    )
    def test_real_query_and_parity_summary(self) -> None:
        oracle_dir = DEFAULT_REPO_ROOT / ORACLE_REL_DIR
        q = run_query(oracle_dir, "WILSON_HEALTH", kind="tuning")
        self.assertEqual(q["counts"]["tuning"], 1)
        self.assertEqual(q["tuning"][0]["value"], 150.0)

        ps = run_parity_summary(oracle_dir, DEFAULT_REPO_ROOT / ROADMAP_REL_PATH)
        self.assertGreater(ps["checklist"]["live_oracle_counts"]["tuning_evaluated"], 4000)
        self.assertEqual(ps["checklist"]["subsystem_total"], 15)


def _run_self_tests() -> int:
    suite = unittest.TestSuite()
    loader = unittest.TestLoader()
    suite.addTests(loader.loadTestsFromTestCase(OracleParityHubTests))
    suite.addTests(loader.loadTestsFromTestCase(RealOracleIntegrationTests))
    runner = unittest.TextTestRunner(verbosity=2)
    result = runner.run(suite)
    return 0 if result.wasSuccessful() else 1


if __name__ == "__main__":
    raise SystemExit(main())
