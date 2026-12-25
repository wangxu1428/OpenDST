#!/usr/bin/env python3
"""OpenDST v0.5 Live Day-1 Survival E2E Playthrough Verifier.

Python 3.12 stdlib (with optional Pillow acceleration for high-contrast contact-sheet
labels and resizing; falls back cleanly to pure-Python PNG decode/resize/stitch/encode).

Orchestrates:
  1. Ephemeral free localhost UDP port selection (127.0.0.1:<port>).
  2. Live opendst-server.exe (--serve ... --scenario day1_survival --save-dir <dir>
     --time-scale 15 --seed 1337 --json).
  3. Live opendst-client.exe (--play-day1-e2e --connect ... --screenshots-dir <dir> --json):
     01_spawn.png -> gather -> craft/equip Axe (02_axe_crafted.png) -> chop Evergreen &
     pickup logs -> craft/light Campfire (03_tree_chopped.png) -> Night inside campfire light
     (04_night_campfire.png, charlie_hits == 0, in_light == true) -> RequestSave / SaveAck.
  4. Clean server #1 stop, non-empty atomic save verification, cold-start server #2 on a
     fresh port with --resume-day1 and same --save-dir, live opendst-client.exe
     --play-day1-reconnect-check -> 05_reconnected.png, asserting bit-exact world digest
     and preserved HP/Hunger/Sanity/Day/Hands/Inventory/Campfire state.
  5. PNG header & 5 distinct SHA-256 hash checks + <= 2 MiB watermarked 5-panel contact
     sheet (docs/screenshots/opendst_v05_preview.png).
  6. Oracle TUNING parity check against .cache/dst_oracle/tuning_evaluated.json (if present)
     and honest parity ledger marking ONLY verified Day-1 sub-rules as `已测(Day-1子集)`
     and unimplemented subsystems as `未测`.
  7. Emits docs/bench/v05_e2e.json and docs/V05_REPORT.md with `Round N | YYYY-MM-DD HH:MM`.

License: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import textwrap
import time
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
EXPECTED_SHOTS: Tuple[str, ...] = (
    "01_spawn.png",
    "02_axe_crafted.png",
    "03_tree_chopped.png",
    "04_night_campfire.png",
    "05_reconnected.png",
)
SHOT_LABELS: Tuple[str, ...] = (
    "01_spawn",
    "02_axe_crafted",
    "03_tree_chopped",
    "04_night_campfire",
    "05_reconnected",
)

UNIMPLEMENTED_SUBSYSTEMS: Tuple[Tuple[str, str], ...] = (
    ("combat_and_health", "Attack periods, weapons, armor, enemies, boss fights"),
    ("farming_and_cooking", "Crockpot recipes, farm plots, moisture/nutrients"),
    ("seasons_and_weather", "Autumn/Winter/Spring/Summer lengths, rain, temperature"),
    ("bosses_and_raids", "Seasonal bosses, hound waves, phase attacks"),
    ("caves_and_shards", "Live cave gameplay & multi-shard player migration"),
    ("ai_and_stategraphs", "Mob brains, pathfinding, full creature stategraphs"),
    ("worldgen_full", "Full vanilla task/room/setpiece/river/ocean worldgen"),
    ("tech_trees_and_skins", "Science/Alchemy prototyping, Blueprint/skins"),
)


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


def validate_png(path: Path) -> Dict[str, Any]:
    info: Dict[str, Any] = {
        "path": str(path),
        "exists": path.is_file(),
        "valid": False,
        "bytes": 0,
        "width": 0,
        "height": 0,
        "sha256": None,
        "error": None,
    }
    if not path.is_file():
        info["error"] = "missing_file"
        return info
    data = path.read_bytes()
    info["bytes"] = len(data)
    info["sha256"] = hashlib.sha256(data).hexdigest()
    if len(data) < 33 or data[:8] != PNG_SIG:
        info["error"] = "invalid_png_signature"
        return info
    ihdr_len = struct.unpack(">I", data[8:12])[0]
    ihdr_type = data[12:16]
    if ihdr_type != b"IHDR" or ihdr_len != 13:
        info["error"] = "invalid_ihdr_chunk"
        return info
    width, height = struct.unpack(">II", data[16:24])
    if width <= 0 or height <= 0:
        info["error"] = "invalid_dimensions"
        return info
    info["width"] = int(width)
    info["height"] = int(height)
    info["valid"] = True
    return info


# ---------------------------------------------------------------------------
# Pure-Python PNG fallback (for environments without Pillow)
# ---------------------------------------------------------------------------

def _png_chunk(tag: bytes, payload: bytes) -> bytes:
    crc = zlib.crc32(tag + payload) & 0xFFFFFFFF
    return struct.pack(">I", len(payload)) + tag + payload + struct.pack(">I", crc)


def _encode_rgb_png(width: int, height: int, rgb: bytes) -> bytes:
    stride = width * 3
    rows = bytearray()
    for y in range(height):
        rows.append(0)
        start = y * stride
        rows.extend(rgb[start : start + stride])
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    idat = zlib.compress(bytes(rows), level=6)
    return PNG_SIG + _png_chunk(b"IHDR", ihdr) + _png_chunk(b"IDAT", idat) + _png_chunk(b"IEND", b"")


def _decode_png_rgb(path: Path) -> Tuple[int, int, bytes]:
    data = path.read_bytes()
    if data[:8] != PNG_SIG:
        raise ValueError(f"Invalid PNG signature: {path}")
    pos = 8
    width = height = bit_depth = color_type = 0
    idat_parts: List[bytes] = []
    while pos + 8 <= len(data):
        length = struct.unpack(">I", data[pos : pos + 4])[0]
        ctype = data[pos + 4 : pos + 8]
        payload = data[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if ctype == b"IHDR":
            width, height, bit_depth, color_type, comp, flt, interlace = struct.unpack(">IIBBBBB", payload)
            if bit_depth != 8 or comp != 0 or flt != 0 or interlace != 0:
                raise ValueError("Unsupported PNG format in pure-Python fallback")
            if color_type not in (2, 6):
                raise ValueError(f"Unsupported PNG color_type={color_type} in pure-Python fallback")
        elif ctype == b"IDAT":
            idat_parts.append(payload)
        elif ctype == b"IEND":
            break
    bpp = 3 if color_type == 2 else 4
    raw = zlib.decompress(b"".join(idat_parts))
    stride = width * bpp
    recon = bytearray(height * stride)
    idx = 0

    def _paeth(a: int, b: int, c: int) -> int:
        p = a + b - c
        pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
        if pa <= pb and pa <= pc:
            return a
        if pb <= pc:
            return b
        return c

    for y in range(height):
        ft = raw[idx]
        idx += 1
        row_off = y * stride
        prev_off = (y - 1) * stride
        for x in range(stride):
            v = raw[idx]
            idx += 1
            a = recon[row_off + x - bpp] if x >= bpp else 0
            b = recon[prev_off + x] if y > 0 else 0
            c = recon[prev_off + x - bpp] if (y > 0 and x >= bpp) else 0
            if ft == 0:
                out_v = v
            elif ft == 1:
                out_v = (v + a) & 0xFF
            elif ft == 2:
                out_v = (v + b) & 0xFF
            elif ft == 3:
                out_v = (v + ((a + b) >> 1)) & 0xFF
            elif ft == 4:
                out_v = (v + _paeth(a, b, c)) & 0xFF
            else:
                raise ValueError(f"Unsupported PNG filter={ft}")
            recon[row_off + x] = out_v

    if bpp == 3:
        return width, height, bytes(recon)
    rgb = bytearray(width * height * 3)
    di = 0
    for i in range(0, len(recon), 4):
        rgb[di : di + 3] = recon[i : i + 3]
        di += 3
    return width, height, bytes(rgb)


def _resize_rgb_nn(w: int, h: int, rgb: bytes, nw: int, nh: int) -> bytes:
    out = bytearray(nw * nh * 3)
    for y in range(nh):
        sy = min(h - 1, (y * h) // nh)
        for x in range(nw):
            sx = min(w - 1, (x * w) // nw)
            si = (sy * w + sx) * 3
            di = (y * nw + x) * 3
            out[di : di + 3] = rgb[si : si + 3]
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
            draw.text((pad, 9), f"OpenDST v0.5 Day-1 E2E  |  {header_text}", fill=(235, 240, 250), font=font_hdr)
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
            # Summary cell in bottom-right slot (6th slot)
            sx = pad + 2 * (tw + pad)
            sy = hdr_h + pad + (th + lbl_h + pad)
            draw.rectangle([sx, sy, sx + tw, sy + th + lbl_h], fill=(26, 29, 36), outline=(78, 86, 108), width=1)
            draw.text((sx + 16, sy + 20), "OpenDST v0.5", fill=(140, 215, 165), font=font_hdr)
            draw.text((sx + 16, sy + 44), header_text, fill=(220, 225, 235), font=font_lbl)
            draw.text((sx + 16, sy + 68), "Live UDP Server + Vulkan Client", fill=(180, 190, 205), font=font_lbl)
            draw.text((sx + 16, sy + 88), "5 Distinct Frames Verified", fill=(180, 190, 205), font=font_lbl)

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
        th = max(90, int(round(scale_w * (decoded[0][1] / max(1, decoded[0][0])))))
        pad = 8
        hdr_h = 20
        cols, rows = 3, 2
        cw = cols * tw + (cols + 1) * pad
        ch = hdr_h + rows * (th + pad) + pad
        canvas = bytearray([22, 24, 30] * (cw * ch))
        # Subtle top header bar color
        for y in range(hdr_h):
            off = y * cw * 3
            canvas[off : off + cw * 3] = bytes([38, 44, 58]) * cw
        for idx, (sw, sh, rgb) in enumerate(decoded):
            resized = _resize_rgb_nn(sw, sh, rgb, tw, th)
            r = idx // cols
            c = idx % cols
            ox = pad + c * (tw + pad)
            oy = hdr_h + pad + r * (th + pad)
            for y in range(th):
                src_i = y * tw * 3
                dst_i = ((oy + y) * cw + ox) * 3
                canvas[dst_i : dst_i + tw * 3] = resized[src_i : src_i + tw * 3]
        png_bytes = _encode_rgb_png(cw, ch, bytes(canvas))
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_bytes(png_bytes)
        last_size = len(png_bytes)
        if last_size <= max_bytes:
            return {
                "ok": True,
                "method": "pure_python_grid_3x2",
                "path": str(out_path),
                "width": cw,
                "height": ch,
                "bytes": last_size,
                "max_bytes": max_bytes,
                "watermark": header_text,
                "sha256": hashlib.sha256(png_bytes).hexdigest(),
            }
    return {
        "ok": False,
        "method": "pure_python_grid_3x2",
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
) -> Dict[str, Any]:
    if len(paths) != 5:
        return {"ok": False, "path": str(out_path), "error": f"expected_5_shots_got_{len(paths)}"}
    try:
        if HAS_PIL:
            return _stitch_with_pillow(paths, SHOT_LABELS, out_path, header_text, max_bytes)
        return _stitch_pure_python(paths, out_path, header_text, max_bytes)
    except Exception as exc:
        return {"ok": False, "path": str(out_path), "error": str(exc)}


# ---------------------------------------------------------------------------
# Save-file, state-parity & oracle-tuning checks
# ---------------------------------------------------------------------------

def inspect_save_dir(save_dir: Path) -> Dict[str, Any]:
    if not save_dir.is_dir():
        return {"ok": False, "save_dir": str(save_dir), "files": [], "error": "save_dir_missing"}
    files: List[Dict[str, Any]] = []
    for p in sorted(save_dir.rglob("*")):
        if not p.is_file():
            continue
        is_tmp = p.name.endswith(".tmp") or p.name.endswith(".part")
        files.append({
            "rel": str(p.relative_to(save_dir)),
            "bytes": p.stat().st_size,
            "is_tmp": is_tmp,
            "sha256": _sha256_file(p),
        })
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
    if not isinstance(st, dict):
        return {}
    return st


def compare_restart_state(pre_doc: Dict[str, Any], post_doc: Dict[str, Any]) -> Dict[str, Any]:
    pre_digest = pre_doc.get("world_digest") or pre_doc.get("save_ack_digest")
    post_digest = post_doc.get("world_digest")
    digest_ok = bool(pre_digest) and bool(post_digest) and pre_digest == post_digest

    pre_st = _extract_state(pre_doc)
    post_st = _extract_state(post_doc)

    # Normalize health/hp alias
    def _get(d: Dict[str, Any], *keys: str) -> Any:
        for k in keys:
            if k in d:
                return d[k]
        return None

    checks: List[Dict[str, Any]] = []

    def _cmp_field(label: str, pre_val: Any, post_val: Any, tol: float = 1e-4) -> None:
        if pre_val is None or post_val is None:
            checks.append({"field": label, "ok": False, "pre": pre_val, "post": post_val, "reason": "missing"})
            return
        if _is_finite_number(pre_val) and _is_finite_number(post_val):
            ok = math.isclose(float(pre_val), float(post_val), rel_tol=tol, abs_tol=tol)
        else:
            ok = pre_val == post_val
        checks.append({"field": label, "ok": ok, "pre": pre_val, "post": post_val})

    _cmp_field("hp", _get(pre_st, "hp", "health"), _get(post_st, "hp", "health"))
    _cmp_field("hunger", _get(pre_st, "hunger"), _get(post_st, "hunger"))
    _cmp_field("sanity", _get(pre_st, "sanity"), _get(post_st, "sanity"))
    _cmp_field("day", _get(pre_st, "day"), _get(post_st, "day"))
    _cmp_field("hands", _get(pre_st, "hands", "equipped_hands"), _get(post_st, "hands", "equipped_hands"))
    _cmp_field("inventory", _get(pre_st, "inventory"), _get(post_st, "inventory"))
    _cmp_field("campfire", _get(pre_st, "campfire"), _get(post_st, "campfire"))

    all_fields_ok = all(c["ok"] for c in checks)
    return {
        "ok": digest_ok and all_fields_ok,
        "pre_world_digest": pre_digest,
        "post_world_digest": post_digest,
        "digest_match": digest_ok,
        "fields_match": all_fields_ok,
        "field_checks": checks,
    }


def check_oracle_tuning(
    engine_tuning: Optional[Dict[str, Any]],
    oracle_path: Optional[Path],
    tol: float = 1e-5,
) -> Dict[str, Any]:
    if oracle_path is None or not oracle_path.is_file():
        return {
            "oracle_present": False,
            "oracle_path": str(oracle_path) if oracle_path else None,
            "engine_reported": bool(engine_tuning),
            "ok": False,
            "status": "oracle_missing",
            "matched": [],
            "mismatched": [],
            "missing_in_oracle": [],
        }
    oracle_doc = json.loads(oracle_path.read_text(encoding="utf-8"))
    ref_map = oracle_doc.get("evaluated_values") or oracle_doc.get("day1_constants") or {}
    if not engine_tuning or not isinstance(engine_tuning, dict):
        return {
            "oracle_present": True,
            "oracle_path": str(oracle_path),
            "engine_reported": False,
            "ok": False,
            "status": "engine_tuning_not_reported",
            "matched": [],
            "mismatched": [],
            "missing_in_oracle": [],
        }
    matched: List[Dict[str, Any]] = []
    mismatched: List[Dict[str, Any]] = []
    missing_in_oracle: List[str] = []
    for k, eng_val in sorted(engine_tuning.items()):
        if not _is_finite_number(eng_val):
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
    ok_all = len(matched) > 0 and len(mismatched) == 0
    return {
        "oracle_present": True,
        "oracle_path": str(oracle_path),
        "engine_reported": True,
        "ok": ok_all,
        "status": "matched" if ok_all else ("mismatch" if mismatched else "no_comparable_keys"),
        "matched": matched,
        "mismatched": mismatched,
        "missing_in_oracle": missing_in_oracle,
    }


def evaluate_e2e_bundle(bundle: Dict[str, Any], max_preview_bytes: int = MAX_PREVIEW_BYTES) -> Dict[str, Any]:
    play = bundle.get("playthrough") or {}
    reconn = bundle.get("reconnect") or {}
    save_info = bundle.get("save_check") or {}
    shots = bundle.get("screenshots") or []
    preview = bundle.get("preview") or {}
    oracle_cmp = bundle.get("oracle_tuning") or {}

    charlie_hits = play.get("charlie_hits")
    in_light = play.get("in_light")
    save_ack = bool(play.get("save_ack_received", False))
    steps_ok = bool(play.get("ok", False))
    reconn_ok = bool(reconn.get("ok", False))

    charlie_ok = (charlie_hits == 0) and (in_light is True)
    save_ok = bool(save_info.get("ok", False)) and save_ack

    restart_cmp = compare_restart_state(play, reconn)

    # Screenshot integrity & 5 distinct hashes
    shot_by_name = {Path(s["path"]).name: s for s in shots if isinstance(s, dict) and "path" in s}
    all_present_valid = all(
        name in shot_by_name and bool(shot_by_name[name].get("valid"))
        for name in EXPECTED_SHOTS
    )
    hashes = [shot_by_name[name].get("sha256") for name in EXPECTED_SHOTS if name in shot_by_name]
    distinct_hashes = len(hashes) == 5 and len(set(hashes)) == 5 and all(hashes)
    shots_ok = all_present_valid and distinct_hashes

    prev_bytes = int(preview.get("bytes") or 0)
    prev_ok = bool(preview.get("ok", False)) and 0 < prev_bytes <= max_preview_bytes

    oracle_ok = bool(oracle_cmp.get("ok", False))

    checks = {
        "playthrough_steps_ok": steps_ok,
        "charlie_night_survival_ok": charlie_ok,
        "save_atomic_and_ack_ok": save_ok,
        "reconnect_client_ok": reconn_ok,
        "cold_restart_digest_and_state_parity_ok": bool(restart_cmp["ok"]),
        "screenshots_5_valid_distinct_ok": shots_ok,
        "preview_under_2mib_ok": prev_ok,
        "oracle_day1_tuning_ok": oracle_ok,
    }
    # Core gameplay E2E verdict requires all runtime + screenshot + parity checks;
    # oracle parity is enforced when oracle file & engine tuning are provided.
    core_ok = all(
        checks[k]
        for k in (
            "playthrough_steps_ok",
            "charlie_night_survival_ok",
            "save_atomic_and_ack_ok",
            "reconnect_client_ok",
            "cold_restart_digest_and_state_parity_ok",
            "screenshots_5_valid_distinct_ok",
            "preview_under_2mib_ok",
        )
    )
    overall_ok = core_ok and (oracle_ok if oracle_cmp.get("oracle_present") else True)

    day1_tag = "已测(Day-1子集)" if (core_ok and oracle_ok) else "未通过"
    ledger = [
        {
            "subsystem": "day1_survival_loop",
            "scope": "spawn/gather/axe/chop/campfire/night-light/Charlie-safe",
            "status": day1_tag if (steps_ok and charlie_ok and oracle_ok) else ("已测(Day-1子集)" if (steps_ok and charlie_ok and not oracle_cmp.get("oracle_present")) else "未通过"),
        },
        {
            "subsystem": "day1_vitals_and_tuning",
            "scope": "oracle-checked Day-1 scalar constants",
            "status": "已测(Day-1子集)" if oracle_ok else ("未测" if not oracle_cmp.get("oracle_present") else "未通过"),
        },
        {
            "subsystem": "day1_save_cold_restart_parity",
            "scope": "RequestSave/SaveAck + atomic save + cold restart + reconnect",
            "status": "已测(Day-1子集)" if (save_ok and restart_cmp["ok"]) else "未通过",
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
        "restart_parity": restart_cmp,
        "screenshots_summary": {
            "count": len(hashes),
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

    lines: List[str] = [
        f"# OpenDST v0.5 Day-1 Survival E2E Report",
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
        "## 2. Live Playthrough & Cold-Restart Parity",
        "",
        f"- **Charlie hits**: `{play.get('charlie_hits')}` | **In campfire light**: `{play.get('in_light')}` | **SaveAck**: `{play.get('save_ack_received')}`",
        f"- **Pre-save world digest**: `{rp.get('pre_world_digest')}`",
        f"- **Post-reconnect world digest**: `{rp.get('post_world_digest')}` (`match={rp.get('digest_match')}`)",
        f"- **State fields match**: `{rp.get('fields_match')}`",
        f"- **Screenshots**: `{eval_res['screenshots_summary']['count']}/5` valid, `{eval_res['screenshots_summary']['distinct_sha256_count']}` distinct SHA-256",
        f"- **Preview**: `{prev.get('path')}` (`{prev.get('bytes', 0)}` / `{eval_res['max_preview_bytes']}` bytes, method=`{prev.get('method')}`)",
        "",
        "## 3. Oracle Day-1 TUNING Cross-Check",
        "",
        f"- **Status**: `{oracle_cmp.get('status')}` (oracle_present=`{oracle_cmp.get('oracle_present')}`, engine_reported=`{oracle_cmp.get('engine_reported')}`)",
    ]
    if oracle_cmp.get("matched"):
        lines += ["", "| Key | Engine | Oracle | Status |", "|---|---:|---:|---|"]
        for m in oracle_cmp["matched"]:
            lines.append(f"| `{m['key']}` | `{m['engine']}` | `{m['oracle']}` | PASS |")
        for m in oracle_cmp.get("mismatched", []):
            lines.append(f"| `{m['key']}` | `{m['engine']}` | `{m['oracle']}` | MISMATCH |")

    lines += [
        "",
        "## 4. Honest Parity Ledger",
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
    time_scale: float = 15.0,
    seed: int = 1337,
    max_preview_bytes: int = MAX_PREVIEW_BYTES,
    client_timeout: float = 120.0,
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
            "--scenario", "day1_survival",
            "--save-dir", str(save_dir),
            "--time-scale", str(time_scale),
            "--seed", str(seed),
            "--json",
        ],
    )
    cli1_cmd = _cmd_for_bin(
        client_bin,
        [
            "--play-day1-e2e",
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
    shot5 = screenshots_dir / "05_reconnected.png"
    srv2_cmd = _cmd_for_bin(
        server_bin,
        [
            "--serve", addr2,
            "--scenario", "day1_survival",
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
            "--play-day1-reconnect-check",
            "--connect", addr2,
            "--screenshot-out", str(shot5),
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
    oracle_cmp = check_oracle_tuning(engine_tuning, oracle_json)

    bundle: Dict[str, Any] = {
        "schema": "opendst_v05_e2e_v1",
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
# Self-test suite (real subprocess mocks + negative tests)
# ---------------------------------------------------------------------------

def _write_solid_png(path: Path, width: int, height: int, rgb_base: Tuple[int, int, int], seed: int) -> None:
    buf = bytearray(width * height * 3)
    for y in range(height):
        for x in range(width):
            i = (y * width + x) * 3
            buf[i] = (rgb_base[0] + ((x * 3 + seed * 17) & 63)) & 255
            buf[i + 1] = (rgb_base[1] + ((y * 5 + seed * 31) & 63)) & 255
            buf[i + 2] = (rgb_base[2] + (((x ^ y) + seed * 13) & 63)) & 255
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(_encode_rgb_png(width, height, bytes(buf)))


def _create_mock_binaries(td: Path) -> Tuple[Path, Path]:
    mock_srv = td / "mock_server.py"
    mock_cli = td / "mock_client.py"

    mock_srv.write_text(
        textwrap.dedent(
            """
            import argparse, json, signal, socket, sys, time
            from pathlib import Path
            p = argparse.ArgumentParser()
            p.add_argument("--serve", required=True)
            p.add_argument("--scenario", default="day1_survival")
            p.add_argument("--save-dir", required=True)
            p.add_argument("--resume-day1", action="store_true")
            p.add_argument("--time-scale", type=float, default=15.0)
            p.add_argument("--seed", type=int, default=1337)
            p.add_argument("--json", action="store_true")
            a = p.parse_args()
            host, port = a.serve.rsplit(":", 1)
            sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            sock.bind((host, int(port)))
            sock.settimeout(0.1)
            stop = {"flag": False}
            def _h(*_): stop["flag"] = True
            signal.signal(signal.SIGTERM, _h)
            signal.signal(signal.SIGINT, _h)
            save_file = Path(a.save_dir) / "world_day1_v3.bin"
            while not stop["flag"]:
                try:
                    data, addr = sock.recvfrom(4096)
                    if data == b"SAVE":
                        save_file.write_bytes(b"OPENDST_V3_SAVE_OK:" + str(a.seed).encode())
                        sock.sendto(b"SAVE_ACK", addr)
                    elif data == b"PING":
                        sock.sendto(b"PONG:" + (b"RESUMED" if a.resume_day1 else b"FRESH"), addr)
                except socket.timeout:
                    pass
            sock.close()
            print(json.dumps({"ok": True, "resumed": a.resume_day1, "save_exists": save_file.is_file()}))
            """
        ).strip()
        + "\n",
        encoding="utf-8",
    )

    mock_cli.write_text(
        textwrap.dedent(
            """
            import argparse, json, socket, struct, zlib
            from pathlib import Path

            def write_png(path, w, h, seed):
                raw = bytearray()
                for y in range(h):
                    raw.append(0)
                    for x in range(w):
                        raw.extend([(x * 7 + seed * 41) & 255, (y * 5 + seed * 29) & 255, ((x + y) * 3 + seed * 19) & 255])
                def ch(t, d):
                    return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
                ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
                png = b"\\x89PNG\\r\\n\\x1a\\n" + ch(b"IHDR", ihdr) + ch(b"IDAT", zlib.compress(bytes(raw))) + ch(b"IEND", b"")
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(png)

            p = argparse.ArgumentParser()
            p.add_argument("--play-day1-e2e", action="store_true")
            p.add_argument("--play-day1-reconnect-check", action="store_true")
            p.add_argument("--connect", required=True)
            p.add_argument("--screenshots-dir")
            p.add_argument("--screenshot-out")
            p.add_argument("--json", action="store_true")
            a = p.parse_args()
            host, port = a.connect.rsplit(":", 1)
            addr = (host, int(port))
            sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            sock.settimeout(2.0)
            state = {
                "hp": 150.0,
                "hunger": 141.2,
                "sanity": 198.5,
                "day": 1,
                "hands": {"item": "axe", "uses": 90},
                "inventory": {"twigs": 2, "cutgrass": 1, "flint": 1, "log": 2, "berries": 3},
                "campfire": {"lit": True, "fuel": 112.5},
            }
            if a.play_day1_e2e:
                sdir = Path(a.screenshots_dir)
                for idx, name in enumerate(("01_spawn.png", "02_axe_crafted.png", "03_tree_chopped.png", "04_night_campfire.png"), 1):
                    write_png(sdir / name, 160, 90, idx)
                sock.sendto(b"SAVE", addr)
                ack, _ = sock.recvfrom(1024)
                print(json.dumps({
                    "ok": ack == b"SAVE_ACK",
                    "charlie_hits": 0,
                    "in_light": True,
                    "save_ack_received": ack == b"SAVE_ACK",
                    "world_digest": "deadbeef12345678cafebabe87654321",
                    "final_state": state,
                    "engine_tuning": {
                        "SEG_TIME": 30,
                        "TOTAL_DAY_TIME": 480,
                        "WILSON_HEALTH": 150,
                        "WILSON_HUNGER": 150,
                        "WILSON_SANITY": 200,
                        "WILSON_HUNGER_RATE": 0.15625,
                        "AXE_USES": 100,
                        "CAMPFIRE_FUEL_START": 135.0,
                    },
                }))
            elif a.play_day1_reconnect_check:
                sock.sendto(b"PING", addr)
                resp, _ = sock.recvfrom(1024)
                write_png(Path(a.screenshot_out), 160, 90, 5)
                print(json.dumps({
                    "ok": resp == b"PONG:RESUMED",
                    "world_digest": "deadbeef12345678cafebabe87654321",
                    "final_state": state,
                }))
            sock.close()
            """
        ).strip()
        + "\n",
        encoding="utf-8",
    )
    return mock_srv, mock_cli


def run_self_test() -> int:
    print("[self-test] Running v05_e2e_verify.py tests...")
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

    with tempfile.TemporaryDirectory(prefix="v05_e2e_selftest_") as td_str:
        td = Path(td_str)
        mock_srv, mock_cli = _create_mock_binaries(td)
        save_dir = td / "save"
        shot_dir = td / "shots"
        prev_out = td / "opendst_v05_preview.png"
        oracle_path = td / "tuning_evaluated.json"
        oracle_path.write_text(
            json.dumps({
                "evaluated_values": {
                    "SEG_TIME": 30,
                    "TOTAL_DAY_TIME": 480,
                    "WILSON_HEALTH": 150,
                    "WILSON_HUNGER": 150,
                    "WILSON_SANITY": 200,
                    "WILSON_HUNGER_RATE": 0.15625,
                    "AXE_USES": 100,
                    "CAMPFIRE_FUEL_START": 135.0,
                }
            }),
            encoding="utf-8",
        )

        # 1. Happy path live mock UDP E2E + cold restart
        bundle = run_live_e2e(
            server_bin=mock_srv,
            client_bin=mock_cli,
            save_dir=save_dir,
            screenshots_dir=shot_dir,
            preview_out=prev_out,
            oracle_json=oracle_path,
            round_num=7,
            server_warmup_s=0.35,
            client_timeout=15.0,
        )
        ev = bundle["evaluation"]
        check("happy_path_pass", ev["verdict"] == "PASS", str(ev["checks"]))
        check("distinct_ports_used", bundle["ports"]["server_1"] != bundle["ports"]["server_2"])
        check("five_distinct_pngs", ev["screenshots_summary"]["distinct_sha256_count"] == 5 and ev["screenshots_summary"]["all_valid"])
        check("preview_created_under_2mib", prev_out.is_file() and 0 < prev_out.stat().st_size <= MAX_PREVIEW_BYTES)

        # 2. Report & --from-json check
        out_json = td / "v05_e2e.json"
        out_md = td / "V05_REPORT.md"
        out_json.write_text(json.dumps(bundle, indent=2), encoding="utf-8")
        rc_from = main(["--from-json", str(out_json), "--out-report", str(out_md)])
        md_text = out_md.read_text(encoding="utf-8") if out_md.is_file() else ""
        check("from_json_cli_pass", rc_from == 0 and "Round 7 |" in md_text and "已测(Day-1子集)" in md_text and "未测" in md_text)

        # 3. Negative: digest mismatch across cold restart
        bad_digest = json.loads(json.dumps(bundle))
        bad_digest["reconnect"]["world_digest"] = "00000000000000000000000000000000"
        ev_d = evaluate_e2e_bundle(bad_digest)
        check("neg_digest_mismatch_fails", ev_d["verdict"] == "FAIL" and not ev_d["checks"]["cold_restart_digest_and_state_parity_ok"])

        # 4. Negative: duplicate PNG SHA-256
        bad_dup = json.loads(json.dumps(bundle))
        bad_dup["screenshots"][1]["sha256"] = bad_dup["screenshots"][0]["sha256"]
        ev_dup = evaluate_e2e_bundle(bad_dup)
        check("neg_duplicate_png_fails", ev_dup["verdict"] == "FAIL" and not ev_dup["checks"]["screenshots_5_valid_distinct_ok"])

        # 5. Negative: Charlie death / outside light
        bad_charlie = json.loads(json.dumps(bundle))
        bad_charlie["playthrough"]["charlie_hits"] = 1
        ev_c1 = evaluate_e2e_bundle(bad_charlie)
        bad_light = json.loads(json.dumps(bundle))
        bad_light["playthrough"]["in_light"] = False
        ev_c2 = evaluate_e2e_bundle(bad_light)
        check("neg_charlie_and_dark_fail", ev_c1["verdict"] == "FAIL" and ev_c2["verdict"] == "FAIL" and not ev_c1["checks"]["charlie_night_survival_ok"] and not ev_c2["checks"]["charlie_night_survival_ok"])

        # 6. Negative: oversized preview
        tiny_prev = build_stitched_preview([shot_dir / n for n in EXPECTED_SHOTS], td / "tiny.png", "Round 7 | test", max_bytes=100)
        bad_prev = json.loads(json.dumps(bundle))
        bad_prev["preview"] = tiny_prev
        ev_p = evaluate_e2e_bundle(bad_prev, max_preview_bytes=100)
        check("neg_oversized_preview_fails", not tiny_prev["ok"] and ev_p["verdict"] == "FAIL" and not ev_p["checks"]["preview_under_2mib_ok"])

        # 7. Negative: state drift (HP/inventory) & missing save
        bad_state = json.loads(json.dumps(bundle))
        bad_state["reconnect"]["final_state"]["hp"] = 50.0
        ev_s = evaluate_e2e_bundle(bad_state)
        bad_save = json.loads(json.dumps(bundle))
        bad_save["save_check"]["ok"] = False
        ev_sv = evaluate_e2e_bundle(bad_save)
        check("neg_state_drift_and_missing_save_fail", ev_s["verdict"] == "FAIL" and ev_sv["verdict"] == "FAIL")

        # 8. Negative: invalid PNG header rejected
        corrupt_png = td / "corrupt.png"
        corrupt_png.write_bytes(b"NOT_A_PNG_AT_ALL_01234567890123456789")
        check("neg_invalid_png_rejected", not validate_png(corrupt_png)["valid"])

        # 9. Negative: oracle tuning mismatch detected
        eng_bad = dict(bundle["playthrough"]["engine_tuning"])
        eng_bad["AXE_USES"] = 999
        ora_bad = check_oracle_tuning(eng_bad, oracle_path)
        check("neg_oracle_mismatch_detected", not ora_bad["ok"] and ora_bad["status"] == "mismatch")

        # 10. Honest parity ledger never marks unimplemented subsystems as tested
        unimpl_names = {n for n, _ in UNIMPLEMENTED_SUBSYSTEMS}
        ledger_ok = all(r["status"] == "未测" for r in ev["parity_ledger"] if r["subsystem"] in unimpl_names)
        check("honest_parity_ledger_unimplemented", ledger_ok)

    total = passed + len(failures)
    if failures:
        print(f"[self-test] FAILED ({len(failures)}/{total} failures)")
        return 1
    print(f"[self-test] ALL CHECKS PASSED ({passed}/{total})")
    return 0


def main(argv: Optional[Sequence[str]] = None) -> int:
    repo_root = Path(__file__).resolve().parent.parent
    parser = argparse.ArgumentParser(description="OpenDST v0.5 Live Day-1 E2E Survival Verifier")
    parser.add_argument("--server-bin", type=Path, default=repo_root / "target" / "release" / "opendst-server.exe")
    parser.add_argument("--client-bin", type=Path, default=repo_root / "target" / "release" / "opendst-client.exe")
    parser.add_argument("--save-dir", type=Path, default=None, help="Save directory (defaults to temporary directory)")
    parser.add_argument("--screenshots-dir", type=Path, default=repo_root / "docs" / "screenshots" / "v05")
    parser.add_argument("--preview-out", type=Path, default=repo_root / "docs" / "screenshots" / "opendst_v05_preview.png")
    parser.add_argument("--oracle-json", type=Path, default=repo_root / ".cache" / "dst_oracle" / "tuning_evaluated.json")
    parser.add_argument("--out-json", type=Path, default=repo_root / "docs" / "bench" / "v05_e2e.json")
    parser.add_argument("--out-report", type=Path, default=repo_root / "docs" / "V05_REPORT.md")
    parser.add_argument("--round", type=int, default=1)
    parser.add_argument("--time-scale", type=float, default=15.0)
    parser.add_argument("--seed", type=int, default=1337)
    parser.add_argument("--max-preview-bytes", type=int, default=MAX_PREVIEW_BYTES)
    parser.add_argument("--from-json", type=Path, default=None, help="Re-evaluate an existing v05_e2e.json without launching binaries")
    parser.add_argument("--self-test", action="store_true", help="Run mock subprocess + negative self-tests")
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    if args.from_json is not None:
        bundle = json.loads(args.from_json.read_text(encoding="utf-8"))
        header_text = bundle.get("round_header") or _round_header(args.round)
        ev = evaluate_e2e_bundle(bundle, max_preview_bytes=args.max_preview_bytes)
        bundle["evaluation"] = ev
        md = render_report_md(bundle, ev, header_text)
        args.out_report.parent.mkdir(parents=True, exist_ok=True)
        args.out_report.write_text(md, encoding="utf-8")
        print(json.dumps({"verdict": ev["verdict"], "checks": ev["checks"], "report": str(args.out_report)}, indent=2, ensure_ascii=False))
        return 0 if ev["overall_ok"] else 1

    if args.save_dir is None:
        td = tempfile.TemporaryDirectory(prefix="opendst_v05_save_")
        save_dir = Path(td.name)
    else:
        td = None
        save_dir = args.save_dir

    try:
        bundle = run_live_e2e(
            server_bin=args.server_bin,
            client_bin=args.client_bin,
            save_dir=save_dir,
            screenshots_dir=args.screenshots_dir,
            preview_out=args.preview_out,
            oracle_json=args.oracle_json,
            round_num=args.round,
            time_scale=args.time_scale,
            seed=args.seed,
            max_preview_bytes=args.max_preview_bytes,
        )
    except Exception as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1
    finally:
        if td is not None:
            td.cleanup()

    ev = bundle["evaluation"]
    header_text = bundle["round_header"]
    args.out_json.parent.mkdir(parents=True, exist_ok=True)
    args.out_json.write_text(json.dumps(bundle, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    args.out_report.parent.mkdir(parents=True, exist_ok=True)
    args.out_report.write_text(render_report_md(bundle, ev, header_text), encoding="utf-8")
    print(json.dumps({"verdict": ev["verdict"], "checks": ev["checks"], "json": str(args.out_json), "report": str(args.out_report)}, indent=2, ensure_ascii=False))
    return 0 if ev["overall_ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
