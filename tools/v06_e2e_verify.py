#!/usr/bin/env python3
"""OpenDST v0.6 Live Combat, AI, Tech & Cooking E2E Playthrough Verifier.

Python 3.12 stdlib (with Pillow acceleration for crisp 3x2 watermarked contact sheets;
falls back cleanly to pure-Python PNG decode/resize/stitch/encode if Pillow is absent).

Orchestrates:
  1. Ephemeral free localhost UDP port selection (127.0.0.1:<port1>).
  2. Live opendst-server.exe (--serve 127.0.0.1:<port1> --scenario v06_survival
     --save-dir <tmp> --time-scale 8.0 --seed 1337 --json).
  3. Live opendst-client.exe (--play-v06-e2e --connect 127.0.0.1:<port1>
     --screenshots-dir <dir> --json):
       01_spawn_clearing.png -> 02_mine_and_science.png -> 03_armed_combat.png
       -> 04_spider_slain_loot.png -> 05_cookpot_meatballs.png -> RequestSave / SaveAck.
  4. Clean server #1 teardown (always in finally), atomic save dir check, cold-restart
     server #2 on a fresh port with --resume-day1 and same --save-dir.
  5. Live opendst-client.exe (--play-v06-reconnect-check --connect 127.0.0.1:<port2>
     --screenshots-dir <dir> --json) -> 06_reconnected_v06.png, verifying bit-exact
     world_digest parity and preserved v0.6 state.
  6. Validates all 6 PNGs are non-empty, valid PNGs with 6 distinct SHA-256 hashes, and
     renders a <= 2 MiB watermarked 3x2 contact sheet
     (docs/screenshots/opendst_v06_preview.png) with top banner `Round N | YYYY-MM-DD HH:MM`.
  7. Cross-checks all 68 official Steam DST constants reported by --play-v06-e2e against
     .cache/dst_oracle/tuning_evaluated.json (`evaluated_values`).
  8. Emits docs/bench/v06_e2e.json and docs/V06_REPORT.md with an honest parity ledger
     marking newly verified v0.6 subsets and keeping unbuilt v0.7-v1.0 systems `未测`.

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
MIN_ORACLE_KEYS = 68
DEFAULT_TIME_SCALE = 8.0
DEFAULT_SEED = 1337

EXPECTED_SHOTS: Tuple[str, ...] = (
    "01_spawn_clearing.png",
    "02_mine_and_science.png",
    "03_armed_combat.png",
    "04_spider_slain_loot.png",
    "05_cookpot_meatballs.png",
    "06_reconnected_v06.png",
)
SHOT_LABELS: Tuple[str, ...] = (
    "01_spawn_clearing",
    "02_mine_and_science",
    "03_armed_combat",
    "04_spider_slain_loot",
    "05_cookpot_meatballs",
    "06_reconnected_v06",
)

# All 22 v0.5 baseline constants that must remain present and matched in v0.6.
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

# Unbuilt v0.7-v1.0 subsystems kept explicitly `未测` in the honest parity ledger.
UNIMPLEMENTED_SUBSYSTEMS: Tuple[Tuple[str, str], ...] = (
    ("seasons_and_weather", "Autumn/Winter/Spring/Summer lengths, rain, temperature, freezing/overheating"),
    ("bosses_and_raids", "Seasonal bosses, hound wave schedules, phase attacks"),
    ("farming_and_ranching", "Farm plots, moisture/nutrients, crops, beefalo domestication"),
    ("caves_and_shards", "Live cave gameplay, multi-shard player migration, ruins reset"),
    ("ocean_and_sailing", "Boats, waves, sea stacks, lunar island, water physics"),
    ("worldgen_full", "Full vanilla task/room/setpiece/river/ocean worldgen"),
    ("alchemy_magic_and_advanced_tech", "Alchemy Engine, Shadow Manipulator, Ancient Pseudoscience, Blueprints"),
    ("full_creature_roster_and_skins", "Complete DST creature roster, boss brains, skins & cosmetics"),
)

# ItemKind numeric codes per docs/V06_SPEC.md
ITEM_SPEAR_CODE = 15
ITEM_ARMORWOOD_CODE = 16


def _round_header(round_num: int, now: Optional[datetime] = None) -> str:
    dt = now if now is not None else datetime.now(timezone.utc)
    return f"Round {round_num} | {dt.strftime('%Y-%m-%d %H:%M')}"


def _is_finite_number(val: Any) -> bool:
    return isinstance(val, (int, float)) and not isinstance(val, bool) and math.isfinite(float(val))


def _sha256_file(path: Path) -> Optional[str]:
    if not path.is_file():
        return None
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def pick_free_udp_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def _parse_last_json_object(raw: str) -> Optional[Dict[str, Any]]:
    text = raw.strip()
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


def _cmd_for_bin(bin_path: Path, extra_args: Sequence[str]) -> List[str]:
    if bin_path.suffix.lower() == ".py":
        return [sys.executable, str(bin_path), *extra_args]
    return [str(bin_path), *extra_args]


def _stop_process(proc: subprocess.Popen[str], timeout: float = 5.0) -> Tuple[str, str, int]:
    if proc.poll() is None:
        try:
            proc.terminate()
            out, err = proc.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            proc.kill()
            out, err = proc.communicate(timeout=timeout)
    else:
        out, err = proc.communicate(timeout=timeout)
    return out or "", err or "", int(proc.returncode or 0)


# ---------------------------------------------------------------------------
# PNG validation & 3x2 watermarked contact sheet builder
# ---------------------------------------------------------------------------

def validate_png(path: Path) -> Dict[str, Any]:
    if not path.is_file():
        return {"path": str(path), "valid": False, "error": "missing"}
    data = path.read_bytes()
    if len(data) < 33:
        return {"path": str(path), "valid": False, "bytes": len(data), "error": "too_small"}
    if not data.startswith(PNG_SIG):
        return {"path": str(path), "valid": False, "bytes": len(data), "error": "bad_signature"}
    ihdr_len = struct.unpack(">I", data[8:12])[0]
    ihdr_tag = data[12:16]
    if ihdr_tag != b"IHDR" or ihdr_len != 13:
        return {"path": str(path), "valid": False, "bytes": len(data), "error": "bad_ihdr"}
    width, height, bit_depth, color_type = struct.unpack(">IIBB", data[16:26])
    if width <= 0 or height <= 0:
        return {"path": str(path), "valid": False, "bytes": len(data), "error": "zero_dimensions"}
    has_idat = False
    has_iend = False
    pos = 8
    while pos + 12 <= len(data):
        clen = struct.unpack(">I", data[pos : pos + 4])[0]
        ctag = data[pos + 4 : pos + 8]
        cend = pos + 12 + clen
        if cend > len(data):
            return {"path": str(path), "valid": False, "bytes": len(data), "error": "truncated_chunk"}
        if ctag == b"IDAT":
            has_idat = True
        elif ctag == b"IEND":
            has_iend = True
            break
        pos = cend
    if not has_idat or not has_iend:
        return {"path": str(path), "valid": False, "bytes": len(data), "error": "missing_idat_or_iend"}
    return {
        "path": str(path),
        "valid": True,
        "bytes": len(data),
        "width": int(width),
        "height": int(height),
        "bit_depth": int(bit_depth),
        "color_type": int(color_type),
        "sha256": hashlib.sha256(data).hexdigest(),
    }


def _png_chunk(tag: bytes, payload: bytes) -> bytes:
    crc = zlib.crc32(tag + payload) & 0xFFFFFFFF
    return struct.pack(">I", len(payload)) + tag + payload + struct.pack(">I", crc)


def _encode_rgb_png(width: int, height: int, rgb: bytes) -> bytes:
    stride = width * 3
    raw = bytearray((stride + 1) * height)
    for y in range(height):
        raw[y * (stride + 1)] = 0
        src = y * stride
        dst = y * (stride + 1) + 1
        raw[dst : dst + stride] = rgb[src : src + stride]
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    idat = zlib.compress(bytes(raw), level=9)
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


def _decode_png_rgb(path: Path) -> Tuple[int, int, bytes]:
    data = path.read_bytes()
    if not data.startswith(PNG_SIG):
        raise ValueError(f"not a PNG: {path}")
    pos = 8
    width = height = bit_depth = color_type = 0
    idat = bytearray()
    while pos + 12 <= len(data):
        clen = struct.unpack(">I", data[pos : pos + 4])[0]
        ctag = data[pos + 4 : pos + 8]
        payload = data[pos + 8 : pos + 8 + clen]
        if ctag == b"IHDR":
            width, height, bit_depth, color_type = struct.unpack(">IIBB", payload[:10])
        elif ctag == b"IDAT":
            idat.extend(payload)
        elif ctag == b"IEND":
            break
        pos += 12 + clen
    if bit_depth != 8 or color_type not in (2, 6):
        raise ValueError(f"unsupported PNG format (bit_depth={bit_depth}, color_type={color_type})")
    bpp = 3 if color_type == 2 else 4
    stride = width * bpp
    raw = zlib.decompress(bytes(idat))
    recon = bytearray(height * stride)
    for y in range(height):
        f = raw[y * (stride + 1)]
        row_in = y * (stride + 1) + 1
        row_out = y * stride
        prev_out = (y - 1) * stride
        for x in range(stride):
            cur = raw[row_in + x]
            a = recon[row_out + x - bpp] if x >= bpp else 0
            b = recon[prev_out + x] if y > 0 else 0
            c = recon[prev_out + x - bpp] if (y > 0 and x >= bpp) else 0
            if f == 0:
                val = cur
            elif f == 1:
                val = (cur + a) & 0xFF
            elif f == 2:
                val = (cur + b) & 0xFF
            elif f == 3:
                val = (cur + ((a + b) >> 1)) & 0xFF
            elif f == 4:
                val = (cur + _paeth(a, b, c)) & 0xFF
            else:
                raise ValueError(f"unsupported PNG filter {f}")
            recon[row_out + x] = val
    if bpp == 3:
        return width, height, bytes(recon)
    rgb = bytearray(width * height * 3)
    for i in range(width * height):
        rgb[i * 3 : i * 3 + 3] = recon[i * 4 : i * 4 + 3]
    return width, height, bytes(rgb)


def _resize_rgb_nn(w: int, h: int, rgb: bytes, nw: int, nh: int) -> bytes:
    out = bytearray(nw * nh * 3)
    for y in range(nh):
        sy = min(h - 1, (y * h) // nh)
        for x in range(nw):
            sx = min(w - 1, (x * w) // nw)
            src = (sy * w + sx) * 3
            dst = (y * nw + x) * 3
            out[dst : dst + 3] = rgb[src : src + 3]
    return bytes(out)


def _stitch_with_pillow(
    paths: Sequence[Path],
    labels: Sequence[str],
    out_path: Path,
    header_text: str,
    max_bytes: int,
) -> Dict[str, Any]:
    imgs = [Image.open(p).convert("RGB") for p in paths]
    try:
        font_hdr = ImageFont.load_default()
        font_lbl = ImageFont.load_default()
        last_size = 0
        for scale_w in (640, 560, 480, 400, 320, 240, 160):
            tw = scale_w
            th = max(90, int(round(scale_w * (imgs[0].height / max(1, imgs[0].width)))))
            pad = 12
            hdr_h = 34
            lbl_h = 22
            cols = 3
            rows = 2
            cw = cols * tw + (cols + 1) * pad
            ch = hdr_h + rows * (th + lbl_h + pad) + pad
            canvas = Image.new("RGB", (cw, ch), (20, 22, 28))
            draw = ImageDraw.Draw(canvas)
            draw.rectangle([0, 0, cw, hdr_h], fill=(32, 36, 48))
            draw.text((pad, 9), f"OpenDST v0.6 E2E  |  {header_text}", fill=(235, 240, 250), font=font_hdr)
            for idx, (im, lbl) in enumerate(zip(imgs, labels)):
                r = idx // cols
                c = idx % cols
                x = pad + c * (tw + pad)
                y = hdr_h + pad + r * (th + lbl_h + pad)
                resized = im.resize((tw, th), Image.Resampling.LANCZOS)
                draw.rectangle([x - 1, y - 1, x + tw, y + th + lbl_h], outline=(78, 86, 108), width=1)
                canvas.paste(resized, (x, y))
                draw.rectangle([x, y + th, x + tw, y + th + lbl_h], fill=(28, 31, 40))
                draw.text((x + 6, y + th + 4), lbl, fill=(215, 225, 240), font=font_lbl)

            out_path.parent.mkdir(parents=True, exist_ok=True)
            canvas.save(out_path, format="PNG", optimize=True)
            last_size = out_path.stat().st_size
            if last_size <= max_bytes:
                return {
                    "ok": True,
                    "method": "pillow_grid_3x2",
                    "path": str(out_path),
                    "width": cw,
                    "height": ch,
                    "bytes": last_size,
                    "max_bytes": max_bytes,
                    "watermark": header_text,
                    "sha256": _sha256_file(out_path),
                }
        return {
            "ok": False,
            "method": "pillow_grid_3x2",
            "path": str(out_path),
            "bytes": last_size,
            "max_bytes": max_bytes,
            "error": "exceeded_max_bytes_even_at_min_scale",
        }
    finally:
        for im in imgs:
            im.close()


def _stitch_pure_python(
    paths: Sequence[Path],
    out_path: Path,
    header_text: str,
    max_bytes: int,
) -> Dict[str, Any]:
    decoded = [_decode_png_rgb(p) for p in paths]
    last_size = 0
    for scale_w in (480, 384, 320, 240, 160):
        tw = scale_w
        th = max(64, int(round(scale_w * (decoded[0][1] / max(1, decoded[0][0])))))
        pad = 8
        hdr_h = 20
        cols = 3
        rows = 2
        cw = cols * tw + (cols + 1) * pad
        ch = hdr_h + rows * (th + pad) + pad
        canvas = bytearray([22, 24, 30] * (cw * ch))
        # Header band accent
        for y in range(hdr_h):
            row = y * cw * 3
            canvas[row : row + cw * 3] = bytes([34, 39, 52]) * cw
        for idx, (w, h, rgb) in enumerate(decoded):
            r = idx // cols
            c = idx % cols
            ox = pad + c * (tw + pad)
            oy = hdr_h + pad + r * (th + pad)
            tile = _resize_rgb_nn(w, h, rgb, tw, th)
            for y in range(th):
                src = y * tw * 3
                dst = ((oy + y) * cw + ox) * 3
                canvas[dst : dst + tw * 3] = tile[src : src + tw * 3]
        png = _encode_rgb_png(cw, ch, bytes(canvas))
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_bytes(png)
        last_size = len(png)
        if last_size <= max_bytes:
            return {
                "ok": True,
                "method": "stdlib_grid_3x2",
                "path": str(out_path),
                "width": cw,
                "height": ch,
                "bytes": last_size,
                "max_bytes": max_bytes,
                "watermark": header_text,
                "sha256": hashlib.sha256(png).hexdigest(),
            }
    return {
        "ok": False,
        "method": "stdlib_grid_3x2",
        "path": str(out_path),
        "bytes": last_size,
        "max_bytes": max_bytes,
        "error": "exceeded_max_bytes_even_at_min_scale",
    }


def build_stitched_preview(
    paths: Sequence[Path],
    out_path: Path,
    header_text: str,
    max_bytes: int = MAX_PREVIEW_BYTES,
    labels: Sequence[str] = SHOT_LABELS,
) -> Dict[str, Any]:
    if len(paths) != len(EXPECTED_SHOTS):
        return {
            "ok": False,
            "path": str(out_path),
            "bytes": 0,
            "error": f"expected_{len(EXPECTED_SHOTS)}_shots_got_{len(paths)}",
        }
    if HAS_PIL:
        return _stitch_with_pillow(paths, labels, out_path, header_text, max_bytes)
    return _stitch_pure_python(paths, out_path, header_text, max_bytes)


# ---------------------------------------------------------------------------
# Save inspection, cold-restart parity, milestones & 68-key oracle check
# ---------------------------------------------------------------------------

def inspect_save_dir(save_dir: Path) -> Dict[str, Any]:
    if not save_dir.is_dir():
        return {"ok": False, "save_dir": str(save_dir), "files": [], "error": "save_dir_missing"}
    files: List[Dict[str, Any]] = []
    for p in sorted(save_dir.rglob("*")):
        if not p.is_file():
            continue
        is_tmp = p.name.endswith(".tmp") or p.name.endswith(".part")
        entry: Dict[str, Any] = {
            "rel": str(p.relative_to(save_dir)),
            "bytes": p.stat().st_size,
            "is_tmp": is_tmp,
            "sha256": _sha256_file(p),
        }
        if not is_tmp and entry["bytes"] >= 8:
            with p.open("rb") as f:
                hdr = f.read(8)
            if hdr.startswith(b"ODSV"):
                entry["magic"] = "ODSV"
                entry["schema_version"] = int.from_bytes(hdr[4:8], "little")
        files.append(entry)
    committed = [f for f in files if not f["is_tmp"] and f["bytes"] > 0]
    return {
        "ok": len(committed) > 0,
        "save_dir": str(save_dir),
        "committed_count": len(committed),
        "files": files,
        "error": None if committed else "no_non_empty_atomic_save_file",
    }


def _extract_state(doc: Dict[str, Any]) -> Dict[str, Any]:
    st = doc.get("final_state") or doc.get("state") or doc.get("player_state") or doc
    return st if isinstance(st, dict) else {}


def _get_any(d: Dict[str, Any], *keys: str) -> Any:
    for k in keys:
        if k in d:
            return d[k]
    return None


def _normalize_body(st: Dict[str, Any]) -> Any:
    if "body" in st:
        return st["body"]
    if "equipped_body" in st:
        return st["equipped_body"]
    if "body_item" in st or "body_uses" in st:
        return {"item": st.get("body_item"), "uses": st.get("body_uses")}
    return None


def compare_restart_state(pre_doc: Dict[str, Any], post_doc: Dict[str, Any]) -> Dict[str, Any]:
    pre_digest = pre_doc.get("world_digest") or pre_doc.get("save_ack_digest")
    post_digest = post_doc.get("world_digest")
    digest_ok = bool(pre_digest) and bool(post_digest) and pre_digest == post_digest

    pre_st = _extract_state(pre_doc)
    post_st = _extract_state(post_doc)

    checks: List[Dict[str, Any]] = []

    def _cmp_field(label: str, pre_val: Any, post_val: Any, tol: float = 1e-4, required: bool = True) -> None:
        if pre_val is None and post_val is None and not required:
            return
        if pre_val is None or post_val is None:
            checks.append({"field": label, "ok": False, "pre": pre_val, "post": post_val, "reason": "missing"})
            return
        if _is_finite_number(pre_val) and _is_finite_number(post_val):
            ok = math.isclose(float(pre_val), float(post_val), rel_tol=tol, abs_tol=tol)
        else:
            ok = pre_val == post_val
        checks.append({"field": label, "ok": ok, "pre": pre_val, "post": post_val})

    _cmp_field("hp", _get_any(pre_st, "hp", "health"), _get_any(post_st, "hp", "health"))
    _cmp_field("hunger", _get_any(pre_st, "hunger"), _get_any(post_st, "hunger"))
    _cmp_field("sanity", _get_any(pre_st, "sanity"), _get_any(post_st, "sanity"))
    _cmp_field("day", _get_any(pre_st, "day"), _get_any(post_st, "day"))
    _cmp_field("hands", _get_any(pre_st, "hands", "equipped_hands"), _get_any(post_st, "hands", "equipped_hands"))
    _cmp_field("body", _normalize_body(pre_st), _normalize_body(post_st))
    _cmp_field("inventory", _get_any(pre_st, "inventory"), _get_any(post_st, "inventory"))
    _cmp_field("tech_tier", _get_any(pre_st, "tech_tier"), _get_any(post_st, "tech_tier"), required=True)
    _cmp_field("prototyped_mask", _get_any(pre_st, "prototyped_mask"), _get_any(post_st, "prototyped_mask"), required=True)
    _cmp_field("kills", _get_any(pre_st, "kills"), _get_any(post_st, "kills"), required=True)
    _cmp_field("charlie_hits", _get_any(pre_st, "charlie_hits"), _get_any(post_st, "charlie_hits"), required=True)
    _cmp_field("cookpot", _get_any(pre_st, "cookpot"), _get_any(post_st, "cookpot"), required=True)
    _cmp_field("campfire", _get_any(pre_st, "campfire"), _get_any(post_st, "campfire"), required=False)
    _cmp_field("firepit", _get_any(pre_st, "firepit"), _get_any(post_st, "firepit"), required=False)

    all_fields_ok = all(c["ok"] for c in checks)
    return {
        "ok": digest_ok and all_fields_ok,
        "pre_world_digest": pre_digest,
        "post_world_digest": post_digest,
        "digest_match": digest_ok,
        "fields_match": all_fields_ok,
        "field_checks": checks,
    }


def _truthy_flag_or_pos(val: Any) -> Optional[bool]:
    if val is None:
        return None
    if isinstance(val, bool):
        return val
    if _is_finite_number(val):
        return float(val) > 0.0
    return None


def _has_structure(st: Dict[str, Any], name: str) -> bool:
    structs = st.get("structures")
    if isinstance(structs, dict):
        return bool(structs.get(name))
    if isinstance(structs, list):
        target = name.lower()
        for item in structs:
            if isinstance(item, str) and item.lower() == target:
                return True
            if isinstance(item, dict) and str(item.get("kind") or item.get("name") or "").lower() == target:
                return True
    return False


def check_v06_milestones(play_doc: Dict[str, Any]) -> Dict[str, Any]:
    ms = play_doc.get("milestones")
    ms_dict = ms if isinstance(ms, dict) else {}
    st = _extract_state(play_doc)

    def _mget(*keys: str) -> Any:
        for k in keys:
            if k in ms_dict:
                return ms_dict[k]
        for k in keys:
            if k in play_doc:
                return play_doc[k]
        return None

    # 1. Mined rock
    mined_raw = _truthy_flag_or_pos(_mget("mined_rock", "rock_mined", "rocks_mined"))
    mined_rock_ok = bool(mined_raw)

    # 2. Built Science Machine (researchlab)
    sci_raw = _truthy_flag_or_pos(_mget("built_researchlab", "researchlab_built", "science_machine_built"))
    researchlab_ok = bool(sci_raw) if sci_raw is not None else _has_structure(st, "researchlab")

    # 3. Crafted & equipped Spear
    spear_both = _truthy_flag_or_pos(_mget("crafted_and_equipped_spear", "spear_crafted_and_equipped"))
    if spear_both is not None:
        spear_ok = spear_both
    else:
        sc = _truthy_flag_or_pos(_mget("spear_crafted", "crafted_spear"))
        se = _truthy_flag_or_pos(_mget("spear_equipped", "equipped_spear"))
        if sc is not None and se is not None:
            spear_ok = sc and se
        else:
            hands = _get_any(st, "hands", "equipped_hands")
            h_item = hands.get("item") if isinstance(hands, dict) else hands
            spear_ok = h_item in (ITEM_SPEAR_CODE, "spear", "Spear")

    # 4. Crafted & equipped ArmorWood
    armor_both = _truthy_flag_or_pos(_mget("crafted_and_equipped_armorwood", "armorwood_crafted_and_equipped"))
    if armor_both is not None:
        armor_ok = armor_both
    else:
        ac = _truthy_flag_or_pos(_mget("armorwood_crafted", "crafted_armorwood"))
        ae = _truthy_flag_or_pos(_mget("armorwood_equipped", "equipped_armorwood"))
        if ac is not None and ae is not None:
            armor_ok = ac and ae
        else:
            body = _normalize_body(st)
            b_item = body.get("item") if isinstance(body, dict) else body
            armor_ok = b_item in (ITEM_ARMORWOOD_CODE, "armorwood", "ArmorWood")

    # 4b. ArmorWood absorbed at least one real combat hit
    armor_hit_raw = _truthy_flag_or_pos(_mget("armor_absorbed_hit", "armorwood_absorbed_hit"))
    armor_absorbed_hit_ok = bool(armor_hit_raw)

    # 5. Fought & killed Spider
    spider_raw = _truthy_flag_or_pos(_mget("fought_and_killed_spider", "spider_killed", "spider_kills"))
    if spider_raw is not None:
        spider_ok = spider_raw
    else:
        kills = st.get("kills") if "kills" in st else play_doc.get("kills")
        spider_ok = _is_finite_number(kills) and float(kills) >= 1.0

    # 6. Built Cookpot
    cookpot_raw = _truthy_flag_or_pos(_mget("built_cookpot", "cookpot_built"))
    cookpot_ok = bool(cookpot_raw) if cookpot_raw is not None else _has_structure(st, "cookpot")

    # 7. Cooked & ate Meatballs
    mb_both = _truthy_flag_or_pos(_mget("cooked_and_ate_meatballs", "meatballs_cooked_and_eaten"))
    if mb_both is not None:
        meatballs_ok = mb_both
    else:
        mc = _truthy_flag_or_pos(_mget("cooked_meatballs", "meatballs_cooked"))
        me = _truthy_flag_or_pos(_mget("ate_meatballs", "meatballs_eaten"))
        meatballs_ok = bool(mc) and bool(me)

    checks = {
        "mined_rock": mined_rock_ok,
        "built_researchlab": researchlab_ok,
        "crafted_and_equipped_spear": spear_ok,
        "crafted_and_equipped_armorwood": armor_ok,
        "armor_absorbed_hit": armor_absorbed_hit_ok,
        "fought_and_killed_spider": spider_ok,
        "built_cookpot": cookpot_ok,
        "cooked_and_ate_meatballs": meatballs_ok,
    }
    return {
        "ok": all(checks.values()),
        "checks": checks,
    }


def check_oracle_tuning(
    engine_tuning: Optional[Dict[str, Any]],
    oracle_path: Optional[Path],
    tol: float = 1e-5,
    min_keys: int = MIN_ORACLE_KEYS,
    required_baseline_keys: Sequence[str] = REQUIRED_V05_BASELINE_KEYS,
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
            "missing_baseline_keys": list(required_baseline_keys),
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
            "missing_baseline_keys": list(required_baseline_keys),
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
    missing_baseline_keys = [k for k in required_baseline_keys if k not in matched_names]

    ok_all = (
        len(matched) >= min_keys
        and len(mismatched) == 0
        and len(missing_in_oracle) == 0
        and len(non_finite_keys) == 0
        and len(missing_baseline_keys) == 0
    )
    if ok_all:
        status = "matched"
    elif mismatched:
        status = "mismatch"
    elif non_finite_keys:
        status = "non_finite_values"
    elif missing_in_oracle:
        status = "missing_in_oracle"
    elif missing_baseline_keys:
        status = "missing_baseline_keys"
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
        "missing_baseline_keys": missing_baseline_keys,
    }


def evaluate_e2e_bundle(
    bundle: Dict[str, Any],
    max_preview_bytes: int = MAX_PREVIEW_BYTES,
) -> Dict[str, Any]:
    play = bundle.get("playthrough") or {}
    reconn = bundle.get("reconnect") or {}
    save_info = bundle.get("save_check") or {}
    shots = bundle.get("screenshots") or []
    preview = bundle.get("preview") or {}
    oracle_cmp = bundle.get("oracle_tuning") or {}

    steps_ok = bool(play.get("ok", False))
    reconn_ok = bool(reconn.get("ok", False))
    charlie_hits = play.get("charlie_hits")
    charlie_ok = (charlie_hits == 0) and not isinstance(charlie_hits, bool)
    save_ack = bool(play.get("save_ack_received", False))
    save_ok = bool(save_info.get("ok", False)) and save_ack

    milestones = check_v06_milestones(play)
    restart_cmp = compare_restart_state(play, reconn)

    # Screenshot integrity & 6 distinct SHA-256 hashes
    shot_by_name = {Path(s["path"]).name: s for s in shots if isinstance(s, dict) and "path" in s}
    all_present_valid = all(
        name in shot_by_name and bool(shot_by_name[name].get("valid")) and int(shot_by_name[name].get("bytes") or 0) > 0
        for name in EXPECTED_SHOTS
    )
    hashes = [shot_by_name[name].get("sha256") for name in EXPECTED_SHOTS if name in shot_by_name]
    distinct_hashes = len(hashes) == len(EXPECTED_SHOTS) and len(set(hashes)) == len(EXPECTED_SHOTS) and all(hashes)
    shots_ok = all_present_valid and distinct_hashes

    prev_bytes = int(preview.get("bytes") or 0)
    prev_ok = bool(preview.get("ok", False)) and 0 < prev_bytes <= max_preview_bytes

    oracle_ok = bool(oracle_cmp.get("ok", False))

    checks = {
        "playthrough_steps_ok": steps_ok,
        "v06_milestones_ok": bool(milestones["ok"]),
        "charlie_zero_hits_ok": charlie_ok,
        "save_atomic_and_ack_ok": save_ok,
        "reconnect_client_ok": reconn_ok,
        "cold_restart_digest_and_state_parity_ok": bool(restart_cmp["ok"]),
        "screenshots_6_valid_distinct_ok": shots_ok,
        "preview_under_2mib_ok": prev_ok,
        "oracle_68_tuning_ok": oracle_ok,
    }
    core_ok = all(
        checks[k]
        for k in (
            "playthrough_steps_ok",
            "v06_milestones_ok",
            "charlie_zero_hits_ok",
            "save_atomic_and_ack_ok",
            "reconnect_client_ok",
            "cold_restart_digest_and_state_parity_ok",
            "screenshots_6_valid_distinct_ok",
            "preview_under_2mib_ok",
        )
    )
    overall_ok = core_ok and oracle_ok

    mc = milestones["checks"]
    ledger = [
        {
            "subsystem": "day1_survival_loop",
            "scope": "spawn/gather/axe/chop/campfire/firepit/night-light/Charlie-safe",
            "status": "已测(v0.6子集)" if (steps_ok and charlie_ok) else "未通过",
        },
        {
            "subsystem": "data_driven_tuning_registry",
            "scope": f"{oracle_cmp.get('min_keys_required', MIN_ORACLE_KEYS)} official Steam DST oracle-checked constants",
            "status": "已测(v0.6子集)" if oracle_ok else ("未测" if not oracle_cmp.get("oracle_present") else "未通过"),
        },
        {
            "subsystem": "mining_and_tech_station",
            "scope": "rock mining, Science Machine (researchlab) Tier-1 prototyping",
            "status": "已测(v0.6子集)" if (mc["mined_rock"] and mc["built_researchlab"]) else "未通过",
        },
        {
            "subsystem": "combat_armor_and_mob_ai",
            "scope": "Spear/ArmorWood durability & 80% absorption, deterministic Spider/Pigman/Hound StateGraph",
            "status": "已测(v0.6子集)" if (mc["crafted_and_equipped_spear"] and mc["crafted_and_equipped_armorwood"] and mc["fought_and_killed_spider"]) else "未通过",
        },
        {
            "subsystem": "crockpot_cooking_and_roasting",
            "scope": "Cookpot 4-slot recipe engine (Meatballs) & campfire roasting",
            "status": "已测(v0.6子集)" if (mc["built_cookpot"] and mc["cooked_and_ate_meatballs"]) else "未通过",
        },
        {
            "subsystem": "save_v4_cold_restart_parity",
            "scope": "RequestSave/SaveAck + Schema v4 atomic save + cold restart + reconnect",
            "status": "已测(v0.6子集)" if (save_ok and restart_cmp["ok"]) else "未通过",
        },
    ] + [
        {"subsystem": sub, "scope": desc, "status": "未测"}
        for sub, desc in UNIMPLEMENTED_SUBSYSTEMS
    ]

    return {
        "verdict": "PASS" if overall_ok else "FAIL",
        "overall_ok": overall_ok,
        "core_ok": core_ok,
        "checks": checks,
        "milestones": milestones,
        "restart_parity": restart_cmp,
        "screenshots_summary": {
            "count": len(hashes),
            "expected": len(EXPECTED_SHOTS),
            "all_valid": all_present_valid,
            "distinct_sha256_count": len(set(h for h in hashes if h)),
        },
        "preview_bytes": prev_bytes,
        "max_preview_bytes": max_preview_bytes,
        "parity_ledger": ledger,
    }


def render_report_md(bundle: Dict[str, Any], eval_res: Dict[str, Any], header_text: str) -> str:
    play = bundle.get("playthrough") or {}
    oracle_cmp = bundle.get("oracle_tuning") or {}
    prev = bundle.get("preview") or {}
    rp = eval_res["restart_parity"]
    ms = eval_res["milestones"]["checks"]
    ss = eval_res["screenshots_summary"]

    lines: List[str] = [
        "# OpenDST v0.6 Combat, AI, Tech & Cooking E2E Report",
        "",
        f"> **{header_text}** | Verdict: **{eval_res['verdict']}**",
        "",
        "## 1. Check Matrix",
        "",
        "| Check | Result |",
        "|---|---|",
    ]
    for k, v in eval_res["checks"].items():
        lines.append(f"| `{k}` | {'PASS' if v else 'FAIL'} |")

    lines += [
        "",
        "## 2. v0.6 Gameplay Milestones",
        "",
        "| Milestone | Result |",
        "|---|---|",
    ]
    for k, v in ms.items():
        lines.append(f"| `{k}` | {'PASS' if v else 'FAIL'} |")

    lines += [
        "",
        "## 3. Live Playthrough & Cold-Restart Parity",
        "",
        f"- **Charlie hits**: `{play.get('charlie_hits')}` | **SaveAck**: `{play.get('save_ack_received')}`",
        f"- **Pre-save world digest**: `{rp.get('pre_world_digest')}`",
        f"- **Post-reconnect world digest**: `{rp.get('post_world_digest')}` (`match={rp.get('digest_match')}`)",
        f"- **State fields match**: `{rp.get('fields_match')}`",
        f"- **Screenshots**: `{ss['count']}/{ss['expected']}` valid, `{ss['distinct_sha256_count']}` distinct SHA-256",
        f"- **Preview**: `{prev.get('path')}` (`{prev.get('bytes', 0)}` / `{eval_res['max_preview_bytes']}` bytes, method=`{prev.get('method')}`)",
        "",
        "## 4. Oracle 68-Key TUNING Cross-Check",
        "",
        f"- **Status**: `{oracle_cmp.get('status')}` (matched=`{oracle_cmp.get('matched_count', 0)}` / min=`{oracle_cmp.get('min_keys_required', MIN_ORACLE_KEYS)}`, oracle_present=`{oracle_cmp.get('oracle_present')}`, engine_reported=`{oracle_cmp.get('engine_reported')}`)",
    ]
    if oracle_cmp.get("matched") or oracle_cmp.get("mismatched"):
        lines += ["", "| Key | Engine | Oracle | Status |", "|---|---:|---:|---|"]
        for m in oracle_cmp.get("matched", []):
            lines.append(f"| `{m['key']}` | `{m['engine']}` | `{m['oracle']}` | PASS |")
        for m in oracle_cmp.get("mismatched", []):
            lines.append(f"| `{m['key']}` | `{m['engine']}` | `{m['oracle']}` | MISMATCH |")
    if oracle_cmp.get("missing_in_oracle"):
        lines.append(f"- **Missing in oracle**: `{', '.join(oracle_cmp['missing_in_oracle'])}`")
    if oracle_cmp.get("non_finite_keys"):
        lines.append(f"- **Non-finite keys**: `{', '.join(oracle_cmp['non_finite_keys'])}`")
    if oracle_cmp.get("missing_baseline_keys"):
        lines.append(f"- **Missing v0.5 baseline keys**: `{', '.join(oracle_cmp['missing_baseline_keys'])}`")

    lines += [
        "",
        "## 5. Honest Parity Ledger",
        "",
        "| Subsystem | Scope | Status |",
        "|---|---|---|",
    ]
    for row in eval_res["parity_ledger"]:
        lines.append(f"| `{row['subsystem']}` | {row['scope']} | {row['status']} |")

    lines.append("")
    return "\n".join(lines)


def run_live_e2e(
    server_bin: Path,
    client_bin: Path,
    save_dir: Path,
    screenshots_dir: Path,
    preview_out: Path,
    oracle_json: Optional[Path],
    round_num: int,
    time_scale: float = DEFAULT_TIME_SCALE,
    seed: int = DEFAULT_SEED,
    max_preview_bytes: int = MAX_PREVIEW_BYTES,
    min_oracle_keys: int = MIN_ORACLE_KEYS,
    client_timeout: float = 180.0,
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
            "--scenario", "v06_survival",
            "--save-dir", str(save_dir),
            "--time-scale", str(time_scale),
            "--seed", str(seed),
            "--json",
        ],
    )
    cli1_cmd = _cmd_for_bin(
        client_bin,
        [
            "--play-v06-e2e",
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
            "--scenario", "v06_survival",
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
            "--play-v06-reconnect-check",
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

    bundle: Dict[str, Any] = {
        "schema": "opendst_v06_e2e_v1",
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
    }
    bundle["evaluation"] = evaluate_e2e_bundle(bundle, max_preview_bytes=max_preview_bytes)
    return bundle


# ---------------------------------------------------------------------------
# Offline unittest self-test suite
# ---------------------------------------------------------------------------

def _write_synthetic_png(path: Path, width: int, height: int, rgb_base: Tuple[int, int, int], seed: int) -> None:
    buf = bytearray(width * height * 3)
    for y in range(height):
        for x in range(width):
            i = (y * width + x) * 3
            buf[i] = (rgb_base[0] + x * 2 + seed * 11) & 0xFF
            buf[i + 1] = (rgb_base[1] + y * 3 + seed * 17) & 0xFF
            buf[i + 2] = (rgb_base[2] + ((x ^ y) & 63) + seed * 23) & 0xFF
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(_encode_rgb_png(width, height, bytes(buf)))


def _make_sample_68_tuning() -> Dict[str, float]:
    base = {k: float(i + 1) for i, k in enumerate(REQUIRED_V05_BASELINE_KEYS)}
    for i in range(MIN_ORACLE_KEYS - len(REQUIRED_V05_BASELINE_KEYS)):
        base[f"V06_CONST_{i:02d}"] = round(10.0 + i * 1.25, 4)
    return base


def _create_mock_binaries(td: Path, tuning_map: Dict[str, float]) -> Tuple[Path, Path]:
    srv_py = td / "mock_server.py"
    cli_py = td / "mock_client.py"

    srv_py.write_text(
        textwrap.dedent(
            """\
            import argparse, json, pathlib, signal, sys, time
            p = argparse.ArgumentParser()
            p.add_argument("--serve", required=True)
            p.add_argument("--scenario", required=True)
            p.add_argument("--save-dir", required=True)
            p.add_argument("--time-scale", type=float, default=8.0)
            p.add_argument("--seed", type=int, default=1337)
            p.add_argument("--resume-day1", action="store_true")
            p.add_argument("--json", action="store_true")
            args = p.parse_args()
            assert args.scenario == "v06_survival", f"unexpected scenario: {args.scenario}"
            sd = pathlib.Path(args.save_dir)
            sd.mkdir(parents=True, exist_ok=True)
            save_file = sd / "v06_save.odsv"
            if not args.resume_day1:
                save_file.write_bytes(b"ODSV" + (4).to_bytes(4, "little") + b"\\x00" * 32)
            else:
                assert save_file.is_file() and save_file.stat().st_size > 0
            stop = False
            def _h(*_):
                global stop
                stop = True
            signal.signal(signal.SIGTERM, _h)
            signal.signal(signal.SIGINT, _h)
            while not stop:
                time.sleep(0.05)
            print(json.dumps({"ok": True, "resumed": args.resume_day1, "scenario": args.scenario}), flush=True)
            """
        ),
        encoding="utf-8",
    )

    tuning_json = json.dumps(tuning_map)
    cli_py.write_text(
        textwrap.dedent(
            f"""\
            import argparse, json, pathlib, struct, zlib
            PNG_SIG = b"\\x89PNG\\r\\n\\x1a\\n"
            def chunk(t, d):
                return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
            def write_png(path, w, h, rgb, seed):
                stride = w * 3
                raw = bytearray((stride + 1) * h)
                for y in range(h):
                    base = y * (stride + 1) + 1
                    for x in range(w):
                        i = base + x * 3
                        raw[i] = (rgb[0] + x * 2 + seed * 13) & 0xFF
                        raw[i + 1] = (rgb[1] + y * 3 + seed * 19) & 0xFF
                        raw[i + 2] = (rgb[2] + (x ^ y) + seed * 29) & 0xFF
                ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
                idat = zlib.compress(bytes(raw), 6)
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(PNG_SIG + chunk(b"IHDR", ihdr) + chunk(b"IDAT", idat) + chunk(b"IEND", b""))

            p = argparse.ArgumentParser()
            p.add_argument("--play-v06-e2e", action="store_true")
            p.add_argument("--play-v06-reconnect-check", action="store_true")
            p.add_argument("--connect", required=True)
            p.add_argument("--screenshots-dir", required=True)
            p.add_argument("--json", action="store_true")
            args = p.parse_args()
            sdir = pathlib.Path(args.screenshots_dir)
            state = {{
                "hp": 146.0,
                "hunger": 122.5,
                "sanity": 195.0,
                "day": 1,
                "hands": {{"item": 15, "uses": 144}},
                "body": {{"item": 16, "uses": 299}},
                "inventory": [[8, 2], [23, 1], [24, 1]],
                "tech_tier": 1,
                "prototyped_mask": 31,
                "kills": 1,
                "charlie_hits": 0,
                "cookpot": {{"slots": [0, 0, 0, 0], "progress_u8": 0, "result": 0}},
                "structures": ["researchlab", "cookpot"],
            }}
            if args.play_v06_e2e:
                shots = [
                    ("01_spawn_clearing.png", (42, 74, 52), 1),
                    ("02_mine_and_science.png", (74, 84, 108), 2),
                    ("03_armed_combat.png", (112, 62, 54), 3),
                    ("04_spider_slain_loot.png", (84, 56, 98), 4),
                    ("05_cookpot_meatballs.png", (130, 96, 48), 5),
                ]
                for name, col, sd in shots:
                    write_png(sdir / name, 160, 90, col, sd)
                out = {{
                    "ok": True,
                    "charlie_hits": 0,
                    "save_ack_received": True,
                    "world_digest": "a1b2c3d4e5f60718293a4b5c6d7e8f90",
                    "milestones": {{
                        "mined_rock": True,
                        "built_researchlab": True,
                        "spear_crafted": True,
                        "spear_equipped": True,
                        "armorwood_crafted": True,
                        "armorwood_equipped": True,
                        "armor_absorbed_hit": True,
                        "spider_killed": True,
                        "built_cookpot": True,
                        "cooked_meatballs": True,
                        "ate_meatballs": True,
                    }},
                    "final_state": state,
                    "engine_tuning": {tuning_json},
                }}
                print(json.dumps(out))
            elif args.play_v06_reconnect_check:
                write_png(sdir / "06_reconnected_v06.png", 160, 90, (48, 108, 128), 6)
                out = {{
                    "ok": True,
                    "world_digest": "a1b2c3d4e5f60718293a4b5c6d7e8f90",
                    "final_state": state,
                }}
                print(json.dumps(out))
            else:
                raise SystemExit("missing mode flag")
            """
        ),
        encoding="utf-8",
    )
    return srv_py, cli_py


class V06VerifierSelfTests(unittest.TestCase):
    def setUp(self) -> None:
        self._td = tempfile.TemporaryDirectory(prefix="opendst_v06_test_")
        self.td = Path(self._td.name)
        self.tuning = _make_sample_68_tuning()
        self.oracle_path = self.td / "tuning_evaluated.json"
        self.oracle_path.write_text(
            json.dumps({"evaluated_values": self.tuning}),
            encoding="utf-8",
        )

    def tearDown(self) -> None:
        self._td.cleanup()

    def test_oracle_68_key_matcher_pass_and_negatives(self) -> None:
        ok = check_oracle_tuning(self.tuning, self.oracle_path)
        self.assertTrue(ok["ok"])
        self.assertEqual(ok["matched_count"], 68)
        self.assertEqual(ok["status"], "matched")

        # Short count (67 keys) must fail
        short = dict(self.tuning)
        short.pop("V06_CONST_00")
        res_short = check_oracle_tuning(short, self.oracle_path)
        self.assertFalse(res_short["ok"])
        self.assertEqual(res_short["status"], "insufficient_key_count")

        # Mismatched value must fail
        bad_val = dict(self.tuning)
        bad_val["V06_CONST_01"] = 999999.0
        res_bad = check_oracle_tuning(bad_val, self.oracle_path)
        self.assertFalse(res_bad["ok"])
        self.assertEqual(res_bad["status"], "mismatch")
        self.assertEqual(len(res_bad["mismatched"]), 1)

        # Missing key in oracle must fail
        extra = dict(self.tuning)
        extra["UNKNOWN_GHOST_CONST"] = 1.0
        res_extra = check_oracle_tuning(extra, self.oracle_path)
        self.assertFalse(res_extra["ok"])
        self.assertEqual(res_extra["status"], "missing_in_oracle")

        # Non-finite value must fail
        nan_map = dict(self.tuning)
        nan_map["V06_CONST_02"] = float("nan")
        res_nan = check_oracle_tuning(nan_map, self.oracle_path)
        self.assertFalse(res_nan["ok"])
        self.assertEqual(res_nan["status"], "non_finite_values")

        # Missing baseline key (even if >= 68 keys total) must fail
        no_base = {k: v for k, v in self.tuning.items() if k != "WILSON_HEALTH"}
        no_base["EXTRA_ONE"] = 42.0
        oracle_plus = dict(self.tuning)
        oracle_plus["EXTRA_ONE"] = 42.0
        oracle_plus_path = self.td / "oracle_plus.json"
        oracle_plus_path.write_text(json.dumps({"evaluated_values": oracle_plus}), encoding="utf-8")
        res_nb = check_oracle_tuning(no_base, oracle_plus_path)
        self.assertFalse(res_nb["ok"])
        self.assertEqual(res_nb["status"], "missing_baseline_keys")

        # Missing oracle file / missing engine tuning must fail
        self.assertFalse(check_oracle_tuning(self.tuning, self.td / "nope.json")["ok"])
        self.assertFalse(check_oracle_tuning(None, self.oracle_path)["ok"])

    def test_6_frame_png_validator_and_3x2_preview(self) -> None:
        sdir = self.td / "shots"
        colors = [
            (40, 80, 50), (70, 90, 120), (130, 50, 50),
            (90, 55, 110), (140, 100, 45), (45, 110, 130),
        ]
        paths: List[Path] = []
        for idx, (name, col) in enumerate(zip(EXPECTED_SHOTS, colors)):
            p = sdir / name
            _write_synthetic_png(p, 160, 90, col, idx + 1)
            paths.append(p)
            v = validate_png(p)
            self.assertTrue(v["valid"], v)
            self.assertEqual((v["width"], v["height"]), (160, 90))

        # Invalid PNG detection
        bad = sdir / "corrupt.png"
        bad.write_bytes(b"NOT_A_PNG_FILE_AT_ALL_01234567890123456789")
        self.assertFalse(validate_png(bad)["valid"])

        out_prev = self.td / "opendst_v06_preview.png"
        banner = _round_header(7, datetime(2026, 12, 26, 4, 30, tzinfo=timezone.utc))
        self.assertEqual(banner, "Round 7 | 2026-12-26 04:30")
        prev = build_stitched_preview(paths, out_prev, banner, max_bytes=MAX_PREVIEW_BYTES)
        self.assertTrue(prev["ok"], prev)
        self.assertLessEqual(prev["bytes"], MAX_PREVIEW_BYTES)
        self.assertTrue(validate_png(out_prev)["valid"])
        self.assertEqual(prev["watermark"], banner)

        # Tiny byte cap must return ok=False cleanly
        tiny_prev = build_stitched_preview(paths, self.td / "tiny.png", banner, max_bytes=64)
        self.assertFalse(tiny_prev["ok"])

        # Wrong shot count must return ok=False cleanly
        self.assertFalse(build_stitched_preview(paths[:5], self.td / "five.png", banner)["ok"])

    def test_end_to_end_mock_and_regression_negatives(self) -> None:
        srv_py, cli_py = _create_mock_binaries(self.td, self.tuning)
        save_dir = self.td / "save"
        shots_dir = self.td / "shots_live"
        prev_out = self.td / "preview.png"

        bundle = run_live_e2e(
            server_bin=srv_py,
            client_bin=cli_py,
            save_dir=save_dir,
            screenshots_dir=shots_dir,
            preview_out=prev_out,
            oracle_json=self.oracle_path,
            round_num=1,
            time_scale=8.0,
            seed=1337,
            server_warmup_s=0.25,
        )
        ev = bundle["evaluation"]
        self.assertTrue(ev["overall_ok"], json.dumps(ev["checks"]))
        self.assertEqual(ev["verdict"], "PASS")
        self.assertEqual(ev["screenshots_summary"]["distinct_sha256_count"], 6)
        self.assertEqual(bundle["save_check"]["files"][0].get("schema_version"), 4)

        md = render_report_md(bundle, ev, bundle["round_header"])
        self.assertIn("OpenDST v0.6", md)
        self.assertIn("Verdict: **PASS**", md)
        self.assertIn("已测(v0.6子集)", md)
        self.assertIn("未测", md)
        self.assertIn("seasons_and_weather", md)
        self.assertIn("bosses_and_raids", md)
        self.assertIn("oracle_68_tuning_ok", md)

        # Negative 1: digest mismatch must FAIL
        bad_digest = json.loads(json.dumps(bundle))
        bad_digest["reconnect"]["world_digest"] = "00000000000000000000000000000000"
        ev_d = evaluate_e2e_bundle(bad_digest)
        self.assertFalse(ev_d["overall_ok"])
        self.assertFalse(ev_d["checks"]["cold_restart_digest_and_state_parity_ok"])

        # Negative 2: charlie_hits > 0 must FAIL
        bad_ch = json.loads(json.dumps(bundle))
        bad_ch["playthrough"]["charlie_hits"] = 1
        ev_c = evaluate_e2e_bundle(bad_ch)
        self.assertFalse(ev_c["overall_ok"])
        self.assertFalse(ev_c["checks"]["charlie_zero_hits_ok"])

        # Negative 3: missing SaveAck must FAIL
        bad_ack = json.loads(json.dumps(bundle))
        bad_ack["playthrough"]["save_ack_received"] = False
        ev_a = evaluate_e2e_bundle(bad_ack)
        self.assertFalse(ev_a["overall_ok"])
        self.assertFalse(ev_a["checks"]["save_atomic_and_ack_ok"])

        # Negative 4: duplicate screenshot SHA-256 must FAIL
        bad_dup = json.loads(json.dumps(bundle))
        bad_dup["screenshots"][1]["sha256"] = bad_dup["screenshots"][0]["sha256"]
        ev_dup = evaluate_e2e_bundle(bad_dup)
        self.assertFalse(ev_dup["overall_ok"])
        self.assertFalse(ev_dup["checks"]["screenshots_6_valid_distinct_ok"])

        # Negative 5: missing milestone (meatballs not eaten) must FAIL
        bad_ms = json.loads(json.dumps(bundle))
        bad_ms["playthrough"]["milestones"]["ate_meatballs"] = False
        ev_ms = evaluate_e2e_bundle(bad_ms)
        self.assertFalse(ev_ms["overall_ok"])
        self.assertFalse(ev_ms["checks"]["v06_milestones_ok"])
        self.assertFalse(ev_ms["milestones"]["checks"]["cooked_and_ate_meatballs"])

        # Negative 6: preview > 2 MiB must FAIL
        bad_prev = json.loads(json.dumps(bundle))
        bad_prev["preview"]["bytes"] = MAX_PREVIEW_BYTES + 1
        ev_p = evaluate_e2e_bundle(bad_prev)
        self.assertFalse(ev_p["overall_ok"])
        self.assertFalse(ev_p["checks"]["preview_under_2mib_ok"])

        # Negative 7: body armor uses mismatch after reconnect must FAIL
        bad_body = json.loads(json.dumps(bundle))
        bad_body["reconnect"]["final_state"]["body"]["uses"] = 123
        ev_b = evaluate_e2e_bundle(bad_body)
        self.assertFalse(ev_b["overall_ok"])
        self.assertFalse(ev_b["checks"]["cold_restart_digest_and_state_parity_ok"])

        # Negative 7b: missing armor_absorbed_hit milestone must FAIL
        bad_absorb = json.loads(json.dumps(bundle))
        bad_absorb["playthrough"]["milestones"]["armor_absorbed_hit"] = False
        ev_ab = evaluate_e2e_bundle(bad_absorb)
        self.assertFalse(ev_ab["overall_ok"])
        self.assertFalse(ev_ab["checks"]["v06_milestones_ok"])
        self.assertFalse(ev_ab["milestones"]["checks"]["armor_absorbed_hit"])

        # Negative 7c: missing required restart field (tech_tier / cookpot) must FAIL
        bad_missing_req = json.loads(json.dumps(bundle))
        bad_missing_req["reconnect"]["final_state"].pop("tech_tier", None)
        ev_req = evaluate_e2e_bundle(bad_missing_req)
        self.assertFalse(ev_req["overall_ok"])
        self.assertFalse(ev_req["checks"]["cold_restart_digest_and_state_parity_ok"])

        # Negative 8: early server crash surfaces RuntimeError cleanly
        crash_srv = self.td / "crash_server.py"
        crash_srv.write_text("import sys; sys.stderr.write('boom\\n'); sys.exit(2)\n", encoding="utf-8")
        with self.assertRaises(RuntimeError):
            run_live_e2e(
                server_bin=crash_srv,
                client_bin=cli_py,
                save_dir=self.td / "save_crash",
                screenshots_dir=self.td / "shots_crash",
                preview_out=self.td / "prev_crash.png",
                oracle_json=self.oracle_path,
                round_num=1,
                server_warmup_s=0.35,
            )


def run_self_test() -> int:
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(V06VerifierSelfTests)
    runner = unittest.TextTestRunner(verbosity=2)
    result = runner.run(suite)
    return 0 if result.wasSuccessful() else 1


def main(argv: Optional[Sequence[str]] = None) -> int:
    default_repo = Path(__file__).resolve().parent.parent
    parser = argparse.ArgumentParser(description="OpenDST v0.6 Live E2E Verifier")
    parser.add_argument("--repo", type=Path, default=default_repo, help="OpenDST repository root")
    parser.add_argument("--server-bin", type=Path, default=None)
    parser.add_argument("--client-bin", type=Path, default=None)
    parser.add_argument("--save-dir", type=Path, default=None, help="Save directory (defaults to temporary directory)")
    parser.add_argument("--screenshots-dir", type=Path, default=None)
    parser.add_argument("--preview-out", type=Path, default=None)
    parser.add_argument("--oracle-json", type=Path, default=None)
    parser.add_argument("--out-json", type=Path, default=None)
    parser.add_argument("--out-report", type=Path, default=None)
    parser.add_argument("--round", type=int, default=1)
    parser.add_argument("--time-scale", type=float, default=DEFAULT_TIME_SCALE)
    parser.add_argument("--seed", type=int, default=DEFAULT_SEED)
    parser.add_argument("--max-preview-bytes", type=int, default=MAX_PREVIEW_BYTES)
    parser.add_argument("--min-oracle-keys", type=int, default=MIN_ORACLE_KEYS)
    parser.add_argument("--from-json", type=Path, default=None, help="Re-evaluate an existing v06_e2e.json without launching binaries")
    parser.add_argument("--self-test", action="store_true", help="Run offline unittest suite (mock subprocess + negative tests)")
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    repo = args.repo.resolve()
    server_bin = args.server_bin or (repo / "target" / "release" / "opendst-server.exe")
    client_bin = args.client_bin or (repo / "target" / "release" / "opendst-client.exe")
    screenshots_dir = args.screenshots_dir or (repo / "docs" / "screenshots" / "v06")
    preview_out = args.preview_out or (repo / "docs" / "screenshots" / "opendst_v06_preview.png")
    oracle_json = args.oracle_json or (repo / ".cache" / "dst_oracle" / "tuning_evaluated.json")
    out_json = args.out_json or (repo / "docs" / "bench" / "v06_e2e.json")
    out_report = args.out_report or (repo / "docs" / "V06_REPORT.md")

    if args.from_json is not None:
        bundle = json.loads(args.from_json.read_text(encoding="utf-8"))
        header_text = bundle.get("round_header") or _round_header(args.round)
        ev = evaluate_e2e_bundle(bundle, max_preview_bytes=args.max_preview_bytes)
        bundle["evaluation"] = ev
        md = render_report_md(bundle, ev, header_text)
        out_report.parent.mkdir(parents=True, exist_ok=True)
        out_report.write_text(md, encoding="utf-8")
        print(json.dumps({"verdict": ev["verdict"], "checks": ev["checks"], "report": str(out_report)}, indent=2, ensure_ascii=False))
        return 0 if ev["overall_ok"] else 1

    if args.save_dir is None:
        td = tempfile.TemporaryDirectory(prefix="opendst_v06_save_")
        save_dir = Path(td.name)
    else:
        td = None
        save_dir = args.save_dir

    try:
        bundle = run_live_e2e(
            server_bin=server_bin,
            client_bin=client_bin,
            save_dir=save_dir,
            screenshots_dir=screenshots_dir,
            preview_out=preview_out,
            oracle_json=oracle_json,
            round_num=args.round,
            time_scale=args.time_scale,
            seed=args.seed,
            max_preview_bytes=args.max_preview_bytes,
            min_oracle_keys=args.min_oracle_keys,
        )
    except Exception as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1
    finally:
        if td is not None:
            td.cleanup()

    ev = bundle["evaluation"]
    header_text = bundle["round_header"]
    out_json.parent.mkdir(parents=True, exist_ok=True)
    out_json.write_text(json.dumps(bundle, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    out_report.parent.mkdir(parents=True, exist_ok=True)
    out_report.write_text(render_report_md(bundle, ev, header_text), encoding="utf-8")
    print(json.dumps({"verdict": ev["verdict"], "checks": ev["checks"], "json": str(out_json), "report": str(out_report)}, indent=2, ensure_ascii=False))
    return 0 if ev["overall_ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
