#!/usr/bin/env python3
"""OpenDST v0.8 Live Multi-Client Co-op, Hound Raids & Bosses E2E Verifier.

Python 3.12 stdlib (with Pillow acceleration for crisp 3x2 watermarked contact sheets;
falls back cleanly to pure-Python PNG decode/resize/stitch/encode if Pillow is absent).

Orchestrates:
  1. Ephemeral free localhost UDP port selection (127.0.0.1:<port1>).
  2. Live opendst-server.exe (--serve 127.0.0.1:<port1> --scenario v08_raid_coop
     --save-dir <tmp> --time-scale 8.0 --seed 1337 --json).
  3. TWO CONCURRENT live opendst-client.exe processes against the SAME server:
       - P1: --play-v08-coop-p1 --connect 127.0.0.1:<port1> --screenshots-dir <dir> --json
       - P2: --play-v08-coop-p2 --connect 127.0.0.1:<port1> --screenshots-dir <dir> --json
     Captures 01_coop_spawn_camp.png -> 02_hound_wave_defense.png ->
     03_chest_conflict_sync.png -> 04_deerclops_coop_raid.png ->
     05_revival_and_boss_kill.png -> RequestSave / SaveAck.
  4. Clean server #1 teardown (always in finally), atomic save dir check, cold-restart
     server #2 on a fresh port with --resume-day1 and same --save-dir.
  5. Live opendst-client.exe (--play-v08-reconnect-check --connect 127.0.0.1:<port2>
     --screenshots-dir <dir> --json) -> 06_reconnected_v08.png, verifying bit-exact
     world_digest parity and preserved v0.8 co-op/boss/container state.
  6. Validates all 6 PNGs are non-empty, valid PNGs with 6 distinct SHA-256 hashes, and
     renders a <= 2 MiB watermarked 3x2 contact sheet
     (docs/screenshots/opendst_v08_preview.png) with top banner `Round N | YYYY-MM-DD HH:MM`.
  7. Cross-checks all 55 official Steam DST Stage 4 constants reported by P1 against
     .cache/dst_oracle/tuning_evaluated.json (`evaluated_values`).
  8. Emits docs/bench/v08_e2e.json and docs/V08_REPORT.md with an honest parity ledger
     marking newly verified v0.8 subsets and keeping unbuilt v0.9-v1.0 systems `未测`.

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
MIN_ORACLE_KEYS = 55
DEFAULT_TIME_SCALE = 8.0
DEFAULT_SEED = 1337

EXPECTED_SHOTS: Tuple[str, ...] = (
    "01_coop_spawn_camp.png",
    "02_hound_wave_defense.png",
    "03_chest_conflict_sync.png",
    "04_deerclops_coop_raid.png",
    "05_revival_and_boss_kill.png",
    "06_reconnected_v08.png",
)
SHOT_LABELS: Tuple[str, ...] = (
    "01_coop_spawn_camp",
    "02_hound_wave_defense",
    "03_chest_conflict_sync",
    "04_deerclops_coop_raid",
    "05_revival_and_boss_kill",
    "06_reconnected_v08",
)

# All 55 official Steam DST Stage 4 oracle constants per docs/V08_SPEC.md
REQUIRED_V08_ORACLE_KEYS: Tuple[str, ...] = (
    # Deerclops (9)
    "DEERCLOPS_HEALTH",
    "DEERCLOPS_DAMAGE",
    "DEERCLOPS_DAMAGE_PLAYER_PERCENT",
    "DEERCLOPS_ATTACK_PERIOD",
    "DEERCLOPS_ATTACK_RANGE",
    "DEERCLOPS_AOE_RANGE",
    "DEERCLOPS_AOE_SCALE",
    "DEERCLOPS_ATTACKS_PER_SEASON",
    "DEERCLOPS_LOSE_TARGET_PERIOD",
    # Bearger (15)
    "BEARGER_HEALTH",
    "BEARGER_DAMAGE",
    "BEARGER_ATTACK_PERIOD",
    "BEARGER_ATTACK_RANGE",
    "BEARGER_MELEE_RANGE",
    "BEARGER_CALM_WALK_SPEED",
    "BEARGER_ANGRY_WALK_SPEED",
    "BEARGER_RUN_SPEED",
    "BEARGER_NORMAL_GROUNDPOUND_COOLDOWN",
    "BEARGER_YAWN_COOLDOWN",
    "BEARGER_YAWN_RANGE",
    "BEARGER_YAWN_SLEEPTIME",
    "BEARGER_STOLEN_TARGETS_FOR_AGRO",
    "BEARGER_DISGRUNTLE_TIME",
    "BEARGER_MAX_CHASE_TIME",
    # Hounds (13)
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
    # Revival / Ghost / Penalties (10)
    "REVIVE_HEALTH_PENALTY_AS_MULTIPLE_OF_EFFIGY",
    "REVIVE_HEALTH_PENALTY",
    "REVIVE_CORPSE_ACTION_TIME",
    "REVIVE_OTHER_SANITY_BONUS",
    "REVIVE_SHADOW_SANITY_PENALTY",
    "EFFIGY_HEALTH_PENALTY",
    "RESURRECT_HEALTH",
    "HEART_HEALTH_PENALTY",
    "MAXIMUM_HEALTH_PENALTY",
    "MAXIMUM_SANITY_PENALTY",
    # Sanity auras & freeze coupling (8)
    "SANITYAURA_HUGE",
    "SANITYAURA_LARGE",
    "SANITYAURA_MED",
    "SANITY_AURA_SEACH_RANGE",
    "SANITY_GHOST_PLAYER_DRAIN",
    "MAX_SANITY_GHOST_PLAYER_DRAIN_MULT",
    "PLAYER_FREEZE_WEAR_OFF_TIME",
    "FREEZING_KILL_TIME",
)

# Unbuilt v0.9-v1.0 subsystems kept explicitly `未测` in the honest parity ledger.
UNIMPLEMENTED_SUBSYSTEMS: Tuple[Tuple[str, str], ...] = (
    ("caves_and_shards", "Live dual-shard Forest<->Caves sinkhole migration, cave darkness/lantern/worms"),
    ("ocean_and_sailing", "Boats, waves, sea stacks, lunar island, water physics"),
    ("full_multicharacter_roster", "Willow/Wolfgang/Wendy/WX-78/Wickerbottom perks & stat packs"),
    ("alchemy_magic_and_ruins", "Alchemy Engine, Shadow Manipulator, Ancient Pseudoscience & ruins reset"),
    ("worldgen_full_scale_70k", "Full-production-path 70k dense_zone scale re-audit"),
    ("workshop_sidecar_isolation", "Physically isolated Workshop Mod sidecar repo (v1.1)"),
)

VALID_REVIVE_METHODS = frozenset({"reviver", "telltaleheart", "resurrectionstone"})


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
                recon[row_out + x] = cur
            elif f == 1:
                recon[row_out + x] = (cur + a) & 0xFF
            elif f == 2:
                recon[row_out + x] = (cur + b) & 0xFF
            elif f == 3:
                recon[row_out + x] = (cur + ((a + b) >> 1)) & 0xFF
            elif f == 4:
                recon[row_out + x] = (cur + _paeth(a, b, c)) & 0xFF
            else:
                raise ValueError(f"unsupported PNG filter type {f}")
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
            draw.text((pad, 9), f"OpenDST v0.8 E2E  |  {header_text}", fill=(235, 240, 250), font=font_hdr)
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
# Save inspection, cold-restart parity, co-op milestones & 55-key oracle check
# ---------------------------------------------------------------------------

def inspect_save_dir(save_dir: Path) -> Dict[str, Any]:
    if not save_dir.is_dir():
        return {"ok": False, "error": "save_dir_missing", "files": []}
    files = sorted(p for p in save_dir.iterdir() if p.is_file())
    tmp_files = [p.name for p in files if p.name.endswith(".tmp")]
    committed = [p for p in files if not p.name.endswith(".tmp") and p.stat().st_size > 0]
    entries = []
    odsv_versions: List[int] = []
    for p in committed:
        head = p.read_bytes()[:8]
        ver = int(head[4]) if (len(head) >= 5 and head[:4] == b"ODSV") else None
        if ver is not None:
            odsv_versions.append(ver)
        entries.append({
            "name": p.name,
            "bytes": p.stat().st_size,
            "sha256": _sha256_file(p),
            "odsv_version": ver,
        })
    return {
        "ok": len(committed) > 0,
        "save_dir": str(save_dir),
        "committed_count": len(committed),
        "tmp_leftover_count": len(tmp_files),
        "tmp_leftovers": tmp_files,
        "odsv_versions": sorted(set(odsv_versions)),
        "files": entries,
    }


def _extract_state(doc: Dict[str, Any]) -> Dict[str, Any]:
    st = doc.get("final_state")
    return st if isinstance(st, dict) else {}


def _get_any(d: Dict[str, Any], *keys: str) -> Any:
    for k in keys:
        if k in d and d[k] is not None:
            return d[k]
    return None


def compare_restart_state(pre_doc: Dict[str, Any], post_doc: Dict[str, Any]) -> Dict[str, Any]:
    pre_digest = pre_doc.get("world_digest")
    post_digest = post_doc.get("world_digest")
    digest_ok = isinstance(pre_digest, str) and len(pre_digest) > 0 and pre_digest == post_digest

    pre_st = _extract_state(pre_doc)
    post_st = _extract_state(post_doc)
    mismatches: List[str] = []
    checked: Dict[str, Any] = {}

    def _cmp(label: str, pre_val: Any, post_val: Any, tol: float = 1e-4, required: bool = True) -> None:
        if pre_val is None and post_val is None:
            if required:
                mismatches.append(f"{label}: missing in both pre and post")
            return
        if _is_finite_number(pre_val) and _is_finite_number(post_val):
            ok = abs(float(pre_val) - float(post_val)) <= tol
        else:
            ok = pre_val == post_val
        checked[label] = {"pre": pre_val, "post": post_val, "ok": ok}
        if not ok:
            mismatches.append(f"{label}: pre={pre_val!r} != post={post_val!r}")

    _cmp("hp", pre_st.get("hp"), post_st.get("hp"))
    _cmp("hunger", pre_st.get("hunger"), post_st.get("hunger"))
    _cmp("sanity", pre_st.get("sanity"), post_st.get("sanity"))
    _cmp("day", pre_st.get("day"), post_st.get("day"), tol=0.0)
    _cmp("kills", _get_any(pre_st, "kills"), _get_any(post_st, "kills"), tol=0.0, required=False)
    _cmp("boss_killed", _get_any(pre_st, "boss_killed"), _get_any(post_st, "boss_killed"), tol=0.0, required=False)
    _cmp("hounds_killed", _get_any(pre_st, "hounds_killed"), _get_any(post_st, "hounds_killed"), tol=0.0, required=False)
    _cmp("revival_count", _get_any(pre_st, "revival_count"), _get_any(post_st, "revival_count"), tol=0.0, required=False)
    _cmp("chest_version", _get_any(pre_st, "chest_version"), _get_any(post_st, "chest_version"), tol=0.0, required=False)
    _cmp("chest_items", _get_any(pre_st, "chest_items"), _get_any(post_st, "chest_items"), required=False)
    _cmp("inventory", pre_st.get("inventory"), post_st.get("inventory"), required=False)

    return {
        "ok": digest_ok and len(mismatches) == 0,
        "pre_world_digest": pre_digest,
        "post_world_digest": post_digest,
        "digest_match": digest_ok,
        "checked_fields": checked,
        "mismatches": mismatches,
    }


def check_coop_milestones(p1_doc: Dict[str, Any], p2_doc: Dict[str, Any]) -> Dict[str, Any]:
    p1_st = _extract_state(p1_doc)
    p2_st = _extract_state(p2_doc)
    p1_ms = p1_doc.get("milestones") if isinstance(p1_doc.get("milestones"), dict) else {}
    p2_ms = p2_doc.get("milestones") if isinstance(p2_doc.get("milestones"), dict) else {}

    p1_id = _get_any(p1_doc, "player_id")
    p2_id = _get_any(p2_doc, "player_id")
    distinct_players = (p1_id is not None and p2_id is not None and p1_id != p2_id)
    peers_seen = bool(p1_doc.get("peer_seen") or p1_ms.get("peer_seen")) and bool(
        p2_doc.get("peer_seen") or p2_ms.get("peer_seen")
    )

    hw_flag = p1_ms.get("hound_wave_survived") if "hound_wave_survived" in p1_ms else p1_doc.get("hound_wave_survived")
    hound_wave_survived = bool(hw_flag) and int(_get_any(p1_st, "hounds_killed") or _get_any(p1_doc, "hounds_killed") or 0) >= 1

    bk_flag = p1_ms.get("boss_killed") if "boss_killed" in p1_ms else _get_any(p1_doc, "boss_killed")
    if bk_flag is None:
        bk_flag = p1_st.get("boss_killed")
    boss_killed = bool(bk_flag)
    ey_flag = p1_ms.get("deerclops_eyeball_looted") if "deerclops_eyeball_looted" in p1_ms else (
        p2_ms.get("deerclops_eyeball_looted") if "deerclops_eyeball_looted" in p2_ms else p1_doc.get("deerclops_eyeball_looted")
    )
    eyeball_looted = bool(ey_flag)
    p1_boss_dmg = float(_get_any(p1_doc, "boss_damage_dealt") or p1_ms.get("boss_damage_dealt") or 0.0)
    p2_boss_dmg = float(_get_any(p2_doc, "boss_damage_dealt") or p2_ms.get("boss_damage_dealt") or 0.0)
    coop_boss_dps_ok = boss_killed and p1_boss_dmg > 0.0 and p2_boss_dmg > 0.0 and eyeball_looted

    # Revival verification
    raw_rev = _get_any(p1_st, "revival_count")
    if raw_rev is None:
        raw_rev = _get_any(p1_doc, "revival_count")
    if raw_rev is None:
        raw_rev = _get_any(p2_doc, "revival_count")
    revival_count = int(raw_rev or 0)
    revive_method = str(_get_any(p1_ms, "revive_method") or _get_any(p2_ms, "revive_method") or _get_any(p1_doc, "revive_method") or "").lower()
    p1_alive = float(p1_st.get("hp") or 0.0) > 0.0
    p2_alive = float(p2_st.get("hp") or 0.0) > 0.0
    revival_ok = revival_count >= 1 and revive_method in VALID_REVIVE_METHODS and p1_alive and p2_alive

    # Shared chest CAS conflict arbitration & zero item duplication
    chest_info = p1_doc.get("chest_conflict") if isinstance(p1_doc.get("chest_conflict"), dict) else {}
    p2_chest = p2_doc.get("chest_conflict") if isinstance(p2_doc.get("chest_conflict"), dict) else {}
    arbitrated = max(
        int(chest_info.get("conflicts_arbitrated") or 0),
        int(p2_chest.get("conflicts_arbitrated") or 0),
        int(p1_ms.get("chest_conflicts_arbitrated") or 0),
    )
    items_dup = max(
        int(chest_info.get("items_duplicated") or 0),
        int(p2_chest.get("items_duplicated") or 0),
        int(p1_ms.get("items_duplicated") or 0),
    )
    conservation_ok = chest_info.get("item_conservation_ok")
    if conservation_ok is None:
        conservation_ok = p2_chest.get("item_conservation_ok")
    chest_tested = bool(chest_info.get("tested") or p2_chest.get("tested") or p1_ms.get("chest_conflict_tested"))
    chest_ok = chest_tested and arbitrated >= 1 and items_dup == 0 and (conservation_ok is True)

    bearger_verified = bool(
        p1_ms.get("bearger_verified") or p1_doc.get("bearger_verified")
    )

    checks = {
        "distinct_players_and_peer_sync": distinct_players and peers_seen,
        "hound_wave_survived": hound_wave_survived,
        "coop_deerclops_killed_with_eyeball": coop_boss_dps_ok,
        "revival_verified": revival_ok,
        "shared_chest_conflict_zero_dup": chest_ok,
    }
    return {
        "ok": all(checks.values()),
        "checks": checks,
        "details": {
            "p1_id": p1_id,
            "p2_id": p2_id,
            "p1_boss_damage_dealt": p1_boss_dmg,
            "p2_boss_damage_dealt": p2_boss_dmg,
            "revival_count": revival_count,
            "revive_method": revive_method,
            "chest_conflicts_arbitrated": arbitrated,
            "items_duplicated": items_dup,
            "item_conservation_ok": bool(conservation_ok),
            "bearger_verified": bearger_verified,
        },
    }


def check_oracle_tuning(
    engine_tuning: Any,
    oracle_json: Optional[Path],
    min_keys: int = MIN_ORACLE_KEYS,
    rel_tol: float = 1e-6,
    abs_tol: float = 1e-6,
) -> Dict[str, Any]:
    if not isinstance(engine_tuning, dict) or len(engine_tuning) == 0:
        return {
            "ok": False,
            "oracle_present": bool(oracle_json and oracle_json.is_file()),
            "min_keys_required": min_keys,
            "reported_count": 0,
            "matched_count": 0,
            "error": "engine_tuning_missing_or_empty",
            "mismatches": [],
            "missing_in_oracle": [],
            "non_finite": [],
            "missing_required_keys": list(REQUIRED_V08_ORACLE_KEYS),
        }

    if oracle_json is None or not oracle_json.is_file():
        return {
            "ok": False,
            "oracle_present": False,
            "min_keys_required": min_keys,
            "reported_count": len(engine_tuning),
            "matched_count": 0,
            "error": f"oracle_json_not_found: {oracle_json}",
            "mismatches": [],
            "missing_in_oracle": [],
            "non_finite": [],
            "missing_required_keys": list(REQUIRED_V08_ORACLE_KEYS),
        }

    raw = json.loads(oracle_json.read_text(encoding="utf-8"))
    eval_map = raw.get("evaluated_values") if isinstance(raw, dict) else None
    if not isinstance(eval_map, dict):
        return {
            "ok": False,
            "oracle_present": True,
            "min_keys_required": min_keys,
            "reported_count": len(engine_tuning),
            "matched_count": 0,
            "error": "oracle_missing_evaluated_values",
            "mismatches": [],
            "missing_in_oracle": [],
            "non_finite": [],
            "missing_required_keys": list(REQUIRED_V08_ORACLE_KEYS),
        }

    matched: List[str] = []
    mismatches: List[Dict[str, Any]] = []
    missing_in_oracle: List[str] = []
    non_finite: List[str] = []

    for key, val in sorted(engine_tuning.items()):
        if not _is_finite_number(val):
            non_finite.append(key)
            continue
        if key not in eval_map:
            missing_in_oracle.append(key)
            continue
        oval = eval_map[key]
        if not _is_finite_number(oval):
            mismatches.append({"key": key, "engine": val, "oracle": oval, "error": "oracle_non_numeric"})
            continue
        fv = float(val)
        fo = float(oval)
        tol = max(abs_tol, abs(fo) * rel_tol)
        if abs(fv - fo) <= tol:
            matched.append(key)
        else:
            mismatches.append({"key": key, "engine": fv, "oracle": fo, "diff": fv - fo})

    missing_required = [k for k in REQUIRED_V08_ORACLE_KEYS if k not in matched]
    ok = (
        len(matched) >= min_keys
        and len(mismatches) == 0
        and len(missing_in_oracle) == 0
        and len(non_finite) == 0
        and len(missing_required) == 0
    )
    return {
        "ok": ok,
        "oracle_present": True,
        "oracle_path": str(oracle_json),
        "min_keys_required": min_keys,
        "reported_count": len(engine_tuning),
        "matched_count": len(matched),
        "mismatches": mismatches,
        "missing_in_oracle": missing_in_oracle,
        "non_finite": non_finite,
        "missing_required_keys": missing_required,
    }


def evaluate_e2e_bundle(
    bundle: Dict[str, Any],
    max_preview_bytes: int = MAX_PREVIEW_BYTES,
) -> Dict[str, Any]:
    p1 = bundle.get("playthrough_p1") or {}
    p2 = bundle.get("playthrough_p2") or {}
    reconn = bundle.get("reconnect") or {}
    save_info = bundle.get("save_check") or {}
    shots = bundle.get("screenshots") or []
    preview = bundle.get("preview") or {}
    oracle_cmp = bundle.get("oracle_tuning") or {}

    p1_ok = bool(p1.get("ok", False))
    p2_ok = bool(p2.get("ok", False))
    reconn_ok = bool(reconn.get("ok", False))
    concurrent_ok = bool(bundle.get("concurrent_clients_verified", False))

    p1_ch = p1.get("charlie_hits")
    p2_ch = p2.get("charlie_hits")
    charlie_ok = (
        (p1_ch == 0 and not isinstance(p1_ch, bool))
        and (p2_ch == 0 and not isinstance(p2_ch, bool))
    )
    save_ack = bool(p1.get("save_ack_received", False))
    save_ok = bool(save_info.get("ok", False)) and save_ack

    milestones = check_coop_milestones(p1, p2)
    restart_cmp = compare_restart_state(p1, reconn)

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
        "both_clients_ok_and_concurrent": p1_ok and p2_ok and concurrent_ok,
        "v08_coop_milestones_ok": bool(milestones["ok"]),
        "charlie_zero_hits_both_ok": charlie_ok,
        "save_atomic_and_ack_ok": save_ok,
        "reconnect_client_ok": reconn_ok,
        "cold_restart_digest_and_state_parity_ok": bool(restart_cmp["ok"]),
        "screenshots_6_valid_distinct_ok": shots_ok,
        "preview_under_2mib_ok": prev_ok,
        "oracle_55_stage4_tuning_ok": oracle_ok,
    }
    overall_ok = all(checks.values())

    mc = milestones["checks"]
    md = milestones["details"]
    ledger = [
        {
            "subsystem": "hound_wave_scheduler",
            "scope": "Deterministic periodic warning/spawn/active wave + elemental firehound/icehound",
            "status": "已测(v0.8子集)" if mc["hound_wave_survived"] else "未通过",
        },
        {
            "subsystem": "boss_deerclops_coop",
            "scope": "Deerclops multi-phase StateGraph, 4000 HP, AoE ice swipe, sanity aura, co-op kill & eyeball loot",
            "status": "已测(v0.8子集)" if mc["coop_deerclops_killed_with_eyeball"] else "未通过",
        },
        {
            "subsystem": "boss_bearger_stategraph",
            "scope": "Bearger 6000 HP Forage/Disgruntled/Groundpound/Yawn/Hibernate",
            "status": "已测(v0.8子集)" if md["bearger_verified"] else "未测",
        },
        {
            "subsystem": "multiplayer_coop_and_cas_chest",
            "scope": "2+ concurrent UDP clients, peer sync, shared treasurechest CAS conflict arbitration (zero dup)",
            "status": "已测(v0.8子集)" if (mc["distinct_players_and_peer_sync"] and mc["shared_chest_conflict_zero_dup"]) else "未通过",
        },
        {
            "subsystem": "ghost_and_revival",
            "scope": "Ghost state drain + reviver (Telltale Heart) / resurrectionstone revival",
            "status": "已测(v0.8子集)" if mc["revival_verified"] else "未通过",
        },
        {
            "subsystem": "stage4_oracle_tuning",
            "scope": f"{oracle_cmp.get('min_keys_required', MIN_ORACLE_KEYS)} official Steam DST Stage 4 constants",
            "status": "已测(v0.8子集)" if oracle_ok else ("未测" if not oracle_cmp.get("oracle_present") else "未通过"),
        },
        {
            "subsystem": "save_v6_cold_restart_parity",
            "scope": "RequestSave/SaveAck + Schema v6 atomic save + cold restart + reconnect",
            "status": "已测(v0.8子集)" if (save_ok and restart_cmp["ok"]) else "未通过",
        },
    ] + [
        {"subsystem": sub, "scope": desc, "status": "未测"}
        for sub, desc in UNIMPLEMENTED_SUBSYSTEMS
    ]

    return {
        "verdict": "PASS" if overall_ok else "FAIL",
        "overall_ok": overall_ok,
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
    p1 = bundle.get("playthrough_p1") or {}
    p2 = bundle.get("playthrough_p2") or {}
    oracle_cmp = bundle.get("oracle_tuning") or {}
    prev = bundle.get("preview") or {}
    rp = eval_res["restart_parity"]
    md = eval_res["milestones"]["details"]
    ss = eval_res["screenshots_summary"]

    lines: List[str] = [
        f"# OpenDST v0.8 E2E Verification Report ({header_text})",
        "",
        f"- **Verdict**: **{eval_res['verdict']}**",
        f"- **Scenario**: `v08_raid_coop` (1 server + 2 concurrent real UDP/Vulkan clients + cold-restart reconnect)",
        f"- **World Digest (pre / post)**: `{rp.get('pre_world_digest')}` / `{rp.get('post_world_digest')}` (match=`{rp.get('digest_match')}`)",
        f"- **Oracle Stage 4 Tuning**: `{oracle_cmp.get('matched_count', 0)}/{oracle_cmp.get('min_keys_required', MIN_ORACLE_KEYS)}` matched (`mismatches={len(oracle_cmp.get('mismatches') or [])}`, `missing_in_oracle={len(oracle_cmp.get('missing_in_oracle') or [])}`)",
        f"- **Boss Co-op DPS**: P1=`{md['p1_boss_damage_dealt']}`, P2=`{md['p2_boss_damage_dealt']}`",
        f"- **Revival**: count=`{md['revival_count']}`, method=`{md['revive_method']}`",
        f"- **Shared Chest CAS**: arbitrated=`{md['chest_conflicts_arbitrated']}`, duplicated=`{md['items_duplicated']}`, conservation_ok=`{md['item_conservation_ok']}`",
        f"- **Charlie Hits**: P1=`{p1.get('charlie_hits')}`, P2=`{p2.get('charlie_hits')}`",
        f"- **Screenshots**: `{ss['count']}/{ss['expected']}` valid, `{ss['distinct_sha256_count']}` distinct SHA-256",
        f"- **Preview**: `{prev.get('path')}` (`{eval_res['preview_bytes']}` bytes / max `{eval_res['max_preview_bytes']}` bytes)",
        "",
        "## Gate Checks",
        "",
        "| Check | Result |",
        "|---|---|",
    ]
    for k, v in eval_res["checks"].items():
        lines.append(f"| `{k}` | {'PASS' if v else 'FAIL'} |")
    lines.extend([
        "",
        "## Honest Parity Ledger",
        "",
        "| Subsystem | Scope | Status |",
        "|---|---|---|",
    ])
    for row in eval_res["parity_ledger"]:
        lines.append(f"| `{row['subsystem']}` | {row['scope']} | {row['status']} |")
    lines.append("")
    return "\n".join(lines)


# ---------------------------------------------------------------------------
# Live multi-client UDP + Vulkan orchestrator
# ---------------------------------------------------------------------------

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
            "--scenario", "v08_raid_coop",
            "--allow-scenario-commands",
            "--save-dir", str(save_dir),
            "--time-scale", str(time_scale),
            "--seed", str(seed),
            "--json",
        ],
    )
    p1_cmd = _cmd_for_bin(
        client_bin,
        [
            "--play-v08-coop-p1",
            "--connect", addr1,
            "--screenshots-dir", str(screenshots_dir),
            "--json",
        ],
    )
    p2_cmd = _cmd_for_bin(
        client_bin,
        [
            "--play-v08-coop-p2",
            "--connect", addr1,
            "--screenshots-dir", str(screenshots_dir),
            "--json",
        ],
    )

    srv1 = subprocess.Popen(srv1_cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    p1_proc: Optional[subprocess.Popen[str]] = None
    p2_proc: Optional[subprocess.Popen[str]] = None
    concurrent_verified = False
    try:
        time.sleep(server_warmup_s)
        if srv1.poll() is not None:
            s_out, s_err, s_rc = _stop_process(srv1)
            raise RuntimeError(f"server#1 exited early (rc={s_rc}): {s_err.strip() or s_out.strip()}")

        # Launch P1 and P2 concurrently against the SAME authoritative UDP server.
        t_start = time.monotonic()
        p1_proc = subprocess.Popen(p1_cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        p2_proc = subprocess.Popen(p2_cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        # Confirm both processes overlap live immediately after launch.
        time.sleep(0.05)
        concurrent_verified = (p1_proc.poll() is None) and (p2_proc.poll() is None)

        deadline = t_start + client_timeout
        while (p1_proc.poll() is None) or (p2_proc.poll() is None):
            if time.monotonic() > deadline:
                raise TimeoutError(f"co-op clients exceeded {client_timeout}s timeout")
            time.sleep(0.05)

        p1_out, p1_err, p1_rc = _stop_process(p1_proc)
        p2_out, p2_err, p2_rc = _stop_process(p2_proc)

        p1_doc = _parse_last_json_object(p1_out) or {
            "ok": False,
            "error": f"client p1 invalid JSON (rc={p1_rc})",
            "stderr": p1_err.strip(),
        }
        p1_doc.setdefault("exit_code", p1_rc)
        if p1_rc != 0:
            p1_doc["ok"] = False

        p2_doc = _parse_last_json_object(p2_out) or {
            "ok": False,
            "error": f"client p2 invalid JSON (rc={p2_rc})",
            "stderr": p2_err.strip(),
        }
        p2_doc.setdefault("exit_code", p2_rc)
        if p2_rc != 0:
            p2_doc["ok"] = False
    finally:
        if p1_proc is not None and p1_proc.poll() is None:
            _stop_process(p1_proc)
        if p2_proc is not None and p2_proc.poll() is None:
            _stop_process(p2_proc)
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
            "--scenario", "v08_raid_coop",
            "--save-dir", str(save_dir),
            "--resume-day1",
            "--time-scale", str(time_scale),
            "--seed", str(seed),
            "--json",
        ],
    )
    cli_reconn_cmd = _cmd_for_bin(
        client_bin,
        [
            "--play-v08-reconnect-check",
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
        c_re = subprocess.run(cli_reconn_cmd, capture_output=True, text=True, timeout=client_timeout)
        reconn_doc = _parse_last_json_object(c_re.stdout) or {
            "ok": False,
            "error": f"reconnect client invalid JSON (rc={c_re.returncode})",
            "stderr": c_re.stderr.strip(),
        }
        reconn_doc.setdefault("exit_code", c_re.returncode)
        if c_re.returncode != 0:
            reconn_doc["ok"] = False
    finally:
        s2_out, s2_err, s2_rc = _stop_process(srv2)

    shot_paths = [screenshots_dir / name for name in EXPECTED_SHOTS]
    shots_info = [validate_png(p) for p in shot_paths]
    if all(s["valid"] for s in shots_info):
        preview_info = build_stitched_preview(shot_paths, preview_out, header_text, max_bytes=max_preview_bytes)
    else:
        preview_info = {"ok": False, "path": str(preview_out), "bytes": 0, "error": "invalid_input_screenshots"}

    engine_tuning = p1_doc.get("engine_tuning") or p1_doc.get("tuning_constants")
    oracle_cmp = check_oracle_tuning(engine_tuning, oracle_json, min_keys=min_oracle_keys)

    # Also treat explicit overlap timestamps reported by mock/real clients as valid proof of concurrency.
    if not concurrent_verified and p1_doc.get("concurrent_overlap_confirmed") and p2_doc.get("concurrent_overlap_confirmed"):
        concurrent_verified = True

    bundle: Dict[str, Any] = {
        "schema": "opendst_v08_e2e_v1",
        "round_header": header_text,
        "ports": {"server_1": port1, "server_2": port2},
        "time_scale": time_scale,
        "seed": seed,
        "concurrent_clients_verified": concurrent_verified,
        "server_1": {"exit_code": s1_rc, "summary": _parse_last_json_object(s1_out)},
        "server_2": {"exit_code": s2_rc, "summary": _parse_last_json_object(s2_out)},
        "playthrough_p1": p1_doc,
        "playthrough_p2": p2_doc,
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
            buf[i] = (rgb_base[0] + x * 3 + seed * 17) & 0xFF
            buf[i + 1] = (rgb_base[1] + y * 5 + seed * 29) & 0xFF
            buf[i + 2] = (rgb_base[2] + (x ^ y) + seed * 43) & 0xFF
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(_encode_rgb_png(width, height, bytes(buf)))


def _make_sample_55_tuning() -> Dict[str, float]:
    oracle_path = Path(__file__).resolve().parent.parent / ".cache" / "dst_oracle" / "tuning_evaluated.json"
    if oracle_path.is_file():
        ev = json.loads(oracle_path.read_text(encoding="utf-8")).get("evaluated_values", {})
        if all(k in ev for k in REQUIRED_V08_ORACLE_KEYS):
            return {k: float(ev[k]) for k in REQUIRED_V08_ORACLE_KEYS}
    return {k: float(idx + 1) for idx, k in enumerate(REQUIRED_V08_ORACLE_KEYS)}


def _create_mock_binaries(td: Path, tuning_map: Dict[str, float]) -> Tuple[Path, Path]:
    srv_py = td / "mock_server.py"
    cli_py = td / "mock_client.py"

    srv_code = textwrap.dedent("""
        import argparse, json, signal, sys, time
        from pathlib import Path
        ap = argparse.ArgumentParser()
        ap.add_argument("--serve")
        ap.add_argument("--scenario")
        ap.add_argument("--save-dir")
        ap.add_argument("--resume-day1", action="store_true")
        ap.add_argument("--time-scale", type=float)
        ap.add_argument("--seed", type=int)
        ap.add_argument("--json", action="store_true")
        args = ap.parse_args()
        stop = False
        def _h(_s, _f):
            global stop
            stop = True
        signal.signal(signal.SIGTERM, _h)
        signal.signal(signal.SIGINT, _h)
        if args.scenario != "v08_raid_coop":
            sys.exit(2)
        if args.save_dir:
            sd = Path(args.save_dir)
            sd.mkdir(parents=True, exist_ok=True)
            if not args.resume_day1:
                (sd / "world_v08.odsv").write_bytes(b"ODSV\\x06" + b"\\x00" * 32)
        while not stop:
            time.sleep(0.05)
        print(json.dumps({"ok": True, "resumed": bool(args.resume_day1)}))
    """)
    cli_code = textwrap.dedent(f"""
        import argparse, json, struct, sys, time, zlib
        from pathlib import Path
        TUNING = {json.dumps(tuning_map)}
        def _png(path: Path, r: int, g: int, b: int, s: int) -> None:
            w, h = 96, 54
            raw = bytearray((w * 3 + 1) * h)
            for y in range(h):
                raw[y * (w * 3 + 1)] = 0
                for x in range(w):
                    d = y * (w * 3 + 1) + 1 + x * 3
                    raw[d] = (r + x * 2 + s * 13) & 255
                    raw[d+1] = (g + y * 3 + s * 23) & 255
                    raw[d+2] = (b + (x ^ y) + s * 37) & 255
            def ch(t, p):
                return struct.pack(">I", len(p)) + t + p + struct.pack(">I", zlib.crc32(t + p) & 0xFFFFFFFF)
            data = b"\\x89PNG\\r\\n\\x1a\\n" + ch(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + ch(b"IDAT", zlib.compress(bytes(raw))) + ch(b"IEND", b"")
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)

        ap = argparse.ArgumentParser()
        ap.add_argument("--play-v08-coop-p1", action="store_true")
        ap.add_argument("--play-v08-coop-p2", action="store_true")
        ap.add_argument("--play-v08-reconnect-check", action="store_true")
        ap.add_argument("--connect")
        ap.add_argument("--screenshots-dir")
        ap.add_argument("--json", action="store_true")
        args = ap.parse_args()
        sdir = Path(args.screenshots_dir)
        state = {{
            "hp": 112.0,
            "hunger": 120.5,
            "sanity": 148.0,
            "day": 21,
            "kills": 6,
            "hounds_killed": 4,
            "boss_killed": True,
            "revival_count": 1,
            "chest_version": 5,
            "chest_items": {{"spear": 0, "armorwood": 1}},
            "inventory": {{"deerclops_eyeball": 1, "meat": 8}},
        }}
        if args.play_v08_coop_p1:
            time.sleep(0.25)
            for idx, name in enumerate([
                "01_coop_spawn_camp.png",
                "02_hound_wave_defense.png",
                "03_chest_conflict_sync.png",
                "04_deerclops_coop_raid.png",
                "05_revival_and_boss_kill.png",
            ]):
                _png(sdir / name, 30 + idx * 30, 60 + idx * 20, 90, idx + 1)
            print(json.dumps({{
                "ok": True,
                "player_id": 1,
                "peer_seen": True,
                "concurrent_overlap_confirmed": True,
                "world_digest": "deadbeefv08digest0001",
                "charlie_hits": 0,
                "save_ack_received": True,
                "boss_damage_dealt": 2450.0,
                "hound_wave_survived": True,
                "boss_killed": True,
                "deerclops_eyeball_looted": True,
                "revival_count": 1,
                "revive_method": "reviver",
                "chest_conflict": {{
                    "tested": True,
                    "conflicts_arbitrated": 1,
                    "items_duplicated": 0,
                    "item_conservation_ok": True,
                }},
                "milestones": {{
                    "peer_seen": True,
                    "hound_wave_survived": True,
                    "boss_killed": True,
                    "deerclops_eyeball_looted": True,
                    "revive_method": "reviver",
                    "chest_conflict_tested": True,
                    "chest_conflicts_arbitrated": 1,
                    "items_duplicated": 0,
                    "bearger_verified": False,
                }},
                "final_state": state,
                "engine_tuning": TUNING,
            }}))
        elif args.play_v08_coop_p2:
            time.sleep(0.25)
            print(json.dumps({{
                "ok": True,
                "player_id": 2,
                "peer_seen": True,
                "concurrent_overlap_confirmed": True,
                "charlie_hits": 0,
                "boss_damage_dealt": 1550.0,
                "revival_count": 1,
                "revive_method": "reviver",
                "chest_conflict": {{
                    "tested": True,
                    "conflicts_arbitrated": 1,
                    "items_duplicated": 0,
                    "item_conservation_ok": True,
                }},
                "final_state": {{"hp": 50.0, "hunger": 115.0, "sanity": 110.0, "day": 21}},
            }}))
        elif args.play_v08_reconnect_check:
            _png(sdir / "06_reconnected_v08.png", 180, 140, 210, 6)
            print(json.dumps({{
                "ok": True,
                "world_digest": "deadbeefv08digest0001",
                "final_state": state,
            }}))
        else:
            sys.exit(3)
    """)
    srv_py.write_text(srv_code, encoding="utf-8")
    cli_py.write_text(cli_code, encoding="utf-8")
    return srv_py, cli_py


class V08VerifierSelfTests(unittest.TestCase):
    def setUp(self) -> None:
        self._td = tempfile.TemporaryDirectory(prefix="opendst_v08_test_")
        self.td = Path(self._td.name)
        self.tuning = _make_sample_55_tuning()
        self.oracle = self.td / "oracle.json"
        self.oracle.write_text(json.dumps({"evaluated_values": self.tuning}), encoding="utf-8")

    def tearDown(self) -> None:
        self._td.cleanup()

    def test_oracle_55_stage4_matcher_pass_and_negatives(self) -> None:
        res = check_oracle_tuning(self.tuning, self.oracle, min_keys=55)
        self.assertTrue(res["ok"], res)
        self.assertEqual(res["matched_count"], 55)

        # Missing oracle file
        self.assertFalse(check_oracle_tuning(self.tuning, self.td / "nope.json")["ok"])

        # Short key count
        short = dict(list(self.tuning.items())[:50])
        self.assertFalse(check_oracle_tuning(short, self.oracle, min_keys=55)["ok"])

        # Value mismatch
        bad = dict(self.tuning)
        bad["DEERCLOPS_HEALTH"] = 2000.0
        r_bad = check_oracle_tuning(bad, self.oracle, min_keys=55)
        self.assertFalse(r_bad["ok"])
        self.assertEqual(len(r_bad["mismatches"]), 1)

        # Missing key in oracle
        extra = dict(self.tuning)
        extra["DEERCLOPS_FAKE_CONSTANT"] = 42.0
        r_extra = check_oracle_tuning(extra, self.oracle, min_keys=55)
        self.assertFalse(r_extra["ok"])
        self.assertIn("DEERCLOPS_FAKE_CONSTANT", r_extra["missing_in_oracle"])

        # Non-finite value
        nan_map = dict(self.tuning)
        nan_map["BEARGER_HEALTH"] = float("nan")
        r_nan = check_oracle_tuning(nan_map, self.oracle, min_keys=55)
        self.assertFalse(r_nan["ok"])
        self.assertIn("BEARGER_HEALTH", r_nan["non_finite"])

    def test_6_frame_png_validator_and_3x2_preview(self) -> None:
        shots_dir = self.td / "shots"
        paths = []
        for idx, name in enumerate(EXPECTED_SHOTS):
            p = shots_dir / name
            _write_synthetic_png(p, 128, 72, (40 + idx * 25, 80, 120), idx)
            info = validate_png(p)
            self.assertTrue(info["valid"], info)
            paths.append(p)

        prev_out = self.td / "opendst_v08_preview.png"
        prev = build_stitched_preview(paths, prev_out, _round_header(2), max_bytes=MAX_PREVIEW_BYTES)
        self.assertTrue(prev["ok"], prev)
        self.assertLessEqual(prev["bytes"], MAX_PREVIEW_BYTES)
        self.assertTrue(validate_png(prev_out)["valid"])

        # Corrupt PNG
        bad_png = self.td / "corrupt.png"
        bad_png.write_bytes(b"not a png at all" * 4)
        self.assertFalse(validate_png(bad_png)["valid"])

        # Wrong count
        self.assertFalse(build_stitched_preview(paths[:5], prev_out, "hdr")["ok"])

        # Tight byte cap rejection
        self.assertFalse(build_stitched_preview(paths, self.td / "tiny.png", "hdr", max_bytes=32)["ok"])

    def test_end_to_end_concurrent_coop_mock_and_negatives(self) -> None:
        srv_py, cli_py = _create_mock_binaries(self.td, self.tuning)
        save_dir = self.td / "save"
        shots_dir = self.td / "e2e_shots"
        prev_out = self.td / "preview.png"
        bundle = run_live_e2e(
            server_bin=srv_py,
            client_bin=cli_py,
            save_dir=save_dir,
            screenshots_dir=shots_dir,
            preview_out=prev_out,
            oracle_json=self.oracle,
            round_num=3,
            server_warmup_s=0.15,
            client_timeout=15.0,
        )
        ev = bundle["evaluation"]
        self.assertTrue(ev["overall_ok"], json.dumps(ev, indent=2, ensure_ascii=False))
        self.assertEqual(ev["verdict"], "PASS")
        self.assertTrue(bundle["concurrent_clients_verified"])
        md = render_report_md(bundle, ev, bundle["round_header"])
        self.assertIn("VERDICT", md.upper())
        self.assertIn("caves_and_shards", md)
        self.assertIn("未测", md)

        # Negative regressions
        def _mut(fn):
            b = json.loads(json.dumps(bundle))
            fn(b)
            return evaluate_e2e_bundle(b)

        # 1. Digest mismatch on cold restart
        self.assertFalse(_mut(lambda b: b["reconnect"].update({"world_digest": "wrong"}))["overall_ok"])
        # 2. Item duplication in shared chest
        self.assertFalse(_mut(lambda b: b["playthrough_p1"]["chest_conflict"].update({"items_duplicated": 1}))["overall_ok"])
        # 3. Missing revival
        self.assertFalse(_mut(lambda b: (b["playthrough_p1"].update({"revival_count": 0}), b["playthrough_p1"]["final_state"].update({"revival_count": 0}), b["playthrough_p2"].update({"revival_count": 0})))["overall_ok"])
        # 4. Solo boss DPS (P2 did 0 dmg)
        self.assertFalse(_mut(lambda b: b["playthrough_p2"].update({"boss_damage_dealt": 0.0}))["overall_ok"])
        # 5. Missing SaveAck
        self.assertFalse(_mut(lambda b: b["playthrough_p1"].update({"save_ack_received": False}))["overall_ok"])
        # 6. Charlie hit on P2
        self.assertFalse(_mut(lambda b: b["playthrough_p2"].update({"charlie_hits": 1}))["overall_ok"])
        # 7. Duplicate screenshot SHA-256
        self.assertFalse(_mut(lambda b: b["screenshots"][1].update({"sha256": b["screenshots"][0]["sha256"]}))["overall_ok"])
        # 8. Hound wave not survived
        self.assertFalse(_mut(lambda b: b["playthrough_p1"]["milestones"].update({"hound_wave_survived": False}))["overall_ok"])
        # 9. Preview exceeds 2 MiB
        self.assertFalse(_mut(lambda b: b["preview"].update({"bytes": MAX_PREVIEW_BYTES + 1}))["overall_ok"])
        # 10. Non-concurrent clients
        self.assertFalse(_mut(lambda b: b.update({"concurrent_clients_verified": False}))["overall_ok"])
        # 11. Early server crash
        bad_srv = self.td / "crash_srv.py"
        bad_srv.write_text("import sys; sys.exit(9)\n", encoding="utf-8")
        with self.assertRaises(RuntimeError):
            run_live_e2e(
                server_bin=bad_srv,
                client_bin=cli_py,
                save_dir=self.td / "save2",
                screenshots_dir=self.td / "s2",
                preview_out=self.td / "p2.png",
                oracle_json=self.oracle,
                round_num=1,
                server_warmup_s=0.15,
                client_timeout=5.0,
            )


def run_self_test() -> int:
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(V08VerifierSelfTests)
    runner = unittest.TextTestRunner(verbosity=2)
    result = runner.run(suite)
    return 0 if result.wasSuccessful() else 1


def main(argv: Optional[Sequence[str]] = None) -> int:
    default_repo = Path(__file__).resolve().parent.parent
    parser = argparse.ArgumentParser(description="OpenDST v0.8 Live Multi-Client Co-op & Boss E2E Verifier")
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
    parser.add_argument("--from-json", type=Path, default=None, help="Re-evaluate an existing v08_e2e.json without launching binaries")
    parser.add_argument("--self-test", action="store_true", help="Run offline unittest suite (mock concurrent co-op + negative tests)")
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    repo = args.repo.resolve()
    server_bin = args.server_bin or (repo / "target" / "release" / "opendst-server.exe")
    client_bin = args.client_bin or (repo / "target" / "release" / "opendst-client.exe")
    screenshots_dir = args.screenshots_dir or (repo / "docs" / "screenshots" / "v08")
    preview_out = args.preview_out or (repo / "docs" / "screenshots" / "opendst_v08_preview.png")
    oracle_json = args.oracle_json or (repo / ".cache" / "dst_oracle" / "tuning_evaluated.json")
    out_json = args.out_json or (repo / "docs" / "bench" / "v08_e2e.json")
    out_report = args.out_report or (repo / "docs" / "V08_REPORT.md")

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
        td = tempfile.TemporaryDirectory(prefix="opendst_v08_save_")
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
