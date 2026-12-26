#!/usr/bin/env python3
"""OpenDST v1.0 Multi-Character, Alchemy/Magic Tech, Minimap/Anim & Parity Audit E2E Verifier.

Python 3.12 stdlib (with Pillow acceleration for crisp 3x2 watermarked contact sheets;
falls back cleanly to pure-Python PNG decode/resize/stitch/encode if Pillow is absent).

Orchestrates:
  1. Ephemeral free localhost UDP port selection (127.0.0.1:<port1>).
  2. Live opendst-server.exe (--serve 127.0.0.1:<port1> --scenario v10_parity
     --save-dir <tmp> --time-scale 8.0 --seed 1337 --json).
  3. Live opendst-client.exe (--play-v10-e2e --connect 127.0.0.1:<port1>
     --screenshots-dir <dir> --json):
       01_multichar_select_spawn.png -> 02_character_perks_active.png ->
       03_alchemy_engine_proto.png -> 04_magic_prestihatitator.png ->
       05_minimap_and_anim_clips.png -> RequestSave / SaveAck.
  4. Clean server #1 teardown (always in finally), atomic save dir check, cold-restart
     server #2 on a fresh port with --resume-day1 and same --save-dir.
  5. Live opendst-client.exe (--play-v10-reconnect-check --connect 127.0.0.1:<port2>
     --screenshots-dir <dir> --json) -> 06_reconnected_v10.png, verifying bit-exact
     world_digest parity and preserved v1.0 character/tech/minimap state.
  6. Validates all 6 PNGs are non-empty, valid PNGs with 6 distinct SHA-256 hashes, and
     renders a <= 2 MiB watermarked 3x2 contact sheet
     (docs/screenshots/opendst_v10_preview.png) with top banner `Round N | YYYY-MM-DD HH:MM`.
  7. Cross-checks all 91 official Steam DST Stage 6 constants reported by --play-v10-e2e
     against .cache/dst_oracle/tuning_evaluated.json (`evaluated_values`).
  8. Generates docs/bench/v10_e2e.json, docs/V10_REPORT.md, and docs/V10_PARITY_REPORT.md
     (15-subsystem honest parity audit synchronized against
     .cache/dst_oracle/vanilla_parity_checklist.json).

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
MIN_ORACLE_KEYS = 91
DEFAULT_TIME_SCALE = 8.0
DEFAULT_SEED = 1337
EXPECTED_SUBSYSTEM_COUNT = 15

EXPECTED_SHOTS: Tuple[str, ...] = (
    "01_multichar_select_spawn.png",
    "02_character_perks_active.png",
    "03_alchemy_engine_proto.png",
    "04_magic_prestihatitator.png",
    "05_minimap_and_anim_clips.png",
    "06_reconnected_v10.png",
)
SHOT_LABELS: Tuple[str, ...] = (
    "01_multichar_select_spawn",
    "02_character_perks_active",
    "03_alchemy_engine_proto",
    "04_magic_prestihatitator",
    "05_minimap_and_anim_clips",
    "06_reconnected_v10",
)

# All 6 playable Stage 6 characters and expected oracle baseline assertions.
EXPECTED_CHARACTERS: Tuple[str, ...] = (
    "wilson",
    "willow",
    "wolfgang",
    "wendy",
    "wx78",
    "wickerbottom",
)

EXPECTED_CHARACTER_VITALS: Dict[str, Tuple[float, float, float]] = {
    "wilson": (150.0, 150.0, 200.0),
    "willow": (150.0, 150.0, 120.0),
    "wolfgang": (200.0, 200.0, 200.0),
    "wendy": (150.0, 150.0, 200.0),
    "wx78": (150.0, 150.0, 150.0),  # DST rework floor (WX78_MIN_*); legacy 100s in oracle table
    "wickerbottom": (125.0, 150.0, 250.0),
}

# Exact 91 Stage 6 official Steam DST constants required per docs/V10_SPEC.md.
REQUIRED_V10_ORACLE_KEYS: Tuple[str, ...] = (
    # Wilson (7)
    "WILSON_HEALTH",
    "WILSON_HUNGER",
    "WILSON_SANITY",
    "WILSON_HUNGER_RATE",
    "WILSON_WALK_SPEED",
    "WILSON_RUN_SPEED",
    "WILSON_ATTACK_PERIOD",
    # Willow (9)
    "WILLOW_HEALTH",
    "WILLOW_HUNGER",
    "WILLOW_SANITY",
    "WILLOW_SANITY_MODIFIER",
    "WILLOW_FIRE_DAMAGE",
    "WILLOW_LIGHTFIRE_SANITY_THRESH",
    "WILLOW_CAMPFIRE_FUEL_MULT",
    "LIGHTER_FUEL",
    "LIGHTER_DAMAGE",
    # Wolfgang (22)
    "WOLFGANG_HEALTH",
    "WOLFGANG_HEALTH_MIGHTY",
    "WOLFGANG_HEALTH_NORMAL",
    "WOLFGANG_HEALTH_WIMPY",
    "WOLFGANG_HUNGER",
    "WOLFGANG_START_HUNGER",
    "WOLFGANG_HUNGER_RATE_MULT_MIGHTY",
    "WOLFGANG_HUNGER_RATE_MULT_NORMAL",
    "WOLFGANG_HUNGER_RATE_MULT_WIMPY",
    "WOLFGANG_SANITY",
    "WOLFGANG_SANITY_DRAIN",
    "WOLFGANG_SANITY_NIGHT_DRAIN",
    "WOLFGANG_SANITY_NIGHT_DRAIN_SMALL",
    "WOLFGANG_ATTACKMULT_MIGHTY_MAX",
    "WOLFGANG_ATTACKMULT_MIGHTY_MIN",
    "WOLFGANG_ATTACKMULT_NORMAL",
    "WOLFGANG_ATTACKMULT_WIMPY_MAX",
    "WOLFGANG_ATTACKMULT_WIMPY_MIN",
    "WOLFGANG_START_MIGHTY_THRESH",
    "WOLFGANG_END_MIGHTY_THRESH",
    "WOLFGANG_START_WIMPY_THRESH",
    "WOLFGANG_END_WIMPY_THRESH",
    # Wendy (9)
    "WENDY_HEALTH",
    "WENDY_HUNGER",
    "WENDY_SANITY",
    "WENDY_DAMAGE_MULT",
    "WENDY_SANITY_MULT",
    "ABIGAIL_HEALTH",
    "ABIGAIL_DAMAGE_PER_SECOND",
    "ABIGAIL_DMG_PERIOD",
    "ABIGAIL_SPEED",
    # WX-78 (13)
    "WX78_HEALTH",
    "WX78_HUNGER",
    "WX78_SANITY",
    "WX78_MAX_HEALTH",
    "WX78_MAX_HUNGER",
    "WX78_MAX_SANITY",
    "WX78_MIN_HEALTH",
    "WX78_MIN_HUNGER",
    "WX78_MIN_SANITY",
    "WX78_RAIN_HURT_RATE",
    "WX78_MAX_MOISTURE_DAMAGE",
    "WX78_MIN_MOISTURE_DAMAGE",
    "REPAIR_GEARS_HEALTH",
    # Wickerbottom (7)
    "WICKERBOTTOM_HEALTH",
    "WICKERBOTTOM_HUNGER",
    "WICKERBOTTOM_SANITY",
    "WICKERBOTTOM_STALE_FOOD_HEALTH",
    "WICKERBOTTOM_STALE_FOOD_HUNGER",
    "WICKERBOTTOM_SPOILED_FOOD_HEALTH",
    "WICKERBOTTOM_SPOILED_FOOD_HUNGER",
    # Tech / Prototyper & Core Station Items (24)
    "MAGIC_PROTOTYPER_SPAWN_RABBIT_CHANCE",
    "SANITY_MED",
    "SANITY_LARGE",
    "SANITY_HUGE",
    "HAMBAT_DAMAGE",
    "HAMBAT_USES",
    "HAMBAT_MIN_DAMAGE_MODIFIER",
    "ARMOR_FOOTBALLHAT",
    "ARMOR_FOOTBALLHAT_ABSORPTION",
    "ARMORMARBLE",
    "ARMORMARBLE_ABSORPTION",
    "ARMORMARBLE_SLOW",
    "NIGHTSWORD_DAMAGE",
    "NIGHTSWORD_USES",
    "ARMOR_SANITY",
    "ARMOR_SANITY_ABSORPTION",
    "ARMOR_SANITY_DMG_AS_SANITY",
    "TOPHAT_PERISHTIME",
    "TENT_USES",
    "PERISH_FRIDGE_MULT",
    "UMBRELLA_USES",
    "PANFLUTE_USES",
    "PANFLUTE_SLEEPRANGE",
    "PANFLUTE_SLEEPTIME",
)

# Canonical 15 vanilla gameplay subsystems matching .cache/dst_oracle/vanilla_parity_checklist.json.
CANONICAL_15_SUBSYSTEMS: Tuple[str, ...] = (
    "worldgen",
    "tiles_and_biomes",
    "prefab_lifecycle",
    "crafting_and_recipes",
    "combat_and_health",
    "hunger_sanity_temperature",
    "seasons_and_weather",
    "day_night_dusk_cycle",
    "ai_and_stategraphs",
    "inventory_and_containers",
    "farming_and_cooking",
    "bosses_and_raids",
    "caves_and_shards",
    "persistence_and_rollback",
    "multiplayer_sync",
)

VALID_PARITY_STATUSES = ("verified_core", "verified_subset", "unverified")

REMAINING_UNPORTED_DEFAULTS: Dict[str, str] = {
    "worldgen": "Ocean/sailing, lunar island, ruins layout, full vanilla setpiece library",
    "tiles_and_biomes": "Water/ocean tiles, lunar turf effects, full 76-tile decorative edges",
    "prefab_lifecycle": "Remaining ~1,500+ non-core prefabs, complex cross-entity events",
    "crafting_and_recipes": "Ancient Pseudoscience, Shadow/Lunar stations, skins & blueprints",
    "combat_and_health": "Planar damage/defense, shadow/lunar alignment, mount combat",
    "hunger_sanity_temperature": "Full WX-78 circuit scanner tree, Wolfgang gym rework, lunar sanity",
    "seasons_and_weather": "Sandstorms, wildfires, smoldering, seasonal mini-events",
    "day_night_dusk_cycle": "Nightmare cycle phases in deep ruins, moon phases & full moon events",
    "ai_and_stategraphs": "Boss/raid niche brains, herding ecosystems, ocean creatures",
    "inventory_and_containers": "Skins, gift wrapping, bundle wraps, beefalo saddlebags",
    "farming_and_cooking": "Full 70+ crockpot recipes, giant crop genetics, seasoning (Warly)",
    "bosses_and_raids": "Dragonfly, Moose/Goose, Antlion, Fuelweaver, Celestial Champion",
    "caves_and_shards": "Deep ruins reset cycle, Atrium, Ancient Guardian, cave monkey villages",
    "persistence_and_rollback": "Multi-slot cluster rollback UI, cloud-save adapter",
    "multiplayer_sync": "Dedicated lobby browser, voice/chat mods, >8-player stress tuning",
}


def _round_header(round_num: int, now: Optional[datetime] = None) -> str:
    dt = now if now is not None else datetime.now(timezone.utc)
    return f"Round {round_num} | {dt.strftime('%Y-%m-%d %H:%M')}"


def _is_finite_number(val: Any) -> bool:
    return isinstance(val, (int, float)) and not isinstance(val, bool) and math.isfinite(float(val))


def _sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        while True:
            chunk = fh.read(65536)
            if not chunk:
                break
            h.update(chunk)
    return h.hexdigest()


def pick_free_udp_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def _parse_last_json_object(stdout: str) -> Optional[Dict[str, Any]]:
    text = (stdout or "").strip()
    if not text:
        return None
    try:
        obj = json.loads(text)
        if isinstance(obj, dict):
            return obj
    except json.JSONDecodeError:
        pass
    for line in reversed(text.splitlines()):
        s = line.strip()
        if s.startswith("{") and s.endswith("}"):
            try:
                obj = json.loads(s)
                if isinstance(obj, dict):
                    return obj
            except json.JSONDecodeError:
                continue
    return None


def _cmd_for_bin(bin_path: Path, args: Sequence[str]) -> List[str]:
    if bin_path.suffix.lower() == ".py":
        return [sys.executable, str(bin_path), *args]
    return [str(bin_path), *args]


def _stop_process(proc: subprocess.Popen[str], grace_s: float = 5.0) -> Tuple[str, str, int]:
    if proc.poll() is None:
        proc.terminate()
        try:
            out, err = proc.communicate(timeout=grace_s)
        except subprocess.TimeoutExpired:
            proc.kill()
            out, err = proc.communicate(timeout=5.0)
    else:
        out, err = proc.communicate(timeout=5.0)
    return out or "", err or "", int(proc.returncode or 0)


# ---------------------------------------------------------------------------
# PNG validation & 3x2 watermarked preview stitching (Pillow + pure-Python fallback)
# ---------------------------------------------------------------------------

def validate_png(path: Path) -> Dict[str, Any]:
    if not path.is_file():
        return {"path": str(path), "name": path.name, "valid": False, "error": "missing"}
    data = path.read_bytes()
    size = len(data)
    if size < 33:
        return {"path": str(path), "name": path.name, "valid": False, "bytes": size, "error": "too_small"}
    if data[:8] != PNG_SIG:
        return {"path": str(path), "name": path.name, "valid": False, "bytes": size, "error": "bad_signature"}
    offset = 8
    width = height = 0
    saw_ihdr = saw_idat = saw_iend = False
    while offset + 8 <= size:
        length = struct.unpack(">I", data[offset : offset + 4])[0]
        ctype = data[offset + 4 : offset + 8]
        c_end = offset + 8 + length
        if c_end + 4 > size:
            return {"path": str(path), "name": path.name, "valid": False, "bytes": size, "error": "truncated_chunk"}
        cdata = data[offset + 8 : c_end]
        stored_crc = struct.unpack(">I", data[c_end : c_end + 4])[0]
        calc_crc = zlib.crc32(ctype + cdata) & 0xFFFFFFFF
        if stored_crc != calc_crc:
            return {"path": str(path), "name": path.name, "valid": False, "bytes": size, "error": "bad_crc"}
        if ctype == b"IHDR":
            if length != 13:
                return {"path": str(path), "name": path.name, "valid": False, "bytes": size, "error": "bad_ihdr"}
            width, height = struct.unpack(">II", cdata[:8])
            saw_ihdr = True
        elif ctype == b"IDAT":
            saw_idat = True
        elif ctype == b"IEND":
            saw_iend = True
            break
        offset = c_end + 4
    if not (saw_ihdr and saw_idat and saw_iend and width > 0 and height > 0):
        return {"path": str(path), "name": path.name, "valid": False, "bytes": size, "error": "incomplete_png"}
    return {
        "path": str(path),
        "name": path.name,
        "valid": True,
        "bytes": size,
        "width": width,
        "height": height,
        "sha256": hashlib.sha256(data).hexdigest(),
    }


def _png_chunk(ctype: bytes, data: bytes) -> bytes:
    crc = zlib.crc32(ctype + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + ctype + data + struct.pack(">I", crc)


def _encode_rgb_png(width: int, height: int, rgb: bytes) -> bytes:
    stride = width * 3
    raw = bytearray()
    for y in range(height):
        raw.append(0)
        start = y * stride
        raw.extend(rgb[start : start + stride])
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    idat = zlib.compress(bytes(raw), level=9)
    return PNG_SIG + _png_chunk(b"IHDR", ihdr) + _png_chunk(b"IDAT", idat) + _png_chunk(b"IEND", b"")


def _paeth(a: int, b: int, c: int) -> int:
    p = a + b - c
    pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
    if pa <= pb and pa <= pc:
        return a
    if pb <= pc:
        return b
    return c


def _decode_png_rgb(path: Path) -> Tuple[int, int, bytes]:
    data = path.read_bytes()
    if data[:8] != PNG_SIG:
        raise ValueError(f"Not a PNG: {path}")
    off = 8
    w = h = bit_depth = color_type = 0
    idat_parts: List[bytes] = []
    while off + 8 <= len(data):
        length = struct.unpack(">I", data[off : off + 4])[0]
        ctype = data[off + 4 : off + 8]
        cdata = data[off + 8 : off + 8 + length]
        if ctype == b"IHDR":
            w, h, bit_depth, color_type, comp, flt, interlace = struct.unpack(">IIBBBBB", cdata)
            if bit_depth != 8 or comp != 0 or flt != 0 or interlace != 0:
                raise ValueError(f"Unsupported PNG format in fallback decoder: {bit_depth}/{color_type}/{interlace}")
            if color_type not in (2, 6):
                raise ValueError(f"Unsupported PNG color_type {color_type}")
        elif ctype == b"IDAT":
            idat_parts.append(cdata)
        elif ctype == b"IEND":
            break
        off += 12 + length
    bpp = 3 if color_type == 2 else 4
    stride = w * bpp
    raw = zlib.decompress(b"".join(idat_parts))
    prev = bytearray(stride)
    out = bytearray(w * h * 3)
    pos = 0
    for y in range(h):
        ftype = raw[pos]
        pos += 1
        row = bytearray(raw[pos : pos + stride])
        pos += stride
        if ftype == 1:
            for i in range(bpp, stride):
                row[i] = (row[i] + row[i - bpp]) & 0xFF
        elif ftype == 2:
            for i in range(stride):
                row[i] = (row[i] + prev[i]) & 0xFF
        elif ftype == 3:
            for i in range(stride):
                a = row[i - bpp] if i >= bpp else 0
                row[i] = (row[i] + ((a + prev[i]) >> 1)) & 0xFF
        elif ftype == 4:
            for i in range(stride):
                a = row[i - bpp] if i >= bpp else 0
                b = prev[i]
                c = prev[i - bpp] if i >= bpp else 0
                row[i] = (row[i] + _paeth(a, b, c)) & 0xFF
        elif ftype != 0:
            raise ValueError(f"Unsupported PNG filter {ftype}")
        prev = row
        dst = y * w * 3
        if bpp == 3:
            out[dst : dst + w * 3] = row
        else:
            for x in range(w):
                si = x * 4
                di = dst + x * 3
                out[di] = row[si]
                out[di + 1] = row[si + 1]
                out[di + 2] = row[si + 2]
    return w, h, bytes(out)


def _resize_rgb_nn(src: bytes, sw: int, sh: int, dw: int, dh: int) -> bytes:
    dst = bytearray(dw * dh * 3)
    for y in range(dh):
        sy = min(sh - 1, (y * sh) // dh)
        row_off = sy * sw * 3
        for x in range(dw):
            sx = min(sw - 1, (x * sw) // dw)
            si = row_off + sx * 3
            di = (y * dw + x) * 3
            dst[di : di + 3] = src[si : si + 3]
    return bytes(dst)


def _stitch_with_pillow(
    shot_paths: Sequence[Path],
    out_path: Path,
    header_text: str,
    max_bytes: int,
) -> Dict[str, Any]:
    cols, rows = 3, 2
    tile_candidates = [(640, 360), (540, 304), (480, 270), (400, 225)]
    imgs = [Image.open(p).convert("RGB") for p in shot_paths]
    try:
        font_hdr = ImageFont.load_default()
        font_lbl = ImageFont.load_default()
        for font_path in ("C:/Windows/Fonts/consola.ttf", "C:/Windows/Fonts/arial.ttf"):
            fp = Path(font_path)
            if fp.is_file():
                font_hdr = ImageFont.truetype(str(fp), 20)
                font_lbl = ImageFont.truetype(str(fp), 14)
                break
        for tw, th in tile_candidates:
            pad = 10
            banner_h = 44
            cw = pad + cols * (tw + pad)
            ch = banner_h + pad + rows * (th + pad)
            canvas = Image.new("RGB", (cw, ch), (18, 22, 28))
            draw = ImageDraw.Draw(canvas)
            draw.rectangle([0, 0, cw, banner_h], fill=(28, 36, 48))
            draw.text((16, 12), f"{header_text}  |  OpenDST v1.0 Parity E2E", fill=(235, 240, 248), font=font_hdr)
            for idx, im in enumerate(imgs):
                r, c = divmod(idx, cols)
                x0 = pad + c * (tw + pad)
                y0 = banner_h + pad + r * (th + pad)
                resized = im.resize((tw, th), Image.Resampling.LANCZOS)
                canvas.paste(resized, (x0, y0))
                lbl = SHOT_LABELS[idx] if idx < len(SHOT_LABELS) else shot_paths[idx].stem
                draw.rectangle([x0, y0, x0 + tw, y0 + 22], fill=(12, 16, 22))
                draw.text((x0 + 8, y0 + 4), lbl, fill=(190, 220, 255), font=font_lbl)
            out_path.parent.mkdir(parents=True, exist_ok=True)
            canvas.save(out_path, format="PNG", optimize=True, compress_level=9)
            sz = out_path.stat().st_size
            if sz <= max_bytes:
                return {
                    "ok": True,
                    "path": str(out_path),
                    "bytes": sz,
                    "width": cw,
                    "height": ch,
                    "backend": "pillow",
                    "banner": header_text,
                    "sha256": _sha256_file(out_path),
                }
        # Last-resort quantized PNG under 2 MiB
        q = canvas.quantize(colors=256)
        q.save(out_path, format="PNG", optimize=True, compress_level=9)
        sz = out_path.stat().st_size
        return {
            "ok": sz <= max_bytes,
            "path": str(out_path),
            "bytes": sz,
            "width": canvas.width,
            "height": canvas.height,
            "backend": "pillow-quantized",
            "banner": header_text,
            "sha256": _sha256_file(out_path),
        }
    finally:
        for im in imgs:
            im.close()


def _stitch_pure_python(
    shot_paths: Sequence[Path],
    out_path: Path,
    header_text: str,
    max_bytes: int,
) -> Dict[str, Any]:
    cols, rows = 3, 2
    decoded = [_decode_png_rgb(p) for p in shot_paths]
    for tw, th in ((480, 270), (360, 202), (240, 135)):
        pad = 8
        banner_h = 28
        cw = pad + cols * (tw + pad)
        ch = banner_h + pad + rows * (th + pad)
        buf = bytearray(cw * ch * 3)
        for i in range(0, len(buf), 3):
            buf[i] = 18
            buf[i + 1] = 22
            buf[i + 2] = 28
        for y in range(banner_h):
            off = y * cw * 3
            for x in range(cw):
                idx = off + x * 3
                buf[idx] = 32
                buf[idx + 1] = 44
                buf[idx + 2] = 60
        for idx, (sw, sh, rgb) in enumerate(decoded):
            r, c = divmod(idx, cols)
            x0 = pad + c * (tw + pad)
            y0 = banner_h + pad + r * (th + pad)
            tile = _resize_rgb_nn(rgb, sw, sh, tw, th)
            for ty in range(th):
                dst_row = ((y0 + ty) * cw + x0) * 3
                src_row = ty * tw * 3
                buf[dst_row : dst_row + tw * 3] = tile[src_row : src_row + tw * 3]
        png_bytes = _encode_rgb_png(cw, ch, bytes(buf))
        if len(png_bytes) <= max_bytes:
            out_path.parent.mkdir(parents=True, exist_ok=True)
            out_path.write_bytes(png_bytes)
            return {
                "ok": True,
                "path": str(out_path),
                "bytes": len(png_bytes),
                "width": cw,
                "height": ch,
                "backend": "pure_python",
                "banner": header_text,
                "sha256": hashlib.sha256(png_bytes).hexdigest(),
            }
    return {"ok": False, "path": str(out_path), "bytes": 0, "error": "preview_exceeded_max_bytes"}


def build_stitched_preview(
    shot_paths: Sequence[Path],
    out_path: Path,
    header_text: str,
    max_bytes: int = MAX_PREVIEW_BYTES,
    force_pure_python: bool = False,
) -> Dict[str, Any]:
    if len(shot_paths) != 6:
        return {"ok": False, "path": str(out_path), "bytes": 0, "error": f"expected_6_shots_got_{len(shot_paths)}"}
    if HAS_PIL and not force_pure_python:
        return _stitch_with_pillow(shot_paths, out_path, header_text, max_bytes)
    return _stitch_pure_python(shot_paths, out_path, header_text, max_bytes)


# ---------------------------------------------------------------------------
# Save inspection, cold-restart parity, character/tech/polish checks & oracle
# ---------------------------------------------------------------------------

def inspect_save_dir(save_dir: Path) -> Dict[str, Any]:
    if not save_dir.is_dir():
        return {"ok": False, "error": "save_dir_missing", "files": [], "tmp_files": []}
    files = sorted(p for p in save_dir.iterdir() if p.is_file())
    tmp_files = [p.name for p in files if p.name.endswith(".tmp")]
    data_files = [p for p in files if not p.name.endswith(".tmp")]
    odsv_files: List[Dict[str, Any]] = []
    for p in data_files:
        head = p.read_bytes()[:8]
        is_odsv = len(head) >= 5 and head[:4] == b"ODSV"
        ver = head[4] if is_odsv else None
        odsv_files.append({"name": p.name, "bytes": p.stat().st_size, "is_odsv": is_odsv, "schema_version": ver})
    has_valid_odsv = any(f["is_odsv"] and f["bytes"] > 8 for f in odsv_files)
    ok = (not tmp_files) and bool(data_files) and has_valid_odsv
    return {
        "ok": ok,
        "files": odsv_files,
        "tmp_files": tmp_files,
        "has_valid_odsv": has_valid_odsv,
    }


def _extract_state(doc: Dict[str, Any]) -> Dict[str, Any]:
    st = doc.get("final_state") or doc.get("state") or doc.get("snapshot") or doc
    return st if isinstance(st, dict) else {}


def compare_restart_state(play_doc: Dict[str, Any], reconn_doc: Dict[str, Any]) -> Dict[str, Any]:
    st1 = _extract_state(play_doc)
    st2 = _extract_state(reconn_doc)
    mismatches: List[Dict[str, Any]] = []

    d1 = st1.get("world_digest") or play_doc.get("world_digest")
    d2 = st2.get("world_digest") or reconn_doc.get("world_digest")
    if not d1 or not d2 or str(d1) != str(d2):
        mismatches.append({"field": "world_digest", "before": d1, "after": d2})

    for field in ("character_id", "prototyped_mask", "tech_tier", "day_count", "phase", "revealed_tiles"):
        v1 = st1.get(field)
        v2 = st2.get(field)
        if v1 is not None or v2 is not None:
            if v1 != v2:
                mismatches.append({"field": field, "before": v1, "after": v2})

    for field in ("health", "hunger", "sanity"):
        v1 = st1.get(field)
        v2 = st2.get(field)
        if _is_finite_number(v1) and _is_finite_number(v2):
            if abs(float(v1) - float(v2)) > 0.05:
                mismatches.append({"field": field, "before": v1, "after": v2})

    return {
        "ok": len(mismatches) == 0,
        "world_digest_before": d1,
        "world_digest_after": d2,
        "mismatches": mismatches,
    }


def check_v10_milestones(play_doc: Dict[str, Any]) -> Dict[str, Any]:
    checks: Dict[str, bool] = {}
    details: Dict[str, Any] = {}

    # 1. All 6 playable characters spawned & perk-verified
    chars = play_doc.get("characters_verified") or {}
    missing_chars: List[str] = []
    bad_vitals: List[str] = []
    failed_perks: List[str] = []
    for name in EXPECTED_CHARACTERS:
        rec = chars.get(name)
        if not isinstance(rec, dict):
            missing_chars.append(name)
            continue
        ehp, ehun, esan = EXPECTED_CHARACTER_VITALS[name]
        hp = rec.get("max_health")
        hun = rec.get("max_hunger")
        san = rec.get("max_sanity")
        if not (_is_finite_number(hp) and _is_finite_number(hun) and _is_finite_number(san)):
            bad_vitals.append(name)
        elif abs(float(hp) - ehp) > 1e-3 or abs(float(hun) - ehun) > 1e-3 or abs(float(san) - esan) > 1e-3:
            bad_vitals.append(f"{name}({hp}/{hun}/{san}!={ehp}/{ehun}/{esan})")
        if not rec.get("perk_ok"):
            failed_perks.append(name)
    checks["all_6_characters_verified"] = (not missing_chars) and (not bad_vitals) and (not failed_perks)
    details["characters"] = {
        "missing": missing_chars,
        "bad_vitals": bad_vitals,
        "failed_perks": failed_perks,
        "count": len(chars) if isinstance(chars, dict) else 0,
    }

    # 2. Alchemy Engine (researchlab2 / SCIENCE_TWO)
    st = _extract_state(play_doc)
    stations = play_doc.get("stations_built") or st.get("stations_built") or []
    stations_lc = {str(s).lower() for s in stations} if isinstance(stations, list) else set()
    proto_recipes = play_doc.get("prototyped_recipes") or st.get("prototyped_recipes") or []
    proto_lc = {str(r).lower() for r in proto_recipes} if isinstance(proto_recipes, list) else set()
    checks["alchemy_engine_built"] = "researchlab2" in stations_lc
    checks["science_two_prototyped"] = any(r in proto_lc for r in ("hambat", "footballhat", "armormarble", "icebox", "tent", "umbrella", "tophat"))
    checks["prestihatitator_built"] = "researchlab4" in stations_lc
    checks["magic_one_prototyped"] = any(r in proto_lc for r in ("nightsword", "armorsanity", "panflute"))

    # 3. Prototype sanity bonus (+SANITY_MED = 15.0) observed at least once
    bonus = play_doc.get("prototype_sanity_bonus")
    checks["prototype_sanity_bonus_ok"] = _is_finite_number(bonus) and abs(float(bonus) - 15.0) <= 1e-3

    # 4. Minimap, animation clip playback, audio hook telemetry
    revealed = st.get("revealed_tiles", play_doc.get("revealed_tiles", 0))
    clips = play_doc.get("anim_clips_played") or []
    audio_events = play_doc.get("audio_hooks_emitted", 0)
    checks["minimap_revealed_positive"] = _is_finite_number(revealed) and int(revealed) > 0
    checks["anim_clips_played_ok"] = isinstance(clips, list) and len(set(str(c).lower() for c in clips)) >= 3
    checks["audio_hooks_emitted_ok"] = _is_finite_number(audio_events) and int(audio_events) >= 1

    # 5. Atomic save ack
    checks["save_ack_ok"] = bool(play_doc.get("save_ack_ok", False))

    details["stations_built"] = sorted(stations_lc)
    details["prototyped_recipes"] = sorted(proto_lc)
    details["revealed_tiles"] = revealed
    details["anim_clips_played"] = clips
    details["audio_hooks_emitted"] = audio_events

    return {
        "ok": all(checks.values()),
        "checks": checks,
        "details": details,
    }


def check_oracle_tuning(
    engine_tuning: Optional[Dict[str, Any]],
    oracle_json: Optional[Path],
    min_keys: int = MIN_ORACLE_KEYS,
    tol: float = 1e-5,
) -> Dict[str, Any]:
    if not isinstance(engine_tuning, dict):
        return {"ok": False, "error": "missing_engine_tuning", "matched": 0, "mismatched": [], "missing_required": list(REQUIRED_V10_ORACLE_KEYS)}
    if oracle_json is None or not oracle_json.is_file():
        return {"ok": False, "error": "oracle_json_missing", "matched": 0, "mismatched": [], "missing_required": []}
    raw = json.loads(oracle_json.read_text(encoding="utf-8"))
    ev = raw.get("evaluated_values", raw)
    if not isinstance(ev, dict):
        return {"ok": False, "error": "bad_oracle_format", "matched": 0, "mismatched": [], "missing_required": []}

    missing_required = [k for k in REQUIRED_V10_ORACLE_KEYS if k not in engine_tuning]
    missing_in_oracle = [k for k in engine_tuning if k not in ev]
    mismatched: List[Dict[str, Any]] = []
    matched = 0
    for k, val in sorted(engine_tuning.items()):
        if k not in ev:
            continue
        if not (_is_finite_number(val) and _is_finite_number(ev[k])):
            mismatched.append({"key": k, "engine": val, "oracle": ev[k], "reason": "non_numeric"})
            continue
        if abs(float(val) - float(ev[k])) <= tol:
            matched += 1
        else:
            mismatched.append({"key": k, "engine": float(val), "oracle": float(ev[k]), "delta": abs(float(val) - float(ev[k]))})

    ok = (matched >= min_keys) and (not missing_required) and (not missing_in_oracle) and (not mismatched)
    return {
        "ok": ok,
        "oracle_path": str(oracle_json),
        "required_keys": len(REQUIRED_V10_ORACLE_KEYS),
        "engine_keys": len(engine_tuning),
        "matched": matched,
        "missing_required": missing_required,
        "missing_in_oracle": missing_in_oracle,
        "mismatched": mismatched,
    }


def build_parity_ledger(
    play_doc: Dict[str, Any],
    checklist_json: Optional[Path] = None,
) -> Dict[str, Any]:
    """Build an honest 15-subsystem parity ledger synchronized to vanilla_parity_checklist.json."""
    checklist_meta: Dict[str, Dict[str, Any]] = {}
    ref_counts: Dict[str, Any] = {}
    if checklist_json is not None and checklist_json.is_file():
        raw = json.loads(checklist_json.read_text(encoding="utf-8"))
        ref_counts = raw.get("reference_counts", {})
        for item in raw.get("subsystems", []):
            if isinstance(item, dict) and "subsystem" in item:
                checklist_meta[str(item["subsystem"])] = item

    reported = play_doc.get("parity_subsystems") or {}
    if not isinstance(reported, dict):
        reported = {}

    entries: List[Dict[str, Any]] = []
    bad_entries: List[str] = []
    counts = {s: 0 for s in VALID_PARITY_STATUSES}

    for sub in CANONICAL_15_SUBSYSTEMS:
        meta = checklist_meta.get(sub, {})
        rep = reported.get(sub)
        if isinstance(rep, dict):
            status = str(rep.get("status", "unverified"))
            evidence = rep.get("evidence") or rep.get("rust_test") or None
            remaining = str(rep.get("remaining") or REMAINING_UNPORTED_DEFAULTS[sub])
        else:
            status = "unverified"
            evidence = meta.get("rust_test")
            remaining = REMAINING_UNPORTED_DEFAULTS[sub]
        if status not in VALID_PARITY_STATUSES:
            bad_entries.append(f"{sub}:invalid_status({status})")
            status = "unverified"
        if status != "unverified" and not evidence:
            bad_entries.append(f"{sub}:verified_without_evidence")
        counts[status] += 1
        entries.append({
            "subsystem": sub,
            "description": str(meta.get("description", sub)),
            "status": status,
            "evidence": evidence,
            "remaining_unported": remaining,
        })

    unexpected_checklist = sorted(set(checklist_meta.keys()) - set(CANONICAL_15_SUBSYSTEMS))
    missing_checklist = sorted(set(CANONICAL_15_SUBSYSTEMS) - set(checklist_meta.keys())) if checklist_meta else []
    ok = (
        len(entries) == EXPECTED_SUBSYSTEM_COUNT
        and not bad_entries
        and not unexpected_checklist
        and not missing_checklist
    )
    return {
        "ok": ok,
        "subsystem_count": len(entries),
        "status_counts": counts,
        "reference_counts": ref_counts,
        "bad_entries": bad_entries,
        "checklist_mismatch": {"missing": missing_checklist, "unexpected": unexpected_checklist},
        "subsystems": entries,
    }


def evaluate_e2e_bundle(
    bundle: Dict[str, Any],
    max_preview_bytes: int = MAX_PREVIEW_BYTES,
) -> Dict[str, Any]:
    play_doc = bundle.get("playthrough") or {}
    reconn_doc = bundle.get("reconnect") or {}
    shots = bundle.get("screenshots") or []
    preview = bundle.get("preview") or {}
    save_check = bundle.get("save_check") or {}
    oracle_cmp = bundle.get("oracle_tuning") or {}
    parity = bundle.get("parity_ledger") or {}

    valid_shots = len(shots) == 6 and all(s.get("valid") for s in shots)
    distinct_hashes = len({s.get("sha256") for s in shots if s.get("valid")})
    milestones = check_v10_milestones(play_doc)
    restart_cmp = compare_restart_state(play_doc, reconn_doc)

    gates: Dict[str, bool] = {
        "playthrough_ok": bool(play_doc.get("ok")),
        "reconnect_ok": bool(reconn_doc.get("ok")),
        "save_dir_atomic_ok": bool(save_check.get("ok")),
        "milestones_ok": bool(milestones["ok"]),
        "restart_parity_ok": bool(restart_cmp["ok"]),
        "oracle_91_matched": bool(oracle_cmp.get("ok")),
        "parity_15_ledger_ok": bool(parity.get("ok")),
        "six_valid_shots": valid_shots,
        "six_distinct_sha256": distinct_hashes == 6,
        "preview_under_2mib": bool(preview.get("ok")) and int(preview.get("bytes", 0)) <= max_preview_bytes,
    }
    return {
        "ok": all(gates.values()),
        "gates": gates,
        "milestones": milestones,
        "restart_parity": restart_cmp,
        "distinct_shot_hashes": distinct_hashes,
    }


def render_report_md(bundle: Dict[str, Any]) -> str:
    ev = bundle["evaluation"]
    verdict = "PASS" if ev["ok"] else "FAIL"
    lines = [
        bundle["round_header"],
        "",
        f"# OpenDST v1.0 E2E Verification Report — **{verdict}**",
        "",
        f"- **Scenario**: `v10_parity` (`seed={bundle['seed']}`, `time_scale={bundle['time_scale']}`)",
        f"- **Preview**: `{bundle['preview'].get('path')}` (`{bundle['preview'].get('bytes', 0)}` bytes)",
        f"- **Oracle Tuning**: `{bundle['oracle_tuning'].get('matched', 0)}/{len(REQUIRED_V10_ORACLE_KEYS)}` matched",
        f"- **Parity Ledger**: `{bundle['parity_ledger'].get('subsystem_count', 0)}/15` subsystems (`docs/V10_PARITY_REPORT.md`)",
        f"- **Distinct Shots**: `{ev['distinct_shot_hashes']}/6`",
        "",
        "## Gate Results",
        "",
        "| Gate | Status |",
        "|---|---|",
    ]
    for k, ok in ev["gates"].items():
        lines.append(f"| `{k}` | {'PASS' if ok else 'FAIL'} |")

    lines.extend(["", "## Stage 6 Milestone Checks", "", "| Check | Status |", "|---|---|"])
    for k, ok in ev["milestones"]["checks"].items():
        lines.append(f"| `{k}` | {'PASS' if ok else 'FAIL'} |")
    lines.append("")
    return "\n".join(lines)


def render_parity_report_md(bundle: Dict[str, Any]) -> str:
    ledger = bundle["parity_ledger"]
    counts = ledger.get("status_counts", {})
    ref = ledger.get("reference_counts", {})
    lines = [
        bundle["round_header"],
        "",
        "# OpenDST v1.0 — 15-Subsystem Honest Vanilla Parity Audit",
        "",
        f"- **Subsystems Audited**: `{ledger.get('subsystem_count', 0)}/15`",
        f"- **Summary**: `verified_core={counts.get('verified_core', 0)}`, "
        f"`verified_subset={counts.get('verified_subset', 0)}`, "
        f"`unverified={counts.get('unverified', 0)}`",
        f"- **Oracle Reference Scale**: tiles=`{ref.get('world_tiles', 'n/a')}`, "
        f"tuning_static=`{ref.get('tuning_static_constants', 'n/a')}`, "
        f"prefab_files=`{ref.get('prefab_files', 'n/a')}`, "
        f"components=`{ref.get('unique_components', 'n/a')}`",
        "- **Policy**: Honest gap accounting — no fabricated 100% parity claims.",
        "",
        "| # | Subsystem | Status | Evidence | Remaining Unported Scope |",
        "|---:|---|---|---|---|",
    ]
    for idx, entry in enumerate(ledger.get("subsystems", []), start=1):
        ev_text = entry["evidence"] if entry["evidence"] else "—"
        lines.append(
            f"| {idx} | `{entry['subsystem']}` | `{entry['status']}` | {ev_text} | {entry['remaining_unported']} |"
        )
    lines.append("")
    return "\n".join(lines)


def run_live_e2e(
    server_bin: Path,
    client_bin: Path,
    save_dir: Path,
    screenshots_dir: Path,
    preview_out: Path,
    oracle_json: Optional[Path],
    checklist_json: Optional[Path],
    round_num: int,
    time_scale: float = DEFAULT_TIME_SCALE,
    seed: int = DEFAULT_SEED,
    max_preview_bytes: int = MAX_PREVIEW_BYTES,
    min_oracle_keys: int = MIN_ORACLE_KEYS,
    client_timeout: float = 240.0,
    server_warmup_s: float = 0.6,
) -> Dict[str, Any]:
    header_text = _round_header(round_num)
    save_dir.mkdir(parents=True, exist_ok=True)
    screenshots_dir.mkdir(parents=True, exist_ok=True)

    port1 = pick_free_udp_port()
    addr1 = f"127.0.0.1:{port1}"
    srv1_cmd = _cmd_for_bin(
        server_bin,
        [
            "--serve", addr1,
            "--scenario", "v10_parity",
            "--allow-scenario-commands",
            "--save-dir", str(save_dir),
            "--time-scale", str(time_scale),
            "--seed", str(seed),
            "--json",
        ],
    )
    cli1_cmd = _cmd_for_bin(
        client_bin,
        [
            "--play-v10-e2e",
            "--connect", addr1,
            "--screenshots-dir", str(screenshots_dir),
            "--json",
        ],
    )

    srv1 = subprocess.Popen(srv1_cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    try:
        time.sleep(server_warmup_s)
        if srv1.poll() is not None:
            s_out, s_err, s_rc = _stop_process(srv1)
            raise RuntimeError(f"server#1 exited early (rc={s_rc}): {s_err.strip() or s_out.strip()}")
        c1 = subprocess.run(cli1_cmd, capture_output=True, text=True, timeout=client_timeout)
        play_doc = _parse_last_json_object(c1.stdout) or {
            "ok": False,
            "error": f"client#1 invalid JSON (rc={c1.returncode})",
            "stderr": c1.stderr.strip(),
        }
        play_doc.setdefault("exit_code", c1.returncode)
        if c1.returncode != 0:
            play_doc["ok"] = False
    finally:
        s1_out, s1_err, s1_rc = _stop_process(srv1)

    save_check = inspect_save_dir(save_dir)

    port2 = pick_free_udp_port()
    while port2 == port1:
        port2 = pick_free_udp_port()
    addr2 = f"127.0.0.1:{port2}"
    srv2_cmd = _cmd_for_bin(
        server_bin,
        [
            "--serve", addr2,
            "--scenario", "v10_parity",
            "--save-dir", str(save_dir),
            "--resume-day1",
            "--time-scale", str(time_scale),
            "--seed", str(seed),
            "--json",
        ],
    )
    cli2_cmd = _cmd_for_bin(
        client_bin,
        [
            "--play-v10-reconnect-check",
            "--connect", addr2,
            "--screenshots-dir", str(screenshots_dir),
            "--json",
        ],
    )

    srv2 = subprocess.Popen(srv2_cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    try:
        time.sleep(server_warmup_s)
        if srv2.poll() is not None:
            s_out, s_err, s_rc = _stop_process(srv2)
            raise RuntimeError(f"server#2 exited early (rc={s_rc}): {s_err.strip() or s_out.strip()}")
        c2 = subprocess.run(cli2_cmd, capture_output=True, text=True, timeout=client_timeout)
        reconn_doc = _parse_last_json_object(c2.stdout) or {
            "ok": False,
            "error": f"client#2 invalid JSON (rc={c2.returncode})",
            "stderr": c2.stderr.strip(),
        }
        reconn_doc.setdefault("exit_code", c2.returncode)
        if c2.returncode != 0:
            reconn_doc["ok"] = False
    finally:
        s2_out, s2_err, s2_rc = _stop_process(srv2)

    shot_paths = [screenshots_dir / name for name in EXPECTED_SHOTS]
    shots_info = [validate_png(p) for p in shot_paths]
    if all(s["valid"] for s in shots_info):
        preview_info = build_stitched_preview(shot_paths, preview_out, header_text, max_bytes=max_preview_bytes)
    else:
        preview_info = {"ok": False, "path": str(preview_out), "bytes": 0, "error": "invalid_input_screenshots"}

    engine_tuning = play_doc.get("engine_tuning") or play_doc.get("tuning_constants")
    oracle_cmp = check_oracle_tuning(engine_tuning, oracle_json, min_keys=min_oracle_keys)
    parity_ledger = build_parity_ledger(play_doc, checklist_json=checklist_json)

    bundle: Dict[str, Any] = {
        "schema": "opendst_v10_e2e_v1",
        "round_header": header_text,
        "ports": {"server_1": port1, "server_2": port2},
        "time_scale": time_scale,
        "seed": seed,
        "server_1": {"exit_code": s1_rc, "summary": _parse_last_json_object(s1_out)},
        "server_2": {"exit_code": s2_rc, "summary": _parse_last_json_object(s2_out)},
        "playthrough": play_doc,
        "reconnect": reconn_doc,
        "save_check": save_check,
        "screenshots": shots_info,
        "preview": preview_info,
        "oracle_tuning": oracle_cmp,
        "parity_ledger": parity_ledger,
    }
    bundle["evaluation"] = evaluate_e2e_bundle(bundle, max_preview_bytes=max_preview_bytes)
    return bundle


# ---------------------------------------------------------------------------
# Offline Self-Test Suite
# ---------------------------------------------------------------------------

def _write_synthetic_png(path: Path, width: int, height: int, seed_val: int) -> None:
    rgb = bytearray(width * height * 3)
    for y in range(height):
        for x in range(width):
            i = (y * width + x) * 3
            rgb[i] = (x * 7 + seed_val * 31) & 0xFF
            rgb[i + 1] = (y * 11 + seed_val * 53) & 0xFF
            rgb[i + 2] = ((x ^ y) + seed_val * 71) & 0xFF
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(_encode_rgb_png(width, height, bytes(rgb)))


def _make_sample_91_tuning() -> Dict[str, float]:
    defaults: Dict[str, float] = {
        "WILSON_HEALTH": 150.0,
        "WILSON_HUNGER": 150.0,
        "WILSON_SANITY": 200.0,
        "WILSON_HUNGER_RATE": 0.15625,
        "WILSON_WALK_SPEED": 4.0,
        "WILSON_RUN_SPEED": 6.0,
        "WILSON_ATTACK_PERIOD": 0.4,
        "WILLOW_HEALTH": 150.0,
        "WILLOW_HUNGER": 150.0,
        "WILLOW_SANITY": 120.0,
        "WILLOW_SANITY_MODIFIER": 1.1,
        "WILLOW_FIRE_DAMAGE": 0.0,
        "WILLOW_LIGHTFIRE_SANITY_THRESH": 0.5,
        "WILLOW_CAMPFIRE_FUEL_MULT": 1.5,
        "LIGHTER_FUEL": 600.0,
        "LIGHTER_DAMAGE": 17.0,
        "WOLFGANG_HEALTH": 200.0,
        "WOLFGANG_HEALTH_MIGHTY": 300.0,
        "WOLFGANG_HEALTH_NORMAL": 200.0,
        "WOLFGANG_HEALTH_WIMPY": 150.0,
        "WOLFGANG_HUNGER": 200.0,
        "WOLFGANG_START_HUNGER": 200.0,
        "WOLFGANG_HUNGER_RATE_MULT_MIGHTY": 3.0,
        "WOLFGANG_HUNGER_RATE_MULT_NORMAL": 1.5,
        "WOLFGANG_HUNGER_RATE_MULT_WIMPY": 1.0,
        "WOLFGANG_SANITY": 200.0,
        "WOLFGANG_SANITY_DRAIN": 1.1,
        "WOLFGANG_SANITY_NIGHT_DRAIN": 1.25,
        "WOLFGANG_SANITY_NIGHT_DRAIN_SMALL": 1.1,
        "WOLFGANG_ATTACKMULT_MIGHTY_MAX": 2.0,
        "WOLFGANG_ATTACKMULT_MIGHTY_MIN": 1.25,
        "WOLFGANG_ATTACKMULT_NORMAL": 1.0,
        "WOLFGANG_ATTACKMULT_WIMPY_MAX": 0.75,
        "WOLFGANG_ATTACKMULT_WIMPY_MIN": 0.5,
        "WOLFGANG_START_MIGHTY_THRESH": 225.0,
        "WOLFGANG_END_MIGHTY_THRESH": 220.0,
        "WOLFGANG_START_WIMPY_THRESH": 100.0,
        "WOLFGANG_END_WIMPY_THRESH": 105.0,
        "WENDY_HEALTH": 150.0,
        "WENDY_HUNGER": 150.0,
        "WENDY_SANITY": 200.0,
        "WENDY_DAMAGE_MULT": 0.75,
        "WENDY_SANITY_MULT": 0.75,
        "ABIGAIL_HEALTH": 600.0,
        "ABIGAIL_DAMAGE_PER_SECOND": 20.0,
        "ABIGAIL_DMG_PERIOD": 1.5,
        "ABIGAIL_SPEED": 5.0,
        "WX78_HEALTH": 100.0,
        "WX78_HUNGER": 100.0,
        "WX78_SANITY": 100.0,
        "WX78_MAX_HEALTH": 400.0,
        "WX78_MAX_HUNGER": 200.0,
        "WX78_MAX_SANITY": 300.0,
        "WX78_MIN_HEALTH": 150.0,
        "WX78_MIN_HUNGER": 150.0,
        "WX78_MIN_SANITY": 150.0,
        "WX78_RAIN_HURT_RATE": 1.0,
        "WX78_MAX_MOISTURE_DAMAGE": -0.5,
        "WX78_MIN_MOISTURE_DAMAGE": -0.6,
        "REPAIR_GEARS_HEALTH": 75.0,
        "WICKERBOTTOM_HEALTH": 125.0,
        "WICKERBOTTOM_HUNGER": 150.0,
        "WICKERBOTTOM_SANITY": 250.0,
        "WICKERBOTTOM_STALE_FOOD_HEALTH": 0.0,
        "WICKERBOTTOM_STALE_FOOD_HUNGER": 0.333,
        "WICKERBOTTOM_SPOILED_FOOD_HEALTH": 0.0,
        "WICKERBOTTOM_SPOILED_FOOD_HUNGER": 0.167,
        "MAGIC_PROTOTYPER_SPAWN_RABBIT_CHANCE": 0.1,
        "SANITY_MED": 15.0,
        "SANITY_LARGE": 33.0,
        "SANITY_HUGE": 50.0,
        "HAMBAT_DAMAGE": 59.5,
        "HAMBAT_USES": 100.0,
        "HAMBAT_MIN_DAMAGE_MODIFIER": 0.5,
        "ARMOR_FOOTBALLHAT": 315.0,
        "ARMOR_FOOTBALLHAT_ABSORPTION": 0.8,
        "ARMORMARBLE": 735.0,
        "ARMORMARBLE_ABSORPTION": 0.95,
        "ARMORMARBLE_SLOW": 0.7,
        "NIGHTSWORD_DAMAGE": 68.0,
        "NIGHTSWORD_USES": 100.0,
        "ARMOR_SANITY": 525.0,
        "ARMOR_SANITY_ABSORPTION": 0.95,
        "ARMOR_SANITY_DMG_AS_SANITY": 0.1,
        "TOPHAT_PERISHTIME": 3840.0,
        "TENT_USES": 15.0,
        "PERISH_FRIDGE_MULT": 0.5,
        "UMBRELLA_USES": 20.0,
        "PANFLUTE_USES": 10.0,
        "PANFLUTE_SLEEPRANGE": 15.0,
        "PANFLUTE_SLEEPTIME": 20.0,
    }
    return defaults


def _make_sample_play_doc(tuning: Dict[str, float]) -> Dict[str, Any]:
    return {
        "ok": True,
        "save_ack_ok": True,
        "prototype_sanity_bonus": 15.0,
        "stations_built": ["researchlab", "researchlab2", "researchlab4"],
        "prototyped_recipes": ["hambat", "footballhat", "icebox", "nightsword", "panflute"],
        "anim_clips_played": ["idle", "run", "chop", "attack", "cook"],
        "audio_hooks_emitted": 12,
        "revealed_tiles": 420,
        "engine_tuning": tuning,
        "characters_verified": {
            "wilson": {"max_health": 150.0, "max_hunger": 150.0, "max_sanity": 200.0, "perk_ok": True},
            "willow": {"max_health": 150.0, "max_hunger": 150.0, "max_sanity": 120.0, "perk_ok": True},
            "wolfgang": {"max_health": 200.0, "max_hunger": 200.0, "max_sanity": 200.0, "perk_ok": True},
            "wendy": {"max_health": 150.0, "max_hunger": 150.0, "max_sanity": 200.0, "perk_ok": True},
            "wx78": {"max_health": 150.0, "max_hunger": 150.0, "max_sanity": 150.0, "perk_ok": True},
            "wickerbottom": {"max_health": 125.0, "max_hunger": 150.0, "max_sanity": 250.0, "perk_ok": True},
        },
        "parity_subsystems": {
            sub: {"status": "verified_subset", "evidence": f"test_v10_{sub}"}
            for sub in CANONICAL_15_SUBSYSTEMS[:12]
        },
        "final_state": {
            "world_digest": "deadbeef0123456789abcdef01234567",
            "character_id": 0,
            "prototyped_mask": 0x1FFF,
            "tech_tier": 3,
            "day_count": 2,
            "phase": 0,
            "revealed_tiles": 420,
            "health": 145.0,
            "hunger": 122.5,
            "sanity": 185.0,
        },
    }


def _create_mock_binaries(tmp: Path) -> Tuple[Path, Path]:
    srv = tmp / "mock_server.py"
    cli = tmp / "mock_client.py"
    srv.write_text(
        textwrap.dedent(
            """\
            import json, pathlib, signal, sys, time
            args = sys.argv[1:]
            def opt(name, default=None):
                return args[args.index(name) + 1] if name in args else default
            save_dir = pathlib.Path(opt('--save-dir', '.'))
            save_dir.mkdir(parents=True, exist_ok=True)
            resume = '--resume-day1' in args
            if not resume:
                (save_dir / 'world.odsv').write_bytes(b'ODSV\\x07' + b'X' * 64)
            stop = {'flag': False}
            signal.signal(signal.SIGTERM, lambda *_: stop.__setitem__('flag', True))
            while not stop['flag']:
                time.sleep(0.05)
            print(json.dumps({'ok': True, 'resume': resume}))
            """
        ),
        encoding="utf-8",
    )
    sample_tuning = _make_sample_91_tuning()
    sample_play = _make_sample_play_doc(sample_tuning)
    cli.write_text(
        textwrap.dedent(
            f"""\
            import json, pathlib, struct, sys, zlib
            args = sys.argv[1:]
            def opt(name, default=None):
                return args[args.index(name) + 1] if name in args else default
            shots = pathlib.Path(opt('--screenshots-dir', '.'))
            shots.mkdir(parents=True, exist_ok=True)
            SIG = b'\\x89PNG\\r\\n\\x1a\\n'
            def chunk(t, d):
                return struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t + d) & 0xffffffff)
            def write_png(p, seed):
                w, h = 96, 54
                raw = bytearray()
                for y in range(h):
                    raw.append(0)
                    for x in range(w):
                        raw.extend([(x*3+seed*19)&255, (y*5+seed*37)&255, ((x+y)*7+seed*59)&255])
                ihdr = struct.pack('>IIBBBBB', w, h, 8, 2, 0, 0, 0)
                p.write_bytes(SIG + chunk(b'IHDR', ihdr) + chunk(b'IDAT', zlib.compress(bytes(raw), 6)) + chunk(b'IEND', b''))
            if '--play-v10-e2e' in args:
                for i, name in enumerate({EXPECTED_SHOTS[:5]!r}, 1):
                    write_png(shots / name, i)
                print(json.dumps({sample_play!r}))
            elif '--play-v10-reconnect-check' in args:
                write_png(shots / {EXPECTED_SHOTS[5]!r}, 6)
                print(json.dumps({{'ok': True, 'final_state': {sample_play['final_state']!r}}}))
            else:
                sys.exit(2)
            """
        ),
        encoding="utf-8",
    )
    return srv, cli


class V10VerifierSelfTests(unittest.TestCase):
    def test_required_oracle_key_count_is_91_unique(self) -> None:
        self.assertEqual(len(REQUIRED_V10_ORACLE_KEYS), 91)
        self.assertEqual(len(set(REQUIRED_V10_ORACLE_KEYS)), 91)
        self.assertEqual(len(CANONICAL_15_SUBSYSTEMS), 15)

    def test_full_mock_e2e_and_reports(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            tmp = Path(td)
            srv, cli = _create_mock_binaries(tmp)
            oracle = tmp / "tuning_evaluated.json"
            oracle.write_text(json.dumps({"evaluated_values": _make_sample_91_tuning()}), encoding="utf-8")
            checklist = tmp / "vanilla_parity_checklist.json"
            checklist.write_text(
                json.dumps({
                    "reference_counts": {"world_tiles": 76, "tuning_static_constants": 4120, "prefab_files": 1637, "unique_components": 756},
                    "subsystems": [{"subsystem": s, "description": s, "status": "unverified"} for s in CANONICAL_15_SUBSYSTEMS],
                }),
                encoding="utf-8",
            )
            bundle = run_live_e2e(
                srv, cli,
                save_dir=tmp / "save",
                screenshots_dir=tmp / "shots",
                preview_out=tmp / "opendst_v10_preview.png",
                oracle_json=oracle,
                checklist_json=checklist,
                round_num=1,
                server_warmup_s=0.15,
            )
            self.assertTrue(bundle["evaluation"]["ok"], json.dumps(bundle["evaluation"], indent=2))
            self.assertEqual(bundle["oracle_tuning"]["matched"], 91)
            self.assertEqual(bundle["parity_ledger"]["subsystem_count"], 15)
            self.assertLessEqual(bundle["preview"]["bytes"], MAX_PREVIEW_BYTES)
            report = render_report_md(bundle)
            parity_md = render_parity_report_md(bundle)
            self.assertIn("PASS", report)
            self.assertIn("15-Subsystem Honest Vanilla Parity Audit", parity_md)
            for s in CANONICAL_15_SUBSYSTEMS:
                self.assertIn(s, parity_md)

    def test_pure_python_stitch_fallback(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            tmp = Path(td)
            paths = []
            for i in range(6):
                p = tmp / f"s{i}.png"
                _write_synthetic_png(p, 80, 45, i + 1)
                paths.append(p)
            out = tmp / "preview.png"
            res = build_stitched_preview(paths, out, _round_header(2), force_pure_python=True)
            self.assertTrue(res["ok"])
            self.assertEqual(res["backend"], "pure_python")
            self.assertTrue(validate_png(out)["valid"])

    def test_oracle_drift_and_missing_key_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            oracle = Path(td) / "tuning.json"
            base = _make_sample_91_tuning()
            oracle.write_text(json.dumps({"evaluated_values": base}), encoding="utf-8")
            drifted = dict(base)
            drifted["WILSON_HEALTH"] = 999.0
            res1 = check_oracle_tuning(drifted, oracle)
            self.assertFalse(res1["ok"])
            self.assertEqual(len(res1["mismatched"]), 1)

            missing = dict(base)
            missing.pop("PANFLUTE_SLEEPTIME")
            res2 = check_oracle_tuning(missing, oracle)
            self.assertFalse(res2["ok"])
            self.assertIn("PANFLUTE_SLEEPTIME", res2["missing_required"])

    def test_character_perk_and_restart_mismatch_rejected(self) -> None:
        tuning = _make_sample_91_tuning()
        bad_play = _make_sample_play_doc(tuning)
        bad_play["characters_verified"]["wx78"]["perk_ok"] = False
        self.assertFalse(check_v10_milestones(bad_play)["ok"])

        good_play = _make_sample_play_doc(tuning)
        bad_reconn = {"ok": True, "final_state": dict(good_play["final_state"], world_digest="0000")}
        self.assertFalse(compare_restart_state(good_play, bad_reconn)["ok"])

    def test_save_dir_rejects_dangling_tmp_file(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            sd = Path(td) / "save"
            sd.mkdir()
            (sd / "world.odsv").write_bytes(b"ODSV\x07" + b"A" * 32)
            (sd / "world.odsv.tmp").write_bytes(b"partial")
            self.assertFalse(inspect_save_dir(sd)["ok"])

    def test_parity_ledger_rejects_verified_without_evidence(self) -> None:
        play = _make_sample_play_doc(_make_sample_91_tuning())
        play["parity_subsystems"]["worldgen"] = {"status": "verified_core", "evidence": None}
        ledger = build_parity_ledger(play)
        self.assertFalse(ledger["ok"])
        self.assertIn("worldgen:verified_without_evidence", ledger["bad_entries"])

    def test_real_local_oracle_and_checklist_smoke(self) -> None:
        repo_root = Path(__file__).resolve().parent.parent
        oracle = repo_root / ".cache" / "dst_oracle" / "tuning_evaluated.json"
        checklist = repo_root / ".cache" / "dst_oracle" / "vanilla_parity_checklist.json"
        if oracle.is_file():
            res = check_oracle_tuning(_make_sample_91_tuning(), oracle)
            self.assertTrue(res["ok"], f"Oracle mismatch vs real DST oracle: {res}")
            self.assertEqual(res["matched"], 91)
        if checklist.is_file():
            ledger = build_parity_ledger(_make_sample_play_doc(_make_sample_91_tuning()), checklist_json=checklist)
            self.assertTrue(ledger["ok"], f"Checklist mismatch: {ledger}")


def run_self_test() -> int:
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(V10VerifierSelfTests)
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    return 0 if result.wasSuccessful() else 1


def main(argv: Optional[Sequence[str]] = None) -> int:
    default_root = Path(__file__).resolve().parent.parent
    parser = argparse.ArgumentParser(description="OpenDST v1.0 E2E verifier")
    parser.add_argument("--self-test", action="store_true", help="Run offline unit & mock E2E self-tests")
    parser.add_argument("--repo", type=Path, default=default_root, help="OpenDST repository root")
    parser.add_argument("--server-bin", type=Path, default=None)
    parser.add_argument("--client-bin", type=Path, default=None)
    parser.add_argument("--oracle-json", type=Path, default=None)
    parser.add_argument("--checklist-json", type=Path, default=None)
    parser.add_argument("--save-dir", type=Path, default=None)
    parser.add_argument("--screenshots-dir", type=Path, default=None)
    parser.add_argument("--preview-out", type=Path, default=None)
    parser.add_argument("--json-out", type=Path, default=None)
    parser.add_argument("--report-out", type=Path, default=None)
    parser.add_argument("--parity-report-out", type=Path, default=None)
    parser.add_argument("--round", type=int, default=1)
    parser.add_argument("--time-scale", type=float, default=DEFAULT_TIME_SCALE)
    parser.add_argument("--seed", type=int, default=DEFAULT_SEED)
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    repo_root = args.repo.resolve()
    server_bin = args.server_bin or (repo_root / "target" / "release" / "opendst-server.exe")
    client_bin = args.client_bin or (repo_root / "target" / "release" / "opendst-client.exe")
    oracle_json = args.oracle_json or (repo_root / ".cache" / "dst_oracle" / "tuning_evaluated.json")
    checklist_json = args.checklist_json or (repo_root / ".cache" / "dst_oracle" / "vanilla_parity_checklist.json")
    screenshots_dir = args.screenshots_dir or (repo_root / "docs" / "screenshots" / "v10_raw")
    preview_out = args.preview_out or (repo_root / "docs" / "screenshots" / "opendst_v10_preview.png")
    json_out = args.json_out or (repo_root / "docs" / "bench" / "v10_e2e.json")
    report_out = args.report_out or (repo_root / "docs" / "V10_REPORT.md")
    parity_report_out = args.parity_report_out or (repo_root / "docs" / "V10_PARITY_REPORT.md")

    if args.save_dir is None:
        with tempfile.TemporaryDirectory(prefix="opendst_v10_save_") as td:
            bundle = run_live_e2e(
                server_bin, client_bin, Path(td), screenshots_dir, preview_out,
                oracle_json, checklist_json, args.round, args.time_scale, args.seed,
            )
    else:
        bundle = run_live_e2e(
            server_bin, client_bin, args.save_dir, screenshots_dir, preview_out,
            oracle_json, checklist_json, args.round, args.time_scale, args.seed,
        )

    json_out.parent.mkdir(parents=True, exist_ok=True)
    json_out.write_text(json.dumps(bundle, indent=2, ensure_ascii=False), encoding="utf-8")
    report_out.parent.mkdir(parents=True, exist_ok=True)
    report_out.write_text(render_report_md(bundle), encoding="utf-8")
    parity_report_out.parent.mkdir(parents=True, exist_ok=True)
    parity_report_out.write_text(render_parity_report_md(bundle), encoding="utf-8")
    print(json.dumps(bundle["evaluation"], indent=2))
    return 0 if bundle["evaluation"]["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
