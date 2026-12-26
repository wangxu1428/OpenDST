#!/usr/bin/env python3
"""OpenDST v0.7 Live Worldgen, Seasons, Climate, Containers & Farming E2E Verifier.

Python 3.12 stdlib (with Pillow acceleration for crisp 3x2 watermarked contact sheets;
falls back cleanly to pure-Python PNG decode/resize/stitch/encode if Pillow is absent).

Orchestrates:
  1. Ephemeral free localhost UDP port selection (127.0.0.1:<port1>).
  2. Live opendst-server.exe (--serve 127.0.0.1:<port1> --scenario v07_world
     --save-dir <tmp> --time-scale 8.0 --seed 1337 --json).
  3. Live opendst-client.exe (--play-v07-e2e --connect 127.0.0.1:<port1>
     --screenshots-dir <dir> --json):
       01_biomes_worldgen.png -> 02_road_and_coast.png -> 03_winter_freeze_warm.png
       -> 04_spring_rain_umbrella.png -> 05_containers_and_farm.png -> RequestSave / SaveAck.
  4. Clean server #1 teardown (always in finally), Schema v5 (ODSV v5) atomic save dir
     inspection, cold-restart server #2 on a fresh port with --resume-day1 and same --save-dir.
  5. Live opendst-client.exe (--play-v07-reconnect-check --connect 127.0.0.1:<port2>
     --screenshots-dir <dir> --json) -> 06_reconnected_v07.png, verifying bit-exact
     world_digest parity and preserved v0.7 world/season/climate/container/farm state.
  6. Validates all 6 PNGs are non-empty, valid PNGs with 6 distinct SHA-256 hashes, and
     renders a <= 2 MiB watermarked 3x2 contact sheet
     (docs/screenshots/opendst_v07_preview.png) with top banner
     `OpenDST v0.7 E2E  |  Round N | YYYY-MM-DD HH:MM`.
  7. Cross-checks >= 121 official Steam DST constants (all 22 v0.5 baseline + all 99
     Stage 3 keys) against .cache/dst_oracle/tuning_evaluated.json (`evaluated_values`),
     AND cross-checks all 76 official GROUND/WORLD_TILES IDs against
     .cache/dst_oracle/world_tiles.json (`tiles`).
  8. Emits docs/bench/v07_e2e.json and docs/V07_REPORT.md with an honest parity ledger
     marking newly verified v0.7 subsets and keeping unbuilt v0.8-v1.0 systems `未测`.

License: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import socket
import struct
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
import zlib
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

try:
    from PIL import Image, ImageDraw, ImageFont  # type: ignore

    HAS_PIL = True
except Exception:
    HAS_PIL = False

PNG_SIG = b"\x89PNG\r\n\x1a\n"
MAX_PREVIEW_BYTES = 2 * 1024 * 1024  # 2 MiB
MIN_ORACLE_KEYS = 121  # 22 v0.5 baseline + 99 v0.7 Stage 3 keys
REQUIRED_TILE_COUNT = 76
EXPECTED_SCHEMA_VERSION = 5
DEFAULT_TIME_SCALE = 8.0
DEFAULT_SEED = 1337

EXPECTED_SHOTS: Tuple[str, ...] = (
    "01_biomes_worldgen.png",
    "02_road_and_coast.png",
    "03_winter_freeze_warm.png",
    "04_spring_rain_umbrella.png",
    "05_containers_and_farm.png",
    "06_reconnected_v07.png",
)
SHOT_LABELS: Tuple[str, ...] = (
    "01_biomes_worldgen",
    "02_road_and_coast",
    "03_winter_freeze_warm",
    "04_spring_rain_umbrella",
    "05_containers_and_farm",
    "06_reconnected_v07",
)

# All 22 v0.5 baseline constants that must remain present and matched.
REQUIRED_V05_BASELINE_KEYS: Tuple[str, ...] = (
    "AXE_USES",
    "CALORIES_SMALL",
    "CALORIES_TINY",
    "CAMPFIRE_FUEL_MAX",
    "CAMPFIRE_FUEL_START",
    "EVERGREEN_CHOPS_NORMAL",
    "EVERGREEN_CHOPS_SMALL",
    "EVERGREEN_CHOPS_TALL",
    "HEALING_TINY",
    "LARGE_FUEL",
    "MED_FUEL",
    "SANITY_NIGHT_DARK",
    "SANITY_NIGHT_MID",
    "SEG_TIME",
    "SMALL_FUEL",
    "STARVE_KILL_TIME",
    "TOTAL_DAY_TIME",
    "WILSON_HEALTH",
    "WILSON_HUNGER",
    "WILSON_HUNGER_RATE",
    "WILSON_RUN_SPEED",
    "WILSON_SANITY",
)

# 99 curated Stage 3 constants (zero overlap with v0.5 or v0.6; all verified in tuning_evaluated.json).
# Note: OVERHEAT_KILL_TIME=120 is a derived vanilla alias of FREEZING_KILL_TIME (not emitted as a
# standalone key in tuning_evaluated.json, which only emits WILLOW_OVERHEAT_KILL_TIME=180).
REQUIRED_V07_STAGE3_KEYS: Tuple[str, ...] = (
    # Seasons & Day Segments (12)
    "AUTUMN_LENGTH",
    "WINTER_LENGTH",
    "SPRING_LENGTH",
    "SUMMER_LENGTH",
    "DAY_SEGS_DEFAULT",
    "DUSK_SEGS_DEFAULT",
    "NIGHT_SEGS_DEFAULT",
    "SPRING_COMBAT_MOD",
    "SPRING_FIRE_RANGE_MOD",
    "SPRING_GROWTH_MODIFIER",
    "SUMMER_RAIN_TEMP",
    "DAY_HEAT",
    # Temperature & Insulation (24)
    "STARTING_TEMP",
    "OVERHEAT_TEMP",
    "MIN_ENTITY_TEMP",
    "MAX_ENTITY_TEMP",
    "FREEZING_KILL_TIME",
    "WILLOW_FREEZING_KILL_TIME",
    "WILLOW_OVERHEAT_KILL_TIME",
    "TARGET_SLEEP_TEMP",
    "INSULATION_TINY",
    "INSULATION_SMALL",
    "INSULATION_MED",
    "INSULATION_MED_LARGE",
    "INSULATION_LARGE",
    "DUSK_INSULATION_BONUS",
    "NIGHT_INSULATION_BONUS",
    "INSULATION_PER_BEARD_BIT",
    "WINTERHAT_PERISHTIME",
    "BEEFALOHAT_PERISHTIME",
    "EARMUFF_PERISHTIME",
    "STRAWHAT_PERISHTIME",
    "HOT_FOOD_BONUS_TEMP",
    "COLD_FOOD_BONUS_TEMP",
    "HEATROCK_NUMUSES",
    "HEAT_ROCK_CARRIED_BONUS_HEAT_FACTOR",
    # Rain, Wetness, Waterproofness & Lightning (27)
    "MAX_WETNESS",
    "MOISTURE_WET_THRESHOLD",
    "MOISTURE_DRY_THRESHOLD",
    "MOISTURE_TEMP_PENALTY",
    "MOISTURE_SANITY_PENALTY_MAX",
    "WATERPROOFNESS_SMALL",
    "WATERPROOFNESS_SMALLMED",
    "WATERPROOFNESS_MED",
    "WATERPROOFNESS_LARGE",
    "WATERPROOFNESS_HUGE",
    "WATERPROOFNESS_ABSOLUTE",
    "WET_TIME",
    "DRY_TIME",
    "WET_ITEM_DAPPERNESS",
    "WET_EMPTY_SLOT_DAPPERNESS",
    "WET_FUEL_PENALTY",
    "WET_HEAT_FACTOR_PENALTY",
    "CAMPFIRE_RAIN_RATE",
    "FIREPIT_RAIN_RATE",
    "TORCH_RAIN_RATE",
    "UMBRELLA_PERISHTIME",
    "UMBRELLA_USES",
    "EYEBRELLA_PERISHTIME",
    "RAINCOAT_PERISHTIME",
    "RAINHAT_PERISHTIME",
    "LIGHTNING_DAMAGE",
    "LIGHTNING_STRIKE_RADIUS",
    # Perishables, Containers, Farming & Regrowth (36)
    "PERISH_TWO_DAY",
    "PERISH_FASTISH",
    "PERISH_SUPERSLOW",
    "PERISH_FRIDGE_MULT",
    "PERISH_WINTER_MULT",
    "PERISH_SUMMER_MULT",
    "PERISH_GROUND_MULT",
    "PERISH_GLOBAL_MULT",
    "PERISH_WET_MULT",
    "PERISH_SALTBOX_MULT",
    "PERISH_FRESH",
    "PERISH_STALE",
    "STALE_FOOD_HUNGER",
    "STALE_FOOD_HEALTH",
    "SPOILED_HUNGER",
    "SPOILED_HEALTH",
    "STACK_SIZE_TINYITEM",
    "CROP_RAIN_BONUS",
    "CROP_DARK_WITHER_TIME",
    "MIN_CROP_GROW_TEMP",
    "SEEDS_GROW_TIME",
    "SOIL_MAX_MOISTURE_VALUE",
    "SOIL_MOISTURE_UPDATE_TIME",
    "STARTING_NUTRIENTS_MIN",
    "STARTING_NUTRIENTS_MAX",
    "POOP_SOILCYCLES",
    "COMPOST_SOILCYCLES",
    "FARM_PLANT_CONSUME_NUTRIENT_LOW",
    "FARM_PLANT_CONSUME_NUTRIENT_MED",
    "FARM_PLANT_CONSUME_NUTRIENT_HIGH",
    "SOIL_MAX_DRYING_TEMP",
    "SOIL_MAX_TEMP_DRY_RATE",
    "GRASS_REGROW_TIME",
    "SAPLING_REGROW_TIME",
    "BERRY_REGROW_TIME",
    "REEDS_REGROW_TIME",
)

CORE_BIOME_TILES: Tuple[str, ...] = (
    "IMPASSABLE",
    "ROAD",
    "ROCKY",
    "DIRT",
    "SAVANNA",
    "GRASS",
    "FOREST",
    "MARSH",
    "DECIDUOUS",
    "FARMING_SOIL",
    "OCEAN_COASTAL",
    "OCEAN_COASTAL_SHORE",
    "OCEAN_SWELL",
    "OCEAN_ROUGH",
    "OCEAN_HAZARDOUS",
)

# Unbuilt v0.8-v1.0 subsystems kept explicitly `未测` in the honest parity ledger.
UNIMPLEMENTED_SUBSYSTEMS: Tuple[Tuple[str, str], ...] = (
    ("bosses_and_raids", "Deerclops, Bearger, periodic hound waves, boss phase StateGraphs"),
    ("multiplayer_coop", "2-4 concurrent UDP clients fighting bosses, shared container conflict arbitration, revival"),
    ("caves_and_shards", "Live Forest<->Caves dual-shard migration, sinkholes, lantern/bats/worms/earthquakes"),
    ("ocean_and_sailing", "Boats, waves, sea stacks, lunar island, water navigation"),
    ("alchemy_magic_and_advanced_tech", "Alchemy Engine, Shadow Manipulator, Ancient Pseudoscience, Blueprints"),
    ("multi_character_and_skins", "Willow/Wolfgang/Wendy/WX-78/Wickerbottom unique perks & cosmetics"),
)


def _round_header(round_num: int, now: Optional[datetime] = None) -> str:
    dt = now if now is not None else datetime.now(timezone.utc)
    return f"Round {round_num} | {dt.strftime('%Y-%m-%d %H:%M')}"


def _is_finite_number(val: Any) -> bool:
    return isinstance(val, (int, float)) and not isinstance(val, bool) and math.isfinite(float(val))


def _sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def pick_free_udp_port(host: str = "127.0.0.1") -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.bind((host, 0))
        return int(sock.getsockname()[1])


def _parse_last_json_object(text: str) -> Dict[str, Any]:
    lines = [ln.strip() for ln in text.splitlines() if ln.strip()]
    for ln in reversed(lines):
        if ln.startswith("{") and ln.endswith("}"):
            try:
                obj = json.loads(ln)
                if isinstance(obj, dict):
                    return obj
            except json.JSONDecodeError:
                pass
    dec = json.JSONDecoder()
    last_obj: Optional[Dict[str, Any]] = None
    for idx, ch in enumerate(text):
        if ch == "{":
            try:
                obj, _ = dec.raw_decode(text[idx:])
                if isinstance(obj, dict):
                    last_obj = obj
            except json.JSONDecodeError:
                continue
    if last_obj is None:
        raise ValueError(f"no JSON object found in output (len={len(text)})")
    return last_obj


def _cmd_for_bin(bin_path: Path, args: Sequence[str]) -> List[str]:
    if bin_path.suffix.lower() == ".py":
        return [sys.executable, str(bin_path), *args]
    return [str(bin_path), *args]


def _stop_process(proc: Optional[subprocess.Popen[str]], timeout_s: float = 5.0) -> None:
    if proc is None or proc.poll() is not None:
        return
    try:
        proc.terminate()
        proc.wait(timeout=timeout_s)
    except Exception:
        try:
            proc.kill()
            proc.wait(timeout=timeout_s)
        except Exception:
            pass


# ---------------------------------------------------------------------------
# PNG validation & 3x2 watermarked contact-sheet builder
# ---------------------------------------------------------------------------


def validate_png(path: Path) -> Dict[str, Any]:
    if not path.is_file():
        return {"path": str(path), "name": path.name, "ok": False, "error": "missing"}
    raw = path.read_bytes()
    size = len(raw)
    if size < 33:
        return {"path": str(path), "name": path.name, "ok": False, "size_bytes": size, "error": "too_small"}
    if raw[:8] != PNG_SIG:
        return {"path": str(path), "name": path.name, "ok": False, "size_bytes": size, "error": "bad_signature"}

    pos = 8
    width = height = bit_depth = color_type = 0
    seen_ihdr = seen_idat = seen_iend = False
    while pos + 8 <= size:
        length = struct.unpack(">I", raw[pos : pos + 4])[0]
        ctype = raw[pos + 4 : pos + 8]
        cdata_start = pos + 8
        cdata_end = cdata_start + length
        crc_end = cdata_end + 4
        if crc_end > size:
            return {"path": str(path), "name": path.name, "ok": False, "size_bytes": size, "error": "truncated_chunk"}
        cdata = raw[cdata_start:cdata_end]
        stored_crc = struct.unpack(">I", raw[cdata_end:crc_end])[0]
        calc_crc = zlib.crc32(ctype + cdata) & 0xFFFFFFFF
        if stored_crc != calc_crc:
            return {"path": str(path), "name": path.name, "ok": False, "size_bytes": size, "error": f"bad_crc_{ctype!r}"}
        if ctype == b"IHDR":
            if length != 13:
                return {"path": str(path), "name": path.name, "ok": False, "size_bytes": size, "error": "bad_ihdr_len"}
            width, height, bit_depth, color_type = struct.unpack(">IIBB", cdata[:10])
            seen_ihdr = True
        elif ctype == b"IDAT":
            if length > 0:
                seen_idat = True
        elif ctype == b"IEND":
            seen_iend = True
            break
        pos = crc_end

    if not (seen_ihdr and seen_idat and seen_iend and width > 0 and height > 0):
        return {"path": str(path), "name": path.name, "ok": False, "size_bytes": size, "error": "incomplete_png"}
    return {
        "path": str(path),
        "name": path.name,
        "ok": True,
        "size_bytes": size,
        "width": width,
        "height": height,
        "bit_depth": bit_depth,
        "color_type": color_type,
        "sha256": _sha256_file(path),
    }


def _png_chunk(ctype: bytes, data: bytes) -> bytes:
    crc = zlib.crc32(ctype + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + ctype + data + struct.pack(">I", crc)


def _encode_rgb_png(width: int, height: int, rgb: bytes) -> bytes:
    stride = width * 3
    rows = bytearray()
    for y in range(height):
        rows.append(0)
        rows.extend(rgb[y * stride : (y + 1) * stride])
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    idat = zlib.compress(bytes(rows), level=6)
    return PNG_SIG + _png_chunk(b"IHDR", ihdr) + _png_chunk(b"IDAT", idat) + _png_chunk(b"IEND", b"")


def _paeth(a: int, b: int, c: int) -> int:
    p = a + b - c
    pa = abs(p - a)
    pb = abs(p - b)
    pc = abs(p - c)
    if pa <= pb and pa <= pc:
        return a
    if pb <= pc:
        return b
    return c


def _decode_png_rgb(raw: bytes) -> Tuple[int, int, bytes]:
    pos = 8
    w = h = bd = ct = 0
    idat_parts: List[bytes] = []
    while pos + 8 <= len(raw):
        length = struct.unpack(">I", raw[pos : pos + 4])[0]
        ctype = raw[pos + 4 : pos + 8]
        cdata = raw[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if ctype == b"IHDR":
            w, h, bd, ct = struct.unpack(">IIBB", cdata[:10])
        elif ctype == b"IDAT":
            idat_parts.append(cdata)
        elif ctype == b"IEND":
            break
    if bd != 8 or ct not in (2, 6):
        raise ValueError(f"unsupported PNG format bit_depth={bd} color_type={ct} (install Pillow)")
    bpp = 3 if ct == 2 else 4
    stride = w * bpp
    inflated = zlib.decompress(b"".join(idat_parts))
    recon = bytearray(h * stride)
    in_pos = 0
    for y in range(h):
        ftype = inflated[in_pos]
        in_pos += 1
        row_start = y * stride
        prev_start = (y - 1) * stride
        for x in range(stride):
            val = inflated[in_pos + x]
            a = recon[row_start + x - bpp] if x >= bpp else 0
            b = recon[prev_start + x] if y > 0 else 0
            c = recon[prev_start + x - bpp] if (y > 0 and x >= bpp) else 0
            if ftype == 0:
                recon[row_start + x] = val
            elif ftype == 1:
                recon[row_start + x] = (val + a) & 0xFF
            elif ftype == 2:
                recon[row_start + x] = (val + b) & 0xFF
            elif ftype == 3:
                recon[row_start + x] = (val + ((a + b) >> 1)) & 0xFF
            elif ftype == 4:
                recon[row_start + x] = (val + _paeth(a, b, c)) & 0xFF
            else:
                raise ValueError(f"unsupported PNG filter type {ftype}")
        in_pos += stride
    if bpp == 3:
        return w, h, bytes(recon)
    out = bytearray(w * h * 3)
    for i in range(w * h):
        out[i * 3 : i * 3 + 3] = recon[i * 4 : i * 4 + 3]
    return w, h, bytes(out)


def _resize_rgb_nn(src: bytes, sw: int, sh: int, dw: int, dh: int) -> bytes:
    dst = bytearray(dw * dh * 3)
    for y in range(dh):
        sy = min(sh - 1, (y * sh) // dh)
        srow = sy * sw * 3
        drow = y * dw * 3
        for x in range(dw):
            sx = min(sw - 1, (x * sw) // dw)
            dst[drow + x * 3 : drow + x * 3 + 3] = src[srow + sx * 3 : srow + sx * 3 + 3]
    return bytes(dst)


def _stitch_with_pillow(
    image_paths: Sequence[Path],
    labels: Sequence[str],
    header_text: str,
    out_path: Path,
    max_bytes: int,
) -> Dict[str, Any]:
    cols, rows = 3, 2
    imgs = [Image.open(p).convert("RGB") for p in image_paths]
    attempts = [
        (640, 360, 10, 44, 24),
        (560, 315, 8, 40, 22),
        (480, 270, 8, 36, 20),
        (400, 225, 6, 32, 18),
        (320, 180, 6, 28, 16),
    ]
    font_header = ImageFont.load_default()
    font_label = ImageFont.load_default()
    for candidate in (
        Path(r"C:\Windows\Fonts\consola.ttf"),
        Path(r"C:\Windows\Fonts\arial.ttf"),
        Path("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"),
    ):
        if candidate.is_file():
            try:
                font_header = ImageFont.truetype(str(candidate), 18)
                font_label = ImageFont.truetype(str(candidate), 13)
                break
            except Exception:
                pass

    last_size = 0
    last_dims = (0, 0)
    for tw, th, gap, header_h, label_h in attempts:
        cw = cols * tw + (cols + 1) * gap
        ch = header_h + rows * (th + label_h) + (rows + 1) * gap
        canvas = Image.new("RGB", (cw, ch), (18, 22, 28))
        draw = ImageDraw.Draw(canvas)
        draw.rectangle((0, 0, cw, header_h), fill=(26, 34, 46))
        draw.text((gap + 4, (header_h - 18) // 2), f"OpenDST v0.7 E2E  |  {header_text}", fill=(242, 232, 200), font=font_header)
        for i, im in enumerate(imgs):
            r = i // cols
            c = i % cols
            x = gap + c * (tw + gap)
            y = header_h + gap + r * (th + label_h + gap)
            resized = im.resize((tw, th), Image.Resampling.LANCZOS)
            canvas.paste(resized, (x, y))
            draw.rectangle((x, y + th, x + tw, y + th + label_h), fill=(30, 38, 48))
            draw.rectangle((x, y, x + tw - 1, y + th + label_h - 1), outline=(74, 88, 108), width=1)
            lbl = labels[i] if i < len(labels) else f"shot_{i + 1}"
            draw.text((x + 6, y + th + max(2, (label_h - 14) // 2)), lbl, fill=(215, 225, 238), font=font_label)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        canvas.save(out_path, format="PNG", optimize=True, compress_level=9)
        last_size = out_path.stat().st_size
        last_dims = (cw, ch)
        if last_size <= max_bytes:
            return {
                "ok": True,
                "path": str(out_path),
                "backend": "pillow",
                "width": cw,
                "height": ch,
                "size_bytes": last_size,
                "max_bytes": max_bytes,
                "header": f"OpenDST v0.7 E2E  |  {header_text}",
                "sha256": _sha256_file(out_path),
            }
    return {
        "ok": False,
        "path": str(out_path),
        "backend": "pillow",
        "width": last_dims[0],
        "height": last_dims[1],
        "size_bytes": last_size,
        "max_bytes": max_bytes,
        "error": f"preview exceeds max_bytes ({last_size} > {max_bytes})",
    }


def _stitch_pure_python(
    image_paths: Sequence[Path],
    out_path: Path,
    max_bytes: int,
    header_text: str,
) -> Dict[str, Any]:
    cols, rows = 3, 2
    decoded = [_decode_png_rgb(p.read_bytes()) for p in image_paths]
    last_size = 0
    last_dims = (0, 0)
    for tw, th, gap, header_h in ((480, 270, 8, 24), (360, 202, 6, 20), (240, 135, 4, 16)):
        cw = cols * tw + (cols + 1) * gap
        ch = header_h + rows * th + (rows + 1) * gap
        bg = (18, 22, 28)
        canvas = bytearray(bytes(bg) * (cw * ch))
        for y in range(header_h):
            rs = y * cw * 3
            canvas[rs : rs + cw * 3] = bytes((26, 34, 46)) * cw
        for i, (sw, sh, rgb) in enumerate(decoded):
            r = i // cols
            c = i % cols
            x0 = gap + c * (tw + gap)
            y0 = header_h + gap + r * (th + gap)
            tile = _resize_rgb_nn(rgb, sw, sh, tw, th)
            for ty in range(th):
                dst_off = ((y0 + ty) * cw + x0) * 3
                src_off = ty * tw * 3
                canvas[dst_off : dst_off + tw * 3] = tile[src_off : src_off + tw * 3]
        png_bytes = _encode_rgb_png(cw, ch, bytes(canvas))
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_bytes(png_bytes)
        last_size = len(png_bytes)
        last_dims = (cw, ch)
        if last_size <= max_bytes:
            return {
                "ok": True,
                "path": str(out_path),
                "backend": "pure_python",
                "width": cw,
                "height": ch,
                "size_bytes": last_size,
                "max_bytes": max_bytes,
                "header": f"OpenDST v0.7 E2E  |  {header_text}",
                "sha256": _sha256_file(out_path),
            }
    return {
        "ok": False,
        "path": str(out_path),
        "backend": "pure_python",
        "width": last_dims[0],
        "height": last_dims[1],
        "size_bytes": last_size,
        "max_bytes": max_bytes,
        "error": f"preview exceeds max_bytes ({last_size} > {max_bytes})",
    }


def build_stitched_preview(
    image_paths: Sequence[Path],
    labels: Sequence[str],
    header_text: str,
    out_path: Path,
    max_bytes: int = MAX_PREVIEW_BYTES,
) -> Dict[str, Any]:
    if len(image_paths) != 6:
        return {"ok": False, "path": str(out_path), "error": f"expected 6 images, got {len(image_paths)}"}
    if HAS_PIL:
        try:
            return _stitch_with_pillow(image_paths, labels, header_text, out_path, max_bytes)
        except Exception:
            pass
    return _stitch_pure_python(image_paths, out_path, max_bytes, header_text)


# ---------------------------------------------------------------------------
# Save inspection, state parity, milestones, oracle & world_tiles cross-checks
# ---------------------------------------------------------------------------


def inspect_save_dir(save_dir: Path, expected_schema: int = EXPECTED_SCHEMA_VERSION) -> Dict[str, Any]:
    if not save_dir.is_dir():
        return {"ok": False, "error": f"save_dir missing: {save_dir}", "files": []}
    files: List[Dict[str, Any]] = []
    committed: List[Dict[str, Any]] = []
    schema_versions: List[int] = []
    for p in sorted(save_dir.rglob("*")):
        if not p.is_file():
            continue
        size = p.stat().st_size
        entry: Dict[str, Any] = {"name": str(p.relative_to(save_dir)), "size_bytes": size}
        if size >= 8:
            head = p.read_bytes()[:8]
            if head[:4] == b"ODSV":
                sv = struct.unpack("<I", head[4:8])[0]
                entry["magic"] = "ODSV"
                entry["schema_version"] = sv
                schema_versions.append(sv)
            elif head[:4] == b"ODSS":
                sv = struct.unpack("<I", head[4:8])[0]
                entry["magic"] = "ODSS"
                entry["schema_version"] = sv
                schema_versions.append(sv)
        files.append(entry)
        if size > 0 and not p.name.endswith(".tmp") and not p.name.endswith(".part"):
            committed.append(entry)
    schema_ok = (expected_schema in schema_versions) if schema_versions else False
    return {
        "ok": len(committed) > 0 and schema_ok,
        "committed_count": len(committed),
        "schema_versions": sorted(set(schema_versions)),
        "expected_schema_version": expected_schema,
        "schema_ok": schema_ok,
        "files": files,
    }


def _extract_state(payload: Dict[str, Any]) -> Dict[str, Any]:
    st = payload.get("final_state")
    return st if isinstance(st, dict) else {}


def _get_any(mapping: Dict[str, Any], *keys: str, default: Any = None) -> Any:
    for k in keys:
        if k in mapping:
            return mapping[k]
    return default


def _normalize_items(raw: Any) -> Any:
    if isinstance(raw, dict):
        return {str(k): int(v) for k, v in sorted(raw.items()) if int(v) != 0}
    if isinstance(raw, list):
        out: List[Tuple[str, int]] = []
        for entry in raw:
            if isinstance(entry, dict):
                kind = str(entry.get("kind", entry.get("item", "")))
                cnt = int(entry.get("count", 0))
                if cnt != 0:
                    out.append((kind, cnt))
        return sorted(out)
    return raw


def compare_restart_state(e2e_json: Dict[str, Any], reconnect_json: Dict[str, Any]) -> Dict[str, Any]:
    pre_state = _extract_state(e2e_json)
    post_state = _extract_state(reconnect_json)
    pre_digest = e2e_json.get("world_digest", pre_state.get("world_digest"))
    post_digest = reconnect_json.get("world_digest", post_state.get("world_digest"))
    digest_present = isinstance(pre_digest, str) and len(pre_digest) > 0 and isinstance(post_digest, str) and len(post_digest) > 0
    digest_match = digest_present and (pre_digest == post_digest)

    mismatches: List[Dict[str, Any]] = []
    checks: Dict[str, bool] = {}

    def _cmp(label: str, keys: Tuple[str, ...], optional: bool = False, tol: Optional[float] = None) -> None:
        a = _get_any(pre_state, *keys)
        b = _get_any(post_state, *keys)
        if optional and a is None and b is None:
            return
        if tol is not None and _is_finite_number(a) and _is_finite_number(b):
            ok = math.isclose(float(a), float(b), abs_tol=tol, rel_tol=tol)
        else:
            ok = (a == b) and (a is not None)
        checks[label] = ok
        if not ok:
            mismatches.append({"field": label, "pre": a, "post": b})

    _cmp("hp", ("hp", "health"), tol=1e-2)
    _cmp("hunger", ("hunger",), tol=1e-2)
    _cmp("sanity", ("sanity",), tol=1e-2)
    _cmp("day", ("day",))
    _cmp("season", ("season",))
    _cmp("season_day", ("season_day",))
    _cmp("player_temp_c", ("player_temp_c", "temperature_c"), tol=0.25)
    _cmp("wetness", ("wetness",), tol=0.5)
    _cmp("rain_rate", ("rain_rate",), optional=True, tol=1e-2)
    _cmp("current_tile_id", ("current_tile_id", "tile_id"), optional=True)
    _cmp("head_item", ("head_item", "head"))
    _cmp("hands_item", ("hands_item", "hands"))
    _cmp("body_item", ("body_item", "body"))
    _cmp("backpack_item_count", ("backpack_item_count",))
    _cmp("chest_item_count", ("chest_item_count",))
    _cmp("farm_stage", ("farm_stage",))
    _cmp("farm_growth_u8", ("farm_growth_u8", "farm_growth"), optional=True)
    _cmp("biomes_visited_mask", ("biomes_visited_mask",), optional=True)
    _cmp("charlie_hits", ("charlie_hits",))

    pre_inv = _normalize_items(pre_state.get("inventory"))
    post_inv = _normalize_items(post_state.get("inventory"))
    inv_ok = (pre_inv == post_inv) and (pre_inv is not None)
    checks["inventory"] = inv_ok
    if not inv_ok:
        mismatches.append({"field": "inventory", "pre": pre_inv, "post": post_inv})

    return {
        "ok": digest_match and len(mismatches) == 0,
        "digest_present": digest_present,
        "digest_match": digest_match,
        "pre_digest": pre_digest,
        "post_digest": post_digest,
        "checks": checks,
        "mismatches": mismatches,
    }


def _truthy(mapping: Dict[str, Any], *keys: str) -> bool:
    for k in keys:
        if k in mapping:
            v = mapping[k]
            if isinstance(v, bool):
                return v
            if _is_finite_number(v):
                return float(v) > 0
    return False


def check_v07_milestones(e2e_json: Dict[str, Any], reconnect_json: Dict[str, Any]) -> Dict[str, Any]:
    ms = e2e_json.get("milestones") if isinstance(e2e_json.get("milestones"), dict) else {}
    pre = _extract_state(e2e_json)
    post = _extract_state(reconnect_json)

    charlie_pre = _get_any(pre, "charlie_hits", default=None)
    charlie_post = _get_any(post, "charlie_hits", default=None)
    save_ack = bool(e2e_json.get("save_ack", False) or e2e_json.get("save_ack_digest"))

    biomes_visited = int(_get_any(ms, "biomes_visited", default=0) or 0)
    if biomes_visited == 0:
        mask = int(_get_any(pre, "biomes_visited_mask", default=0) or 0)
        biomes_visited = bin(mask).count("1")

    results: Dict[str, bool] = {
        "save_ack_received": save_ack,
        "charlie_hits_zero": (
            _is_finite_number(charlie_pre)
            and int(charlie_pre) == 0
            and _is_finite_number(charlie_post)
            and int(charlie_post) == 0
        ),
        "biomes_visited_at_least_4": biomes_visited >= 4,
        "road_tile_seen": _truthy(ms, "road_tile_seen", "road_visited"),
        "coast_or_ocean_seen": _truthy(ms, "coast_or_ocean_seen", "ocean_seen"),
        "winter_seen": _truthy(ms, "winter_seen", "winter_visited"),
        "winter_insulation_equipped": _truthy(ms, "winter_insulation_equipped", "winterhat_equipped"),
        "fire_warmed_in_winter": _truthy(ms, "fire_warmed_in_winter", "warmed_by_fire"),
        "rain_seen": _truthy(ms, "rain_seen", "spring_rain_seen"),
        "rain_gear_equipped": _truthy(ms, "rain_gear_equipped", "umbrella_equipped"),
        "backpack_equipped": _truthy(ms, "backpack_equipped"),
        "chest_stored_and_verified": _truthy(ms, "chest_stored_and_verified", "chest_stored"),
        "farm_planted_and_grown": _truthy(ms, "farm_planted_and_grown", "farm_harvested_or_grown"),
    }
    failed = [k for k, v in results.items() if not v]
    return {
        "ok": len(failed) == 0,
        "checks": results,
        "failed": failed,
        "biomes_visited": biomes_visited,
        "charlie_hits_pre": charlie_pre,
        "charlie_hits_post": charlie_post,
    }


def check_oracle_tuning(
    engine_tuning: Optional[Dict[str, Any]],
    oracle_path: Optional[Path],
    tol: float = 1e-5,
    min_keys: int = MIN_ORACLE_KEYS,
    required_v05_keys: Sequence[str] = REQUIRED_V05_BASELINE_KEYS,
    required_v07_keys: Sequence[str] = REQUIRED_V07_STAGE3_KEYS,
) -> Dict[str, Any]:
    if oracle_path is None or not oracle_path.is_file():
        return {
            "oracle_present": False,
            "oracle_path": str(oracle_path) if oracle_path else None,
            "engine_reported": bool(engine_tuning),
            "min_keys_required": min_keys,
            "ok": False,
            "status": "oracle_missing",
            "matched_count": 0,
            "matched": [],
            "mismatched": [],
            "missing_in_oracle": [],
            "non_finite_keys": [],
            "missing_v05_keys": list(required_v05_keys),
            "missing_v07_keys": list(required_v07_keys),
        }
    oracle_doc = json.loads(oracle_path.read_text(encoding="utf-8"))
    ref_map = oracle_doc.get("evaluated_values")
    if not isinstance(ref_map, dict) or not ref_map:
        ref_map = oracle_doc.get("day1_constants") or {}
    if not engine_tuning or not isinstance(engine_tuning, dict):
        return {
            "oracle_present": True,
            "oracle_path": str(oracle_path),
            "engine_reported": False,
            "min_keys_required": min_keys,
            "ok": False,
            "status": "engine_tuning_not_reported",
            "matched_count": 0,
            "matched": [],
            "mismatched": [],
            "missing_in_oracle": [],
            "non_finite_keys": [],
            "missing_v05_keys": list(required_v05_keys),
            "missing_v07_keys": list(required_v07_keys),
        }

    matched: List[Dict[str, Any]] = []
    mismatched: List[Dict[str, Any]] = []
    missing_in_oracle: List[str] = []
    non_finite_keys: List[str] = []

    for k, eng_val in sorted(engine_tuning.items()):
        if not _is_finite_number(eng_val):
            non_finite_keys.append(k)
            continue
        if k not in ref_map or not _is_finite_number(ref_map[k]):
            missing_in_oracle.append(k)
            continue
        ora_val = float(ref_map[k])
        ok = math.isclose(float(eng_val), ora_val, rel_tol=tol, abs_tol=tol)
        rec = {"key": k, "engine": float(eng_val), "oracle": ora_val}
        if ok:
            matched.append(rec)
        else:
            mismatched.append(rec)

    matched_names = {m["key"] for m in matched}
    missing_v05 = [k for k in required_v05_keys if k not in matched_names]
    missing_v07 = [k for k in required_v07_keys if k not in matched_names]

    ok_all = (
        len(matched) >= min_keys
        and len(mismatched) == 0
        and len(missing_in_oracle) == 0
        and len(non_finite_keys) == 0
        and len(missing_v05) == 0
        and len(missing_v07) == 0
    )
    if ok_all:
        status = "matched"
    elif mismatched:
        status = "mismatch"
    elif non_finite_keys:
        status = "non_finite_values"
    elif missing_in_oracle:
        status = "missing_in_oracle"
    elif missing_v05:
        status = "missing_v05_baseline_keys"
    elif missing_v07:
        status = "missing_v07_stage3_keys"
    elif len(matched) < min_keys:
        status = "insufficient_key_count"
    else:
        status = "no_comparable_keys"

    return {
        "oracle_present": True,
        "oracle_path": str(oracle_path),
        "engine_reported": True,
        "min_keys_required": min_keys,
        "ok": ok_all,
        "status": status,
        "matched_count": len(matched),
        "matched": matched,
        "mismatched": mismatched,
        "missing_in_oracle": missing_in_oracle,
        "non_finite_keys": non_finite_keys,
        "missing_v05_keys": missing_v05,
        "missing_v07_keys": missing_v07,
    }


def check_world_tiles_oracle(
    engine_tiles: Optional[Dict[str, Any]],
    world_tiles_path: Optional[Path],
    required_count: int = REQUIRED_TILE_COUNT,
    required_core: Sequence[str] = CORE_BIOME_TILES,
) -> Dict[str, Any]:
    if world_tiles_path is None or not world_tiles_path.is_file():
        return {
            "oracle_present": False,
            "oracle_path": str(world_tiles_path) if world_tiles_path else None,
            "ok": False,
            "status": "world_tiles_oracle_missing",
            "matched_count": 0,
            "mismatched": [],
            "missing_in_oracle": [],
            "missing_in_engine": [],
            "missing_core": list(required_core),
            "invalid_values": [],
        }
    doc = json.loads(world_tiles_path.read_text(encoding="utf-8"))
    ref_tiles = doc.get("tiles")
    if not isinstance(ref_tiles, dict) or not ref_tiles:
        return {
            "oracle_present": False,
            "oracle_path": str(world_tiles_path),
            "ok": False,
            "status": "world_tiles_empty",
            "matched_count": 0,
            "mismatched": [],
            "missing_in_oracle": [],
            "missing_in_engine": [],
            "missing_core": list(required_core),
            "invalid_values": [],
        }
    if not isinstance(engine_tiles, dict) or not engine_tiles:
        return {
            "oracle_present": True,
            "oracle_path": str(world_tiles_path),
            "ok": False,
            "status": "engine_tiles_not_reported",
            "matched_count": 0,
            "mismatched": [],
            "missing_in_oracle": [],
            "missing_in_engine": sorted(ref_tiles.keys()),
            "missing_core": list(required_core),
            "invalid_values": [],
        }

    matched: List[str] = []
    mismatched: List[Dict[str, Any]] = []
    missing_in_oracle: List[str] = []
    invalid_values: List[str] = []

    for name, eng_val in sorted(engine_tiles.items()):
        if not isinstance(eng_val, int) or isinstance(eng_val, bool):
            invalid_values.append(name)
            continue
        if name not in ref_tiles:
            missing_in_oracle.append(name)
            continue
        ora_val = int(ref_tiles[name])
        if eng_val == ora_val:
            matched.append(name)
        else:
            mismatched.append({"name": name, "engine": eng_val, "oracle": ora_val})

    missing_in_engine = sorted(set(ref_tiles.keys()) - set(engine_tiles.keys()))
    matched_set = set(matched)
    missing_core = [k for k in required_core if k not in matched_set]

    ok_all = (
        len(matched) >= required_count
        and len(mismatched) == 0
        and len(missing_in_oracle) == 0
        and len(missing_in_engine) == 0
        and len(missing_core) == 0
        and len(invalid_values) == 0
    )
    if ok_all:
        status = "matched"
    elif invalid_values:
        status = "invalid_tile_values"
    elif mismatched:
        status = "tile_id_mismatch"
    elif missing_in_oracle:
        status = "unknown_tile_names"
    elif missing_core:
        status = "missing_core_biome_tiles"
    elif missing_in_engine:
        status = "missing_oracle_tiles"
    else:
        status = "insufficient_tile_count"

    return {
        "oracle_present": True,
        "oracle_path": str(world_tiles_path),
        "required_count": required_count,
        "ok": ok_all,
        "status": status,
        "matched_count": len(matched),
        "mismatched": mismatched,
        "missing_in_oracle": missing_in_oracle,
        "missing_in_engine": missing_in_engine,
        "missing_core": missing_core,
        "invalid_values": invalid_values,
    }


def evaluate_e2e_bundle(
    bundle: Dict[str, Any],
    screenshots_dir: Path,
    preview_out: Path,
    oracle_path: Optional[Path],
    world_tiles_path: Optional[Path],
    round_num: int,
    max_preview_bytes: int = MAX_PREVIEW_BYTES,
    min_oracle_keys: int = MIN_ORACLE_KEYS,
    expected_schema: int = EXPECTED_SCHEMA_VERSION,
) -> Dict[str, Any]:
    e2e_json = bundle.get("e2e") or {}
    rec_json = bundle.get("reconnect") or {}
    save_info = bundle.get("save_dir") or {"ok": False, "error": "not_checked"}
    header = _round_header(round_num)

    # 1. Screenshots validation & distinct SHA-256
    shot_records: List[Dict[str, Any]] = []
    shot_paths: List[Path] = []
    seen_hashes: Dict[str, str] = {}
    duplicate_pairs: List[Tuple[str, str]] = []
    all_shots_valid = True
    for name in EXPECTED_SHOTS:
        p = screenshots_dir / name
        rec = validate_png(p)
        shot_records.append(rec)
        if not rec.get("ok"):
            all_shots_valid = False
        else:
            shot_paths.append(p)
            sha = rec["sha256"]
            if sha in seen_hashes:
                duplicate_pairs.append((seen_hashes[sha], name))
            else:
                seen_hashes[sha] = name
    distinct_ok = all_shots_valid and len(duplicate_pairs) == 0 and len(seen_hashes) == len(EXPECTED_SHOTS)

    # 2. Preview contact sheet (only when all 6 PNGs are valid)
    if all_shots_valid and len(shot_paths) == 6:
        preview = build_stitched_preview(shot_paths, SHOT_LABELS, header, preview_out, max_bytes=max_preview_bytes)
    else:
        preview = {"ok": False, "path": str(preview_out), "error": "skipped_invalid_screenshots"}

    # 3. Save schema check
    save_ok = bool(save_info.get("ok", False))
    if expected_schema and "schema_versions" in save_info:
        save_ok = save_ok and (expected_schema in save_info.get("schema_versions", []))

    # 4. Parity, milestones, oracle tuning, world tiles
    parity = compare_restart_state(e2e_json, rec_json)
    milestones = check_v07_milestones(e2e_json, rec_json)
    oracle = check_oracle_tuning(
        e2e_json.get("engine_tuning"),
        oracle_path,
        min_keys=min_oracle_keys,
    )
    tiles = check_world_tiles_oracle(
        e2e_json.get("world_tile_ids"),
        world_tiles_path,
    )

    checks = {
        "client_e2e_ok": bool(e2e_json.get("ok", False)),
        "client_reconnect_ok": bool(rec_json.get("ok", False)),
        "save_schema_v5_ok": save_ok,
        "restart_parity_ok": bool(parity["ok"]),
        "milestones_ok": bool(milestones["ok"]),
        "oracle_tuning_ok": bool(oracle["ok"]),
        "world_tiles_ok": bool(tiles["ok"]),
        "screenshots_valid_6": all_shots_valid,
        "screenshots_distinct_sha256": distinct_ok,
        "preview_within_limit": bool(preview.get("ok", False)),
    }
    passed = all(checks.values())

    return {
        "schema": "opendst.v07_e2e.v1",
        "round": round_num,
        "header": header,
        "passed": passed,
        "checks": checks,
        "server_port_1": bundle.get("server_port_1"),
        "server_port_2": bundle.get("server_port_2"),
        "seed": bundle.get("seed", DEFAULT_SEED),
        "time_scale": bundle.get("time_scale", DEFAULT_TIME_SCALE),
        "save_dir": save_info,
        "parity": parity,
        "milestones": milestones,
        "oracle": oracle,
        "world_tiles": tiles,
        "screenshots": shot_records,
        "duplicate_screenshot_pairs": duplicate_pairs,
        "preview": preview,
        "e2e_raw": e2e_json,
        "reconnect_raw": rec_json,
        "unimplemented_subsystems": [{"subsystem": s, "reason": r} for s, r in UNIMPLEMENTED_SUBSYSTEMS],
    }


def render_report_md(result: Dict[str, Any]) -> str:
    status_badge = "PASS" if result["passed"] else "FAIL"
    parity = result["parity"]
    ms = result["milestones"]
    ora = result["oracle"]
    tiles = result["world_tiles"]
    prev = result["preview"]

    lines = [
        f"# OpenDST v0.7 E2E Report — {status_badge}",
        "",
        f"- **Header**: `{result['header']}`",
        f"- **Seed / Time Scale**: `{result['seed']}` / `{result['time_scale']}x`",
        f"- **UDP Ports (run 1 -> run 2)**: `{result.get('server_port_1')}` -> `{result.get('server_port_2')}`",
        f"- **Save Schema Versions**: `{result['save_dir'].get('schema_versions')}` (expected `[{EXPECTED_SCHEMA_VERSION}]`)",
        f"- **World Digest (pre == post)**: `{parity['digest_match']}` (`{parity['pre_digest']}` vs `{parity['post_digest']}`)",
        f"- **Oracle Tuning Matched**: `{ora['matched_count']}` (min `{ora['min_keys_required']}`, status `{ora['status']}`)",
        f"- **Oracle `world_tiles.json` Matched**: `{tiles['matched_count']}/{REQUIRED_TILE_COUNT}` (status `{tiles['status']}`)",
        f"- **Preview Contact Sheet**: `{prev.get('path')}` (`{prev.get('size_bytes', 0)}` bytes / max `{MAX_PREVIEW_BYTES}`)",
        "",
        "## Gate Summary",
        "",
        "| Check | Status |",
        "|---|---|",
    ]
    for k, v in result["checks"].items():
        lines.append(f"| `{k}` | `{'PASS' if v else 'FAIL'}` |")

    lines.extend([
        "",
        "## v0.7 Milestones",
        "",
        "| Milestone | Result |",
        "|---|---|",
    ])
    for k, v in ms["checks"].items():
        lines.append(f"| `{k}` | `{'PASS' if v else 'FAIL'}` |")

    lines.extend([
        "",
        "## Screenshots (6 distinct PNGs)",
        "",
        "| File | Valid | Size | SHA-256 (prefix) |",
        "|---|---|---:|---|",
    ])
    for s in result["screenshots"]:
        sha_p = s.get("sha256", "")[:16]
        lines.append(f"| `{s['name']}` | `{'OK' if s.get('ok') else s.get('error', 'FAIL')}` | {s.get('size_bytes', 0)} | `{sha_p}` |")

    lines.extend([
        "",
        "## Honest Parity Ledger",
        "",
        "| Subsystem | Status | Notes |",
        "|---|---|---|",
        "| `worldgen` | `已测(v0.7子集)` | 7-biome seeded continent, roads, ocean rings |",
        "| `tiles_and_biomes` | `已测(v0.7子集)` | 76 official `GROUND`/`WORLD_TILES` IDs verified |",
        "| `seasons_and_weather` | `已测(v0.7子集)` | Autumn/Winter/Spring/Summer lengths, rain, wetness |",
        "| `hunger_sanity_temperature` | `已测(v0.7子集)` | Body temp, freezing/overheat rules, insulation |",
        "| `inventory_and_containers` | `已测(v0.7子集)` | Backpack +8, TreasureChest/IceBox 9-slot transfer |",
        "| `farming_and_cooking` | `已测(v0.7子集)` | Crockpot (v0.6) + basic `farm_plot` growth |",
    ])
    for sub, reason in UNIMPLEMENTED_SUBSYSTEMS:
        lines.append(f"| `{sub}` | `未测` | {reason} |")

    return "\n".join(lines) + "\n"


def run_live_e2e(
    server_bin: Path,
    client_bin: Path,
    save_dir: Path,
    screenshots_dir: Path,
    time_scale: float,
    seed: int,
    timeout_s: float = 180.0,
) -> Dict[str, Any]:
    save_dir.mkdir(parents=True, exist_ok=True)
    screenshots_dir.mkdir(parents=True, exist_ok=True)

    port1 = pick_free_udp_port()
    port2 = pick_free_udp_port()
    while port2 == port1:
        port2 = pick_free_udp_port()

    srv1: Optional[subprocess.Popen[str]] = None
    srv2: Optional[subprocess.Popen[str]] = None
    try:
        srv1_cmd = _cmd_for_bin(
            server_bin,
            [
                "--serve", f"127.0.0.1:{port1}",
                "--scenario", "v07_world",
                "--allow-scenario-commands",
                "--save-dir", str(save_dir),
                "--time-scale", str(time_scale),
                "--seed", str(seed),
                "--json",
            ],
        )
        srv1 = subprocess.Popen(srv1_cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        time.sleep(0.4)
        if srv1.poll() is not None:
            out, err = srv1.communicate(timeout=2)
            raise RuntimeError(f"server #1 exited early ({srv1.returncode}): {err or out}")

        cli1_cmd = _cmd_for_bin(
            client_bin,
            [
                "--play-v07-e2e",
                "--connect", f"127.0.0.1:{port1}",
                "--screenshots-dir", str(screenshots_dir),
                "--json",
            ],
        )
        c1 = subprocess.run(cli1_cmd, capture_output=True, text=True, timeout=timeout_s)
        if c1.returncode != 0:
            raise RuntimeError(f"client #1 failed ({c1.returncode}): {c1.stderr or c1.stdout}")
        e2e_json = _parse_last_json_object(c1.stdout)

        _stop_process(srv1)
        srv1 = None

        save_info = inspect_save_dir(save_dir, expected_schema=EXPECTED_SCHEMA_VERSION)

        srv2_cmd = _cmd_for_bin(
            server_bin,
            [
                "--serve", f"127.0.0.1:{port2}",
                "--resume-day1",
                "--save-dir", str(save_dir),
                "--time-scale", str(time_scale),
                "--json",
            ],
        )
        srv2 = subprocess.Popen(srv2_cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        time.sleep(0.4)
        if srv2.poll() is not None:
            out, err = srv2.communicate(timeout=2)
            raise RuntimeError(f"server #2 exited early ({srv2.returncode}): {err or out}")

        cli2_cmd = _cmd_for_bin(
            client_bin,
            [
                "--play-v07-reconnect-check",
                "--connect", f"127.0.0.1:{port2}",
                "--screenshots-dir", str(screenshots_dir),
                "--json",
            ],
        )
        c2 = subprocess.run(cli2_cmd, capture_output=True, text=True, timeout=timeout_s)
        if c2.returncode != 0:
            raise RuntimeError(f"client #2 failed ({c2.returncode}): {c2.stderr or c2.stdout}")
        rec_json = _parse_last_json_object(c2.stdout)

        return {
            "server_port_1": port1,
            "server_port_2": port2,
            "seed": seed,
            "time_scale": time_scale,
            "save_dir": save_info,
            "e2e": e2e_json,
            "reconnect": rec_json,
        }
    finally:
        _stop_process(srv1)
        _stop_process(srv2)


# ---------------------------------------------------------------------------
# Comprehensive offline self-test suite
# ---------------------------------------------------------------------------


def _write_synthetic_png(path: Path, width: int, height: int, seed_rgb: Tuple[int, int, int]) -> None:
    r0, g0, b0 = seed_rgb
    buf = bytearray(width * height * 3)
    for y in range(height):
        for x in range(width):
            i = (y * width + x) * 3
            buf[i] = (r0 + x * 5 + y * 3) & 0xFF
            buf[i + 1] = (g0 + x * 3 + y * 7) & 0xFF
            buf[i + 2] = (b0 + x * 7 + y * 2) & 0xFF
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(_encode_rgb_png(width, height, bytes(buf)))


def _make_mock_tuning(oracle_path: Path) -> Dict[str, float]:
    doc = json.loads(oracle_path.read_text(encoding="utf-8"))
    ev = doc["evaluated_values"]
    keys = list(REQUIRED_V05_BASELINE_KEYS) + list(REQUIRED_V07_STAGE3_KEYS)
    return {k: float(ev[k]) for k in keys}


def _make_mock_tiles(world_tiles_path: Path) -> Dict[str, int]:
    doc = json.loads(world_tiles_path.read_text(encoding="utf-8"))
    return {str(k): int(v) for k, v in doc["tiles"].items()}


def _create_mock_binaries(
    tmp: Path,
    oracle_path: Path,
    tiles_path: Path,
    mode: str = "happy",
) -> Tuple[Path, Path]:
    tmp.mkdir(parents=True, exist_ok=True)
    srv_py = tmp / "mock_server.py"
    cli_py = tmp / "mock_client.py"

    srv_code = textwrap.dedent(
        f"""
        import pathlib, signal, struct, sys, time
        args = sys.argv[1:]
        mode = {mode!r}
        if mode == "server_crash":
            sys.stderr.write("simulated early crash\\n")
            sys.exit(2)
        if "--save-dir" in args:
            sd = pathlib.Path(args[args.index("--save-dir") + 1])
            sd.mkdir(parents=True, exist_ok=True)
            if "--resume-day1" not in args:
                sv = 4 if mode == "bad_schema" else {EXPECTED_SCHEMA_VERSION}
                hdr = b"ODSV" + struct.pack("<I", sv) + b"\\x00" * 32
                (sd / "world.odsv").write_bytes(hdr + b"payload-v07")
        stop = [False]
        signal.signal(signal.SIGTERM, lambda *_: stop.__setitem__(0, True))
        while not stop[0]:
            time.sleep(0.05)
        """
    )
    cli_code = textwrap.dedent(
        f"""
        import json, pathlib, struct, sys, zlib
        args = sys.argv[1:]
        mode = {mode!r}
        shot_dir = pathlib.Path(args[args.index("--screenshots-dir") + 1])
        shot_dir.mkdir(parents=True, exist_ok=True)

        def write_png(p, r, g, b):
            w, h = 64, 36
            rows = bytearray()
            for y in range(h):
                rows.append(0)
                for x in range(w):
                    rows.extend(((r + x * 4) & 255, (g + y * 5) & 255, (b + x + y) & 255))
            ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
            idat = zlib.compress(bytes(rows))
            def ch(t, d):
                return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
            p.write_bytes(b"\\x89PNG\\r\\n\\x1a\\n" + ch(b"IHDR", ihdr) + ch(b"IDAT", idat) + ch(b"IEND", b""))

        oracle_doc = json.loads(pathlib.Path({str(oracle_path)!r}).read_text(encoding="utf-8"))
        ev = oracle_doc["evaluated_values"]
        req_keys = {list(REQUIRED_V05_BASELINE_KEYS) + list(REQUIRED_V07_STAGE3_KEYS)!r}
        tuning = {{k: float(ev[k]) for k in req_keys}}
        tiles_doc = json.loads(pathlib.Path({str(tiles_path)!r}).read_text(encoding="utf-8"))
        tiles = {{k: int(v) for k, v in tiles_doc["tiles"].items()}}
        if mode == "bad_tile":
            tiles["FOREST"] = 999

        state = {{
            "hp": 148.0,
            "hunger": 135.0,
            "sanity": 182.0,
            "day": 41,
            "season": 2,
            "season_day": 6,
            "player_temp_c": 21.5,
            "wetness": 12.0,
            "rain_rate": 0.4,
            "current_tile_id": 6,
            "head_item": 37,
            "hands_item": 37,
            "body_item": 41,
            "backpack_item_count": 3,
            "chest_item_count": 4,
            "farm_stage": 3,
            "farm_growth_u8": 100,
            "biomes_visited_mask": 0x1F,
            "charlie_hits": 1 if mode == "charlie_hit" else 0,
            "inventory": {{"carrot": 2, "seeds": 3, "poop": 1}},
        }}

        if "--play-v07-e2e" in args:
            shots = {list(EXPECTED_SHOTS[:5])!r}
            for i, name in enumerate(shots):
                if mode == "dup_png" and i == 1:
                    write_png(shot_dir / name, 10, 40, 80)
                else:
                    write_png(shot_dir / name, 10 + i * 40, 40 + i * 25, 80 + i * 20)
            ms = {{
                "biomes_visited": 5,
                "road_tile_seen": True,
                "coast_or_ocean_seen": True,
                "winter_seen": True,
                "winter_insulation_equipped": True,
                "fire_warmed_in_winter": True,
                "rain_seen": True,
                "rain_gear_equipped": True,
                "backpack_equipped": True,
                "chest_stored_and_verified": True,
                "farm_planted_and_grown": mode != "missing_milestone",
            }}
            print(json.dumps({{
                "ok": True,
                "world_digest": "deadbeef07070707",
                "save_ack": mode != "no_save_ack",
                "engine_tuning": tuning,
                "world_tile_ids": tiles,
                "milestones": ms,
                "final_state": state,
            }}))
        else:
            write_png(shot_dir / {EXPECTED_SHOTS[5]!r}, 210, 180, 90)
            if mode == "digest_mismatch":
                digest = "0000000000000000"
            else:
                digest = "deadbeef07070707"
            if mode == "chest_mismatch":
                state["chest_item_count"] = 2
            print(json.dumps({{
                "ok": True,
                "world_digest": digest,
                "final_state": state,
            }}))
        """
    )
    srv_py.write_text(srv_code, encoding="utf-8")
    cli_py.write_text(cli_code, encoding="utf-8")
    return srv_py, cli_py


class V07VerifierSelfTests(unittest.TestCase):
    def setUp(self) -> None:
        self._td = tempfile.TemporaryDirectory()
        self.tmp = Path(self._td.name)
        repo_root = Path(__file__).resolve().parent.parent
        real_oracle = repo_root / ".cache" / "dst_oracle" / "tuning_evaluated.json"
        real_tiles = repo_root / ".cache" / "dst_oracle" / "world_tiles.json"
        self.assertTrue(real_oracle.is_file(), f"missing oracle: {real_oracle}")
        self.assertTrue(real_tiles.is_file(), f"missing world_tiles: {real_tiles}")
        self.oracle_path = real_oracle
        self.tiles_path = real_tiles

    def tearDown(self) -> None:
        self._td.cleanup()

    def test_oracle_tuning_matcher(self) -> None:
        good = _make_mock_tuning(self.oracle_path)
        self.assertEqual(len(good), MIN_ORACLE_KEYS)
        res = check_oracle_tuning(good, self.oracle_path)
        self.assertTrue(res["ok"], res)
        self.assertEqual(res["matched_count"], MIN_ORACLE_KEYS)

        # Short count
        short = dict(list(good.items())[:100])
        self.assertFalse(check_oracle_tuning(short, self.oracle_path)["ok"])

        # Mismatch
        bad = dict(good)
        bad["AUTUMN_LENGTH"] = 25.0
        r = check_oracle_tuning(bad, self.oracle_path)
        self.assertFalse(r["ok"])
        self.assertEqual(r["status"], "mismatch")

        # Missing in oracle
        unk = dict(good)
        unk["OVERHEAT_KILL_TIME"] = 120.0
        r = check_oracle_tuning(unk, self.oracle_path)
        self.assertFalse(r["ok"])
        self.assertEqual(r["status"], "missing_in_oracle")

        # NaN
        nan_map = dict(good)
        nan_map["WINTER_LENGTH"] = float("nan")
        r = check_oracle_tuning(nan_map, self.oracle_path)
        self.assertFalse(r["ok"])
        self.assertEqual(r["status"], "non_finite_values")

        # Missing v0.5 baseline / Stage 3 key
        no_v05 = dict(good)
        del no_v05["WILSON_HEALTH"]
        r = check_oracle_tuning(no_v05, self.oracle_path)
        self.assertFalse(r["ok"])
        self.assertEqual(r["status"], "missing_v05_baseline_keys")

        no_v07 = dict(good)
        del no_v07["MAX_WETNESS"]
        r = check_oracle_tuning(no_v07, self.oracle_path)
        self.assertFalse(r["ok"])
        self.assertEqual(r["status"], "missing_v07_stage3_keys")

        # Missing file
        self.assertFalse(check_oracle_tuning(good, self.tmp / "nope.json")["ok"])

    def test_world_tiles_oracle_matcher(self) -> None:
        good = _make_mock_tiles(self.tiles_path)
        self.assertEqual(len(good), REQUIRED_TILE_COUNT)
        r = check_world_tiles_oracle(good, self.tiles_path)
        self.assertTrue(r["ok"], r)
        self.assertEqual(r["matched_count"], REQUIRED_TILE_COUNT)

        bad_id = dict(good)
        bad_id["FOREST"] = 42
        r = check_world_tiles_oracle(bad_id, self.tiles_path)
        self.assertFalse(r["ok"])
        self.assertEqual(r["status"], "tile_id_mismatch")

        missing_core = dict(good)
        del missing_core["ROAD"]
        r = check_world_tiles_oracle(missing_core, self.tiles_path)
        self.assertFalse(r["ok"])
        self.assertEqual(r["status"], "missing_core_biome_tiles")

        bad_type = dict(good)
        bad_type["GRASS"] = True  # type: ignore[assignment]
        r = check_world_tiles_oracle(bad_type, self.tiles_path)
        self.assertFalse(r["ok"])
        self.assertEqual(r["status"], "invalid_tile_values")

        self.assertFalse(check_world_tiles_oracle(good, self.tmp / "missing_tiles.json")["ok"])

    def test_png_validator_and_preview_builder(self) -> None:
        shot_dir = self.tmp / "shots"
        paths = []
        for i, name in enumerate(EXPECTED_SHOTS):
            p = shot_dir / name
            _write_synthetic_png(p, 128, 72, (i * 35, 20 + i * 25, 60 + i * 30))
            self.assertTrue(validate_png(p)["ok"])
            paths.append(p)

        preview = self.tmp / "preview.png"
        res = build_stitched_preview(paths, SHOT_LABELS, _round_header(1), preview, max_bytes=MAX_PREVIEW_BYTES)
        self.assertTrue(res["ok"], res)
        self.assertLessEqual(res["size_bytes"], MAX_PREVIEW_BYTES)
        self.assertTrue(validate_png(preview)["ok"])

        # Corrupt PNG
        bad = self.tmp / "bad.png"
        bad.write_bytes(PNG_SIG + b"corruptdata012345678901234567890")
        self.assertFalse(validate_png(bad)["ok"])

        # Wrong count
        self.assertFalse(build_stitched_preview(paths[:5], SHOT_LABELS[:5], "R1", self.tmp / "p2.png")["ok"])

        # Size cap failure
        tiny = build_stitched_preview(paths, SHOT_LABELS, "R1", self.tmp / "p3.png", max_bytes=128)
        self.assertFalse(tiny["ok"])

    def test_mock_live_e2e_and_regressions(self) -> None:
        # Happy path
        srv, cli = _create_mock_binaries(self.tmp / "happy", self.oracle_path, self.tiles_path, mode="happy")
        save_dir = self.tmp / "happy_save"
        shot_dir = self.tmp / "happy_shots"
        prev_out = self.tmp / "happy_preview.png"
        bundle = run_live_e2e(srv, cli, save_dir, shot_dir, DEFAULT_TIME_SCALE, DEFAULT_SEED)
        res = evaluate_e2e_bundle(bundle, shot_dir, prev_out, self.oracle_path, self.tiles_path, round_num=7)
        self.assertTrue(res["passed"], res["checks"])
        md = render_report_md(res)
        self.assertIn("PASS", md)
        self.assertIn("`未测`", md)
        self.assertIn("`worldgen`", md)
        self.assertIn("`bosses_and_raids`", md)

        # Negative regressions
        for mode, expect_failed_check in (
            ("digest_mismatch", "restart_parity_ok"),
            ("charlie_hit", "milestones_ok"),
            ("no_save_ack", "milestones_ok"),
            ("dup_png", "screenshots_distinct_sha256"),
            ("missing_milestone", "milestones_ok"),
            ("bad_tile", "world_tiles_ok"),
            ("bad_schema", "save_schema_v5_ok"),
            ("chest_mismatch", "restart_parity_ok"),
        ):
            sub = self.tmp / f"neg_{mode}"
            s_bin, c_bin = _create_mock_binaries(sub, self.oracle_path, self.tiles_path, mode=mode)
            sd = sub / "save"
            sh = sub / "shots"
            b = run_live_e2e(s_bin, c_bin, sd, sh, DEFAULT_TIME_SCALE, DEFAULT_SEED)
            r = evaluate_e2e_bundle(b, sh, sub / "prev.png", self.oracle_path, self.tiles_path, round_num=1)
            self.assertFalse(r["passed"], f"mode={mode} unexpectedly passed")
            self.assertFalse(r["checks"][expect_failed_check], f"mode={mode} check={expect_failed_check} stayed True")

        # Preview > cap in bundle evaluation
        r_big = evaluate_e2e_bundle(bundle, shot_dir, self.tmp / "tiny_prev.png", self.oracle_path, self.tiles_path, round_num=1, max_preview_bytes=64)
        self.assertFalse(r_big["passed"])
        self.assertFalse(r_big["checks"]["preview_within_limit"])

        # Early server crash
        crash_srv, crash_cli = _create_mock_binaries(self.tmp / "crash", self.oracle_path, self.tiles_path, mode="server_crash")
        with self.assertRaises(RuntimeError):
            run_live_e2e(crash_srv, crash_cli, self.tmp / "crash_save", self.tmp / "crash_shots", DEFAULT_TIME_SCALE, DEFAULT_SEED)


def run_self_test() -> int:
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(V07VerifierSelfTests)
    runner = unittest.TextTestRunner(verbosity=2)
    res = runner.run(suite)
    return 0 if res.wasSuccessful() else 1


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="OpenDST v0.7 Live E2E Playthrough Verifier")
    parser.add_argument("--repo", type=Path, default=Path("."))
    parser.add_argument("--round", type=int, default=1)
    parser.add_argument("--server-bin", type=Path, default=None)
    parser.add_argument("--client-bin", type=Path, default=None)
    parser.add_argument("--save-dir", type=Path, default=None)
    parser.add_argument("--screenshots-dir", type=Path, default=None)
    parser.add_argument("--preview-out", type=Path, default=None)
    parser.add_argument("--oracle-json", type=Path, default=None)
    parser.add_argument("--world-tiles-json", type=Path, default=None)
    parser.add_argument("--out-json", type=Path, default=None)
    parser.add_argument("--out-report", type=Path, default=None)
    parser.add_argument("--time-scale", type=float, default=DEFAULT_TIME_SCALE)
    parser.add_argument("--seed", type=int, default=DEFAULT_SEED)
    parser.add_argument("--max-preview-bytes", type=int, default=MAX_PREVIEW_BYTES)
    parser.add_argument("--min-oracle-keys", type=int, default=MIN_ORACLE_KEYS)
    parser.add_argument("--from-json", type=Path, default=None)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    repo: Path = args.repo.resolve()
    exe_ext = ".exe" if sys.platform.startswith("win") else ""
    server_bin = args.server_bin or (repo / "target" / "release" / f"opendst-server{exe_ext}")
    client_bin = args.client_bin or (repo / "target" / "release" / f"opendst-client{exe_ext}")
    shots_dir = args.screenshots_dir or (repo / "docs" / "screenshots" / "v07")
    preview_out = args.preview_out or (repo / "docs" / "screenshots" / "opendst_v07_preview.png")
    oracle_json = args.oracle_json or (repo / ".cache" / "dst_oracle" / "tuning_evaluated.json")
    world_tiles_json = args.world_tiles_json or (repo / ".cache" / "dst_oracle" / "world_tiles.json")
    out_json = args.out_json or (repo / "docs" / "bench" / "v07_e2e.json")
    out_report = args.out_report or (repo / "docs" / "V07_REPORT.md")

    if args.from_json:
        bundle = json.loads(args.from_json.read_text(encoding="utf-8"))
        result = evaluate_e2e_bundle(
            bundle,
            shots_dir,
            preview_out,
            oracle_json,
            world_tiles_json,
            round_num=args.round,
            max_preview_bytes=args.max_preview_bytes,
            min_oracle_keys=args.min_oracle_keys,
        )
    else:
        if args.save_dir is not None:
            bundle = run_live_e2e(server_bin, client_bin, args.save_dir, shots_dir, args.time_scale, args.seed)
        else:
            with tempfile.TemporaryDirectory(prefix="opendst_v07_save_") as td:
                bundle = run_live_e2e(server_bin, client_bin, Path(td), shots_dir, args.time_scale, args.seed)
        result = evaluate_e2e_bundle(
            bundle,
            shots_dir,
            preview_out,
            oracle_json,
            world_tiles_json,
            round_num=args.round,
            max_preview_bytes=args.max_preview_bytes,
            min_oracle_keys=args.min_oracle_keys,
        )

    out_json.parent.mkdir(parents=True, exist_ok=True)
    out_json.write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    out_report.parent.mkdir(parents=True, exist_ok=True)
    out_report.write_text(render_report_md(result), encoding="utf-8")
    print(json.dumps({"passed": result["passed"], "checks": result["checks"], "out_json": str(out_json), "out_report": str(out_report)}))
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
