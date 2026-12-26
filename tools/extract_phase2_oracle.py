#!/usr/bin/env python3
"""Phase 2 offline vanilla DST metadata extractor (Python 3.12 stdlib only).

Reads the user's locally installed Steam DST data directory read-only and
extracts structured JSON metadata into gitignored `.cache/dst_oracle/`:
  - recipes_full.json
  - preparedfoods_full.json
  - characters_full.json
  - bosses_full.json
  - inventory_icons.json
  - fsb_banks.json

Never copies Klei binary assets or raw Lua sources into tracked git paths.
Zero runtime coupling with OpenDST Rust binaries.

License: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import ast
import json
import math
import os
import re
import struct
import sys
import tempfile
import xml.etree.ElementTree as ET
import zipfile
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

DEFAULT_DST_DATA_DIR = Path(r"D:\steam\steamapps\common\Don't Starve Together\data")
DEFAULT_OUT_DIR = Path(".cache/dst_oracle")

PLAYABLE_CHARACTERS: Tuple[str, ...] = (
    "wilson",
    "willow",
    "wolfgang",
    "wendy",
    "wx78",
    "wickerbottom",
    "woodie",
    "wes",
    "waxwell",
    "wathgrithr",
    "webber",
    "winona",
    "warly",
    "wortox",
    "wormwood",
    "wurt",
    "walter",
    "wanda",
)

MAJOR_BOSSES: Tuple[str, ...] = (
    "deerclops",
    "bearger",
    "dragonfly",
    "moose",
    "mossling",
    "antlion",
    "beequeen",
    "minotaur",
    "klaus",
    "toadstool",
    "malbatross",
    "stalker_atrium",
    "alterguardian_phase1",
    "alterguardian_phase2",
    "alterguardian_phase3",
)

# FSB5 FMOD_SOUND_FORMAT mode ids
FSB5_CODEC_NAMES: Dict[int, str] = {
    0: "NONE",
    1: "PCM8",
    2: "PCM16",
    3: "PCM24",
    4: "PCM32",
    5: "PCMFLOAT",
    6: "GCADPCM",
    7: "IMAADPCM",
    8: "VAG",
    9: "HEVAG",
    10: "XMA",
    11: "MPEG",
    12: "CELT",
    13: "AT9",
    14: "XWMA",
    15: "VORBIS",
    16: "FADPCM",
}

LUA_TOKEN_COMMENT_RE = re.compile(
    r"(--\[(=*)\[[\s\S]*?\]\2\])"
    r"|(--[^\n]*)"
    r"|(\"(?:\\.|[^\"\\])*\")"
    r"|('(?:\\.|[^'\\])*')"
)

IDENT_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")
NUM_RE = re.compile(r"^-?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?$")
BOOL_RE = re.compile(r"^(true|false)$")
STRING_LIT_RE = re.compile(r"""^(?:"((?:\\.|[^"\\])*)"|'((?:\\.|[^'\\])*)')$""")

SAFE_MATH_FUNCS: Dict[str, Any] = {
    "ceil": math.ceil,
    "floor": math.floor,
    "abs": abs,
    "min": min,
    "max": max,
    "sqrt": math.sqrt,
    "pow": pow,
    "round": round,
}


def utc_now_iso() -> str:
    return datetime.now(timezone.utc).isoformat()


def strip_lua_comments(src: str) -> str:
    def _repl(m: re.Match[str]) -> str:
        if m.group(1) or m.group(3):
            return "\n" * m.group(0).count("\n")
        return m.group(0)

    return LUA_TOKEN_COMMENT_RE.sub(_repl, src)


def extract_balanced(src: str, open_idx: int, open_ch: str, close_ch: str) -> Optional[Tuple[str, int]]:
    if open_idx < 0 or open_idx >= len(src) or src[open_idx] != open_ch:
        return None
    depth = 0
    in_str: Optional[str] = None
    i = open_idx
    n = len(src)
    while i < n:
        ch = src[i]
        if in_str is not None:
            if ch == "\\":
                i += 2
                continue
            if ch == in_str:
                in_str = None
            i += 1
            continue
        if ch in ("'", '"'):
            in_str = ch
            i += 1
            continue
        if ch == open_ch:
            depth += 1
        elif ch == close_ch:
            depth -= 1
            if depth == 0:
                return src[open_idx + 1 : i], i
        i += 1
    return None


def split_top_level(text: str, sep: str = ",") -> List[str]:
    parts: List[str] = []
    cur: List[str] = []
    depth_paren = 0
    depth_brace = 0
    depth_bracket = 0
    in_str: Optional[str] = None
    i = 0
    n = len(text)
    while i < n:
        ch = text[i]
        if in_str is not None:
            cur.append(ch)
            if ch == "\\":
                if i + 1 < n:
                    cur.append(text[i + 1])
                    i += 2
                    continue
            elif ch == in_str:
                in_str = None
            i += 1
            continue
        if ch in ("'", '"'):
            in_str = ch
            cur.append(ch)
            i += 1
            continue
        if ch == "(":
            depth_paren += 1
        elif ch == ")":
            depth_paren = max(0, depth_paren - 1)
        elif ch == "{":
            depth_brace += 1
        elif ch == "}":
            depth_brace = max(0, depth_brace - 1)
        elif ch == "[":
            depth_bracket += 1
        elif ch == "]":
            depth_bracket = max(0, depth_bracket - 1)
        elif ch == sep and depth_paren == 0 and depth_brace == 0 and depth_bracket == 0:
            part = "".join(cur).strip()
            if part:
                parts.append(part)
            cur = []
            i += 1
            continue
        cur.append(ch)
        i += 1
    tail = "".join(cur).strip()
    if tail:
        parts.append(tail)
    return parts


def parse_lua_string(expr: str) -> Optional[str]:
    m = STRING_LIT_RE.match(expr.strip())
    if not m:
        return None
    raw = m.group(1) if m.group(1) is not None else m.group(2)
    return raw.replace(r'\"', '"').replace(r"\'", "'").replace(r"\\", "\\")


def _safe_eval_ast(node: ast.AST, env: Dict[str, Any]) -> Any:
    if isinstance(node, ast.Expression):
        return _safe_eval_ast(node.body, env)
    if isinstance(node, ast.Constant):
        if isinstance(node.value, (int, float, bool)):
            return node.value
        raise ValueError("unsupported constant")
    if isinstance(node, ast.UnaryOp):
        val = _safe_eval_ast(node.operand, env)
        if not isinstance(val, (int, float)) or isinstance(val, bool):
            raise ValueError("non-numeric unary")
        if isinstance(node.op, ast.UAdd):
            return +val
        if isinstance(node.op, ast.USub):
            return -val
        raise ValueError("unsupported unary op")
    if isinstance(node, ast.BinOp):
        lhs = _safe_eval_ast(node.left, env)
        rhs = _safe_eval_ast(node.right, env)
        if not isinstance(lhs, (int, float)) or not isinstance(rhs, (int, float)):
            raise ValueError("non-numeric binop")
        if isinstance(node.op, ast.Add):
            return lhs + rhs
        if isinstance(node.op, ast.Sub):
            return lhs - rhs
        if isinstance(node.op, ast.Mult):
            return lhs * rhs
        if isinstance(node.op, ast.Div):
            return lhs / rhs
        if isinstance(node.op, ast.FloorDiv):
            return lhs // rhs
        if isinstance(node.op, ast.Mod):
            return lhs % rhs
        if isinstance(node.op, ast.Pow):
            if abs(rhs) > 64:
                raise ValueError("exponent too large")
            return lhs**rhs
        raise ValueError("unsupported binop")
    if isinstance(node, ast.Name):
        if node.id in env:
            return env[node.id]
        raise KeyError(node.id)
    if isinstance(node, ast.Attribute):
        if isinstance(node.value, ast.Name):
            key = f"{node.value.id}.{node.attr}"
            if key in env:
                return env[key]
            if node.value.id == "math" and node.attr in SAFE_MATH_FUNCS:
                return SAFE_MATH_FUNCS[node.attr]
        raise KeyError("attribute")
    if isinstance(node, ast.Subscript):
        base = _safe_eval_ast(node.value, env)
        idx = _safe_eval_ast(node.slice, env)
        if isinstance(base, dict) and idx in base:
            return base[idx]
        if isinstance(base, list) and isinstance(idx, int):
            if 1 <= idx <= len(base):
                return base[idx - 1]
        raise KeyError("subscript")
    if isinstance(node, ast.Call):
        fn = _safe_eval_ast(node.func, env)
        if not callable(fn):
            raise ValueError("not callable")
        args = [_safe_eval_ast(a, env) for a in node.args]
        return fn(*args)
    raise ValueError(f"unsupported ast node {type(node).__name__}")


def eval_lua_expr(expr: str, env: Dict[str, Any]) -> Optional[Any]:
    s = expr.strip()
    if not s or len(s) > 256:
        return None
    if BOOL_RE.match(s):
        return s == "true"
    if s == "nil":
        return None
    str_val = parse_lua_string(s)
    if str_val is not None:
        return str_val
    if NUM_RE.match(s):
        try:
            v = float(s)
            return int(v) if v.is_integer() and "." not in s and "e" not in s.lower() else v
        except ValueError:
            return None
    # Translate simple Lua table literal of numbers { [0] = 1, 2, 3 } or { a, b, c }
    if s.startswith("{") and s.endswith("}"):
        inner = s[1:-1].strip()
        items = split_top_level(inner, ",")
        d: Dict[int, Any] = {}
        is_array = True
        seq_idx = 1
        for item in items:
            m = re.match(r"^\[\s*(-?\d+)\s*\]\s*=\s*(.+)$", item)
            if m:
                is_array = False
                k = int(m.group(1))
                v = eval_lua_expr(m.group(2), env)
                if v is None:
                    return None
                d[k] = v
            else:
                v = eval_lua_expr(item, env)
                if v is None:
                    return None
                d[seq_idx] = v
                seq_idx += 1
        return [d[i] for i in range(1, seq_idx)] if is_array else d
    if "function" in s or " and " in s or " or " in s or ".." in s:
        return None
    py_expr = s.replace("math.huge", "1e9")
    try:
        tree = ast.parse(py_expr, mode="eval")
        val = _safe_eval_ast(tree, env)
        if isinstance(val, float) and math.isnan(val):
            return None
        return val
    except Exception:
        return None


def parse_lua_table_kv(body: str) -> List[Tuple[str, str]]:
    out: List[Tuple[str, str]] = []
    for entry in split_top_level(body, ","):
        # Find top-level '=' not inside parens/braces/brackets/strings
        in_str: Optional[str] = None
        dp = db = dk = 0
        eq_idx = -1
        i = 0
        n = len(entry)
        while i < n:
            ch = entry[i]
            if in_str is not None:
                if ch == "\\":
                    i += 2
                    continue
                if ch == in_str:
                    in_str = None
                i += 1
                continue
            if ch in ("'", '"'):
                in_str = ch
            elif ch == "(":
                dp += 1
            elif ch == ")":
                dp = max(0, dp - 1)
            elif ch == "{":
                db += 1
            elif ch == "}":
                db = max(0, db - 1)
            elif ch == "[":
                dk += 1
            elif ch == "]":
                dk = max(0, dk - 1)
            elif ch == "=" and dp == 0 and db == 0 and dk == 0:
                if i + 1 < n and entry[i + 1] == "=":
                    i += 2
                    continue
                if i > 0 and entry[i - 1] in ("~", "<", ">", "="):
                    i += 1
                    continue
                eq_idx = i
                break
            i += 1
        if eq_idx <= 0:
            continue
        k = entry[:eq_idx].strip()
        v = entry[eq_idx + 1 :].strip()
        if IDENT_RE.match(k):
            out.append((k, v))
    return out


def parse_tuning(tuning_src: str) -> Tuple[Dict[str, Any], Dict[str, str]]:
    clean = strip_lua_comments(tuning_src)
    env: Dict[str, Any] = {}
    # Pass 1: local scalars (multi-pass handles dependent local definitions)
    local_defs: List[Tuple[str, str]] = []
    for line in clean.splitlines():
        m = re.match(r"^\s*local\s+([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.+?)\s*;?\s*$", line)
        if m:
            local_defs.append((m.group(1), m.group(2)))
    for _ in range(4):
        progressed = False
        for name, expr in local_defs:
            if name in env:
                continue
            val = eval_lua_expr(expr, env)
            if val is not None:
                env[name] = val
                progressed = True
        if not progressed:
            break

    # Extract largest TUNING = { ... } table (skips empty `TUNING = {}` forward-init)
    best_body: Optional[str] = None
    for m_head in re.finditer(r"\bTUNING\s*=\s*\{", clean):
        res = extract_balanced(clean, m_head.end() - 1, "{", "}")
        if res is not None:
            body, _ = res
            if best_body is None or len(body) > len(best_body):
                best_body = body
    raw_entries: Dict[str, str] = {}
    if best_body:
        for k, v in parse_lua_table_kv(best_body):
            raw_entries[k] = v

    # Also capture top-level TUNING.FOO = expr assignments outside the table
    for m in re.finditer(r"^\s*TUNING\.([A-Za-z_][A-Za-z0-9_]*)\s*=\s*([^\n;]+)", clean, re.M):
        raw_entries.setdefault(m.group(1), m.group(2).strip().rstrip(","))

    # Iterative evaluation (multi-pass resolves forward/cross references)
    tuning_vals: Dict[str, Any] = {}
    eval_env = dict(env)
    for _ in range(5):
        progressed = False
        for k, expr in raw_entries.items():
            if k in tuning_vals:
                continue
            val = eval_lua_expr(expr, eval_env)
            if val is not None:
                tuning_vals[k] = val
                eval_env[k] = val
                eval_env[f"TUNING.{k}"] = val
                progressed = True
        if not progressed:
            break

    return tuning_vals, raw_entries


def _parse_ingredients(ing_expr: str, eval_env: Dict[str, Any]) -> List[Dict[str, Any]]:
    s = ing_expr.strip()
    if not (s.startswith("{") and s.endswith("}")):
        return []
    inner = s[1:-1].strip()
    out: List[Dict[str, Any]] = []
    for item in split_top_level(inner, ","):
        m = re.match(r"Ingredient\s*\(", item)
        if not m:
            continue
        res = extract_balanced(item, m.end() - 1, "(", ")")
        if res is None:
            continue
        args = split_top_level(res[0], ",")
        if len(args) < 2:
            continue
        itype = parse_lua_string(args[0]) or args[0].strip()
        amt_expr = args[1].strip()
        amt = eval_lua_expr(amt_expr, eval_env)
        entry: Dict[str, Any] = {"type": itype}
        if isinstance(amt, (int, float)) and not isinstance(amt, bool):
            entry["amount"] = amt
        else:
            entry["amount"] = None
            entry["amount_expr"] = amt_expr
        out.append(entry)
    return out


def _parse_string_list(expr: str) -> List[str]:
    s = expr.strip()
    if not (s.startswith("{") and s.endswith("}")):
        sv = parse_lua_string(s)
        return [sv] if sv else ([s] if s else [])
    inner = s[1:-1].strip()
    out: List[str] = []
    for item in split_top_level(inner, ","):
        sv = parse_lua_string(item)
        out.append(sv if sv is not None else item.strip())
    return out


def extract_recipes(zf: zipfile.ZipFile, tuning_vals: Dict[str, Any]) -> Dict[str, Any]:
    src = strip_lua_comments(zf.read("scripts/recipes.lua").decode("utf-8", "replace"))
    eval_env: Dict[str, Any] = {f"TUNING.{k}": v for k, v in tuning_vals.items()}
    eval_env.update(tuning_vals)

    recipes: List[Dict[str, Any]] = []
    for m in re.finditer(r"^(Recipe2|Recipe)\s*\(", src, re.M):
        fn_name = m.group(1)
        res = extract_balanced(src, m.end() - 1, "(", ")")
        if res is None:
            continue
        args_str, _ = res
        args = split_top_level(args_str, ",")
        if len(args) < 3:
            continue
        rname = parse_lua_string(args[0])
        if not rname:
            continue
        ingredients = _parse_ingredients(args[1], eval_env)

        record: Dict[str, Any] = {
            "name": rname,
            "source_fn": fn_name,
            "ingredients": ingredients,
            "tech": None,
            "builder_tag": None,
            "nounlock": False,
            "numtogive": 1,
            "placer": None,
            "min_spacing": None,
            "station_tag": None,
            "filters": [],
        }

        if fn_name == "Recipe2":
            record["tech"] = args[2].strip()
            if len(args) >= 4:
                cfg_s = args[3].strip()
                if cfg_s.startswith("{") and cfg_s.endswith("}"):
                    for k, v in parse_lua_table_kv(cfg_s[1:-1]):
                        if k == "builder_tag":
                            record["builder_tag"] = parse_lua_string(v) or v
                        elif k == "nounlock":
                            record["nounlock"] = v.strip() == "true"
                        elif k == "numtogive":
                            nv = eval_lua_expr(v, eval_env)
                            record["numtogive"] = nv if isinstance(nv, (int, float)) else v
                        elif k == "placer":
                            record["placer"] = parse_lua_string(v) or v
                        elif k == "min_spacing":
                            nv = eval_lua_expr(v, eval_env)
                            record["min_spacing"] = nv if isinstance(nv, (int, float)) else v
                        elif k == "station_tag":
                            record["station_tag"] = parse_lua_string(v) or v
                        elif k == "image":
                            record["image"] = parse_lua_string(v) or v
                        elif k == "atlas":
                            record["atlas"] = parse_lua_string(v) or v
                        elif k == "product":
                            record["product"] = parse_lua_string(v) or v
            if len(args) >= 5:
                record["filters"] = _parse_string_list(args[4])
        else:
            # Legacy Recipe(name, ingredients, tab, level, placer, min_spacing, nounlock, numtogive, builder_tag, atlas, image)
            record["tech"] = args[3].strip() if len(args) >= 4 else None
            if len(args) >= 3 and args[2].strip() != "nil":
                record["filters"] = [args[2].strip()]
            if len(args) >= 5 and args[4].strip() != "nil":
                record["placer"] = parse_lua_string(args[4]) or args[4].strip()
            if len(args) >= 6 and args[5].strip() != "nil":
                nv = eval_lua_expr(args[5], eval_env)
                record["min_spacing"] = nv if isinstance(nv, (int, float)) else args[5].strip()
            if len(args) >= 7 and args[6].strip() == "true":
                record["nounlock"] = True
            if len(args) >= 8 and args[7].strip() != "nil":
                nv = eval_lua_expr(args[7], eval_env)
                if isinstance(nv, (int, float)):
                    record["numtogive"] = nv
            if len(args) >= 9 and args[8].strip() != "nil":
                record["builder_tag"] = parse_lua_string(args[8]) or args[8].strip()

        recipes.append(record)

    return {
        "schema_version": 1,
        "generated_at": utc_now_iso(),
        "source": "scripts/recipes.lua",
        "count": len(recipes),
        "recipes": recipes,
    }


def _parse_foods_file(src: str, source_name: str, eval_env: Dict[str, Any]) -> List[Dict[str, Any]]:
    clean = strip_lua_comments(src)
    m = re.search(r"\blocal\s+(?:foods|items)\s*=\s*\{", clean)
    if not m:
        return []
    res = extract_balanced(clean, m.end() - 1, "{", "}")
    if res is None:
        return []
    body, _ = res

    foods: List[Dict[str, Any]] = []
    for food_name, entry_expr in parse_lua_table_kv(body):
        entry_expr = entry_expr.strip()
        if not (entry_expr.startswith("{") and entry_expr.endswith("}")):
            continue
        fields = dict(parse_lua_table_kv(entry_expr[1:-1]))

        def _num_field(key: str) -> Optional[Any]:
            raw = fields.get(key)
            if raw is None:
                return None
            val = eval_lua_expr(raw, eval_env)
            return round(val, 4) if isinstance(val, float) else val

        foodtype_raw = fields.get("foodtype", "").strip()
        foodtype = foodtype_raw.split(".")[-1] if foodtype_raw else None

        test_hint: Optional[str] = None
        if "test" in fields:
            t_raw = fields["test"]
            mt = re.search(r"\breturn\s+(.+?)\s+end\s*$", t_raw, re.S)
            if mt:
                test_hint = re.sub(r"\s+", " ", mt.group(1)).strip()
            else:
                test_hint = re.sub(r"\s+", " ", t_raw).strip()[:240]

        tags: List[str] = []
        if "tags" in fields:
            tags = _parse_string_list(fields["tags"])

        rec: Dict[str, Any] = {
            "name": food_name,
            "source": source_name,
            "hunger": _num_field("hunger"),
            "health": _num_field("health"),
            "sanity": _num_field("sanity"),
            "perishtime": _num_field("perishtime"),
            "cooktime": _num_field("cooktime"),
            "priority": _num_field("priority"),
            "weight": _num_field("weight"),
            "foodtype": foodtype,
            "tags": tags,
            "test_expr_hint": test_hint,
        }
        for opt_key in ("temperature", "temperatureduration"):
            v = _num_field(opt_key)
            if v is not None:
                rec[opt_key] = v
        foods.append(rec)
    return foods


def extract_preparedfoods(zf: zipfile.ZipFile, tuning_vals: Dict[str, Any]) -> Dict[str, Any]:
    eval_env: Dict[str, Any] = {f"TUNING.{k}": v for k, v in tuning_vals.items()}
    eval_env.update(tuning_vals)

    all_foods: List[Dict[str, Any]] = []
    sources = [
        "scripts/preparedfoods.lua",
        "scripts/preparedfoods_warly.lua",
        "scripts/preparednonfoods.lua",
    ]
    present_sources: List[str] = []
    names = set(zf.namelist())
    for sp in sources:
        if sp in names:
            present_sources.append(sp)
            src = zf.read(sp).decode("utf-8", "replace")
            all_foods.extend(_parse_foods_file(src, sp, eval_env))

    return {
        "schema_version": 1,
        "generated_at": utc_now_iso(),
        "sources": present_sources,
        "count": len(all_foods),
        "foods": all_foods,
    }


def _extract_numeric_from_expr(expr: str, eval_env: Dict[str, Any]) -> Optional[float]:
    v = eval_lua_expr(expr, eval_env)
    if isinstance(v, (int, float)) and not isinstance(v, bool):
        return float(v)
    return None


def extract_characters(zf: zipfile.ZipFile, tuning_vals: Dict[str, Any]) -> Dict[str, Any]:
    eval_env: Dict[str, Any] = {f"TUNING.{k}": v for k, v in tuning_vals.items()}
    eval_env.update(tuning_vals)

    base_health = float(tuning_vals.get("WILSON_HEALTH", 150))
    base_hunger = float(tuning_vals.get("WILSON_HUNGER", 150))
    base_sanity = float(tuning_vals.get("WILSON_SANITY", 200))
    base_hunger_rate = float(tuning_vals.get("WILSON_HUNGER_RATE", 0.15625))
    base_walk_speed = float(tuning_vals.get("WILSON_WALK_SPEED", 4))
    base_run_speed = float(tuning_vals.get("WILSON_RUN_SPEED", 6))
    base_damage = float(tuning_vals.get("UNARMED_DAMAGE", 10))

    characters: Dict[str, Dict[str, Any]] = {}
    names = set(zf.namelist())
    for ch in PLAYABLE_CHARACTERS:
        prefix = ch.upper()
        p_path = f"scripts/prefabs/{ch}.lua"
        prefab_src = strip_lua_comments(zf.read(p_path).decode("utf-8", "replace")) if p_path in names else ""

        def _first_match(pat: str) -> Optional[str]:
            m = re.search(pat, prefab_src)
            return m.group(1).strip() if m else None

        # Health
        health = tuning_vals.get(f"{prefix}_HEALTH")
        if health is None and ch == "wolfgang":
            health = tuning_vals.get("WOLFGANG_HEALTH_NORMAL")
        if health is None and ch == "wanda":
            health = tuning_vals.get("WANDA_OLDAGER")
        if health is None:
            mh = _first_match(r"SetMaxHealth\s*\(([^)]+)\)")
            if mh:
                health = _extract_numeric_from_expr(mh, eval_env)
        if health is None:
            health = base_health

        # Hunger
        hunger = tuning_vals.get(f"{prefix}_HUNGER")
        if hunger is None:
            mh = _first_match(r"SetMax\s*\(([^)]*HUNGER[^)]*)\)")
            if mh:
                hunger = _extract_numeric_from_expr(mh, eval_env)
        if hunger is None:
            hunger = base_hunger

        # Sanity
        sanity = tuning_vals.get(f"{prefix}_SANITY")
        if sanity is None:
            ms = _first_match(r"SetMax\s*\(([^)]*SANITY[^)]*)\)")
            if ms:
                sanity = _extract_numeric_from_expr(ms, eval_env)
        if sanity is None:
            sanity = base_sanity

        # Damage multiplier
        damage_mult = tuning_vals.get(f"{prefix}_DAMAGE_MULT")
        if damage_mult is None:
            dm_expr = _first_match(r"damagemultiplier\s*=\s*([^\n;]+)")
            if dm_expr:
                damage_mult = _extract_numeric_from_expr(dm_expr, eval_env)
        if damage_mult is None:
            damage_mult = 1.0

        # Hunger rate
        hunger_rate = base_hunger_rate
        hr_expr = _first_match(r"hungerrate\s*=\s*([^\n;]+)")
        if hr_expr:
            val = _extract_numeric_from_expr(hr_expr, eval_env)
            if val is not None:
                hunger_rate = val

        # Collect notable tuning constants for this character
        extra: Dict[str, Any] = {}
        for k, v in sorted(tuning_vals.items()):
            if k.startswith(prefix + "_") and isinstance(v, (int, float, bool)):
                if any(
                    tok in k
                    for tok in (
                        "HEALTH",
                        "HUNGER",
                        "SANITY",
                        "DAMAGE",
                        "SPEED",
                        "OLDAGER",
                        "TEMP",
                        "MOISTURE",
                        "INSUL",
                        "FIRE",
                    )
                ):
                    extra[k] = round(v, 5) if isinstance(v, float) else v

        characters[ch] = {
            "id": ch,
            "prefab": p_path if p_path in names else None,
            "health": round(float(health), 4),
            "hunger": round(float(hunger), 4),
            "sanity": round(float(sanity), 4),
            "hunger_rate": round(float(hunger_rate), 6),
            "damage_mult": round(float(damage_mult), 4),
            "base_unarmed_damage": round(base_damage, 4),
            "walk_speed": round(base_walk_speed, 4),
            "run_speed": round(base_run_speed, 4),
            "extra_tuning": extra,
        }

    return {
        "schema_version": 1,
        "generated_at": utc_now_iso(),
        "sources": ["scripts/tuning.lua", "scripts/prefabs/{character}.lua"],
        "count": len(characters),
        "characters": characters,
    }


def extract_bosses(zf: zipfile.ZipFile, tuning_vals: Dict[str, Any]) -> Dict[str, Any]:
    eval_env: Dict[str, Any] = {f"TUNING.{k}": v for k, v in tuning_vals.items()}
    eval_env.update(tuning_vals)
    names = set(zf.namelist())

    # Special prefab filename mapping
    prefab_map = {
        "stalker_atrium": "scripts/prefabs/stalker.lua",
    }

    bosses: Dict[str, Dict[str, Any]] = {}
    for boss in MAJOR_BOSSES:
        p = boss.upper()
        p_path = prefab_map.get(boss, f"scripts/prefabs/{boss}.lua")
        prefab_src = strip_lua_comments(zf.read(p_path).decode("utf-8", "replace")) if p_path in names else ""

        def _pick(*keys: str) -> Optional[Any]:
            for k in keys:
                val = tuning_vals.get(k)
                if isinstance(val, (int, float)) and not isinstance(val, bool):
                    return val
                if isinstance(val, dict) and 0 in val and isinstance(val[0], (int, float)):
                    return val[0]
            return None

        def _prefab_num(pat: str) -> Optional[float]:
            m = re.search(pat, prefab_src)
            if not m:
                return None
            return _extract_numeric_from_expr(m.group(1), eval_env)

        health = _pick(f"{p}_HEALTH", f"{p}_MAXHEALTH")
        damage = _pick(
            f"{p}_DAMAGE",
            f"{p}_ROLLDAMAGE",
            f"{p}_DAMAGE_LVL",
            f"{p}_AOEDAMAGE",
        )
        attack_period = _pick(
            f"{p}_ATTACK_PERIOD",
            f"{p}_MAX_ATTACK_PERIOD",
            f"{p}_ATTACK_PERIOD_LVL",
        )
        walk_speed = _pick(
            f"{p}_WALK_SPEED",
            f"{p}_CALM_WALK_SPEED",
            f"{p}_SPEED",
            f"{p}_SPEED_LVL",
        )
        run_speed = _pick(
            f"{p}_RUN_SPEED",
            f"{p}_ANGRY_WALK_SPEED",
            f"{p}_FIRE_SPEED",
            f"{p}_SPEED",
        )
        attack_range = _pick(f"{p}_ATTACK_RANGE", f"{p}_CAST_RANGE")
        aggro_dist = _pick(f"{p}_AGGRO_DIST", f"{p}_TARGET_DIST")

        # Stalker Atrium shares damage/speed with base STALKER_*
        if boss == "stalker_atrium":
            if damage is None:
                damage = _pick("STALKER_DAMAGE")
            if walk_speed is None:
                walk_speed = _pick("STALKER_SPEED")
            if run_speed is None:
                run_speed = _pick("STALKER_SPEED")
            if attack_range is None:
                attack_range = _pick("STALKER_ATTACK_RANGE")

        # Fallback to prefab literal assignments
        if walk_speed is None:
            walk_speed = _prefab_num(r"locomotor\.walkspeed\s*=\s*([^\n;]+)")
        if run_speed is None:
            run_speed = _prefab_num(r"locomotor\.runspeed\s*=\s*([^\n;]+)") or walk_speed
        if damage is None:
            damage = _prefab_num(r"SetDefaultDamage\s*\(([^)]+)\)")
        if attack_period is None:
            attack_period = _prefab_num(r"SetAttackPeriod\s*\(([^)]+)\)")

        raw_keys: Dict[str, Any] = {}
        match_prefix = p + "_"
        for k, v in sorted(tuning_vals.items()):
            if k.startswith(match_prefix) and isinstance(v, (int, float, bool, dict, list)):
                if isinstance(v, float):
                    raw_keys[k] = round(v, 4)
                else:
                    raw_keys[k] = v

        def _r(x: Optional[Any]) -> Optional[Any]:
            return round(float(x), 4) if isinstance(x, (int, float)) else None

        bosses[boss] = {
            "id": boss,
            "prefab": p_path if p_path in names else None,
            "health": _r(health),
            "damage": _r(damage),
            "attack_period": _r(attack_period),
            "walk_speed": _r(walk_speed),
            "run_speed": _r(run_speed),
            "attack_range": _r(attack_range),
            "aggro_dist": _r(aggro_dist),
            "tuning_keys": raw_keys,
        }

    return {
        "schema_version": 1,
        "generated_at": utc_now_iso(),
        "sources": ["scripts/tuning.lua", "scripts/prefabs/{boss}.lua"],
        "count": len(bosses),
        "bosses": bosses,
    }


def _parse_atlas_xml(xml_bytes: bytes, source_label: str) -> Tuple[Optional[str], Dict[str, Dict[str, Any]]]:
    root = ET.fromstring(xml_bytes)
    tex_el = root.find("Texture")
    atlas_file = tex_el.attrib.get("filename") if tex_el is not None else None
    icons: Dict[str, Dict[str, Any]] = {}
    elements_el = root.find("Elements")
    if elements_el is None:
        return atlas_file, icons
    for el in elements_el.findall("Element"):
        name = el.attrib.get("name")
        if not name:
            continue
        try:
            u1 = float(el.attrib["u1"])
            u2 = float(el.attrib["u2"])
            v1 = float(el.attrib["v1"])
            v2 = float(el.attrib["v2"])
        except (KeyError, ValueError):
            continue
        icons[name] = {
            "atlas": atlas_file,
            "source_xml": source_label,
            "u1": u1,
            "u2": u2,
            "v1": v1,
            "v2": v2,
        }
    return atlas_file, icons


def extract_inventory_icons(dst_data_dir: Path) -> Dict[str, Any]:
    images_zip = dst_data_dir / "databundles" / "images.zip"
    target_xmls = (
        "images/inventoryimages.xml",
        "images/inventoryimages1.xml",
        "images/inventoryimages2.xml",
        "images/inventoryimages3.xml",
        "images/inventoryimages4.xml",
        "images/hud.xml",
        "images/hud2.xml",
    )

    atlases: List[Dict[str, Any]] = []
    icons: Dict[str, Dict[str, Any]] = {}

    if images_zip.is_file():
        with zipfile.ZipFile(images_zip, "r") as zf:
            available = set(zf.namelist())
            for xml_path in target_xmls:
                if xml_path not in available:
                    continue
                atlas_file, parsed = _parse_atlas_xml(zf.read(xml_path), xml_path)
                atlases.append({"xml": xml_path, "texture": atlas_file, "count": len(parsed)})
                for name, meta in parsed.items():
                    icons.setdefault(name, meta)

    # Also check loose XMLs in data/images if matching inventoryimages* or hud*.xml
    loose_dir = dst_data_dir / "images"
    if loose_dir.is_dir():
        for p in sorted(loose_dir.glob("*.xml")):
            if p.name.startswith("inventoryimages") or p.name in ("hud.xml", "hud2.xml"):
                atlas_file, parsed = _parse_atlas_xml(p.read_bytes(), f"images/{p.name}")
                atlases.append({"xml": f"images/{p.name}", "texture": atlas_file, "count": len(parsed)})
                for name, meta in parsed.items():
                    icons.setdefault(name, meta)

    cc_dir = loose_dir / "colour_cubes"
    colour_cubes = sorted(p.name for p in cc_dir.glob("*.tex")) if cc_dir.is_dir() else []

    return {
        "schema_version": 1,
        "generated_at": utc_now_iso(),
        "sources": [a["xml"] for a in atlases],
        "atlases": atlases,
        "count": len(icons),
        "colour_cubes_count": len(colour_cubes),
        "colour_cubes": colour_cubes,
        "icons": icons,
    }


def parse_fsb5_header(path: Path) -> Dict[str, Any]:
    file_size = path.stat().st_size
    entry: Dict[str, Any] = {
        "file": path.name,
        "file_size": file_size,
        "magic": None,
        "version": None,
        "num_samples": 0,
        "sample_headers_size": 0,
        "name_table_size": 0,
        "data_size": 0,
        "mode_id": None,
        "codec": "UNKNOWN",
        "sample_names": [],
    }
    if file_size < 28:
        return entry

    with path.open("rb") as f:
        hdr = f.read(64)
        magic = hdr[:4].decode("ascii", "replace")
        entry["magic"] = magic
        if magic != "FSB5":
            return entry
        ver, num_samples, shdr_sz, ntbl_sz, data_sz, mode_id = struct.unpack_from("<IIIIII", hdr, 4)
        entry["version"] = ver
        entry["num_samples"] = num_samples
        entry["sample_headers_size"] = shdr_sz
        entry["name_table_size"] = ntbl_sz
        entry["data_size"] = data_sz
        entry["mode_id"] = mode_id
        entry["codec"] = FSB5_CODEC_NAMES.get(mode_id, f"MODE_{mode_id}")

        hdr_sz = 60 if ver == 1 else 64
        if ntbl_sz > 0 and num_samples > 0 and hdr_sz + shdr_sz + ntbl_sz <= file_size:
            f.seek(hdr_sz + shdr_sz)
            ntbl = f.read(ntbl_sz)
            if len(ntbl) == ntbl_sz and ntbl_sz >= num_samples * 4:
                offs = struct.unpack_from(f"<{num_samples}I", ntbl, 0)
                names: List[str] = []
                for off in offs:
                    if off >= ntbl_sz:
                        continue
                    end = ntbl.find(b"\x00", off)
                    if end == -1:
                        end = ntbl_sz
                    names.append(ntbl[off:end].decode("utf-8", "replace"))
                entry["sample_names"] = names

    return entry


def extract_fsb_banks(dst_data_dir: Path) -> Dict[str, Any]:
    sound_dir = dst_data_dir / "sound"
    banks: List[Dict[str, Any]] = []
    total_samples = 0
    codec_counts: Dict[str, int] = {}
    if sound_dir.is_dir():
        for p in sorted(sound_dir.glob("*.fsb")):
            meta = parse_fsb5_header(p)
            banks.append(meta)
            total_samples += meta["num_samples"]
            c = meta["codec"]
            codec_counts[c] = codec_counts.get(c, 0) + 1

    return {
        "schema_version": 1,
        "generated_at": utc_now_iso(),
        "source_dir": "data/sound",
        "count": len(banks),
        "total_samples": total_samples,
        "codec_counts": codec_counts,
        "banks": banks,
    }


def atomic_write_json(path: Path, payload: Dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(prefix=path.stem + "_", suffix=".tmp", dir=str(path.parent))
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="\n") as f:
            json.dump(payload, f, ensure_ascii=False, indent=2)
            f.write("\n")
        os.replace(tmp_name, path)
    except Exception:
        if os.path.exists(tmp_name):
            os.unlink(tmp_name)
        raise


def parse_args(argv: Optional[Sequence[str]] = None) -> argparse.Namespace:
    ap = argparse.ArgumentParser(description="Extract Phase 2 offline DST oracle metadata.")
    ap.add_argument(
        "--dst-data-dir",
        type=Path,
        default=DEFAULT_DST_DATA_DIR,
        help="Path to local Steam DST data directory.",
    )
    ap.add_argument(
        "--out-dir",
        type=Path,
        default=DEFAULT_OUT_DIR,
        help="Output directory under gitignored cache.",
    )
    return ap.parse_args(argv)


def main(argv: Optional[Sequence[str]] = None) -> int:
    args = parse_args(argv)
    dst_data_dir: Path = args.dst_data_dir
    out_dir: Path = args.out_dir

    scripts_zip = dst_data_dir / "databundles" / "scripts.zip"
    if not scripts_zip.is_file():
        print(f"ERROR: scripts.zip not found at {scripts_zip}", file=sys.stderr)
        return 1

    with zipfile.ZipFile(scripts_zip, "r") as zf:
        tuning_src = zf.read("scripts/tuning.lua").decode("utf-8", "replace")
        tuning_vals, _ = parse_tuning(tuning_src)

        recipes_doc = extract_recipes(zf, tuning_vals)
        foods_doc = extract_preparedfoods(zf, tuning_vals)
        chars_doc = extract_characters(zf, tuning_vals)
        bosses_doc = extract_bosses(zf, tuning_vals)

    icons_doc = extract_inventory_icons(dst_data_dir)
    fsb_doc = extract_fsb_banks(dst_data_dir)

    outputs = [
        ("recipes_full.json", recipes_doc),
        ("preparedfoods_full.json", foods_doc),
        ("characters_full.json", chars_doc),
        ("bosses_full.json", bosses_doc),
        ("inventory_icons.json", icons_doc),
        ("fsb_banks.json", fsb_doc),
    ]
    for filename, doc in outputs:
        atomic_write_json(out_dir / filename, doc)

    print(
        json.dumps(
            {
                "status": "ok",
                "out_dir": str(out_dir),
                "tuning_evaluated": len(tuning_vals),
                "recipes": recipes_doc["count"],
                "preparedfoods": foods_doc["count"],
                "characters": chars_doc["count"],
                "bosses": bosses_doc["count"],
                "inventory_icons": icons_doc["count"],
                "colour_cubes": icons_doc["colour_cubes_count"],
                "fsb_banks": fsb_doc["count"],
                "fsb_total_samples": fsb_doc["total_samples"],
                "fsb_codecs": fsb_doc["codec_counts"],
            },
            indent=2,
        )
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
