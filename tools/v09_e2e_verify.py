#!/usr/bin/env python3
"""OpenDST v0.9 Live Dual-Shard Caves Migration, Survival & Scale E2E Verifier.

Python 3.12 stdlib (with Pillow acceleration for crisp 3x2 watermarked contact sheets;
falls back cleanly to pure-Python PNG decode/resize/stitch/encode if Pillow is absent).

Orchestrates live dual-shard Forest (`Master`) <-> Caves (`Caves`) playthrough:
  1. Allocates free localhost UDP ports for Master #1, Caves #1, and shard IPC #1.
  2. Launches live Master shard (`--shard-role master --scenario v09_caves_master`) and
     live Caves shard (`--shard-role caves --scenario v09_caves_under`).
  3. Launches live Vulkan opendst-client.exe (`--play-v09-shard-e2e --connect 127.0.0.1:<m1>
     --screenshots-dir <dir> --json`):
       01_forest_sinkhole.png -> enter sinkhole -> 02_caves_arrival_dark.png
       -> pick lightbulb & light lantern -> 03_lantern_lightbulbs.png
       -> bat combat & earthquake -> 04_bat_combat_quake.png
       -> exit to Forest & save both shards -> 05_forest_return_save.png.
  4. Stops both shard servers cleanly in `finally`, inspects atomic save dirs & WAL
     (no stuck `InFlight` / `PendingOut` entries).
  5. Cold-restarts BOTH Master #2 and Caves #2 on fresh ports with `--resume-day1`
     against the same save dirs.
  6. Launches live Vulkan opendst-client.exe (`--play-v09-reconnect-check --connect ...`)
     -> 06_reconnected_dual_shard.png, verifying bit-exact `world_digest` parity on
     BOTH shards and zero item duplication across the entire lifecycle.
  7. Validates 6 distinct PNGs and builds <= 2 MiB watermarked 3x2 contact sheet
     (`docs/screenshots/opendst_v09_preview.png`, banner `Round N | YYYY-MM-DD HH:MM`).
  8. Cross-checks official Steam DST Stage 5 cave constants against
     `.cache/dst_oracle/tuning_evaluated.json` (`evaluated_values`) and cave `GROUND`
     tile IDs against `.cache/dst_oracle/world_tiles.json`.
  9. Optionally validates a full-production-path scale matrix JSON (`--perf-matrix-json`)
     per v0.4 §6/§7 rules (strict env separation, short-window warning, honest 70k status).
 10. Emits `docs/bench/v09_e2e.json` and `docs/V09_REPORT.md`.

License: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import secrets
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
MIN_ORACLE_KEYS = 33
DEFAULT_TIME_SCALE = 8.0
DEFAULT_SEED = 1337
FULL_SUSTAIN_REF_SECS = 1800.0

EXPECTED_SHOTS: Tuple[str, ...] = (
    "01_forest_sinkhole.png",
    "02_caves_arrival_dark.png",
    "03_lantern_lightbulbs.png",
    "04_bat_combat_quake.png",
    "05_forest_return_save.png",
    "06_reconnected_dual_shard.png",
)
SHOT_LABELS: Tuple[str, ...] = (
    "01_forest_sinkhole",
    "02_caves_arrival_dark",
    "03_lantern_lightbulbs",
    "04_bat_combat_quake",
    "05_forest_return_save",
    "06_reconnected_dual_shard",
)

# 33 core Stage 5 official Steam DST constants (all verified in tuning_evaluated.json).
REQUIRED_V09_ORACLE_KEYS: Tuple[str, ...] = (
    "BAT_ATTACK_DIST",
    "BAT_ATTACK_PERIOD",
    "BAT_DAMAGE",
    "BAT_ESCAPE_RADIUS",
    "BAT_ESCAPE_TIME",
    "BAT_HEALTH",
    "BAT_HIT_DIST",
    "BAT_TARGET_DIST",
    "BAT_WALK_SPEED",
    "BATCAVE_MAX_CHILDREN",
    "BATCAVE_REGEN_PERIOD",
    "BATCAVE_SPAWN_PERIOD",
    "BUNNYMAN_DAMAGE",
    "BUNNYMAN_HEALTH",
    "CAVEIN_BOULDER_MINE",
    "CAVE_ENTRANCE_BATS_MAX_CHILDREN",
    "CAVE_LIGHT_WAKE_TIME",
    "CAVES_MOISTURE_MULT",
    "CAVES_TEMP_LOCUS",
    "CAVES_TEMP_MULT",
    "FLOWER_CAVE_LIGHT_TIME",
    "FLOWER_CAVE_RECHARGE_TIME",
    "LANTERN_LIGHTTIME",
    "MINERHAT_LIGHTTIME",
    "MONKEY_HEALTH",
    "MONKEY_MELEE_DAMAGE",
    "QUAKE_BLOCKER_RANGE",
    "QUAKE_FREQUENCY_MULTIPLIER",
    "SANITY_NIGHT_DARK",
    "SANITY_NIGHT_LIGHT",
    "WORM_ATTACK_PERIOD",
    "WORM_DAMAGE",
    "WORM_HEALTH",
)

# Official cave GROUND tile IDs from .cache/dst_oracle/world_tiles.json
REQUIRED_CAVE_TILES: Dict[str, int] = {
    "CAVE": 13,
    "FUNGUS": 14,
    "SINKHOLE": 15,
    "UNDERROCK": 16,
    "MUD": 17,
    "BRICK": 18,
    "TILES": 20,
}

# Unimplemented or separately tracked subsystems kept explicitly `未测` in honest ledger.
UNIMPLEMENTED_SUBSYSTEMS: Tuple[Tuple[str, str], ...] = (
    ("ruins_reset_and_ancient_boss", "Ancient Fuelweaver, ruins reset loop, nightmare cycle"),
    ("ocean_and_sailing", "Boats, waves, sea stacks, lunar island, water physics"),
    ("worldgen_full_caves", "Full multi-biome cave/ruins task-set generation beyond v09_caves_under"),
    ("full_creature_roster_and_skins", "Complete DST creature roster, boss brains, skins & cosmetics"),
    ("workshop_sidecar_isolation", "External mod compatibility sidecar (Stage 6 v1.0)"),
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
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def pick_free_udp_port(exclude: Sequence[int] = ()) -> int:
    excl = set(exclude)
    for _ in range(32):
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.bind(("127.0.0.1", 0))
            port = int(s.getsockname()[1])
        if port not in excl:
            return port
    raise RuntimeError("failed to allocate distinct free UDP port")


def _parse_last_json_object(raw: str) -> Optional[Dict[str, Any]]:
    text = (raw or "").strip()
    if not text:
        return None
    try:
        parsed = json.loads(text)
        if isinstance(parsed, dict):
            return parsed
    except json.JSONDecodeError:
        pass
    for line in reversed(text.splitlines()):
        line = line.strip()
        if not (line.startswith("{") and line.endswith("}")):
            continue
        try:
            parsed = json.loads(line)
            if isinstance(parsed, dict):
                return parsed
        except json.JSONDecodeError:
            continue
    return None


def _cmd_for_bin(bin_path: Path, extra_args: Sequence[str]) -> List[str]:
    if bin_path.suffix.lower() == ".py":
        return [sys.executable, str(bin_path), *extra_args]
    return [str(bin_path), *extra_args]


def _stop_process(proc: subprocess.Popen[str], timeout: float = 5.0) -> Tuple[str, str, int]:
    if proc.poll() is None:
        proc.terminate()
        try:
            out, err = proc.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            proc.kill()
            out, err = proc.communicate(timeout=timeout)
    else:
        out, err = proc.communicate(timeout=timeout)
    return out or "", err or "", int(proc.returncode if proc.returncode is not None else -1)


# ---------------------------------------------------------------------------
# PNG validation & <= 2 MiB watermarked 3x2 contact sheet builder
# ---------------------------------------------------------------------------

def validate_png(path: Path) -> Dict[str, Any]:
    info: Dict[str, Any] = {
        "name": path.name,
        "path": str(path),
        "exists": path.is_file(),
        "bytes": 0,
        "width": 0,
        "height": 0,
        "sha256": None,
        "valid": False,
        "error": None,
    }
    if not path.is_file():
        info["error"] = "missing"
        return info
    data = path.read_bytes()
    info["bytes"] = len(data)
    if len(data) < 33:
        info["error"] = "too_small"
        return info
    if not data.startswith(PNG_SIG):
        info["error"] = "bad_png_signature"
        return info
    ihdr_len = struct.unpack(">I", data[8:12])[0]
    ihdr_type = data[12:16]
    if ihdr_type != b"IHDR" or ihdr_len != 13:
        info["error"] = "bad_ihdr"
        return info
    w, h = struct.unpack(">II", data[16:24])
    if w <= 0 or h <= 0:
        info["error"] = "zero_dimensions"
        return info
    if HAS_PIL:
        try:
            with Image.open(path) as im:
                im.load()
                w, h = im.size
        except Exception as exc:
            info["error"] = f"pil_decode_error: {exc}"
            return info
    info["width"] = int(w)
    info["height"] = int(h)
    info["sha256"] = hashlib.sha256(data).hexdigest()
    info["valid"] = True
    return info


def _png_chunk(tag: bytes, payload: bytes) -> bytes:
    crc = zlib.crc32(tag + payload) & 0xFFFFFFFF
    return struct.pack(">I", len(payload)) + tag + payload + struct.pack(">I", crc)


def _encode_rgb_png(width: int, height: int, rgb: bytes) -> bytes:
    stride = width * 3
    raw = bytearray()
    for y in range(height):
        raw.append(0)
        start = y * stride
        raw.extend(rgb[start : start + stride])
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    idat = zlib.compress(bytes(raw), level=6)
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
        raise ValueError(f"invalid PNG signature: {path}")
    pos = 8
    width = height = bit_depth = color_type = 0
    idat_parts: List[bytes] = []
    while pos + 8 <= len(data):
        length = struct.unpack(">I", data[pos : pos + 4])[0]
        ctype = data[pos + 4 : pos + 8]
        chunk = data[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if ctype == b"IHDR":
            width, height, bit_depth, color_type, _, _, _ = struct.unpack(">IIBBBBB", chunk)
        elif ctype == b"IDAT":
            idat_parts.append(chunk)
        elif ctype == b"IEND":
            break
    if bit_depth != 8 or color_type not in (2, 6):
        raise ValueError(f"unsupported PNG format (depth={bit_depth}, color={color_type})")
    bpp = 3 if color_type == 2 else 4
    raw = zlib.decompress(b"".join(idat_parts))
    stride = width * bpp
    recon = bytearray(height * stride)
    src = 0
    for y in range(height):
        flt = raw[src]
        src += 1
        row_off = y * stride
        prev_off = (y - 1) * stride
        for x in range(stride):
            val = raw[src]
            src += 1
            a = recon[row_off + x - bpp] if x >= bpp else 0
            b = recon[prev_off + x] if y > 0 else 0
            c = recon[prev_off + x - bpp] if (y > 0 and x >= bpp) else 0
            if flt == 0:
                recon[row_off + x] = val
            elif flt == 1:
                recon[row_off + x] = (val + a) & 0xFF
            elif flt == 2:
                recon[row_off + x] = (val + b) & 0xFF
            elif flt == 3:
                recon[row_off + x] = (val + ((a + b) >> 1)) & 0xFF
            elif flt == 4:
                recon[row_off + x] = (val + _paeth(a, b, c)) & 0xFF
            else:
                raise ValueError(f"unsupported PNG filter: {flt}")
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
            di = (y * nw + x) * 3
            si = (sy * w + sx) * 3
            out[di : di + 3] = rgb[si : si + 3]
    return bytes(out)


def _stitch_with_pillow(
    shot_paths: Sequence[Path],
    out_path: Path,
    header_text: str,
    max_bytes: int,
) -> Dict[str, Any]:
    out_path.parent.mkdir(parents=True, exist_ok=True)
    font = ImageFont.load_default()
    banner_h = 44
    label_h = 24
    pad = 10
    bg = (16, 18, 24)
    banner_bg = (26, 32, 46)
    border_col = (74, 88, 120)
    text_col = (238, 242, 250)

    loaded: List[Image.Image] = []
    for p in shot_paths:
        with Image.open(p) as im:
            loaded.append(im.convert("RGB"))

    candidate_widths = (640, 560, 480, 400, 320, 240, 192, 128)
    last_bytes = 0
    for cell_w in candidate_widths:
        cell_h = max(90, int(round(cell_w * 9 / 16)))
        canvas_w = pad + 3 * (cell_w + pad)
        canvas_h = banner_h + pad + 2 * (label_h + cell_h + pad)
        canvas = Image.new("RGB", (canvas_w, canvas_h), bg)
        draw = ImageDraw.Draw(canvas)
        draw.rectangle([0, 0, canvas_w, banner_h], fill=banner_bg)
        draw.text((12, 14), f"OpenDST v0.9 E2E  |  {header_text}", fill=text_col, font=font)

        for idx, img in enumerate(loaded):
            col = idx % 3
            row = idx // 3
            x0 = pad + col * (cell_w + pad)
            y0 = banner_h + pad + row * (label_h + cell_h + pad)
            draw.rectangle([x0, y0, x0 + cell_w, y0 + label_h], fill=(32, 38, 52))
            draw.text((x0 + 6, y0 + 5), SHOT_LABELS[idx], fill=(215, 226, 246), font=font)
            resized = img.resize((cell_w, cell_h), Image.Resampling.LANCZOS)
            canvas.paste(resized, (x0, y0 + label_h))
            draw.rectangle([x0, y0, x0 + cell_w, y0 + label_h + cell_h], outline=border_col, width=1)

        canvas.save(out_path, format="PNG", optimize=True, compress_level=9)
        last_bytes = out_path.stat().st_size
        if last_bytes <= max_bytes:
            return {
                "ok": True,
                "path": str(out_path),
                "bytes": last_bytes,
                "width": canvas_w,
                "height": canvas_h,
                "banner": header_text,
                "renderer": "pillow",
            }
    return {
        "ok": False,
        "path": str(out_path),
        "bytes": last_bytes,
        "max_bytes": max_bytes,
        "banner": header_text,
        "renderer": "pillow",
        "error": f"preview exceeds max_bytes ({last_bytes} > {max_bytes})",
    }


def _stitch_pure_python(
    shot_paths: Sequence[Path],
    out_path: Path,
    header_text: str,
    max_bytes: int,
) -> Dict[str, Any]:
    out_path.parent.mkdir(parents=True, exist_ok=True)
    decoded = [_decode_png_rgb(p) for p in shot_paths]
    banner_h = 28
    pad = 8
    last_bytes = 0
    for cell_w in (480, 360, 280, 200, 140, 96):
        cell_h = max(60, (cell_w * 9) // 16)
        cw = pad + 3 * (cell_w + pad)
        ch = banner_h + pad + 2 * (cell_h + pad)
        canvas = bytearray(cw * ch * 3)
        for y in range(banner_h):
            off = y * cw * 3
            for x in range(cw):
                canvas[off + x * 3 : off + x * 3 + 3] = (26, 32, 46)
        for idx, (w, h, rgb) in enumerate(decoded):
            col = idx % 3
            row = idx // 3
            x0 = pad + col * (cell_w + pad)
            y0 = banner_h + pad + row * (cell_h + pad)
            tile = _resize_rgb_nn(w, h, rgb, cell_w, cell_h)
            for ty in range(cell_h):
                src_i = ty * cell_w * 3
                dst_i = ((y0 + ty) * cw + x0) * 3
                canvas[dst_i : dst_i + cell_w * 3] = tile[src_i : src_i + cell_w * 3]
        png_bytes = _encode_rgb_png(cw, ch, bytes(canvas))
        out_path.write_bytes(png_bytes)
        last_bytes = len(png_bytes)
        if last_bytes <= max_bytes:
            return {
                "ok": True,
                "path": str(out_path),
                "bytes": last_bytes,
                "width": cw,
                "height": ch,
                "banner": header_text,
                "renderer": "pure_python",
            }
    return {
        "ok": False,
        "path": str(out_path),
        "bytes": last_bytes,
        "max_bytes": max_bytes,
        "banner": header_text,
        "renderer": "pure_python",
        "error": f"preview exceeds max_bytes ({last_bytes} > {max_bytes})",
    }


def build_stitched_preview(
    shot_paths: Sequence[Path],
    out_path: Path,
    header_text: str,
    max_bytes: int = MAX_PREVIEW_BYTES,
) -> Dict[str, Any]:
    if len(shot_paths) != len(EXPECTED_SHOTS):
        return {
            "ok": False,
            "path": str(out_path),
            "bytes": 0,
            "error": f"expected {len(EXPECTED_SHOTS)} shots, got {len(shot_paths)}",
        }
    if HAS_PIL:
        return _stitch_with_pillow(shot_paths, out_path, header_text, max_bytes)
    return _stitch_pure_python(shot_paths, out_path, header_text, max_bytes)


# ---------------------------------------------------------------------------
# Save directory & WAL inspection
# ---------------------------------------------------------------------------

def inspect_shard_save_dir(save_dir: Path, shard_name: str) -> Dict[str, Any]:
    res: Dict[str, Any] = {
        "shard": shard_name,
        "path": str(save_dir),
        "exists": save_dir.is_dir(),
        "files": [],
        "tmp_leftovers": [],
        "stuck_wal_entries": [],
        "save_version": None,
        "ok": False,
    }
    if not save_dir.is_dir():
        return res
    files = sorted(p for p in save_dir.iterdir() if p.is_file())
    res["files"] = [p.name for p in files]
    res["tmp_leftovers"] = [p.name for p in files if p.name.endswith(".tmp")]
    for p in files:
        if p.name.endswith(".wal.json") or p.name == "migration_wal.json":
            try:
                wal = json.loads(p.read_text(encoding="utf-8"))
                entries = wal if isinstance(wal, list) else wal.get("entries", [])
                for e in entries:
                    if isinstance(e, dict) and e.get("state") in ("PendingOut", "InFlight", "Staging"):
                        res["stuck_wal_entries"].append(e)
            except Exception as exc:
                res["stuck_wal_entries"].append({"file": p.name, "parse_error": str(exc)})
        if p.suffix.lower() in (".odsv", ".bin", ".sav"):
            data = p.read_bytes()
            if len(data) >= 8 and data[:4] == b"ODSV":
                res["save_version"] = struct.unpack("<I", data[4:8])[0]
    committed = [p for p in files if not p.name.endswith(".tmp")]
    schema_ok = res["save_version"] is None or int(res["save_version"]) >= 7
    res["ok"] = bool(committed) and not res["tmp_leftovers"] and not res["stuck_wal_entries"] and schema_ok
    return res


# ---------------------------------------------------------------------------
# Zero item duplication, migration, cave survival & dual-shard parity checks
# ---------------------------------------------------------------------------

def _counts_map(raw: Any) -> Dict[str, int]:
    if not isinstance(raw, dict):
        return {}
    out: Dict[str, int] = {}
    for k, v in raw.items():
        if isinstance(v, (int, float)) and not isinstance(v, bool):
            out[str(k)] = int(v)
    return out


def check_item_ledger_no_duplication(play_doc: Dict[str, Any], reconn_doc: Dict[str, Any]) -> Dict[str, Any]:
    """Verify exact item conservation & zero duplication across Forest -> Caves -> Forest -> Restart."""
    ledger = play_doc.get("item_ledger") if isinstance(play_doc.get("item_ledger"), dict) else {}
    pre = _counts_map(ledger.get("pre_enter_forest"))
    acquired = _counts_map(ledger.get("acquired"))
    consumed = _counts_map(ledger.get("consumed"))
    post_return = _counts_map(ledger.get("post_return_forest"))
    post_reconn = _counts_map(
        (reconn_doc.get("item_ledger") or {}).get("post_reconnect")
        or (reconn_doc.get("final_state") or {}).get("inventory_counts")
    )

    duplicate_uids = ledger.get("duplicate_item_uids", [])
    dup_uid_count = len(duplicate_uids) if isinstance(duplicate_uids, list) else int(duplicate_uids or 0)
    max_shards = int(ledger.get("max_simultaneous_shards_for_player", 0) or 0)

    mismatches: List[str] = []
    if not pre:
        mismatches.append("missing_item_ledger_pre_enter_forest")
    if not post_return:
        mismatches.append("missing_item_ledger_post_return_forest")
    if not post_reconn:
        mismatches.append("missing_item_ledger_post_reconnect")

    all_keys = sorted(set(pre) | set(acquired) | set(consumed) | set(post_return) | set(post_reconn))
    conservation_diffs: Dict[str, Dict[str, int]] = {}
    for k in all_keys:
        expected = pre.get(k, 0) + acquired.get(k, 0) - consumed.get(k, 0)
        got_ret = post_return.get(k, 0)
        got_rec = post_reconn.get(k, 0)
        if expected != got_ret or got_ret != got_rec:
            conservation_diffs[k] = {
                "expected": expected,
                "post_return": got_ret,
                "post_reconnect": got_rec,
            }
            mismatches.append(f"item_conservation:{k}:exp={expected},ret={got_ret},rec={got_rec}")

    if dup_uid_count != 0:
        mismatches.append(f"duplicate_item_uids={dup_uid_count}")
    if max_shards != 1:
        mismatches.append(f"max_simultaneous_shards_for_player={max_shards}(req=1)")

    return {
        "ok": len(mismatches) == 0,
        "item_kinds_checked": len(all_keys),
        "duplicate_uid_count": dup_uid_count,
        "max_simultaneous_shards_for_player": max_shards,
        "conservation_diffs": conservation_diffs,
        "mismatches": mismatches,
    }


def check_dual_shard_milestones(play_doc: Dict[str, Any]) -> Dict[str, Any]:
    mig = play_doc.get("migration") if isinstance(play_doc.get("migration"), dict) else {}
    cave = play_doc.get("cave_survival") if isinstance(play_doc.get("cave_survival"), dict) else {}
    st = play_doc.get("final_state") if isinstance(play_doc.get("final_state"), dict) else {}

    epochs = mig.get("epochs", [])
    epochs_increasing = (
        isinstance(epochs, list)
        and len(epochs) >= 2
        and all(isinstance(x, int) and not isinstance(x, bool) for x in epochs)
        and all(epochs[i] < epochs[i + 1] for i in range(len(epochs) - 1))
    )

    checks: Dict[str, bool] = {
        "entered_cave": bool(mig.get("entered_cave")),
        "exited_cave": bool(mig.get("exited_cave")),
        "migration_count_ge_2": int(mig.get("migration_count", 0) or 0) >= 2,
        "migration_epochs_increasing": epochs_increasing,
        "returned_to_master": str(mig.get("active_shard_after", "")).lower() == "master",
        "no_rollback_errors": int(mig.get("rollback_errors", 0) or 0) == 0,
        "player_not_on_both_shards": not bool(mig.get("player_on_both_shards", False)),
        "lightbulb_picked": int(cave.get("lightbulb_picked", 0) or 0) >= 1,
        "lantern_equipped": bool(cave.get("lantern_equipped")),
        "lantern_lit_in_cave": bool(cave.get("lantern_lit_in_cave")),
        "sanity_drain_verified": bool(cave.get("sanity_drain_verified")),
        "bat_encountered_or_killed": int(cave.get("bats_killed", 0) or 0) >= 1 or bool(cave.get("bat_encountered")),
        "earthquake_observed": bool(cave.get("earthquake_observed")),
        "charlie_hits_zero": int(cave.get("charlie_hits", st.get("charlie_hits", -1))) == 0,
        "save_ack_master": bool(play_doc.get("save_ack_master")),
        "save_ack_caves": bool(play_doc.get("save_ack_caves")),
    }
    failed = [k for k, ok in checks.items() if not ok]
    return {"ok": len(failed) == 0, "checks": checks, "failed": failed}


def compare_dual_shard_restart_parity(play_doc: Dict[str, Any], reconn_doc: Dict[str, Any]) -> Dict[str, Any]:
    pre_dig = play_doc.get("shard_digests") if isinstance(play_doc.get("shard_digests"), dict) else {}
    post_dig = reconn_doc.get("shard_digests") if isinstance(reconn_doc.get("shard_digests"), dict) else {}

    m_pre = pre_dig.get("master") or play_doc.get("master_world_digest")
    m_post = post_dig.get("master") or reconn_doc.get("master_world_digest")
    c_pre = pre_dig.get("caves") or play_doc.get("caves_world_digest")
    c_post = post_dig.get("caves") or reconn_doc.get("caves_world_digest")

    master_match = bool(m_pre) and bool(m_post) and m_pre == m_post
    caves_match = bool(c_pre) and bool(c_post) and c_pre == c_post

    st_pre = play_doc.get("final_state") if isinstance(play_doc.get("final_state"), dict) else {}
    st_post = reconn_doc.get("final_state") if isinstance(reconn_doc.get("final_state"), dict) else {}

    state_fields = ("hp", "hunger", "sanity", "day", "hands_item", "head_item", "body_item", "tech_tier", "prototyped_mask", "migration_epoch")
    state_diffs: Dict[str, Dict[str, Any]] = {}
    for f in state_fields:
        if f in st_pre or f in st_post:
            if st_pre.get(f) != st_post.get(f):
                state_diffs[f] = {"pre": st_pre.get(f), "post": st_post.get(f)}

    ok = master_match and caves_match and not state_diffs
    return {
        "ok": ok,
        "master_digest_match": master_match,
        "caves_digest_match": caves_match,
        "master_pre": m_pre,
        "master_post": m_post,
        "caves_pre": c_pre,
        "caves_post": c_post,
        "state_diffs": state_diffs,
    }


# ---------------------------------------------------------------------------
# Oracle constant & cave tile verification
# ---------------------------------------------------------------------------

def check_oracle_tuning(
    engine_tuning: Any,
    oracle_json: Optional[Path],
    min_keys: int = MIN_ORACLE_KEYS,
    rel_tol: float = 1e-6,
) -> Dict[str, Any]:
    res: Dict[str, Any] = {
        "ok": False,
        "oracle_path": str(oracle_json) if oracle_json else None,
        "engine_key_count": 0,
        "matched_count": 0,
        "mismatches": [],
        "missing_in_oracle": [],
        "missing_required_keys": [],
        "non_finite_keys": [],
        "min_keys_required": min_keys,
    }
    if not isinstance(engine_tuning, dict) or not engine_tuning:
        res["mismatches"].append("missing_engine_tuning")
        return res
    res["engine_key_count"] = len(engine_tuning)

    if oracle_json is None or not oracle_json.is_file():
        res["mismatches"].append("missing_oracle_json")
        return res
    try:
        oracle_doc = json.loads(oracle_json.read_text(encoding="utf-8"))
        ev = oracle_doc.get("evaluated_values", {})
    except Exception as exc:
        res["mismatches"].append(f"oracle_parse_error:{exc}")
        return res

    if not isinstance(ev, dict):
        res["mismatches"].append("oracle_evaluated_values_invalid")
        return res

    for req_k in REQUIRED_V09_ORACLE_KEYS:
        if req_k not in engine_tuning:
            res["missing_required_keys"].append(req_k)

    for k, val in sorted(engine_tuning.items()):
        if not _is_finite_number(val):
            res["non_finite_keys"].append(k)
            continue
        if k not in ev or not _is_finite_number(ev[k]):
            res["missing_in_oracle"].append(k)
            continue
        expected = float(ev[k])
        actual = float(val)
        tol = max(rel_tol, abs(expected) * rel_tol)
        if abs(actual - expected) <= tol:
            res["matched_count"] += 1
        else:
            res["mismatches"].append({"key": k, "expected": expected, "actual": actual})

    res["ok"] = (
        res["matched_count"] >= min_keys
        and not res["mismatches"]
        and not res["missing_in_oracle"]
        and not res["missing_required_keys"]
        and not res["non_finite_keys"]
    )
    return res


def check_cave_world_tiles(world_tiles_json: Optional[Path]) -> Dict[str, Any]:
    res: Dict[str, Any] = {
        "ok": False,
        "path": str(world_tiles_json) if world_tiles_json else None,
        "checked": 0,
        "mismatches": [],
    }
    if world_tiles_json is None or not world_tiles_json.is_file():
        res["mismatches"].append("missing_world_tiles_json")
        return res
    try:
        doc = json.loads(world_tiles_json.read_text(encoding="utf-8"))
        tiles = doc.get("tiles", {})
    except Exception as exc:
        res["mismatches"].append(f"world_tiles_parse_error:{exc}")
        return res
    for name, expected_id in REQUIRED_CAVE_TILES.items():
        res["checked"] += 1
        actual = tiles.get(name)
        if actual != expected_id:
            res["mismatches"].append({"tile": name, "expected": expected_id, "actual": actual})
    res["ok"] = len(res["mismatches"]) == 0
    return res


# ---------------------------------------------------------------------------
# Optional v0.4 §6/§7 full-production-path scale matrix check
# ---------------------------------------------------------------------------

def check_perf_matrix(perf_json: Optional[Path]) -> Dict[str, Any]:
    if perf_json is None:
        return {"provided": False, "ok": True, "note": "not_provided"}
    if not perf_json.is_file():
        return {"provided": True, "ok": False, "error": f"missing_perf_json:{perf_json}"}
    doc = json.loads(perf_json.read_text(encoding="utf-8"))
    env_class = doc.get("env_class")
    sustain_s = float(doc.get("sustain_secs", 0.0) or 0.0)
    full_prod = bool(doc.get("full_production_path", False))
    cells = doc.get("cells", [])
    warnings: List[str] = []
    errors: List[str] = []
    if env_class not in ("windows_local", "linux_headless_cloud"):
        errors.append(f"invalid_env_class:{env_class}")
    if sustain_s < FULL_SUSTAIN_REF_SECS:
        warnings.append(f"SHORT WINDOW WARNING: measured {sustain_s}s vs {FULL_SUSTAIN_REF_SECS}s target")
    if not full_prod:
        errors.append("full_production_path_must_be_true_for_v09_reaudit")
    dense_70k = next((c for c in cells if c.get("entities") == 70000 and c.get("scenario") == "dense_zone"), None)
    return {
        "provided": True,
        "ok": len(errors) == 0,
        "env_class": env_class,
        "full_production_path": full_prod,
        "sustain_secs": sustain_s,
        "highest_passing_tier": doc.get("claimed_highest_passing_tier"),
        "first_failing_tier": doc.get("claimed_first_failing_tier"),
        "dense_70k_status": dense_70k.get("status") if isinstance(dense_70k, dict) else None,
        "dense_70k_p99_ms": dense_70k.get("tick_p99_ms") if isinstance(dense_70k, dict) else None,
        "warnings": warnings,
        "errors": errors,
    }


# ---------------------------------------------------------------------------
# Overall evaluation & report rendering
# ---------------------------------------------------------------------------

def evaluate_e2e_bundle(bundle: Dict[str, Any], max_preview_bytes: int = MAX_PREVIEW_BYTES) -> Dict[str, Any]:
    play_doc = bundle.get("playthrough") or {}
    reconn_doc = bundle.get("reconnect") or {}
    shots = bundle.get("screenshots") or []
    preview = bundle.get("preview") or {}
    oracle = bundle.get("oracle_tuning") or {}
    tiles = bundle.get("cave_tiles") or {}
    save_master = bundle.get("save_check_master") or {}
    save_caves = bundle.get("save_check_caves") or {}
    perf = bundle.get("perf_matrix") or {"provided": False, "ok": True}

    hashes = [s.get("sha256") for s in shots if s.get("valid") and s.get("sha256")]
    shots_ok = len(shots) == len(EXPECTED_SHOTS) and all(s.get("valid") for s in shots)
    distinct_ok = len(set(hashes)) == len(EXPECTED_SHOTS)
    preview_ok = bool(preview.get("ok")) and int(preview.get("bytes", 0)) <= max_preview_bytes

    milestones = check_dual_shard_milestones(play_doc)
    item_ledger = check_item_ledger_no_duplication(play_doc, reconn_doc)
    restart_parity = compare_dual_shard_restart_parity(play_doc, reconn_doc)

    gates: Dict[str, bool] = {
        "client_play_ok": bool(play_doc.get("ok")),
        "client_reconnect_ok": bool(reconn_doc.get("ok")),
        "save_dir_master_ok": bool(save_master.get("ok")),
        "save_dir_caves_ok": bool(save_caves.get("ok")),
        "dual_shard_milestones": bool(milestones["ok"]),
        "zero_item_duplication": bool(item_ledger["ok"]),
        "dual_shard_restart_parity": bool(restart_parity["ok"]),
        "oracle_tuning_matched": bool(oracle.get("ok")),
        "cave_tiles_matched": bool(tiles.get("ok")),
        "screenshots_valid_6": shots_ok,
        "screenshots_distinct_6": distinct_ok,
        "preview_under_2mib": preview_ok,
        "perf_matrix_valid": bool(perf.get("ok", True)),
    }
    overall = all(gates.values())
    return {
        "verdict": "PASS" if overall else "FAIL",
        "gates": gates,
        "failed_gates": [k for k, v in gates.items() if not v],
        "milestones": milestones,
        "item_ledger": item_ledger,
        "restart_parity": restart_parity,
    }


def render_report_md(bundle: Dict[str, Any], eval_res: Dict[str, Any], header_text: str) -> str:
    oracle = bundle.get("oracle_tuning") or {}
    tiles = bundle.get("cave_tiles") or {}
    preview = bundle.get("preview") or {}
    perf = bundle.get("perf_matrix") or {}
    rp = eval_res["restart_parity"]
    il = eval_res["item_ledger"]

    lines: List[str] = [
        header_text,
        "",
        "# OpenDST v0.9 Report — Dual-Shard Caves Migration, Survival & Scale",
        "",
        f"- **E2E Verdict**: **{eval_res['verdict']}**",
        f"- **Failed Gates**: `{', '.join(eval_res['failed_gates']) if eval_res['failed_gates'] else 'none'}`",
        f"- **Oracle Cave Constants**: matched `{oracle.get('matched_count', 0)}` / min `{oracle.get('min_keys_required', MIN_ORACLE_KEYS)}` (ok=`{oracle.get('ok')}`)",
        f"- **Cave GROUND Tiles**: checked `{tiles.get('checked', 0)}` (ok=`{tiles.get('ok')}`)",
        f"- **Zero Item Duplication**: ok=`{il.get('ok')}`, duplicate_uids=`{il.get('duplicate_uid_count')}`, max_simultaneous_shards=`{il.get('max_simultaneous_shards_for_player')}`",
        f"- **Dual-Shard Digest Parity**: Master match=`{rp.get('master_digest_match')}`, Caves match=`{rp.get('caves_digest_match')}`",
        f"- **Preview Sheet**: `{preview.get('path')}` (`{preview.get('bytes', 0)}` bytes, renderer=`{preview.get('renderer')}`)",
        "",
        "## 1. Gate Summary",
        "",
        "| Gate | Status |",
        "|---|---|",
    ]
    for k, ok in eval_res["gates"].items():
        lines.append(f"| `{k}` | **{'PASS' if ok else 'FAIL'}** |")

    lines.extend([
        "",
        "## 2. Scale Re-Audit Status (v0.4 §6/§7)",
        "",
    ])
    if perf.get("provided"):
        lines.append(f"- Environment Class: `{perf.get('env_class')}` (kept strictly separate from other OS classes)")
        lines.append(f"- Full Production Path: `{perf.get('full_production_path')}`")
        lines.append(f"- Highest Passing Tier: `{perf.get('highest_passing_tier')}` | First Failing Tier: `{perf.get('first_failing_tier')}`")
        lines.append(f"- `70,000 dense_zone`: status=`{perf.get('dense_70k_status')}`, p99=`{perf.get('dense_70k_p99_ms')}ms`")
        for w in perf.get("warnings", []):
            lines.append(f"- **{w}**")
    else:
        lines.append("- **未测** (`--perf-matrix-json` not supplied during this run).")

    lines.extend([
        "",
        "## 3. Honest Parity Ledger",
        "",
        "| Subsystem | Status | Scope / Note |",
        "|---|---|---|",
        f"| `caves_and_shards` | `{'已测(v0.9子集)' if eval_res['verdict'] == 'PASS' else 'FAIL'}` | Live `Master` <-> `Caves` migration, lantern/lightbulb/bat/quake, cold restart |",
    ])
    for name, note in UNIMPLEMENTED_SUBSYSTEMS:
        lines.append(f"| `{name}` | `未测` | {note} |")

    lines.append("")
    return "\n".join(lines)


# ---------------------------------------------------------------------------
# Live dual-shard UDP + Vulkan E2E runner
# ---------------------------------------------------------------------------

def _launch_shard_pair(
    server_bin: Path,
    save_dir: Path,
    time_scale: float,
    seed: int,
    resume: bool,
    warmup_s: float,
) -> Tuple[subprocess.Popen[str], subprocess.Popen[str], int, int, int]:
    master_dir = save_dir / "master"
    caves_dir = save_dir / "caves"
    master_dir.mkdir(parents=True, exist_ok=True)
    caves_dir.mkdir(parents=True, exist_ok=True)

    m_port = pick_free_udp_port()
    c_port = pick_free_udp_port(exclude=(m_port,))
    ipc_port = pick_free_udp_port(exclude=(m_port, c_port))
    shard_token = secrets.token_hex(16)

    common_tail = ["--shard-token", shard_token, "--time-scale", str(time_scale), "--seed", str(seed), "--json"]
    if resume:
        common_tail.append("--resume-day1")

    m_cmd = _cmd_for_bin(
        server_bin,
        [
            "--serve", f"127.0.0.1:{m_port}",
            "--shard-role", "master",
            "--shard-id", "0",
            "--shard-ipc", f"127.0.0.1:{ipc_port}",
            "--peer-shard", f"127.0.0.1:{c_port}",
            "--scenario", "v09_caves_master",
            "--save-dir", str(master_dir),
            *common_tail,
        ],
    )
    c_cmd = _cmd_for_bin(
        server_bin,
        [
            "--serve", f"127.0.0.1:{c_port}",
            "--shard-role", "caves",
            "--shard-id", "1",
            "--shard-ipc", f"127.0.0.1:{ipc_port}",
            "--peer-shard", f"127.0.0.1:{m_port}",
            "--scenario", "v09_caves_under",
            "--save-dir", str(caves_dir),
            *common_tail,
        ],
    )

    m_proc = subprocess.Popen(m_cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    try:
        c_proc = subprocess.Popen(c_cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    except Exception:
        _stop_process(m_proc)
        raise

    time.sleep(warmup_s)
    if m_proc.poll() is not None:
        mo, me, mrc = _stop_process(m_proc)
        _stop_process(c_proc)
        raise RuntimeError(f"master shard exited early (rc={mrc}): {me.strip() or mo.strip()}")
    if c_proc.poll() is not None:
        co, ce, crc = _stop_process(c_proc)
        _stop_process(m_proc)
        raise RuntimeError(f"caves shard exited early (rc={crc}): {ce.strip() or co.strip()}")
    return m_proc, c_proc, m_port, c_port, ipc_port


def run_live_e2e(
    server_bin: Path,
    client_bin: Path,
    save_dir: Path,
    screenshots_dir: Path,
    preview_out: Path,
    oracle_json: Optional[Path],
    world_tiles_json: Optional[Path],
    round_num: int,
    perf_matrix_json: Optional[Path] = None,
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

    # Phase 1: Boot Master #1 + Caves #1, run full dual-shard playthrough & save both shards.
    m1, c1, m1_port, c1_port, ipc1_port = _launch_shard_pair(
        server_bin, save_dir, time_scale, seed, resume=False, warmup_s=server_warmup_s
    )
    try:
        cli1_cmd = _cmd_for_bin(
            client_bin,
            [
                "--play-v09-shard-e2e",
                "--connect", f"127.0.0.1:{m1_port}",
                "--screenshots-dir", str(screenshots_dir),
                "--json",
            ],
        )
        p1 = subprocess.run(cli1_cmd, capture_output=True, text=True, timeout=client_timeout)
        play_doc = _parse_last_json_object(p1.stdout) or {
            "ok": False,
            "error": f"client#1 invalid JSON (rc={p1.returncode})",
            "stderr": p1.stderr.strip(),
        }
        play_doc.setdefault("exit_code", p1.returncode)
        if p1.returncode != 0:
            play_doc["ok"] = False
    finally:
        m1_out, _, m1_rc = _stop_process(m1)
        c1_out, _, c1_rc = _stop_process(c1)

    save_check_master = inspect_shard_save_dir(save_dir / "master", "master")
    save_check_caves = inspect_shard_save_dir(save_dir / "caves", "caves")

    # Phase 2: Cold-restart BOTH Master #2 + Caves #2 from persisted save dirs & verify parity.
    m2, c2, m2_port, c2_port, ipc2_port = _launch_shard_pair(
        server_bin, save_dir, time_scale, seed, resume=True, warmup_s=server_warmup_s
    )
    try:
        cli2_cmd = _cmd_for_bin(
            client_bin,
            [
                "--play-v09-reconnect-check",
                "--connect", f"127.0.0.1:{m2_port}",
                "--screenshots-dir", str(screenshots_dir),
                "--json",
            ],
        )
        p2 = subprocess.run(cli2_cmd, capture_output=True, text=True, timeout=client_timeout)
        reconn_doc = _parse_last_json_object(p2.stdout) or {
            "ok": False,
            "error": f"client#2 invalid JSON (rc={p2.returncode})",
            "stderr": p2.stderr.strip(),
        }
        reconn_doc.setdefault("exit_code", p2.returncode)
        if p2.returncode != 0:
            reconn_doc["ok"] = False
    finally:
        m2_out, _, m2_rc = _stop_process(m2)
        c2_out, _, c2_rc = _stop_process(c2)

    shot_paths = [screenshots_dir / name for name in EXPECTED_SHOTS]
    shots_info = [validate_png(p) for p in shot_paths]
    if all(s["valid"] for s in shots_info):
        preview_info = build_stitched_preview(shot_paths, preview_out, header_text, max_bytes=max_preview_bytes)
    else:
        preview_info = {"ok": False, "path": str(preview_out), "bytes": 0, "error": "invalid_input_screenshots"}

    engine_tuning = play_doc.get("engine_tuning") or play_doc.get("tuning_constants")
    oracle_cmp = check_oracle_tuning(engine_tuning, oracle_json, min_keys=min_oracle_keys)
    cave_tiles_cmp = check_cave_world_tiles(world_tiles_json)
    perf_cmp = check_perf_matrix(perf_matrix_json)

    bundle: Dict[str, Any] = {
        "schema": "opendst_v09_e2e_v1",
        "round_header": header_text,
        "ports": {
            "master_1": m1_port, "caves_1": c1_port, "ipc_1": ipc1_port,
            "master_2": m2_port, "caves_2": c2_port, "ipc_2": ipc2_port,
        },
        "time_scale": time_scale,
        "seed": seed,
        "shards_phase1": {
            "master_exit_code": m1_rc,
            "caves_exit_code": c1_rc,
            "master_summary": _parse_last_json_object(m1_out),
            "caves_summary": _parse_last_json_object(c1_out),
        },
        "shards_phase2": {
            "master_exit_code": m2_rc,
            "caves_exit_code": c2_rc,
            "master_summary": _parse_last_json_object(m2_out),
            "caves_summary": _parse_last_json_object(c2_out),
        },
        "playthrough": play_doc,
        "reconnect": reconn_doc,
        "save_check_master": save_check_master,
        "save_check_caves": save_check_caves,
        "screenshots": shots_info,
        "preview": preview_info,
        "oracle_tuning": oracle_cmp,
        "cave_tiles": cave_tiles_cmp,
        "perf_matrix": perf_cmp,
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
    path.write_bytes(_encode_rgb_png(width, height, bytes(buf)))


def _make_sample_v09_tuning() -> Dict[str, float]:
    oracle_path = Path(__file__).resolve().parent.parent / ".cache" / "dst_oracle" / "tuning_evaluated.json"
    if oracle_path.is_file():
        ev = json.loads(oracle_path.read_text(encoding="utf-8")).get("evaluated_values", {})
        return {k: float(ev[k]) for k in REQUIRED_V09_ORACLE_KEYS}
    return {
        "BAT_ATTACK_DIST": 1.5,
        "BAT_ATTACK_PERIOD": 1.0,
        "BAT_DAMAGE": 20.0,
        "BAT_ESCAPE_RADIUS": 40.0,
        "BAT_ESCAPE_TIME": 60.0,
        "BAT_HEALTH": 50.0,
        "BAT_HIT_DIST": 1.0,
        "BAT_TARGET_DIST": 8.0,
        "BAT_WALK_SPEED": 8.0,
        "BATCAVE_MAX_CHILDREN": 4.0,
        "BATCAVE_REGEN_PERIOD": 120.0,
        "BATCAVE_SPAWN_PERIOD": 20.0,
        "BUNNYMAN_DAMAGE": 40.0,
        "BUNNYMAN_HEALTH": 200.0,
        "CAVEIN_BOULDER_MINE": 3.0,
        "CAVE_ENTRANCE_BATS_MAX_CHILDREN": 6.0,
        "CAVE_LIGHT_WAKE_TIME": 4.0,
        "CAVES_MOISTURE_MULT": 3.0,
        "CAVES_TEMP_LOCUS": 0.0,
        "CAVES_TEMP_MULT": 0.6,
        "FLOWER_CAVE_LIGHT_TIME": 90.0,
        "FLOWER_CAVE_RECHARGE_TIME": 110.0,
        "LANTERN_LIGHTTIME": 468.0,
        "MINERHAT_LIGHTTIME": 468.0,
        "MONKEY_HEALTH": 125.0,
        "MONKEY_MELEE_DAMAGE": 20.0,
        "QUAKE_BLOCKER_RANGE": 40.0,
        "QUAKE_FREQUENCY_MULTIPLIER": 1.0,
        "SANITY_NIGHT_DARK": -0.8333333333333334,
        "SANITY_NIGHT_LIGHT": -0.08333333333333333,
        "WORM_ATTACK_PERIOD": 4.0,
        "WORM_DAMAGE": 75.0,
        "WORM_HEALTH": 900.0,
    }


def _create_mock_binaries(td: Path, tuning_map: Dict[str, float]) -> Tuple[Path, Path]:
    srv_py = td / "mock_shard_server.py"
    cli_py = td / "mock_v09_client.py"

    srv_py.write_text(
        textwrap.dedent(
            """\
            import json, signal, struct, sys, time
            from pathlib import Path

            args = sys.argv[1:]
            def opt(name, default=""):
                return args[args.index(name) + 1] if name in args else default

            role = opt("--shard-role", "master")
            save_dir = Path(opt("--save-dir", "."))
            resume = "--resume-day1" in args
            save_dir.mkdir(parents=True, exist_ok=True)
            sav = save_dir / f"{role}.odsv"
            if not sav.exists():
                sav.write_bytes(b"ODSV" + struct.pack("<I", 7) + role.encode("ascii"))
            wal = save_dir / "migration_wal.json"
            wal.write_text(json.dumps({"entries": [{"transfer_id": 1, "state": "CommittedOut" if role == "master" else "CommittedIn"}]}), encoding="utf-8")

            running = True
            def handle(sig, frame):
                global running
                running = False
            signal.signal(signal.SIGTERM, handle)
            signal.signal(signal.SIGINT, handle)
            deadline = time.time() + 15.0
            while running and time.time() < deadline:
                time.sleep(0.05)
            print(json.dumps({"ok": True, "shard_role": role, "resumed": resume}))
            """
        ),
        encoding="utf-8",
    )

    tuning_json_lit = json.dumps(tuning_map)
    cli_py.write_text(
        textwrap.dedent(
            f"""\
            import json, struct, sys, zlib
            from pathlib import Path

            args = sys.argv[1:]
            shots_dir = Path(args[args.index("--screenshots-dir") + 1])
            shots_dir.mkdir(parents=True, exist_ok=True)

            def write_png(p, r, g, b, seed):
                w, h = 160, 90
                raw = bytearray()
                for y in range(h):
                    raw.append(0)
                    for x in range(w):
                        raw.extend(((r + x + seed * 11) & 255, (g + y + seed * 23) & 255, (b + (x ^ y) + seed * 37) & 255))
                def chunk(t, d):
                    return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
                ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
                p.write_bytes(b"\\x89PNG\\r\\n\\x1a\\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(bytes(raw))) + chunk(b"IEND", b""))

            tuning = {tuning_json_lit}
            if "--play-v09-shard-e2e" in args:
                names = [
                    ("01_forest_sinkhole.png", (30, 80, 40), 1),
                    ("02_caves_arrival_dark.png", (15, 18, 30), 2),
                    ("03_lantern_lightbulbs.png", (120, 110, 40), 3),
                    ("04_bat_combat_quake.png", (90, 35, 35), 4),
                    ("05_forest_return_save.png", (40, 100, 55), 5),
                ]
                for n, (r, g, b), s in names:
                    write_png(shots_dir / n, r, g, b, s)
                print(json.dumps({{
                    "ok": True,
                    "save_ack_master": True,
                    "save_ack_caves": True,
                    "shard_digests": {{"master": "aaaa1111", "caves": "bbbb2222"}},
                    "migration": {{
                        "entered_cave": True,
                        "exited_cave": True,
                        "migration_count": 2,
                        "epochs": [1, 2],
                        "active_shard_after": "master",
                        "rollback_errors": 0,
                        "player_on_both_shards": False
                    }},
                    "cave_survival": {{
                        "lightbulb_picked": 2,
                        "lantern_equipped": True,
                        "lantern_lit_in_cave": True,
                        "sanity_drain_verified": True,
                        "bats_killed": 1,
                        "earthquake_observed": True,
                        "charlie_hits": 0
                    }},
                    "item_ledger": {{
                        "pre_enter_forest": {{"twigs": 4, "rope": 2, "flint": 2}},
                        "acquired": {{"lightbulb": 2, "rocks": 1}},
                        "consumed": {{"twigs": 3, "rope": 2, "lightbulb": 2}},
                        "post_return_forest": {{"twigs": 1, "rope": 0, "flint": 2, "lightbulb": 0, "rocks": 1, "lantern": 0}},
                        "duplicate_item_uids": [],
                        "max_simultaneous_shards_for_player": 1
                    }},
                    "final_state": {{
                        "hp": 130.0, "hunger": 120.0, "sanity": 175.0, "day": 1,
                        "hands_item": 40, "head_item": 0, "body_item": 0,
                        "tech_tier": 1, "prototyped_mask": 8, "migration_epoch": 2
                    }},
                    "engine_tuning": tuning
                }}))
            elif "--play-v09-reconnect-check" in args:
                write_png(shots_dir / "06_reconnected_dual_shard.png", 45, 90, 120, 6)
                print(json.dumps({{
                    "ok": True,
                    "shard_digests": {{"master": "aaaa1111", "caves": "bbbb2222"}},
                    "item_ledger": {{
                        "post_reconnect": {{"twigs": 1, "rope": 0, "flint": 2, "lightbulb": 0, "rocks": 1, "lantern": 0}}
                    }},
                    "final_state": {{
                        "hp": 130.0, "hunger": 120.0, "sanity": 175.0, "day": 1,
                        "hands_item": 40, "head_item": 0, "body_item": 0,
                        "tech_tier": 1, "prototyped_mask": 8, "migration_epoch": 2
                    }}
                }}))
            else:
                sys.exit(2)
            """
        ),
        encoding="utf-8",
    )
    return srv_py, cli_py


class V09VerifierSelfTests(unittest.TestCase):
    def test_oracle_tuning_and_cave_tiles(self) -> None:
        tuning = _make_sample_v09_tuning()
        with tempfile.TemporaryDirectory() as td:
            p = Path(td)
            o_path = p / "tuning_evaluated.json"
            o_path.write_text(json.dumps({"evaluated_values": tuning}), encoding="utf-8")
            t_path = p / "world_tiles.json"
            t_path.write_text(json.dumps({"tiles": REQUIRED_CAVE_TILES}), encoding="utf-8")

            self.assertTrue(check_oracle_tuning(tuning, o_path)["ok"])
            self.assertTrue(check_cave_world_tiles(t_path)["ok"])

            bad = dict(tuning)
            bad["BAT_HEALTH"] = 999.0
            self.assertFalse(check_oracle_tuning(bad, o_path)["ok"])

            nan_t = dict(tuning)
            nan_t["LANTERN_LIGHTTIME"] = float("nan")
            self.assertFalse(check_oracle_tuning(nan_t, o_path)["ok"])

            short_t = {k: tuning[k] for k in list(tuning)[:5]}
            self.assertFalse(check_oracle_tuning(short_t, o_path)["ok"])

            bad_tiles = p / "bad_tiles.json"
            bt = dict(REQUIRED_CAVE_TILES)
            bt["CAVE"] = 99
            bad_tiles.write_text(json.dumps({"tiles": bt}), encoding="utf-8")
            self.assertFalse(check_cave_world_tiles(bad_tiles)["ok"])

    def test_item_ledger_and_perf_matrix(self) -> None:
        base_play = {
            "item_ledger": {
                "pre_enter_forest": {"twigs": 3, "rope": 2},
                "acquired": {"lightbulb": 2},
                "consumed": {"twigs": 3, "rope": 2, "lightbulb": 2},
                "post_return_forest": {"twigs": 0, "rope": 0, "lightbulb": 0},
                "duplicate_item_uids": [],
                "max_simultaneous_shards_for_player": 1,
            }
        }
        base_rec = {"item_ledger": {"post_reconnect": {"twigs": 0, "rope": 0, "lightbulb": 0}}}
        self.assertTrue(check_item_ledger_no_duplication(base_play, base_rec)["ok"])

        # Duplication caught!
        dup_play = json.loads(json.dumps(base_play))
        dup_play["item_ledger"]["post_return_forest"]["rope"] = 1
        self.assertFalse(check_item_ledger_no_duplication(dup_play, base_rec)["ok"])

        # Duplicate UID caught!
        uid_play = json.loads(json.dumps(base_play))
        uid_play["item_ledger"]["duplicate_item_uids"] = [42]
        self.assertFalse(check_item_ledger_no_duplication(uid_play, base_rec)["ok"])

        # Player present on 2 shards caught!
        two_shard = json.loads(json.dumps(base_play))
        two_shard["item_ledger"]["max_simultaneous_shards_for_player"] = 2
        self.assertFalse(check_item_ledger_no_duplication(two_shard, base_rec)["ok"])

        # Perf matrix v0.4 §6/§7 checks
        with tempfile.TemporaryDirectory() as td:
            pj = Path(td) / "perf.json"
            pj.write_text(json.dumps({
                "env_class": "windows_local",
                "full_production_path": True,
                "sustain_secs": 10.0,
                "claimed_highest_passing_tier": 70000,
                "claimed_first_failing_tier": 200000,
                "cells": [{"entities": 70000, "scenario": "dense_zone", "status": "PASS", "tick_p99_ms": 21.4}],
            }), encoding="utf-8")
            pr = check_perf_matrix(pj)
            self.assertTrue(pr["ok"])
            self.assertTrue(any("SHORT WINDOW WARNING" in w for w in pr["warnings"]))

            pj.write_text(json.dumps({"env_class": "windows_local", "full_production_path": False, "sustain_secs": 1800.0}), encoding="utf-8")
            self.assertFalse(check_perf_matrix(pj)["ok"])

    def test_preview_builder_and_full_mock_dual_shard_e2e(self) -> None:
        tuning = _make_sample_v09_tuning()
        with tempfile.TemporaryDirectory() as td:
            p = Path(td)
            oracle_path = p / "tuning_evaluated.json"
            oracle_path.write_text(json.dumps({"evaluated_values": tuning}), encoding="utf-8")
            tiles_path = p / "world_tiles.json"
            tiles_path.write_text(json.dumps({"tiles": REQUIRED_CAVE_TILES}), encoding="utf-8")

            srv_py, cli_py = _create_mock_binaries(p, tuning)
            bundle = run_live_e2e(
                server_bin=srv_py,
                client_bin=cli_py,
                save_dir=p / "saves",
                screenshots_dir=p / "shots",
                preview_out=p / "preview.png",
                oracle_json=oracle_path,
                world_tiles_json=tiles_path,
                round_num=1,
                server_warmup_s=0.25,
            )
            ev = bundle["evaluation"]
            self.assertEqual(ev["verdict"], "PASS", f"unexpected failure: {ev}")
            self.assertTrue((p / "preview.png").is_file())
            self.assertLessEqual((p / "preview.png").stat().st_size, MAX_PREVIEW_BYTES)

            md = render_report_md(bundle, ev, bundle["round_header"])
            self.assertIn("PASS", md)
            self.assertIn("未测", md)
            self.assertIn("Round 1 |", md)

            # Negative regressions
            bad_dig = json.loads(json.dumps(bundle))
            bad_dig["reconnect"]["shard_digests"]["caves"] = "deadbeef"
            self.assertEqual(evaluate_e2e_bundle(bad_dig)["verdict"], "FAIL")

            bad_charlie = json.loads(json.dumps(bundle))
            bad_charlie["playthrough"]["cave_survival"]["charlie_hits"] = 1
            self.assertEqual(evaluate_e2e_bundle(bad_charlie)["verdict"], "FAIL")

            bad_ack = json.loads(json.dumps(bundle))
            bad_ack["playthrough"]["save_ack_caves"] = False
            self.assertEqual(evaluate_e2e_bundle(bad_ack)["verdict"], "FAIL")

            bad_dup_png = json.loads(json.dumps(bundle))
            bad_dup_png["screenshots"][1]["sha256"] = bad_dup_png["screenshots"][0]["sha256"]
            self.assertEqual(evaluate_e2e_bundle(bad_dup_png)["verdict"], "FAIL")

            bad_wal = json.loads(json.dumps(bundle))
            bad_wal["save_check_master"]["ok"] = False
            self.assertEqual(evaluate_e2e_bundle(bad_wal)["verdict"], "FAIL")

            bad_prev_sz = json.loads(json.dumps(bundle))
            bad_prev_sz["preview"]["bytes"] = MAX_PREVIEW_BYTES + 1
            self.assertEqual(evaluate_e2e_bundle(bad_prev_sz)["verdict"], "FAIL")

            # Stuck InFlight WAL detection
            wal_dir = p / "stuck_save"
            wal_dir.mkdir()
            (wal_dir / "master.odsv").write_bytes(b"ODSV" + struct.pack("<I", 7))
            (wal_dir / "migration_wal.json").write_text(json.dumps({"entries": [{"transfer_id": 9, "state": "InFlight"}]}), encoding="utf-8")
            self.assertFalse(inspect_shard_save_dir(wal_dir, "master")["ok"])

            # Wrong screenshot count rejected by preview builder
            self.assertFalse(build_stitched_preview([p / "shots" / EXPECTED_SHOTS[0]], p / "bad.png", "h")["ok"])


def run_self_test() -> int:
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(V09VerifierSelfTests)
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    return 0 if result.wasSuccessful() else 1


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="OpenDST v0.9 dual-shard caves E2E verifier")
    parser.add_argument("--repo", type=Path, default=Path("."))
    parser.add_argument("--round", type=int, default=1)
    parser.add_argument("--server-bin", type=Path, default=None)
    parser.add_argument("--client-bin", type=Path, default=None)
    parser.add_argument("--save-dir", type=Path, default=None)
    parser.add_argument("--screenshots-dir", type=Path, default=None)
    parser.add_argument("--preview-out", type=Path, default=None)
    parser.add_argument("--oracle-json", type=Path, default=None)
    parser.add_argument("--world-tiles-json", type=Path, default=None)
    parser.add_argument("--perf-matrix-json", type=Path, default=None)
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

    repo = args.repo.resolve()
    out_json = args.out_json or (repo / "docs" / "bench" / "v09_e2e.json")
    out_report = args.out_report or (repo / "docs" / "V09_REPORT.md")

    if args.from_json is not None:
        bundle = json.loads(args.from_json.read_text(encoding="utf-8"))
        ev = evaluate_e2e_bundle(bundle, max_preview_bytes=args.max_preview_bytes)
        bundle["evaluation"] = ev
        out_json.parent.mkdir(parents=True, exist_ok=True)
        out_json.write_text(json.dumps(bundle, indent=2, ensure_ascii=False), encoding="utf-8")
        out_report.parent.mkdir(parents=True, exist_ok=True)
        out_report.write_text(render_report_md(bundle, ev, bundle.get("round_header", _round_header(args.round))), encoding="utf-8")
        return 0 if ev["verdict"] == "PASS" else 1

    server_bin = args.server_bin or (repo / "target" / "release" / "opendst-server.exe")
    client_bin = args.client_bin or (repo / "target" / "release" / "opendst-client.exe")
    screenshots_dir = args.screenshots_dir or (repo / "docs" / "screenshots" / "v09")
    preview_out = args.preview_out or (repo / "docs" / "screenshots" / "opendst_v09_preview.png")
    oracle_json = args.oracle_json or (repo / ".cache" / "dst_oracle" / "tuning_evaluated.json")
    world_tiles_json = args.world_tiles_json or (repo / ".cache" / "dst_oracle" / "world_tiles.json")

    def _run_with_save_dir(sd: Path) -> int:
        bundle = run_live_e2e(
            server_bin=server_bin,
            client_bin=client_bin,
            save_dir=sd,
            screenshots_dir=screenshots_dir,
            preview_out=preview_out,
            oracle_json=oracle_json,
            world_tiles_json=world_tiles_json,
            round_num=args.round,
            perf_matrix_json=args.perf_matrix_json,
            time_scale=args.time_scale,
            seed=args.seed,
            max_preview_bytes=args.max_preview_bytes,
            min_oracle_keys=args.min_oracle_keys,
        )
        out_json.parent.mkdir(parents=True, exist_ok=True)
        out_json.write_text(json.dumps(bundle, indent=2, ensure_ascii=False), encoding="utf-8")
        out_report.parent.mkdir(parents=True, exist_ok=True)
        out_report.write_text(render_report_md(bundle, bundle["evaluation"], bundle["round_header"]), encoding="utf-8")
        print(json.dumps({"verdict": bundle["evaluation"]["verdict"], "failed_gates": bundle["evaluation"]["failed_gates"], "out_json": str(out_json), "out_report": str(out_report)}))
        return 0 if bundle["evaluation"]["verdict"] == "PASS" else 1

    if args.save_dir is not None:
        return _run_with_save_dir(args.save_dir)
    with tempfile.TemporaryDirectory(prefix="opendst_v09_e2e_") as td:
        return _run_with_save_dir(Path(td))


if __name__ == "__main__":
    raise SystemExit(main())
