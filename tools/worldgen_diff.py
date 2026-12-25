#!/usr/bin/env python3
"""
OpenDST M1 Worldgen Quality & Diff Verifier (Pure Python 3 stdlib).

Validates exported M1 worldgen reports/JSONs (`dnh_blueprint_v1` or generic
worldgen JSON) and Klei DST Lua save files against genuine Don't Starve
Together worldgen topology, biome diversity, landmark, and entity invariants.

Designed to catch degenerate toy worlds, random-noise confetti maps, and
fake circular/polygonal pie-chart Voronoi approximations, while optionally
comparing tile histograms and entity diversity against a real Steam DST save.
"""

from __future__ import annotations

import argparse
import base64
from collections import Counter, deque
import json
import math
import os
from pathlib import Path
import random
import re
import struct
import sys
import tempfile
from typing import Any, Dict, Iterable, List, Optional, Sequence, Set, Tuple

# Standard DST numeric tile IDs (used only as fallback when a JSON omits world_tile_map).
DEFAULT_TILE_ID_TO_NAME: Dict[int, str] = {
    0: "INVALID",
    1: "IMPASSABLE",
    2: "ROAD",
    3: "ROCKY",
    4: "DIRT",
    5: "SAVANNA",
    6: "GRASS",
    7: "FOREST",
    8: "MARSH",
    9: "WEB",
    10: "WOODFLOOR",
    11: "CARPET",
    12: "CHECKER",
    13: "CAVE",
    14: "FUNGUS",
    15: "SINKHOLE",
    16: "UNDERROCK",
    17: "MUD",
    18: "BRICK",
    19: "BRICK_GLOW",
    20: "TILES",
    21: "TILES_GLOW",
    22: "TRIM",
    23: "TRIM_GLOW",
    24: "FUNGUSRED",
    25: "FUNGUSGREEN",
    30: "DECIDUOUS",
    31: "DESERT_DIRT",
    32: "SCALE",
    42: "PEBBLEBEACH",
    43: "METEOR",
    44: "SHELLBEACH",
    45: "ARCHIVE",
    46: "FUNGUSMOON",
    200: "FAKE_GROUND",
    201: "OCEAN_COASTAL",
    202: "OCEAN_COASTAL_SHORE",
    203: "OCEAN_SWELL",
    204: "OCEAN_ROUGH",
    205: "OCEAN_BRINEPOOL",
    206: "OCEAN_BRINEPOOL_SHORE",
    207: "OCEAN_HAZARDOUS",
    208: "OCEAN_WATERLOG",
    257: "MONKEY_GROUND",
    258: "MONKEY_DOCK",
    260: "VENT",
    263: "MONKEY_DOCK",
    65535: "INVALID",
}

NON_LAND_TILE_NAMES: Set[str] = {"INVALID", "IMPASSABLE", "FAKE_GROUND"}
NON_LAND_TILE_IDS: Set[int] = {0, 1, 200, 65535}

FOREST_CORE_BIOMES: Set[str] = {
    "GRASS",
    "FOREST",
    "SAVANNA",
    "ROCKY",
    "MARSH",
    "DECIDUOUS",
    "DESERT_DIRT",
    "DIRT",
    "METEOR",
    "PEBBLEBEACH",
    "ROAD",
    "MONKEY_GROUND",
}

CAVE_CORE_BIOMES: Set[str] = {
    "CAVE",
    "FUNGUS",
    "FUNGUSRED",
    "FUNGUSGREEN",
    "FUNGUSMOON",
    "MUD",
    "SINKHOLE",
    "UNDERROCK",
    "ROCKY",
    "MARSH",
    "BRICK",
    "TILES",
    "TRIM",
    "VENT",
    "ARCHIVE",
}

KLEI_VRSN_HEADER = b"VRSN\x00\x01\x00\x00\x00"


class WorldData:
    """Normalized representation of a DST world map (from Lua save or JSON)."""

    def __init__(
        self,
        source: str,
        width: int,
        height: int,
        tiles: Sequence[int],
        tile_id_to_name: Dict[int, str],
        entity_counts: Counter,
        entity_coords: List[Tuple[float, float]],
        tile_scale: float = 4.0,
        seed: Optional[int] = None,
        world_name: str = "world",
        level_id: Optional[str] = None,
        vrsn_header_valid: Optional[bool] = None,
    ) -> None:
        self.source = source
        self.width = width
        self.height = height
        self.tiles = list(tiles)
        self.tile_id_to_name = dict(tile_id_to_name)
        self.entity_counts = Counter(entity_counts)
        self.entity_coords = list(entity_coords)
        self.tile_scale = tile_scale
        self.seed = seed
        self.world_name = world_name
        self.level_id = level_id
        self.vrsn_header_valid = vrsn_header_valid

    def tile_name(self, tid: int) -> str:
        return self.tile_id_to_name.get(tid, DEFAULT_TILE_ID_TO_NAME.get(tid, f"TILE_{tid}"))

    def is_ocean(self, tid: int) -> bool:
        return self.tile_name(tid).startswith("OCEAN_")

    def is_land(self, tid: int) -> bool:
        if tid in NON_LAND_TILE_IDS:
            return False
        name = self.tile_name(tid)
        if name in NON_LAND_TILE_NAMES or name.startswith("OCEAN_"):
            return False
        return True


def encode_vrsn_tiles_b64(width: int, height: int, tiles: Sequence[int]) -> str:
    if width <= 0 or height <= 0 or len(tiles) != width * height:
        raise ValueError(f"tile length {len(tiles)} does not match {width}x{height}")
    buf = bytearray(KLEI_VRSN_HEADER)
    buf.extend(struct.pack(f"<{len(tiles)}H", *tiles))
    return base64.b64encode(bytes(buf)).decode("ascii")


def decode_vrsn_tiles_b64(encoded: str, width: int, height: int) -> Tuple[List[int], bool]:
    raw = base64.b64decode(encoded.strip())
    count = width * height
    expected = count * 2
    if len(raw) == expected + 9 and raw[:4] == b"VRSN":
        tiles = list(struct.unpack_from(f"<{count}H", raw, 9))
        return tiles, (raw[:9] == KLEI_VRSN_HEADER or raw[:4] == b"VRSN")
    if len(raw) == expected:
        return list(struct.unpack(f"<{count}H", raw)), False
    if len(raw) > expected + 9 and raw[:4] == b"VRSN" and (len(raw) - 9) % count == 0:
        stride = (len(raw) - 9) // count
        tiles = [struct.unpack_from("<H", raw, 9 + i * stride)[0] for i in range(count)]
        return tiles, True
    raise ValueError(f"VRSN tile payload decoded to {len(raw)} bytes, expected {expected} or {expected + 9}")


def _extract_lua_table_body(text: str, key: str) -> Optional[str]:
    pattern = re.compile(rf'(?<![A-Za-z0-9_]){re.escape(key)}(?![A-Za-z0-9_])["\'\]]*\s*=\s*(?:function\s*\([^)]*\)\s*return\s*)?\{{')
    m = pattern.search(text)
    if not m:
        return None
    open_idx = m.end() - 1
    depth = 0
    quote: Optional[str] = None
    escaped = False
    for i in range(open_idx, len(text)):
        ch = text[i]
        if quote is not None:
            if escaped:
                escaped = False
            elif ch == "\\":
                escaped = True
            elif ch == quote:
                quote = None
            continue
        if ch in ('"', "'"):
            quote = ch
        elif ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                return text[open_idx + 1 : i]
    return None


def _parse_lua_entities(text: str) -> Tuple[Counter, List[Tuple[float, float]]]:
    counts: Counter = Counter()
    coords: List[Tuple[float, float]] = []

    # Primary format: Klei save tablefunctions["ents_<prefab>_fn"] = function() return { ... } end
    fn_pat = re.compile(
        r'tablefunctions\["ents_([A-Za-z0-9_]+)_fn"\]\s*=\s*function\s*\(\)\s*\n?\s*return\s*\{',
    )
    pos = 0
    found_fn = False
    while True:
        m = fn_pat.search(text, pos)
        if not m:
            break
        found_fn = True
        prefab = m.group(1)
        open_idx = m.end() - 1
        depth = 0
        quote: Optional[str] = None
        escaped = False
        close_idx = -1
        for i in range(open_idx, len(text)):
            ch = text[i]
            if quote is not None:
                if escaped:
                    escaped = False
                elif ch == "\\":
                    escaped = True
                elif ch == quote:
                    quote = None
                continue
            if ch in ('"', "'"):
                quote = ch
            elif ch == "{":
                depth += 1
            elif ch == "}":
                depth -= 1
                if depth == 0:
                    close_idx = i
                    break
        if close_idx < 0:
            break
        body = text[open_idx + 1 : close_idx]
        pos = close_idx + 1
        c, pts = _count_top_level_lua_entities(body)
        if c > 0:
            counts[prefab] += c
            coords.extend(pts)

    if not found_fn:
        # Fallback: inline ents_<prefab>_fn = { ... }
        for m in re.finditer(r'ents_([A-Za-z0-9_]+)_fn\s*=\s*\{', text):
            prefab = m.group(1)
            body = _extract_lua_table_body(text[m.start():], f"ents_{prefab}_fn")
            if body is not None:
                c, pts = _count_top_level_lua_entities(body)
                if c > 0:
                    counts[prefab] += c
                    coords.extend(pts)
    return counts, coords


_NUM_X_RE = re.compile(r'(?<![A-Za-z0-9_])x\s*=\s*(-?\d+(?:\.\d+)?)')
_NUM_Z_RE = re.compile(r'(?<![A-Za-z0-9_])z\s*=\s*(-?\d+(?:\.\d+)?)')


def _count_top_level_lua_entities(body: str) -> Tuple[int, List[Tuple[float, float]]]:
    """Count top-level `{...}` entity entries and extract top-level x,z coordinates."""
    pts: List[Tuple[float, float]] = []
    count = 0
    depth = 0
    quote: Optional[str] = None
    escaped = False
    entry_start = -1

    for i, ch in enumerate(body):
        if quote is not None:
            if escaped:
                escaped = False
            elif ch == "\\":
                escaped = True
            elif ch == quote:
                quote = None
            continue
        if ch in ('"', "'"):
            quote = ch
        elif ch == "{":
            if depth == 0:
                entry_start = i + 1
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0 and entry_start >= 0:
                count += 1
                chunk = body[entry_start:i]
                # Fast-path strip nested `{...}` when present so nested data.x/data.z aren't read.
                if "{" in chunk:
                    chunk = _strip_nested_braces(chunk)
                mx = _NUM_X_RE.search(chunk)
                mz = _NUM_Z_RE.search(chunk)
                if mx and mz:
                    pts.append((float(mx.group(1)), float(mz.group(1))))
                entry_start = -1

    if count == 0:
        # Handle single unnested entity table: {x=..., z=...}
        stripped = _strip_nested_braces(body) if "{" in body else body
        mx = _NUM_X_RE.search(stripped)
        mz = _NUM_Z_RE.search(stripped)
        if mx and mz:
            return 1, [(float(mx.group(1)), float(mz.group(1)))]
    return count, pts


def _strip_nested_braces(text: str) -> str:
    out: List[str] = []
    depth = 0
    quote: Optional[str] = None
    escaped = False
    for ch in text:
        if quote is not None:
            if escaped:
                escaped = False
            elif ch == "\\":
                escaped = True
            elif ch == quote:
                quote = None
            if depth == 0:
                out.append(ch)
            continue
        if ch in ('"', "'"):
            quote = ch
            if depth == 0:
                out.append(ch)
        elif ch == "{":
            depth += 1
        elif ch == "}":
            depth = max(0, depth - 1)
        elif depth == 0:
            out.append(ch)
    return "".join(out)


def load_lua_save(path: str, raw_bytes: bytes) -> WorldData:
    text = raw_bytes.decode("utf-8", errors="replace")
    map_body = _extract_lua_table_body(text, "map_fn") or text
    meta_body = _extract_lua_table_body(text, "meta_fn") or _extract_lua_table_body(text, "meta") or ""

    m_w = re.search(r'(?<![A-Za-z0-9_])width\s*=\s*(\d+)', map_body) or re.search(r'(?<![A-Za-z0-9_])width\s*=\s*(\d+)', text)
    m_h = re.search(r'(?<![A-Za-z0-9_])height\s*=\s*(\d+)', map_body) or re.search(r'(?<![A-Za-z0-9_])height\s*=\s*(\d+)', text)
    m_t = re.search(r'(?<![A-Za-z0-9_])tiles\s*=\s*"([A-Za-z0-9+/=\s]+)"', map_body) or re.search(
        r'(?<![A-Za-z0-9_])tiles\s*=\s*"([A-Za-z0-9+/=\s]+)"', text
    )
    if not (m_w and m_h and m_t):
        raise ValueError(f"{path}: missing width/height/tiles in Lua save")
    width, height = int(m_w.group(1)), int(m_h.group(1))
    tiles, vrsn_ok = decode_vrsn_tiles_b64(m_t.group(1), width, height)

    tile_id_to_name: Dict[int, str] = {}
    wtm_body = _extract_lua_table_body(map_body, "world_tile_map") or _extract_lua_table_body(text, "world_tile_map")
    if wtm_body:
        for k1, k2, val in re.findall(r'(?:\["([^"]+)"\]|([A-Za-z0-9_]+))\s*=\s*(\d+)', wtm_body):
            tile_id_to_name[int(val)] = k1 or k2

    m_scale = re.search(r'(?<![A-Za-z0-9_])tile_scale\s*=\s*(\d+(?:\.\d+)?)', map_body)
    tile_scale = float(m_scale.group(1)) if m_scale else 4.0

    m_seed = re.search(r'(?<![A-Za-z0-9_])seed\s*=\s*(\d+)', meta_body) or re.search(r'(?<![A-Za-z0-9_])seed\s*=\s*(\d+)', text)
    seed = int(m_seed.group(1)) if m_seed else None

    m_lvl = re.search(r'(?<![A-Za-z0-9_])level_id\s*=\s*"([^"]+)"', meta_body)
    level_id = m_lvl.group(1) if m_lvl else None

    m_wname = re.search(r'(?<![A-Za-z0-9_])world_name\s*=\s*"([^"]+)"', map_body) or re.search(
        r'(?<![A-Za-z0-9_])world_name\s*=\s*"([^"]+)"', meta_body
    )
    world_name = m_wname.group(1) if m_wname else Path(path).name

    ent_counts, ent_coords = _parse_lua_entities(text)
    return WorldData(
        source=path,
        width=width,
        height=height,
        tiles=tiles,
        tile_id_to_name=tile_id_to_name,
        entity_counts=ent_counts,
        entity_coords=ent_coords,
        tile_scale=tile_scale,
        seed=seed,
        world_name=world_name,
        level_id=level_id,
        vrsn_header_valid=vrsn_ok,
    )


def _expand_json_tiles(raw_tiles: Any, width: int, height: int, name_to_id: Dict[str, int]) -> Tuple[List[int], Optional[bool]]:
    expected = width * height
    if isinstance(raw_tiles, str):
        return decode_vrsn_tiles_b64(raw_tiles, width, height)
    if isinstance(raw_tiles, dict):
        for k in ("runs", "rle", "tiles", "tiles_rle", "tile_runs"):
            if k in raw_tiles:
                return _expand_json_tiles(raw_tiles[k], width, height, name_to_id)
        raise ValueError("JSON tiles object missing runs array")
    if not isinstance(raw_tiles, list):
        raise ValueError("JSON tiles must be a VRSN base64 string, flat array, or RLE run list")

    def resolve(v: Any) -> int:
        if isinstance(v, int):
            return v
        if isinstance(v, str):
            if v.isdigit():
                return int(v)
            if v in name_to_id:
                return name_to_id[v]
        raise ValueError(f"unrecognized tile value {v!r}")

    if len(raw_tiles) == expected and all(isinstance(x, (int, str)) for x in raw_tiles):
        return [resolve(x) for x in raw_tiles], None

    out: List[int] = []
    for item in raw_tiles:
        if isinstance(item, list) and len(item) == 2:
            tid, cnt = resolve(item[0]), int(item[1])
            out.extend([tid] * cnt)
        elif isinstance(item, dict):
            tval = next((item[k] for k in ("tile", "tile_id", "id", "value") if k in item), None)
            cval = next((item[k] for k in ("count", "run", "length") if k in item), None)
            if tval is None or cval is None:
                raise ValueError(f"invalid RLE run dict: {item!r}")
            out.extend([resolve(tval)] * int(cval))
        else:
            out.append(resolve(item))
    return out, None


def load_json_world(path: str, text: str) -> WorldData:
    root = json.loads(text)
    if not isinstance(root, dict):
        raise ValueError(f"{path}: JSON root must be an object")

    scope = root.get("map") if isinstance(root.get("map"), dict) else root
    width = int(scope.get("width", root.get("width", 0)))
    height = int(scope.get("height", root.get("height", 0)))
    if width <= 0 or height <= 0:
        raise ValueError(f"{path}: JSON world missing positive width/height")

    tile_id_to_name: Dict[int, str] = {}
    name_to_id: Dict[str, int] = {}
    for src in (scope, root):
        for key in ("tile_id_to_name", "world_tile_map", "tile_names", "tile_map", "palette"):
            mapping = src.get(key)
            if isinstance(mapping, dict):
                for k, v in mapping.items():
                    if str(k).isdigit() and isinstance(v, str):
                        tile_id_to_name[int(k)] = v
                        name_to_id[v] = int(k)
                    elif isinstance(v, int):
                        tile_id_to_name[v] = str(k)
                        name_to_id[str(k)] = v

    raw_tiles = None
    for key in ("tiles", "tiles_vrsn", "tile_rle", "tiles_rle", "tile_runs", "rle"):
        if key in scope:
            raw_tiles = scope[key]
            break
        if key in root:
            raw_tiles = root[key]
            break
    if raw_tiles is None:
        raise ValueError(f"{path}: JSON world missing tiles field")

    tiles, vrsn_ok = _expand_json_tiles(raw_tiles, width, height, name_to_id)
    tile_scale = float(scope.get("tile_scale", root.get("tile_scale", 4.0)))
    seed_val = root.get("seed", scope.get("seed"))
    seed = int(seed_val) if isinstance(seed_val, int) else None
    world_name = str(root.get("world_name", scope.get("world_name", root.get("name", Path(path).name))))
    level_id = root.get("level_id") or root.get("location") or scope.get("prefab") or root.get("world_kind")
    if level_id is not None:
        level_id = str(level_id)

    ent_counts: Counter = Counter()
    ent_coords: List[Tuple[float, float]] = []
    raw_ents = root.get("entities", root.get("ents", scope.get("entities", scope.get("ents"))))
    if isinstance(raw_ents, list):
        for item in raw_ents:
            if isinstance(item, dict):
                prefab = str(item.get("prefab", "unknown"))
                ent_counts[prefab] += 1
                if "x" in item and "z" in item:
                    ent_coords.append((float(item["x"]), float(item["z"])))
    elif isinstance(raw_ents, dict):
        for prefab, val in raw_ents.items():
            if isinstance(val, int):
                ent_counts[prefab] += val
            elif isinstance(val, list):
                ent_counts[prefab] += len(val)
                for item in val:
                    if isinstance(item, dict) and "x" in item and "z" in item:
                        ent_coords.append((float(item["x"]), float(item["z"])))
            elif isinstance(val, dict):
                ent_counts[prefab] += 1
                if "x" in val and "z" in val:
                    ent_coords.append((float(val["x"]), float(val["z"])))

    return WorldData(
        source=path,
        width=width,
        height=height,
        tiles=tiles,
        tile_id_to_name=tile_id_to_name,
        entity_counts=ent_counts,
        entity_coords=ent_coords,
        tile_scale=tile_scale,
        seed=seed,
        world_name=world_name,
        level_id=level_id,
        vrsn_header_valid=vrsn_ok,
    )


def load_world(path: str) -> WorldData:
    raw = Path(path).read_bytes()
    trimmed = raw.lstrip()
    if trimmed.startswith(b"{"):
        return load_json_world(path, raw.decode("utf-8"))
    return load_lua_save(path, raw)


def detect_world_mode(world: WorldData, requested_mode: str = "auto") -> str:
    if requested_mode in ("forest", "cave"):
        return requested_mode
    hint = " ".join(
        s.lower()
        for s in (world.level_id or "", world.world_name or "", Path(world.source).as_posix())
        if s
    )
    if any(tok in hint for tok in ("dst_cave", "/caves/", "\\caves\\", "caves_", "cave")):
        # Avoid misclassifying a path that merely mentions cave_entrance unless clear cave hint
        if "forest" not in hint and "master" not in hint:
            return "cave"
    # Fall back to actual tile composition
    hist = Counter(world.tiles)
    ocean_cnt = sum(c for t, c in hist.items() if world.is_ocean(t))
    cave_specific = sum(
        c
        for t, c in hist.items()
        if world.tile_name(t) in {"CAVE", "MUD", "SINKHOLE", "FUNGUS", "FUNGUSRED", "FUNGUSGREEN", "FUNGUSMOON", "UNDERROCK"}
    )
    forest_specific = sum(
        c
        for t, c in hist.items()
        if world.tile_name(t) in {"GRASS", "FOREST", "SAVANNA", "DECIDUOUS", "DESERT_DIRT", "METEOR"}
    )
    if ocean_cnt == 0 and cave_specific > forest_specific:
        return "cave"
    return "forest"


def analyze_world(world: WorldData, requested_mode: str = "auto") -> Dict[str, Any]:
    mode = detect_world_mode(world, requested_mode)
    w, h = world.width, world.height
    total_tiles = w * h
    tile_hist = Counter(world.tiles)

    land_mask = [world.is_land(t) for t in world.tiles]
    land_cnt = sum(land_mask)
    ocean_cnt = sum(c for t, c in tile_hist.items() if world.is_ocean(t))
    impass_cnt = total_tiles - land_cnt - ocean_cnt

    land_ratio = land_cnt / total_tiles if total_tiles else 0.0
    ocean_ratio = ocean_cnt / total_tiles if total_tiles else 0.0
    impass_ratio = impass_cnt / total_tiles if total_tiles else 0.0

    # Connected land components + coastline perimeter + local biome coherence
    vis = bytearray(total_tiles)
    land_components: List[int] = []
    coast_edges = 0
    land_adj_pairs = 0
    same_biome_adj_pairs = 0
    tiles = world.tiles

    for y in range(h):
        row = y * w
        for x in range(w):
            idx = row + x
            if not land_mask[idx]:
                continue
            tid = tiles[idx]
            # Perimeter against non-land / map edge
            if x == 0 or not land_mask[idx - 1]:
                coast_edges += 1
            if x + 1 == w or not land_mask[idx + 1]:
                coast_edges += 1
            else:
                land_adj_pairs += 1
                if tiles[idx + 1] == tid:
                    same_biome_adj_pairs += 1
            if y == 0 or not land_mask[idx - w]:
                coast_edges += 1
            if y + 1 == h or not land_mask[idx + w]:
                coast_edges += 1
            else:
                land_adj_pairs += 1
                if tiles[idx + w] == tid:
                    same_biome_adj_pairs += 1

            if not vis[idx]:
                q = deque([idx])
                vis[idx] = 1
                sz = 0
                while q:
                    cur = q.popleft()
                    sz += 1
                    cx = cur % w
                    cy = cur // w
                    if cx > 0 and land_mask[cur - 1] and not vis[cur - 1]:
                        vis[cur - 1] = 1
                        q.append(cur - 1)
                    if cx + 1 < w and land_mask[cur + 1] and not vis[cur + 1]:
                        vis[cur + 1] = 1
                        q.append(cur + 1)
                    if cy > 0 and land_mask[cur - w] and not vis[cur - w]:
                        vis[cur - w] = 1
                        q.append(cur - w)
                    if cy + 1 < h and land_mask[cur + w] and not vis[cur + w]:
                        vis[cur + w] = 1
                        q.append(cur + w)
                land_components.append(sz)

    land_components.sort(reverse=True)
    largest_comp_share = (land_components[0] / land_cnt) if (land_components and land_cnt > 0) else 0.0
    coastline_complexity = (coast_edges / (4.0 * math.sqrt(land_cnt))) if land_cnt > 0 else 0.0
    biome_coherence = (same_biome_adj_pairs / land_adj_pairs) if land_adj_pairs > 0 else 0.0

    # Connected same-tile biome patches (>= 16 tiles each) — defeats radial 6-8 wedge pie-charts!
    bvis = bytearray(total_tiles)
    significant_biome_patches = 0
    for idx in range(total_tiles):
        if not land_mask[idx] or bvis[idx]:
            continue
        tid = tiles[idx]
        q = deque([idx])
        bvis[idx] = 1
        sz = 0
        while q:
            cur = q.popleft()
            sz += 1
            cx = cur % w
            cy = cur // w
            if cx > 0 and not bvis[cur - 1] and tiles[cur - 1] == tid:
                bvis[cur - 1] = 1
                q.append(cur - 1)
            if cx + 1 < w and not bvis[cur + 1] and tiles[cur + 1] == tid:
                bvis[cur + 1] = 1
                q.append(cur + 1)
            if cy > 0 and not bvis[cur - w] and tiles[cur - w] == tid:
                bvis[cur - w] = 1
                q.append(cur - w)
            if cy + 1 < h and not bvis[cur + w] and tiles[cur + w] == tid:
                bvis[cur + w] = 1
                q.append(cur + w)
        if sz >= 16:
            significant_biome_patches += 1

    # Biome histograms by name
    land_biome_counts: Counter = Counter()
    ocean_biome_counts: Counter = Counter()
    for tid, cnt in tile_hist.items():
        name = world.tile_name(tid)
        if world.is_land(tid):
            land_biome_counts[name] += cnt
        elif world.is_ocean(tid):
            ocean_biome_counts[name] += cnt

    core_set = FOREST_CORE_BIOMES if mode == "forest" else CAVE_CORE_BIOMES
    min_biome_tiles = max(25, int(land_cnt * 0.0015))
    present_core_biomes = sorted(b for b in core_set if land_biome_counts.get(b, 0) >= min_biome_tiles)
    significant_ocean_biomes = sorted(b for b, c in ocean_biome_counts.items() if c >= 25)
    top_land_biome_share = (
        land_biome_counts.most_common(1)[0][1] / land_cnt if (land_biome_counts and land_cnt > 0) else 1.0
    )

    # Landmarks & entities
    ec = world.entity_counts
    total_entities = sum(ec.values())
    distinct_prefabs = len(ec)

    def group_sum(names: Iterable[str]) -> int:
        return sum(ec.get(n, 0) for n in names)

    def prefix_sum(prefixes: Tuple[str, ...]) -> int:
        return sum(cnt for prefab, cnt in ec.items() if prefab.startswith(prefixes))

    landmark_results: Dict[str, Dict[str, Any]] = {}
    if mode == "forest":
        req_groups = {
            "spawn_or_portal": (group_sum(("multiplayer_portal", "multiplayer_portal_moonrock", "spawnpoint_multiplayer")), 1),
            "pigking": (group_sum(("pigking",)), 1),
            "wormhole": (group_sum(("wormhole",)), 1),
            "forest_trees": (group_sum(("evergreen", "evergreen_sparse", "deciduoustree", "twiggytree")), 50),
            "basic_flora": (group_sum(("berrybush", "berrybush2", "berrybush_juicy", "grass", "sapling")), 50),
        }
        for gname, (found, minimum) in req_groups.items():
            landmark_results[gname] = {"found": found, "min": minimum, "ok": found >= minimum}
        bonus_landmarks = {
            "cave_entrance": group_sum(("cave_entrance", "cave_entrance_open")),
            "walrus_camp": group_sum(("walrus_camp",)),
            "beequeenhive": group_sum(("beequeenhive",)),
            "dragonfly_spawner": group_sum(("dragonfly_spawner",)),
            "antlion_spawner": group_sum(("antlion_spawner",)),
            "oasislake": group_sum(("oasislake",)),
            "pighouse": group_sum(("pighouse",)),
            "spiderden": group_sum(("spiderden",)),
            "beehive": group_sum(("beehive",)),
        }
        bonus_hits = sum(1 for v in bonus_landmarks.values() if v > 0)
        landmark_results["world_setpieces"] = {"found": bonus_hits, "min": 2, "ok": bonus_hits >= 2, "detail": bonus_landmarks}
    else:
        ruins_cnt = (
            prefix_sum(("ruins_", "ancient_altar", "wall_ruins", "brokenwall_ruins"))
            + group_sum(("thulecite", "monkeybarrel", "slurper_spawner"))
        )
        req_groups = {
            "cave_entry_or_spawn": (
                group_sum(("cave_exit", "cave_entrance", "cave_entrance_open", "stairs", "multiplayer_portal", "spawnpoint_multiplayer")),
                1,
            ),
            "stalagmites": (
                prefix_sum(("stalagmite",)),
                20,
            ),
            "mushtrees": (
                prefix_sum(("mushtree_",)),
                20,
            ),
            "cave_flora": (
                group_sum(("lichen", "cave_fern", "flower_cave", "flower_cave_double", "flower_cave_triple")),
                20,
            ),
            "ruins": (ruins_cnt, 5),
        }
        for gname, (found, minimum) in req_groups.items():
            landmark_results[gname] = {"found": found, "min": minimum, "ok": found >= minimum}

    # Entity spatial dispersion check
    world_span_x = w * world.tile_scale
    world_span_z = h * world.tile_scale
    if len(world.entity_coords) >= 2:
        xs = [p[0] for p in world.entity_coords]
        zs = [p[1] for p in world.entity_coords]
        ent_span_x_ratio = (max(xs) - min(xs)) / world_span_x if world_span_x > 0 else 0.0
        ent_span_z_ratio = (max(zs) - min(zs)) / world_span_z if world_span_z > 0 else 0.0
    else:
        ent_span_x_ratio = None
        ent_span_z_ratio = None

    # Evaluate invariants
    checks: List[Dict[str, Any]] = []

    def add_check(name: str, ok: bool, detail: str) -> None:
        checks.append({"name": name, "passed": bool(ok), "detail": detail})

    add_check(
        "dimensions",
        w >= 128 and h >= 128 and len(tiles) == total_tiles,
        f"{w}x{h} ({len(tiles)} tiles; min 128x128)",
    )
    if world.vrsn_header_valid is not None:
        add_check("vrsn_header", world.vrsn_header_valid, "valid Klei VRSN tile blob header")

    add_check(
        "land_ratio",
        0.10 <= land_ratio <= 0.65,
        f"land={land_ratio*100:.1f}%, ocean={ocean_ratio*100:.1f}%, impass={impass_ratio*100:.1f}% (expected land 10%-65%)",
    )

    if mode == "forest":
        add_check(
            "ocean_presence",
            ocean_ratio >= 0.25 and len(significant_ocean_biomes) >= 2,
            f"ocean={ocean_ratio*100:.1f}%, ocean_types={len(significant_ocean_biomes)} ({', '.join(significant_ocean_biomes[:6])})",
        )
    else:
        add_check(
            "cave_void_envelope",
            impass_ratio >= 0.35,
            f"impassable_void={impass_ratio*100:.1f}% (expected >=35% for Caves)",
        )

    min_complexity = 2.2 if mode == "forest" else 3.5
    add_check(
        "coastline_topology",
        largest_comp_share >= 0.50 and coastline_complexity >= min_complexity,
        f"complexity={coastline_complexity:.2f} (min {min_complexity:.1f}), largest_land_share={largest_comp_share*100:.1f}%, components={len(land_components)}",
    )
    add_check(
        "anti_pie_chart_and_coherence",
        biome_coherence >= 0.65 and significant_biome_patches >= 12,
        f"local_coherence={biome_coherence*100:.1f}% (min 65%), significant_biome_patches={significant_biome_patches} (min 12)",
    )
    add_check(
        "biome_diversity",
        len(present_core_biomes) >= 6 and top_land_biome_share < 0.65,
        f"core_biomes={len(present_core_biomes)}/6+ ({', '.join(present_core_biomes)}), top_biome_share={top_land_biome_share*100:.1f}% (<65%)",
    )

    missing_landmarks = [k for k, v in landmark_results.items() if not v["ok"]]
    missing_detail = ", ".join(
        f"{k}({landmark_results[k]['found']}<{landmark_results[k]['min']})"
        for k in missing_landmarks
    )
    add_check(
        "dst_landmarks",
        len(missing_landmarks) == 0,
        "all required landmark groups present" if not missing_landmarks else f"missing/low: {missing_detail}",
    )

    add_check(
        "entity_sanity",
        total_entities >= 2000 and distinct_prefabs >= 25,
        f"entities={total_entities} (min 2000), distinct_prefabs={distinct_prefabs} (min 25)",
    )

    if ent_span_x_ratio is not None and ent_span_z_ratio is not None:
        add_check(
            "entity_spatial_spread",
            ent_span_x_ratio >= 0.35 and ent_span_z_ratio >= 0.35,
            f"bbox_coverage=({ent_span_x_ratio*100:.1f}%, {ent_span_z_ratio*100:.1f}%) of world span (min 35%)",
        )

    passed = all(c["passed"] for c in checks)
    return {
        "source": world.source,
        "mode": mode,
        "passed": passed,
        "dimensions": {"width": w, "height": h, "tile_scale": world.tile_scale},
        "seed": world.seed,
        "world_name": world.world_name,
        "ratios": {"land": land_ratio, "ocean": ocean_ratio, "impassable": impass_ratio},
        "topology": {
            "land_tiles": land_cnt,
            "land_components": len(land_components),
            "top_components": land_components[:5],
            "largest_component_share": largest_comp_share,
            "coast_edges": coast_edges,
            "coastline_complexity": coastline_complexity,
            "biome_coherence": biome_coherence,
            "significant_biome_patches": significant_biome_patches,
        },
        "biomes": {
            "core_present": present_core_biomes,
            "ocean_present": significant_ocean_biomes,
            "top_land_biome_share": top_land_biome_share,
            "land_histogram": dict(land_biome_counts.most_common()),
            "ocean_histogram": dict(ocean_biome_counts.most_common()),
        },
        "entities": {
            "total": total_entities,
            "distinct_prefabs": distinct_prefabs,
            "top_prefabs": ec.most_common(15),
            "landmarks": landmark_results,
            "span_ratio": None if ent_span_x_ratio is None else [ent_span_x_ratio, ent_span_z_ratio],
        },
        "checks": checks,
    }


def _cosine_similarity(a: Dict[str, float], b: Dict[str, float]) -> float:
    keys = set(a.keys()) | set(b.keys())
    dot = sum(a.get(k, 0.0) * b.get(k, 0.0) for k in keys)
    na = math.sqrt(sum(v * v for v in a.values()))
    nb = math.sqrt(sum(v * v for v in b.values()))
    if na == 0.0 or nb == 0.0:
        return 0.0
    return dot / (na * nb)


def _normalize_hist(hist: Dict[str, int]) -> Dict[str, float]:
    total = sum(hist.values())
    if total <= 0:
        return {}
    return {k: v / total for k, v in hist.items()}


def compare_worlds(candidate_report: Dict[str, Any], reference_report: Dict[str, Any]) -> Dict[str, Any]:
    cand_land = _normalize_hist(candidate_report["biomes"]["land_histogram"])
    ref_land = _normalize_hist(reference_report["biomes"]["land_histogram"])
    all_biomes = sorted(set(cand_land.keys()) | set(ref_land.keys()))

    tvd_land = 0.5 * sum(abs(cand_land.get(k, 0.0) - ref_land.get(k, 0.0)) for k in all_biomes)
    cos_land = _cosine_similarity(cand_land, ref_land)

    cand_core = set(candidate_report["biomes"]["core_present"])
    ref_core = set(reference_report["biomes"]["core_present"])
    core_union = cand_core | ref_core
    core_jaccard = (len(cand_core & ref_core) / len(core_union)) if core_union else 0.0

    cand_ents = candidate_report["entities"]["total"]
    ref_ents = reference_report["entities"]["total"]
    cand_prefabs = candidate_report["entities"]["distinct_prefabs"]
    ref_prefabs = reference_report["entities"]["distinct_prefabs"]

    cand_top = {k for k, _ in candidate_report["entities"]["top_prefabs"]}
    ref_top = {k for k, _ in reference_report["entities"]["top_prefabs"]}

    biome_deltas = []
    for k in all_biomes:
        cp = cand_land.get(k, 0.0)
        rp = ref_land.get(k, 0.0)
        if cp >= 0.01 or rp >= 0.01:
            biome_deltas.append({"biome": k, "candidate_pct": round(cp * 100, 2), "reference_pct": round(rp * 100, 2), "delta_pct": round((cp - rp) * 100, 2)})
    biome_deltas.sort(key=lambda d: abs(d["delta_pct"]), reverse=True)

    return {
        "reference_source": reference_report["source"],
        "reference_mode": reference_report["mode"],
        "land_ratio_delta": round(candidate_report["ratios"]["land"] - reference_report["ratios"]["land"], 4),
        "ocean_ratio_delta": round(candidate_report["ratios"]["ocean"] - reference_report["ratios"]["ocean"], 4),
        "coastline_complexity_ratio": round(
            candidate_report["topology"]["coastline_complexity"] / max(reference_report["topology"]["coastline_complexity"], 1e-6),
            3,
        ),
        "land_biome_cosine_similarity": round(cos_land, 4),
        "land_biome_total_variation_distance": round(tvd_land, 4),
        "core_biome_jaccard": round(core_jaccard, 4),
        "entity_count_ratio": round(cand_ents / max(ref_ents, 1), 3),
        "distinct_prefab_ratio": round(cand_prefabs / max(ref_prefabs, 1), 3),
        "shared_top_prefabs": sorted(cand_top & ref_top),
        "top_biome_deltas": biome_deltas[:12],
    }


def discover_local_steam_saves() -> Dict[str, List[str]]:
    """Find local Steam DST Master & Caves saves (preferring Cluster_7, then Cluster_1, etc.)."""
    klei_root = Path(os.path.expandvars(r"%USERPROFILE%\Documents\Klei\DoNotStarveTogether"))
    found: Dict[str, List[Tuple[int, float, str]]] = {"Master": [], "Caves": []}
    if not klei_root.is_dir():
        return {"Master": [], "Caves": []}

    for root, _dirs, files in os.walk(klei_root):
        if "client_save" in root:
            continue
        m = re.search(r"(Cluster_[^\\/]+)[\\/](Master|Caves)[\\/]save[\\/]session[\\/]", root)
        if not m:
            continue
        cluster, shard = m.group(1), m.group(2)
        priority = 0 if cluster.lower() == "cluster_7" else (1 if cluster.lower() == "cluster_1" else 2)
        for fname in files:
            if fname.isdigit() and fname != "0000000000":
                fpath = os.path.join(root, fname)
                try:
                    st = os.stat(fpath)
                except OSError:
                    continue
                if st.st_size > 50_000:
                    found[shard].append((priority, -st.st_mtime, fpath))

    result: Dict[str, List[str]] = {}
    for shard, items in found.items():
        items.sort()
        # Keep newest save per cluster directory
        seen_clusters: Set[str] = set()
        dedup: List[str] = []
        for _prio, _neg_mtime, p in items:
            cm = re.search(r"(Cluster_[^\\/]+)", p)
            cname = cm.group(1) if cm else p
            if cname not in seen_clusters:
                seen_clusters.add(cname)
                dedup.append(p)
        result[shard] = dedup
    return result


def _build_degenerate_toy_world() -> WorldData:
    """64x64 square blob with 2 biomes and 100 entities — must FAIL."""
    w, h = 64, 64
    tiles = [201] * (w * h)
    for y in range(16, 48):
        for x in range(16, 48):
            tiles[y * w + x] = 6 if x < 32 else 7
    ents = Counter({"evergreen": 80, "grass": 19, "multiplayer_portal": 1})
    coords = [(float(i % 10), float(i // 10)) for i in range(100)]
    return WorldData(
        source="<synthetic:toy_64x64>",
        width=w,
        height=h,
        tiles=tiles,
        tile_id_to_name={6: "GRASS", 7: "FOREST", 201: "OCEAN_COASTAL"},
        entity_counts=ents,
        entity_coords=coords,
        world_name="toy_map",
    )


def _build_fake_pie_chart_voronoi_world() -> WorldData:
    """425x425 smooth circular island carved into 8 radial biome wedges — must FAIL."""
    w, h = 425, 425
    cx, cy = w * 0.5, h * 0.5
    r_land = 115.0  # ~23% land ratio
    wedges = [6, 7, 5, 3, 8, 30, 31, 4]  # 8 real DST Forest biomes!
    tiles = [204] * (w * h)
    for y in range(h):
        dy = y - cy
        row = y * w
        for x in range(w):
            dx = x - cx
            dist = math.hypot(dx, dy)
            if dist <= r_land:
                angle = math.atan2(dy, dx) + math.pi
                wedge_idx = int(angle / (2.0 * math.pi) * len(wedges)) % len(wedges)
                tiles[row + x] = wedges[wedge_idx]
            elif dist <= r_land + 20.0:
                tiles[row + x] = 201
            elif dist <= r_land + 55.0:
                tiles[row + x] = 203

    ents = Counter(
        {
            "multiplayer_portal": 1,
            "pigking": 1,
            "wormhole": 6,
            "evergreen": 2500,
            "grass": 800,
            "sapling": 600,
            "berrybush": 400,
            "cave_entrance": 4,
            "pighouse": 20,
        }
    )
    coords = [(-400.0 + (i % 80) * 10.0, -400.0 + (i // 80) * 15.0) for i in range(4332)]
    return WorldData(
        source="<synthetic:fake_pie_chart_425x425>",
        width=w,
        height=h,
        tiles=tiles,
        tile_id_to_name={
            3: "ROCKY",
            4: "DIRT",
            5: "SAVANNA",
            6: "GRASS",
            7: "FOREST",
            8: "MARSH",
            30: "DECIDUOUS",
            31: "DESERT_DIRT",
            201: "OCEAN_COASTAL",
            203: "OCEAN_SWELL",
            204: "OCEAN_ROUGH",
        },
        entity_counts=ents,
        entity_coords=coords,
        world_name="fake_pie_chart",
    )


def _build_random_confetti_world() -> WorldData:
    """425x425 per-tile random biome noise — must FAIL local spatial coherence."""
    rng = random.Random(1337)
    w, h = 425, 425
    biomes = [3, 5, 6, 7, 8, 30, 31]
    tiles = [204] * (w * h)
    for y in range(110, 315):
        row = y * w
        for x in range(110, 315):
            tiles[row + x] = rng.choice(biomes)
    return WorldData(
        source="<synthetic:random_confetti_425x425>",
        width=w,
        height=h,
        tiles=tiles,
        tile_id_to_name={3: "ROCKY", 5: "SAVANNA", 6: "GRASS", 7: "FOREST", 8: "MARSH", 30: "DECIDUOUS", 31: "DESERT_DIRT", 204: "OCEAN_ROUGH"},
        entity_counts=Counter({"evergreen": 3000}),
        entity_coords=[(-500.0, -500.0), (500.0, 500.0)],
        world_name="confetti",
    )


def print_report(report: Dict[str, Any], comparison: Optional[Dict[str, Any]] = None) -> None:
    status = "PASS" if report["passed"] else "FAIL"
    dims = report["dimensions"]
    print(f"[{status}] {report['source']} (mode={report['mode']}, {dims['width']}x{dims['height']}, seed={report['seed']})")
    for chk in report["checks"]:
        mark = "OK  " if chk["passed"] else "FAIL"
        print(f"  [{mark}] {chk['name']:28s} : {chk['detail']}")
    if comparison is not None:
        print(f"  --- Compare vs {comparison['reference_source']} ({comparison['reference_mode']}) ---")
        print(
            f"  land_cosine={comparison['land_biome_cosine_similarity']:.4f}, "
            f"land_tvd={comparison['land_biome_total_variation_distance']:.4f}, "
            f"core_jaccard={comparison['core_biome_jaccard']:.4f}, "
            f"coast_ratio={comparison['coastline_complexity_ratio']:.2f}, "
            f"ent_ratio={comparison['entity_count_ratio']:.2f}, "
            f"prefab_ratio={comparison['distinct_prefab_ratio']:.2f}"
        )


def run_self_test(as_json: bool = False) -> int:
    saves = discover_local_steam_saves()
    master_saves = saves.get("Master", [])
    cave_saves = saves.get("Caves", [])
    if not master_saves:
        print("[SELF-TEST FAIL] No local Steam DST Master save found under %USERPROFILE%\\Documents\\Klei\\DoNotStarveTogether", file=sys.stderr)
        return 2

    results: List[Dict[str, Any]] = []
    all_ok = True

    # 1. Real Steam DST Master save MUST PASS (prefers Cluster_7)
    master_path = master_saves[0]
    master_world = load_world(master_path)
    master_rep = analyze_world(master_world, "forest")
    ok_master = master_rep["passed"]
    all_ok = all_ok and ok_master
    results.append({"case": "real_steam_master_pass", "expected": True, "actual": ok_master, "report": master_rep})

    # 2. Real Steam DST Caves save MUST PASS (if present)
    if cave_saves:
        caves_path = cave_saves[0]
        caves_world = load_world(caves_path)
        caves_rep = analyze_world(caves_world, "cave")
        ok_caves = caves_rep["passed"]
        all_ok = all_ok and ok_caves
        results.append({"case": "real_steam_caves_pass", "expected": True, "actual": ok_caves, "report": caves_rep})

    # 3. Real save VRSN JSON round-trip via load_world
    with tempfile.TemporaryDirectory() as tmpdir:
        mini_tiles = [201, 201, 6, 7]
        vrsn_b64 = encode_vrsn_tiles_b64(2, 2, mini_tiles)
        assert vrsn_b64.startswith("VlJTTgABAAAA")
        dec_tiles, vrsn_ok = decode_vrsn_tiles_b64(vrsn_b64, 2, 2)
        assert dec_tiles == mini_tiles and vrsn_ok
        json_path = Path(tmpdir) / "mini_check.json"
        json_path.write_text(
            json.dumps(
                {
                    "format": "dnh_blueprint_v1",
                    "encoding": "rle-row-major-v1",
                    "width": 2,
                    "height": 2,
                    "tiles": [[201, 2], [6, 1], [7, 1]],
                    "tile_id_to_name": {"6": "GRASS", "7": "FOREST", "201": "OCEAN_COASTAL"},
                    "entities": [{"prefab": "evergreen", "x": 1.0, "z": 2.0}],
                }
            ),
            encoding="utf-8",
        )
        loaded_json = load_world(str(json_path))
        assert loaded_json.tiles == mini_tiles and loaded_json.entity_counts["evergreen"] == 1

    # 4. --compare-save check against another real Master save (or self)
    ref_path = master_saves[1] if len(master_saves) > 1 else master_saves[0]
    ref_rep = analyze_world(load_world(ref_path), "forest")
    cmp_res = compare_worlds(master_rep, ref_rep)
    ok_cmp = cmp_res["land_biome_cosine_similarity"] >= 0.50 and cmp_res["core_biome_jaccard"] >= 0.60
    all_ok = all_ok and ok_cmp
    results.append({"case": "real_save_compare_metrics", "expected": True, "actual": ok_cmp, "comparison": cmp_res})

    # 5. Degenerate toy map MUST FAIL
    toy_rep = analyze_world(_build_degenerate_toy_world(), "forest")
    ok_toy = not toy_rep["passed"]
    all_ok = all_ok and ok_toy
    results.append({"case": "degenerate_toy_rejected", "expected": False, "actual": toy_rep["passed"], "report": toy_rep})

    # 6. Fake pie-chart Voronoi map MUST FAIL
    pie_rep = analyze_world(_build_fake_pie_chart_voronoi_world(), "forest")
    ok_pie = not pie_rep["passed"]
    all_ok = all_ok and ok_pie
    results.append({"case": "fake_pie_chart_rejected", "expected": False, "actual": pie_rep["passed"], "report": pie_rep})

    # 7. Random confetti map MUST FAIL
    conf_rep = analyze_world(_build_random_confetti_world(), "forest")
    ok_conf = not conf_rep["passed"]
    all_ok = all_ok and ok_conf
    results.append({"case": "random_confetti_rejected", "expected": False, "actual": conf_rep["passed"], "report": conf_rep})

    if as_json:
        print(json.dumps({"self_test_passed": all_ok, "cases": results}, indent=2))
    else:
        for entry in results:
            case = entry["case"]
            if "report" in entry:
                rep = entry["report"]
                matched = rep["passed"] == entry["expected"]
                tag = "PASS" if matched else "FAIL"
                print(f"[SELF-TEST {tag}] {case}: expected_pass={entry['expected']} actual_pass={rep['passed']}")
                print_report(rep)
            else:
                tag = "PASS" if entry["actual"] else "FAIL"
                print(f"[SELF-TEST {tag}] {case}: {entry['comparison']}")
        print(f"\nSELF-TEST SUMMARY: {'ALL PASSED' if all_ok else 'FAILED'} ({len(results)} cases)")

    return 0 if all_ok else 1


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(
        description="Verify genuine DST worldgen quality invariants and compare against official Steam DST saves."
    )
    parser.add_argument("target", nargs="?", help="Path to exported world JSON (`dnh_blueprint_v1` / M1 report) or Klei Lua save")
    parser.add_argument("--mode", choices=("auto", "forest", "cave"), default="auto", help="World type invariant profile (default: auto)")
    parser.add_argument("--compare-save", dest="compare_save", help="Optional path to an official Steam DST save for histogram & entity diff")
    parser.add_argument("--json", action="store_true", help="Emit machine-readable JSON report")
    parser.add_argument("--self-test", action="store_true", help="Run built-in verification against local Steam DST saves and synthetic traps")
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test(as_json=args.json)

    if not args.target:
        parser.error("either provide a target world file or pass --self-test")

    world = load_world(args.target)
    report = analyze_world(world, args.mode)

    comparison = None
    if args.compare_save:
        ref_world = load_world(args.compare_save)
        ref_report = analyze_world(ref_world, report["mode"])
        comparison = compare_worlds(report, ref_report)

    if args.json:
        payload = dict(report)
        if comparison is not None:
            payload["comparison"] = comparison
        print(json.dumps(payload, indent=2))
    else:
        print_report(report, comparison)

    return 0 if report["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
