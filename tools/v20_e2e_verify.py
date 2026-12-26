#!/usr/bin/env python3
"""OpenDST v2.0 Playable Client Live E2E Verifier.

Python 3.12 stdlib (with Pillow acceleration for crisp labeled 3x2 contact sheets;
falls back cleanly to pure-Python PNG decode/resize/stitch/encode if Pillow is absent).

Orchestrates:
  1. Ephemeral localhost UDP port selection (127.0.0.1:<port1>).
  2. Live opendst-server.exe (--serve 127.0.0.1:<port1> --scenario full_dst
     --allow-scenario-commands --save-dir <tmp> --time-scale 8.0 --seed 1337 --json).
  3. Live opendst-client.exe (--connect 127.0.0.1:<port1> --play-v20-e2e --mute
     --screenshot-dir <dir> --json).
  4. Clean server #1 shutdown, atomic ODSV v9 save verification (no lingering .tmp),
     cold-restart server #2 on a fresh port with --resume-day1 and same --save-dir.
  5. Live opendst-client.exe (--connect 127.0.0.1:<port2> --play-v20-reconnect-check
     --mute --screenshot-dir <dir> --json).
  6. Validates bit-exact ODSV v9 world_digest parity, all v2.0 interactive/audio/visual
     hard gates, 6 valid non-black unique PNG screenshots, and renders a <= 2.0 MiB
     labeled 3x2 contact sheet (docs/screenshots/opendst_v20_preview.png) with timestamp
     & Round header.
  7. Writes structured JSON report (.cache/v20_e2e_report.json or --out).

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
MAX_PREVIEW_BYTES = 2 * 1024 * 1024  # 2.0 MiB
EXPECTED_ODSV_VERSION = 9
DEFAULT_TIME_SCALE = 8.0
DEFAULT_SEED = 1337

EXPECTED_SHOTS: Tuple[str, ...] = (
    "01_main_menu.png",
    "02_character_select.png",
    "03_ingame_ui_icons_skeleton.png",
    "04_mouse_raycast_placement_audio.png",
    "05_colour_cube_weather_pause.png",
    "06_reconnected_v20.png",
)
SHOT_LABELS: Tuple[str, ...] = (
    "01_main_menu",
    "02_character_select",
    "03_ingame_ui_icons_skeleton",
    "04_mouse_raycast_placement_audio",
    "05_colour_cube_weather_pause",
    "06_reconnected_v20",
)

MIN_FSB_BANKS = 100
MIN_VOICES_PLAYED = 1
MIN_STEAM_ICONS = 30
MIN_COLOUR_CUBES = 10
MIN_SKELETON_LAYERS = 10
MIN_WEATHER_PARTICLES = 1
MIN_DEPLOYED_STRUCTURES = 1


def _round_header(round_num: int, now: Optional[datetime] = None) -> str:
    dt = now if now is not None else datetime.now(timezone.utc)
    return f"Round {round_num} | {dt.strftime('%Y-%m-%d %H:%M UTC')}"


def _is_int(val: Any) -> bool:
    return isinstance(val, int) and not isinstance(val, bool)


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


def _pick_metric(doc: Dict[str, Any], key: str) -> Any:
    if key in doc and doc[key] is not None:
        return doc[key]
    for container in ("final_state", "state", "telemetry", "summary", "metrics", "snapshot"):
        sub = doc.get(container)
        if isinstance(sub, dict) and key in sub and sub[key] is not None:
            return sub[key]
    return None


def _milestones_ok(val: Any) -> bool:
    if isinstance(val, bool):
        return val
    if _is_int(val):
        return int(val) >= 1
    if isinstance(val, list):
        return len(val) >= 1 and all(bool(x) for x in val)
    if isinstance(val, dict):
        return len(val) >= 1 and all(bool(v) for v in val.values())
    return False


# ---------------------------------------------------------------------------
# PNG validation (including non-black check) & 3x2 contact sheet stitching
# ---------------------------------------------------------------------------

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
            w, h, bit_depth, color_type, _, _, _ = struct.unpack(">IIBBBBB", cdata)
        elif ctype == b"IDAT":
            idat_parts.append(cdata)
        elif ctype == b"IEND":
            break
        off += 12 + length
    if bit_depth != 8 or color_type not in (2, 6):
        raise ValueError(f"Unsupported PNG format (depth={bit_depth}, type={color_type}) in {path}")
    bpp = 3 if color_type == 2 else 4
    stride = w * bpp
    raw = zlib.decompress(b"".join(idat_parts))
    recon = bytearray(h * stride)
    src_off = 0
    for y in range(h):
        ftype = raw[src_off]
        src_off += 1
        row_start = y * stride
        prev_start = (y - 1) * stride
        for x in range(stride):
            v = raw[src_off + x]
            a = recon[row_start + x - bpp] if x >= bpp else 0
            b = recon[prev_start + x] if y > 0 else 0
            c = recon[prev_start + x - bpp] if (y > 0 and x >= bpp) else 0
            if ftype == 0:
                recon[row_start + x] = v
            elif ftype == 1:
                recon[row_start + x] = (v + a) & 0xFF
            elif ftype == 2:
                recon[row_start + x] = (v + b) & 0xFF
            elif ftype == 3:
                recon[row_start + x] = (v + ((a + b) >> 1)) & 0xFF
            elif ftype == 4:
                recon[row_start + x] = (v + _paeth(a, b, c)) & 0xFF
            else:
                raise ValueError(f"Unknown PNG filter {ftype} in {path}")
        src_off += stride
    if bpp == 3:
        return w, h, bytes(recon)
    rgb = bytearray(w * h * 3)
    di = 0
    for si in range(0, len(recon), 4):
        rgb[di] = recon[si]
        rgb[di + 1] = recon[si + 1]
        rgb[di + 2] = recon[si + 2]
        di += 3
    return w, h, bytes(rgb)


def _resize_rgb_nn(rgb: bytes, sw: int, sh: int, dw: int, dh: int) -> bytes:
    out = bytearray(dw * dh * 3)
    for dy in range(dh):
        sy = min(sh - 1, (dy * sh) // dh)
        for dx in range(dw):
            sx = min(sw - 1, (dx * sw) // dw)
            si = (sy * sw + sx) * 3
            di = (dy * dw + dx) * 3
            out[di : di + 3] = rgb[si : si + 3]
    return bytes(out)


def _analyze_luma(path: Path) -> Dict[str, Any]:
    if HAS_PIL:
        with Image.open(path) as im:
            rgb = im.convert("RGB")
            # Downsample for fast, deterministic luminance metrics.
            small = rgb.resize((64, 36), Image.Resampling.BILINEAR)
            pixels = list(small.getdata())
    else:
        w, h, buf = _decode_png_rgb(path)
        step_x = max(1, w // 64)
        step_y = max(1, h // 36)
        pixels = []
        for y in range(0, h, step_y):
            row = y * w * 3
            for x in range(0, w, step_x):
                i = row + x * 3
                pixels.append((buf[i], buf[i + 1], buf[i + 2]))
    if not pixels:
        return {"mean_luma": 0.0, "max_channel": 0, "nonzero_ratio": 0.0, "is_black": True}
    total_luma = 0.0
    max_ch = 0
    nonzero = 0
    for r, g, b in pixels:
        luma = 0.2126 * r + 0.7152 * g + 0.0722 * b
        total_luma += luma
        hi = max(r, g, b)
        if hi > max_ch:
            max_ch = hi
        if hi > 4:
            nonzero += 1
    mean_luma = total_luma / len(pixels)
    nonzero_ratio = nonzero / len(pixels)
    is_black = (mean_luma < 1.0) or (max_ch < 8) or (nonzero_ratio < 0.01)
    return {
        "mean_luma": round(mean_luma, 3),
        "max_channel": max_ch,
        "nonzero_ratio": round(nonzero_ratio, 4),
        "is_black": is_black,
    }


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
    try:
        luma = _analyze_luma(path)
    except Exception as exc:
        return {
            "path": str(path),
            "name": path.name,
            "valid": False,
            "bytes": size,
            "width": width,
            "height": height,
            "error": f"decode_failed: {exc}",
        }
    return {
        "path": str(path),
        "name": path.name,
        "valid": True,
        "bytes": size,
        "width": width,
        "height": height,
        "sha256": hashlib.sha256(data).hexdigest(),
        **luma,
    }


def _stitch_with_pillow(
    shot_paths: Sequence[Path],
    out_path: Path,
    header_text: str,
    title: str,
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
        canvas = None
        for tw, th in tile_candidates:
            pad = 10
            banner_h = 44
            lbl_h = 22
            cw = pad + cols * (tw + pad)
            ch = banner_h + pad + rows * (lbl_h + th + pad)
            canvas = Image.new("RGB", (cw, ch), (18, 22, 28))
            draw = ImageDraw.Draw(canvas)
            draw.rectangle([0, 0, cw, banner_h], fill=(28, 36, 48))
            draw.text((16, 12), f"{header_text}  |  {title}", fill=(235, 240, 248), font=font_hdr)
            for idx, im in enumerate(imgs):
                r, c = divmod(idx, cols)
                x0 = pad + c * (tw + pad)
                y0 = banner_h + pad + r * (lbl_h + th + pad)
                lbl = SHOT_LABELS[idx] if idx < len(SHOT_LABELS) else shot_paths[idx].stem
                draw.rectangle([x0, y0, x0 + tw, y0 + lbl_h], fill=(12, 16, 22))
                draw.text((x0 + 8, y0 + 4), lbl, fill=(190, 220, 255), font=font_lbl)
                resized = im.resize((tw, th), Image.Resampling.LANCZOS)
                canvas.paste(resized, (x0, y0 + lbl_h))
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
        assert canvas is not None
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
            buf[i], buf[i + 1], buf[i + 2] = 18, 22, 28
        for y in range(banner_h):
            off = y * cw * 3
            for x in range(cw):
                idx = off + x * 3
                buf[idx], buf[idx + 1], buf[idx + 2] = 32, 44, 60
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
        return _stitch_with_pillow(
            shot_paths, out_path, header_text, "OpenDST v2.0 Playable Client E2E", max_bytes
        )
    return _stitch_pure_python(shot_paths, out_path, header_text, max_bytes)


# ---------------------------------------------------------------------------
# ODSV v9 save inspection, digest parity & v2.0 hard-gate checks
# ---------------------------------------------------------------------------

def inspect_save_dir(save_dir: Path, expected_schema: int = EXPECTED_ODSV_VERSION) -> Dict[str, Any]:
    if not save_dir.is_dir():
        return {"ok": False, "error": "save_dir_missing", "files": [], "tmp_files": []}
    files = sorted(p for p in save_dir.iterdir() if p.is_file())
    tmp_files = [p.name for p in files if p.name.endswith(".tmp")]
    data_files = [p for p in files if not p.name.endswith(".tmp")]
    odsv_files: List[Dict[str, Any]] = []
    for p in data_files:
        head = p.read_bytes()[:8]
        is_odsv = len(head) >= 8 and head[:4] == b"ODSV"
        ver = struct.unpack("<I", head[4:8])[0] if is_odsv else None
        odsv_files.append({
            "name": p.name,
            "bytes": p.stat().st_size,
            "is_odsv": is_odsv,
            "schema_version": ver,
        })
    has_valid_odsv_v9 = any(
        f["is_odsv"] and f["schema_version"] == expected_schema and f["bytes"] > 8 for f in odsv_files
    )
    ok = (not tmp_files) and bool(data_files) and has_valid_odsv_v9
    return {
        "ok": ok,
        "expected_schema": expected_schema,
        "files": odsv_files,
        "tmp_files": tmp_files,
        "has_valid_odsv": has_valid_odsv_v9,
    }


def compare_restart_digest(play_doc: Dict[str, Any], reconn_doc: Dict[str, Any]) -> Dict[str, Any]:
    d1 = _pick_metric(play_doc, "world_digest")
    d2 = _pick_metric(reconn_doc, "world_digest")
    ok = bool(d1) and bool(d2) and str(d1) == str(d2)
    return {
        "ok": ok,
        "world_digest_before": d1,
        "world_digest_after": d2,
    }


def check_v20_gates(play_doc: Dict[str, Any]) -> Dict[str, Any]:
    fsb_banks = _pick_metric(play_doc, "fsb_banks_indexed")
    voices = _pick_metric(play_doc, "voices_played")
    icons = _pick_metric(play_doc, "steam_icons_resolved")
    cubes = _pick_metric(play_doc, "colour_cubes_loaded")
    skel_layers = _pick_metric(play_doc, "skeleton_layers_rendered")
    weather = _pick_metric(play_doc, "weather_particles_emitted")
    deployed = _pick_metric(play_doc, "deployed_structures_count")
    menus = _pick_metric(play_doc, "menu_screens_verified")
    milestones = _pick_metric(play_doc, "milestones_passed")

    checks = {
        "fsb_banks_indexed_ge_100": _is_int(fsb_banks) and fsb_banks >= MIN_FSB_BANKS,
        "voices_played_ge_1": _is_int(voices) and voices >= MIN_VOICES_PLAYED,
        "steam_icons_resolved_ge_30": _is_int(icons) and icons >= MIN_STEAM_ICONS,
        "colour_cubes_loaded_ge_10": _is_int(cubes) and cubes >= MIN_COLOUR_CUBES,
        "skeleton_layers_rendered_ge_10": _is_int(skel_layers) and skel_layers >= MIN_SKELETON_LAYERS,
        "weather_particles_emitted_ge_1": _is_int(weather) and weather >= MIN_WEATHER_PARTICLES,
        "deployed_structures_count_ge_1": _is_int(deployed) and deployed >= MIN_DEPLOYED_STRUCTURES,
        "menu_screens_verified": menus is True,
        "milestones_passed": _milestones_ok(milestones),
    }
    return {
        "ok": all(checks.values()),
        "checks": checks,
        "observed": {
            "fsb_banks_indexed": fsb_banks,
            "voices_played": voices,
            "steam_icons_resolved": icons,
            "colour_cubes_loaded": cubes,
            "skeleton_layers_rendered": skel_layers,
            "weather_particles_emitted": weather,
            "deployed_structures_count": deployed,
            "menu_screens_verified": menus,
            "milestones_passed": milestones,
        },
    }


def evaluate_e2e_bundle(bundle: Dict[str, Any], max_preview_bytes: int = MAX_PREVIEW_BYTES) -> Dict[str, Any]:
    play_doc = bundle.get("playthrough") or {}
    reconn_doc = bundle.get("reconnect") or {}
    save_check = bundle.get("save_check") or {}
    shots = bundle.get("screenshots") or []
    preview = bundle.get("preview") or {}

    digest_cmp = compare_restart_digest(play_doc, reconn_doc)
    v20_gates = check_v20_gates(play_doc)
    unique_hashes = {s.get("sha256") for s in shots if s.get("valid") and s.get("sha256")}
    shots_ok = (
        len(shots) == 6
        and all(bool(s.get("valid")) and (not bool(s.get("is_black", True))) for s in shots)
        and len(unique_hashes) == 6
    )
    preview_ok = (
        bool(preview.get("ok"))
        and _is_int(preview.get("bytes"))
        and 0 < int(preview["bytes"]) <= max_preview_bytes
    )

    gate_map = {
        "play_client_ok": bool(play_doc.get("ok")) and play_doc.get("exit_code", 0) == 0,
        "reconnect_client_ok": bool(reconn_doc.get("ok")) and reconn_doc.get("exit_code", 0) == 0,
        "save_odsv_v9_ok": bool(save_check.get("ok")),
        "world_digest_parity": digest_cmp["ok"],
        **v20_gates["checks"],
        "screenshots_6_valid_non_black_unique": shots_ok,
        "preview_under_2mib": preview_ok,
    }
    failed = [k for k, v in gate_map.items() if not v]
    return {
        "ok": len(failed) == 0,
        "gates": gate_map,
        "failed_gates": failed,
        "digest_parity": digest_cmp,
        "v20_observed": v20_gates["observed"],
        "preview_bytes": preview.get("bytes", 0),
        "unique_screenshot_hashes": len(unique_hashes),
    }


def run_live_e2e(
    server_bin: Path,
    client_bin: Path,
    save_dir: Path,
    screenshots_dir: Path,
    preview_out: Path,
    round_num: int,
    time_scale: float = DEFAULT_TIME_SCALE,
    seed: int = DEFAULT_SEED,
    max_preview_bytes: int = MAX_PREVIEW_BYTES,
    client_timeout: float = 240.0,
    server_warmup_s: float = 0.6,
    client_shot_flag: str = "--screenshot-dir",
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
            "--scenario", "full_dst",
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
            "--connect", addr1,
            "--play-v20-e2e",
            "--mute",
            client_shot_flag, str(screenshots_dir),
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

    save_check = inspect_save_dir(save_dir, expected_schema=EXPECTED_ODSV_VERSION)

    port2 = pick_free_udp_port()
    while port2 == port1:
        port2 = pick_free_udp_port()
    addr2 = f"127.0.0.1:{port2}"
    srv2_cmd = _cmd_for_bin(
        server_bin,
        [
            "--serve", addr2,
            "--scenario", "full_dst",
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
            "--connect", addr2,
            "--play-v20-reconnect-check",
            "--mute",
            client_shot_flag, str(screenshots_dir),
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

    bundle: Dict[str, Any] = {
        "schema": "opendst_v20_e2e_v1",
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
    }
    bundle["evaluation"] = evaluate_e2e_bundle(bundle, max_preview_bytes=max_preview_bytes)
    return bundle


# ---------------------------------------------------------------------------
# Offline self-tests (mock server/client + negative gate coverage)
# ---------------------------------------------------------------------------

def _write_synthetic_png(path: Path, color: Tuple[int, int, int], width: int = 160, height: int = 90) -> None:
    rgb = bytearray(width * height * 3)
    for y in range(height):
        for x in range(width):
            i = (y * width + x) * 3
            rgb[i] = (color[0] + (x % 37)) & 0xFF
            rgb[i + 1] = (color[1] + (y % 29)) & 0xFF
            rgb[i + 2] = (color[2] + ((x + y) % 19)) & 0xFF
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(_encode_rgb_png(width, height, bytes(rgb)))


class V20VerifierSelfTests(unittest.TestCase):
    def test_mock_full_v20_e2e_passes_and_rejects_black_and_digest_mismatch(self) -> None:
        with tempfile.TemporaryDirectory(prefix="opendst_v20_selftest_") as td:
            root = Path(td)
            mock_srv = root / "mock_server.py"
            mock_cli = root / "mock_client.py"
            save_dir = root / "save"
            shot_dir = root / "shots"
            preview_out = root / "preview.png"

            mock_srv.write_text(
                "import argparse, json, pathlib, signal, struct, sys, time\n"
                "p = argparse.ArgumentParser()\n"
                "p.add_argument('--serve'); p.add_argument('--scenario')\n"
                "p.add_argument('--allow-scenario-commands', action='store_true')\n"
                "p.add_argument('--save-dir'); p.add_argument('--resume-day1', action='store_true')\n"
                "p.add_argument('--time-scale', type=float); p.add_argument('--seed', type=int)\n"
                "p.add_argument('--json', action='store_true')\n"
                "a = p.parse_args()\n"
                "sd = pathlib.Path(a.save_dir); sd.mkdir(parents=True, exist_ok=True)\n"
                "if not a.resume_day1:\n"
                "    (sd / 'world.odsv').write_bytes(b'ODSV' + struct.pack('<I', 9) + b'mockstatev9')\n"
                "signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))\n"
                "print(json.dumps({'ok': True, 'scenario': a.scenario, 'resumed': a.resume_day1}), flush=True)\n"
                "while True: time.sleep(0.05)\n",
                encoding="utf-8",
            )
            mock_cli.write_text(
                "import argparse, json, pathlib, struct, zlib\n"
                "def wpng(path, r, g, b):\n"
                "    w, h = 64, 36\n"
                "    raw = bytearray()\n"
                "    for y in range(h):\n"
                "        raw.append(0)\n"
                "        for x in range(w):\n"
                "            raw.extend([(r + x) & 255, (g + y) & 255, (b + x + y) & 255])\n"
                "    def ch(t, d): return struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t+d)&0xFFFFFFFF)\n"
                "    data = b'\\x89PNG\\r\\n\\x1a\\n' + ch(b'IHDR', struct.pack('>IIBBBBB', w, h, 8, 2, 0, 0, 0)) + ch(b'IDAT', zlib.compress(bytes(raw))) + ch(b'IEND', b'')\n"
                "    path.write_bytes(data)\n"
                "p = argparse.ArgumentParser()\n"
                "p.add_argument('--connect'); p.add_argument('--play-v20-e2e', action='store_true')\n"
                "p.add_argument('--play-v20-reconnect-check', action='store_true')\n"
                "p.add_argument('--mute', action='store_true'); p.add_argument('--screenshot-dir')\n"
                "p.add_argument('--json', action='store_true')\n"
                "a = p.parse_args()\n"
                "d = pathlib.Path(a.screenshot_dir); d.mkdir(parents=True, exist_ok=True)\n"
                "if a.play_v20_e2e:\n"
                "    for i, (n, c) in enumerate([('01_main_menu.png',(40,60,120)),('02_character_select.png',(120,60,40)),('03_ingame_ui_icons_skeleton.png',(40,140,80)),('04_mouse_raycast_placement_audio.png',(140,120,40)),('05_colour_cube_weather_pause.png',(80,40,140))]):\n"
                "        wpng(d / n, *c)\n"
                "    print(json.dumps({'ok': True, 'world_digest': 'deadbeef01', 'fsb_banks_indexed': 142, 'voices_played': 4, 'steam_icons_resolved': 48, 'colour_cubes_loaded': 16, 'skeleton_layers_rendered': 22, 'weather_particles_emitted': 15, 'deployed_structures_count': 2, 'menu_screens_verified': True, 'milestones_passed': True}))\n"
                "else:\n"
                "    wpng(d / '06_reconnected_v20.png', 60, 160, 160)\n"
                "    print(json.dumps({'ok': True, 'world_digest': 'deadbeef01'}))\n",
                encoding="utf-8",
            )

            bundle = run_live_e2e(
                mock_srv, mock_cli, save_dir, shot_dir, preview_out, round_num=1, server_warmup_s=0.25
            )
            self.assertTrue(bundle["evaluation"]["ok"], f"expected PASS: {bundle['evaluation']}")
            self.assertTrue(preview_out.is_file())
            self.assertLessEqual(preview_out.stat().st_size, MAX_PREVIEW_BYTES)

            # Black screenshot must fail validation & gate.
            black_png = root / "black.png"
            black_rgb = bytes(64 * 36 * 3)
            black_png.write_bytes(_encode_rgb_png(64, 36, black_rgb))
            info = validate_png(black_png)
            self.assertTrue(info["valid"])
            self.assertTrue(info["is_black"])

            # Digest mismatch must fail gate.
            bad_bundle = json.loads(json.dumps(bundle))
            bad_bundle["reconnect"]["world_digest"] = "0000000000"
            bad_eval = evaluate_e2e_bundle(bad_bundle)
            self.assertFalse(bad_eval["ok"])
            self.assertIn("world_digest_parity", bad_eval["failed_gates"])


def run_self_test() -> int:
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(V20VerifierSelfTests)
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    return 0 if result.wasSuccessful() else 1


def main(argv: Optional[Sequence[str]] = None) -> int:
    default_root = Path(__file__).resolve().parent.parent
    parser = argparse.ArgumentParser(description="OpenDST v2.0 live E2E verifier")
    parser.add_argument("--self-test", action="store_true", help="Run offline mock E2E self-tests")
    parser.add_argument("--repo", type=Path, default=default_root, help="OpenDST repository root")
    parser.add_argument("--server-bin", type=Path, default=None)
    parser.add_argument("--client-bin", type=Path, default=None)
    parser.add_argument("--save-dir", type=Path, default=None)
    parser.add_argument("--screenshot-dir", "--screenshots-dir", dest="screenshot_dir", type=Path, default=None)
    parser.add_argument("--preview-out", type=Path, default=None)
    parser.add_argument("--out", "--json-out", dest="json_out", type=Path, default=None)
    parser.add_argument("--round", type=int, default=1)
    parser.add_argument("--time-scale", type=float, default=DEFAULT_TIME_SCALE)
    parser.add_argument("--seed", type=int, default=DEFAULT_SEED)
    parser.add_argument("--client-shot-flag", type=str, default="--screenshot-dir")
    parser.add_argument("--client-timeout", type=float, default=240.0)
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    repo_root = args.repo.resolve()
    server_bin = args.server_bin or (repo_root / "target" / "release" / "opendst-server.exe")
    client_bin = args.client_bin or (repo_root / "target" / "release" / "opendst-client.exe")
    screenshot_dir = args.screenshot_dir or (repo_root / "docs" / "screenshots" / "v20_raw")
    preview_out = args.preview_out or (repo_root / "docs" / "screenshots" / "opendst_v20_preview.png")
    json_out = args.json_out or (repo_root / ".cache" / "v20_e2e_report.json")

    if args.save_dir is None:
        with tempfile.TemporaryDirectory(prefix="opendst_v20_save_") as td:
            bundle = run_live_e2e(
                server_bin,
                client_bin,
                Path(td),
                screenshot_dir,
                preview_out,
                args.round,
                args.time_scale,
                args.seed,
                client_timeout=args.client_timeout,
                client_shot_flag=args.client_shot_flag,
            )
    else:
        bundle = run_live_e2e(
            server_bin,
            client_bin,
            args.save_dir,
            screenshot_dir,
            preview_out,
            args.round,
            args.time_scale,
            args.seed,
            client_timeout=args.client_timeout,
            client_shot_flag=args.client_shot_flag,
        )

    json_out.parent.mkdir(parents=True, exist_ok=True)
    json_out.write_text(json.dumps(bundle, indent=2, ensure_ascii=False), encoding="utf-8")
    print(json.dumps(bundle["evaluation"], indent=2))
    return 0 if bundle["evaluation"]["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
