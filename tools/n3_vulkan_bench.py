#!/usr/bin/env python3
"""OpenDST v0.4 N3 Vulkan client presentation benchmark harness.

Python 3.12 stdlib only (optional Pillow acceleration for preview stitching,
with full pure-Python PNG decoder/resizer/stitcher/encoder fallback).

Verifies v0.4 sections 4.2 & 6 N3 requirements:
  - Fixed-camera 10,000-frame Vulkan benchmark (`--bench-frames 10000
    --fixed-camera-path --json`) + 3 real PNG screenshots (`start`, `mid`, `end`).
  - Independent timing breakdown (NEVER sums overlapping CPU submit & GPU pass):
      world_sim_hz, new_world_frame_hz (>= 160 Hz candidate),
      present_hz (>= 240 Hz / <= 4.17 ms candidate),
      interpolation_frames, repeated_present_frames, input_latency_ms,
      CPU submit p50/p95/p99/max ms, GPU pass p50/p95/p99/max ms, VRAM peak MB.
  - Builds <= 2 MiB stitched preview PNG (`docs/screenshots/opendst_N3_preview.png`).
  - Generates docs/bench/n3_vulkan.json and docs/N3_REPORT.md with honest
    separation of N3 engine verdict, 160Hz/240Hz candidate verdicts, and
    vanilla gameplay parity (unverified).

License: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import platform
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

PNG_SIG = b"\x89PNG\r\n\x1a\n"
MAX_PREVIEW_BYTES = 2 * 1024 * 1024  # 2 MiB (matches flashbox_report.py)
DEFAULT_BENCH_FRAMES = 10_000
CANDIDATE_NEW_FRAME_HZ = 160.0
CANDIDATE_PRESENT_HZ = 240.0
CANDIDATE_PRESENT_FRAME_MS = 4.17


def _is_finite_number(val: Any) -> bool:
    return isinstance(val, (int, float)) and not isinstance(val, bool) and math.isfinite(float(val))


def _round_header(round_num: int, now: Optional[datetime] = None) -> str:
    dt = now if now is not None else datetime.now(timezone.utc)
    return f"Round {round_num} | {dt.strftime('%Y-%m-%d %H:%M')}"


def _sha256_file(path: Path) -> Optional[str]:
    if not path.is_file():
        return None
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def _parse_last_json_obj(stdout: str) -> Dict[str, Any]:
    text = stdout.strip()
    if not text:
        raise ValueError("Empty stdout; expected JSON object")
    try:
        parsed = json.loads(text)
        if isinstance(parsed, dict):
            return parsed
    except json.JSONDecodeError:
        pass
    decoder = json.JSONDecoder()
    best: Optional[Dict[str, Any]] = None
    for idx, ch in enumerate(text):
        if ch != "{":
            continue
        try:
            obj, _ = decoder.raw_decode(text[idx:])
        except json.JSONDecodeError:
            continue
        if isinstance(obj, dict):
            best = obj
    if best is None:
        raise ValueError(f"No valid JSON object found in stdout (len={len(text)})")
    return best


def _build_cmd(binary: Path, args: Sequence[str]) -> List[str]:
    if binary.suffix.lower() == ".py":
        return [sys.executable, str(binary), *args]
    return [str(binary), *args]


# ---------------------------------------------------------------------------
# Pure-Python PNG validation, decoding, resizing, stitching & encoding
# ---------------------------------------------------------------------------

def inspect_png(path: Path) -> Dict[str, Any]:
    if not path.is_file():
        return {"valid": False, "path": str(path), "error": "file_missing"}
    raw = path.read_bytes()
    if len(raw) < 33 or raw[:8] != PNG_SIG:
        return {"valid": False, "path": str(path), "size_bytes": len(raw), "error": "invalid_png_signature"}
    offset = 8
    width = height = bit_depth = color_type = 0
    saw_ihdr = False
    saw_idat = False
    saw_iend = False
    while offset + 8 <= len(raw):
        length = struct.unpack(">I", raw[offset:offset + 4])[0]
        ctype = raw[offset + 4:offset + 8]
        data_start = offset + 8
        data_end = data_start + length
        crc_end = data_end + 4
        if crc_end > len(raw):
            return {"valid": False, "path": str(path), "size_bytes": len(raw), "error": "truncated_chunk"}
        chunk_data = raw[data_start:data_end]
        if ctype == b"IHDR":
            if length != 13:
                return {"valid": False, "path": str(path), "error": "bad_ihdr_length"}
            width, height, bit_depth, color_type, comp, filt, interlace = struct.unpack(">IIBBBBB", chunk_data)
            if width <= 0 or height <= 0 or comp != 0 or filt != 0:
                return {"valid": False, "path": str(path), "error": "bad_ihdr_values"}
            saw_ihdr = True
        elif ctype == b"IDAT":
            saw_idat = True
        elif ctype == b"IEND":
            saw_iend = True
            break
        offset = crc_end
    if not (saw_ihdr and saw_idat and saw_iend):
        return {"valid": False, "path": str(path), "error": "missing_required_chunks"}
    return {
        "valid": True,
        "path": str(path),
        "size_bytes": len(raw),
        "sha256": hashlib.sha256(raw).hexdigest(),
        "width": width,
        "height": height,
        "bit_depth": bit_depth,
        "color_type": color_type,
    }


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


def _decode_png_rgb(path: Path) -> Tuple[int, int, bytearray]:
    """Decode non-interlaced 8-bit RGB/RGBA/Gray/GrayAlpha PNG to packed RGB."""
    raw = path.read_bytes()
    if raw[:8] != PNG_SIG:
        raise ValueError("Invalid PNG signature")
    offset = 8
    width = height = bit_depth = color_type = interlace = 0
    idat_parts: List[bytes] = []
    while offset + 8 <= len(raw):
        length = struct.unpack(">I", raw[offset:offset + 4])[0]
        ctype = raw[offset + 4:offset + 8]
        chunk = raw[offset + 8:offset + 8 + length]
        offset += 12 + length
        if ctype == b"IHDR":
            width, height, bit_depth, color_type, _, _, interlace = struct.unpack(">IIBBBBB", chunk)
        elif ctype == b"IDAT":
            idat_parts.append(chunk)
        elif ctype == b"IEND":
            break
    if bit_depth != 8 or interlace != 0:
        raise ValueError(f"Unsupported PNG format: bit_depth={bit_depth}, interlace={interlace}")
    bpp_map = {0: 1, 2: 3, 4: 2, 6: 4}
    if color_type not in bpp_map:
        raise ValueError(f"Unsupported PNG color_type={color_type}")
    bpp = bpp_map[color_type]
    stride = width * bpp
    decompressed = zlib.decompress(b"".join(idat_parts))
    expected = height * (1 + stride)
    if len(decompressed) < expected:
        raise ValueError("Truncated PNG pixel stream")

    rows: List[bytearray] = []
    pos = 0
    for y in range(height):
        flt = decompressed[pos]
        pos += 1
        row = bytearray(decompressed[pos:pos + stride])
        pos += stride
        prev = rows[y - 1] if y > 0 else None
        if flt == 1:
            for i in range(bpp, stride):
                row[i] = (row[i] + row[i - bpp]) & 0xFF
        elif flt == 2 and prev is not None:
            for i in range(stride):
                row[i] = (row[i] + prev[i]) & 0xFF
        elif flt == 3:
            for i in range(stride):
                left = row[i - bpp] if i >= bpp else 0
                up = prev[i] if prev is not None else 0
                row[i] = (row[i] + ((left + up) >> 1)) & 0xFF
        elif flt == 4:
            for i in range(stride):
                left = row[i - bpp] if i >= bpp else 0
                up = prev[i] if prev is not None else 0
                ul = prev[i - bpp] if (prev is not None and i >= bpp) else 0
                row[i] = (row[i] + _paeth(left, up, ul)) & 0xFF
        elif flt != 0:
            raise ValueError(f"Unknown PNG filter type {flt}")
        rows.append(row)

    out = bytearray(width * height * 3)
    dst = 0
    for row in rows:
        if color_type == 2:
            out[dst:dst + width * 3] = row
            dst += width * 3
        elif color_type == 6:
            for x in range(0, stride, 4):
                out[dst] = row[x]
                out[dst + 1] = row[x + 1]
                out[dst + 2] = row[x + 2]
                dst += 3
        elif color_type == 0:
            for x in range(stride):
                v = row[x]
                out[dst] = v
                out[dst + 1] = v
                out[dst + 2] = v
                dst += 3
        elif color_type == 4:
            for x in range(0, stride, 2):
                v = row[x]
                out[dst] = v
                out[dst + 1] = v
                out[dst + 2] = v
                dst += 3
    return width, height, out


def _resize_rgb_nearest(
    src_w: int, src_h: int, src: bytearray, dst_w: int, dst_h: int
) -> bytearray:
    if src_w == dst_w and src_h == dst_h:
        return src
    dst = bytearray(dst_w * dst_h * 3)
    for y in range(dst_h):
        sy = min(src_h - 1, (y * src_h) // dst_h)
        srow = sy * src_w * 3
        drow = y * dst_w * 3
        for x in range(dst_w):
            sx = min(src_w - 1, (x * src_w) // dst_w)
            si = srow + sx * 3
            di = drow + x * 3
            dst[di] = src[si]
            dst[di + 1] = src[si + 1]
            dst[di + 2] = src[si + 2]
    return dst


def _encode_png_rgb(width: int, height: int, rgb: bytes) -> bytes:
    def chunk(ctype: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(ctype + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + ctype + data + struct.pack(">I", crc)

    raw_rows = bytearray()
    stride = width * 3
    for y in range(height):
        raw_rows.append(0)
        start = y * stride
        raw_rows.extend(rgb[start:start + stride])
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    idat = zlib.compress(bytes(raw_rows), level=6)
    return PNG_SIG + chunk(b"IHDR", ihdr) + chunk(b"IDAT", idat) + chunk(b"IEND", b"")


def build_stitched_preview(
    shot_paths: Sequence[Path],
    out_path: Path,
    max_bytes: int = MAX_PREVIEW_BYTES,
) -> Dict[str, Any]:
    """Stitch 3 PNGs horizontally into <= max_bytes preview PNG."""
    out_path.parent.mkdir(parents=True, exist_ok=True)
    # Try Pillow if installed (optional fast path)
    try:
        from PIL import Image  # type: ignore[import-not-found]

        imgs = [Image.open(str(p)).convert("RGB") for p in shot_paths]
        target_h = min(img.height for img in imgs)
        gap = 4
        for scale in (1.0, 0.75, 0.5, 0.35, 0.25):
            h = max(32, int(target_h * scale))
            resized = [img.resize((max(32, int(img.width * h / img.height)), h)) for img in imgs]
            total_w = sum(im.width for im in resized) + gap * (len(resized) - 1)
            canvas = Image.new("RGB", (total_w, h), (24, 24, 28))
            x = 0
            for im in resized:
                canvas.paste(im, (x, 0))
                x += im.width + gap
            canvas.save(str(out_path), format="PNG", optimize=True)
            size = out_path.stat().st_size
            if size <= max_bytes:
                return {"ok": True, "method": "pillow", "path": str(out_path), "size_bytes": size, "width": total_w, "height": h}
    except Exception:
        pass

    # Pure-Python fallback
    try:
        decoded = [_decode_png_rgb(p) for p in shot_paths]
        base_h = min(h for _, h, _ in decoded)
        gap = 4
        for max_h in (base_h, min(base_h, 540), min(base_h, 360), min(base_h, 240), min(base_h, 160), 96):
            if max_h <= 0:
                continue
            panels: List[Tuple[int, int, bytearray]] = []
            for w, h, rgb in decoded:
                new_h = max(16, max_h)
                new_w = max(16, int(round(w * (new_h / h))))
                panels.append((new_w, new_h, _resize_rgb_nearest(w, h, rgb, new_w, new_h)))
            total_w = sum(pw for pw, _, _ in panels) + gap * (len(panels) - 1)
            out_h = panels[0][1]
            canvas = bytearray([24, 24, 28] * (total_w * out_h))
            x_off = 0
            for pw, ph, prgb in panels:
                for y in range(ph):
                    src_i = y * pw * 3
                    dst_i = (y * total_w + x_off) * 3
                    canvas[dst_i:dst_i + pw * 3] = prgb[src_i:src_i + pw * 3]
                x_off += pw + gap
            encoded = _encode_png_rgb(total_w, out_h, canvas)
            if len(encoded) <= max_bytes:
                out_path.write_bytes(encoded)
                return {
                    "ok": True,
                    "method": "pure_python_stitch",
                    "path": str(out_path),
                    "size_bytes": len(encoded),
                    "width": total_w,
                    "height": out_h,
                }
    except Exception as exc:
        stitch_err = str(exc)
    else:
        stitch_err = "exceeded_max_bytes_even_at_min_scale"

    # Last-resort fallback: copy best verified PNG <= max_bytes
    candidates = [p for p in shot_paths if inspect_png(p).get("valid") and p.stat().st_size <= max_bytes]
    if candidates:
        best = candidates[len(candidates) // 2]
        shutil.copy2(str(best), str(out_path))
        info = inspect_png(out_path)
        return {
            "ok": True,
            "method": "copy_best_fallback",
            "path": str(out_path),
            "size_bytes": out_path.stat().st_size,
            "width": info.get("width"),
            "height": info.get("height"),
            "note": stitch_err,
        }
    return {"ok": False, "method": "failed", "path": str(out_path), "error": stitch_err}


# ---------------------------------------------------------------------------
# Orchestration
# ---------------------------------------------------------------------------

def run_n3_bench(
    client_bin: Path,
    bench_frames: int,
    screenshots_dir: Path,
    preview_out: Path,
    max_preview_bytes: int = MAX_PREVIEW_BYTES,
    timeout_s: float = 1800.0,
) -> Dict[str, Any]:
    if not client_bin.is_file():
        raise FileNotFoundError(f"Client binary not found: {client_bin}")
    screenshots_dir.mkdir(parents=True, exist_ok=True)
    shot_start = screenshots_dir / "n3_start.png"
    shot_mid = screenshots_dir / "n3_mid.png"
    shot_end = screenshots_dir / "n3_end.png"

    cmd = _build_cmd(client_bin, [
        "--bench-frames", str(bench_frames),
        "--fixed-camera-path",
        "--screenshot-start", str(shot_start),
        "--screenshot-mid", str(shot_mid),
        "--screenshot-end", str(shot_end),
        "--json",
    ])
    proc = subprocess.run(
        cmd,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout_s,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"Client benchmark failed (rc={proc.returncode}): {proc.stderr.strip()[:500]}")
    raw = _parse_last_json_obj(proc.stdout)

    # Allow client to report alternate screenshot filenames if it chose its own
    reported_shots = raw.get("screenshots") or {}
    shots_info: Dict[str, Dict[str, Any]] = {}
    valid_paths: List[Path] = []
    for key, default_p in (("start", shot_start), ("mid", shot_mid), ("end", shot_end)):
        p = Path(reported_shots[key]) if isinstance(reported_shots.get(key), str) else default_p
        info = inspect_png(p)
        shots_info[key] = info
        if info.get("valid"):
            valid_paths.append(p)

    if len(valid_paths) == 3:
        preview_info = build_stitched_preview(valid_paths, preview_out, max_bytes=max_preview_bytes)
    else:
        preview_info = {"ok": False, "method": "skipped", "path": str(preview_out), "error": "missing_valid_screenshots"}

    return {
        "schema": "opendst.n3_vulkan.v1",
        "generated_at_utc": datetime.now(timezone.utc).isoformat(),
        "host": {
            "os": platform.system(),
            "release": platform.release(),
            "machine": platform.machine(),
            "cpu_count": os.cpu_count(),
            "python": platform.python_version(),
        },
        "config": {
            "client_bin": str(client_bin),
            "target_frames": bench_frames,
            "fixed_camera_path": bool(raw.get("fixed_camera_path", False)),
            "max_preview_bytes": max_preview_bytes,
        },
        "scene": {
            "resolution": raw.get("resolution"),
            "entity_count": raw.get("entity_count"),
            "renderer": raw.get("renderer", "vulkan"),
        },
        "metrics": {
            "frames_completed": raw.get("frames_completed"),
            "world_sim_hz": raw.get("world_sim_hz"),
            "new_world_frame_hz": raw.get("new_world_frame_hz"),
            "present_hz": raw.get("present_hz"),
            "interpolation_frames": raw.get("interpolation_frames"),
            "repeated_present_frames": raw.get("repeated_present_frames"),
            "input_latency_ms": raw.get("input_latency_ms"),
            "vram_peak_mb": raw.get("vram_peak_mb"),
            "cpu_submit_ms": raw.get("cpu_submit_ms"),
            "gpu_pass_ms": raw.get("gpu_pass_ms"),
        },
        "screenshots": shots_info,
        "preview": preview_info,
    }


# ---------------------------------------------------------------------------
# Strict evaluation (independent CPU/GPU timing, honest candidate verdicts)
# ---------------------------------------------------------------------------

def _check_percentiles(obj: Any) -> Tuple[bool, str]:
    if not isinstance(obj, dict):
        return False, "missing_object"
    keys = ("p50", "p95", "p99", "max")
    vals: List[float] = []
    for k in keys:
        v = obj.get(k)
        if not _is_finite_number(v) or float(v) < 0.0:
            return False, f"invalid_{k}={v}"
        vals.append(float(v))
    if not (vals[0] <= vals[1] <= vals[2] <= vals[3]):
        return False, f"non_monotonic={vals}"
    return True, f"p50={vals[0]:.3f}, p95={vals[1]:.3f}, p99={vals[2]:.3f}, max={vals[3]:.3f}"


def evaluate_n3(data: Dict[str, Any]) -> Dict[str, Any]:
    failures: List[str] = []
    checks: Dict[str, Dict[str, Any]] = {}

    cfg = data.get("config") or {}
    m = data.get("metrics") or {}
    shots = data.get("screenshots") or {}
    preview = data.get("preview") or {}

    target_frames = int(cfg.get("target_frames") or DEFAULT_BENCH_FRAMES)
    max_preview_bytes = int(cfg.get("max_preview_bytes") or MAX_PREVIEW_BYTES)

    # 1. Frames & fixed camera path
    frames_done = m.get("frames_completed")
    ok_frames = (
        isinstance(frames_done, int)
        and frames_done >= target_frames
        and cfg.get("fixed_camera_path") is True
    )
    checks["bench_frames"] = {
        "pass": ok_frames,
        "detail": f"completed={frames_done}, required>={target_frames}, fixed_camera={cfg.get('fixed_camera_path')}",
    }
    if not ok_frames:
        failures.append(f"bench_frames: {checks['bench_frames']['detail']}")

    # 2. Independent Hz & latency fields
    sim_hz = m.get("world_sim_hz")
    nwf_hz = m.get("new_world_frame_hz")
    pres_hz = m.get("present_hz")
    interp = m.get("interpolation_frames")
    repeat = m.get("repeated_present_frames")
    lat = m.get("input_latency_ms")
    vram = m.get("vram_peak_mb")
    ok_hz = (
        all(_is_finite_number(x) and float(x) > 0 for x in (sim_hz, nwf_hz, pres_hz))
        and isinstance(interp, int) and interp >= 0
        and isinstance(repeat, int) and repeat >= 0
        and _is_finite_number(lat) and float(lat) >= 0.0
        and _is_finite_number(vram) and float(vram) >= 0.0
    )
    checks["independent_metrics"] = {
        "pass": ok_hz,
        "detail": f"sim_hz={sim_hz}, new_world_frame_hz={nwf_hz}, present_hz={pres_hz}, latency_ms={lat}, vram_mb={vram}",
    }
    if not ok_hz:
        failures.append(f"independent_metrics: {checks['independent_metrics']['detail']}")

    # 3. CPU submit & GPU pass percentiles (kept strictly separate)
    cpu_ok, cpu_detail = _check_percentiles(m.get("cpu_submit_ms"))
    gpu_ok, gpu_detail = _check_percentiles(m.get("gpu_pass_ms"))
    checks["cpu_submit_timing"] = {"pass": cpu_ok, "detail": cpu_detail}
    checks["gpu_pass_timing"] = {"pass": gpu_ok, "detail": gpu_detail}
    if not cpu_ok:
        failures.append(f"cpu_submit_timing: {cpu_detail}")
    if not gpu_ok:
        failures.append(f"gpu_pass_timing: {gpu_detail}")

    # 4. 3 real PNG screenshots on disk
    shot_issues: List[str] = []
    for k in ("start", "mid", "end"):
        info = shots.get(k)
        if not isinstance(info, dict) or not info.get("valid"):
            shot_issues.append(f"{k}=invalid")
            continue
        p = Path(str(info.get("path", "")))
        live = inspect_png(p)
        if not live.get("valid"):
            shot_issues.append(f"{k}={live.get('error')}")
    ok_shots = len(shot_issues) == 0
    checks["screenshots_3x_png"] = {
        "pass": ok_shots,
        "detail": "start, mid, end valid PNGs" if ok_shots else ", ".join(shot_issues),
    }
    if not ok_shots:
        failures.append(f"screenshots_3x_png: {checks['screenshots_3x_png']['detail']}")

    # 5. Stitched preview PNG <= 2 MiB
    prev_path = Path(str(preview.get("path", "")))
    prev_live = inspect_png(prev_path) if preview.get("ok") else {"valid": False, "error": preview.get("error", "preview_failed")}
    prev_size = int(prev_live.get("size_bytes") or 0)
    ok_prev = bool(prev_live.get("valid")) and 0 < prev_size <= max_preview_bytes
    checks["preview_png_size"] = {
        "pass": ok_prev,
        "detail": f"method={preview.get('method')}, size={prev_size}B (max={max_preview_bytes}B), valid={prev_live.get('valid')}",
    }
    if not ok_prev:
        failures.append(f"preview_png_size: {checks['preview_png_size']['detail']}")

    # Separate honest candidate verdicts (NEVER conflate with N3 plumbing PASS)
    nwf_pass = _is_finite_number(nwf_hz) and float(nwf_hz) >= CANDIDATE_NEW_FRAME_HZ
    pres_ms = (1000.0 / float(pres_hz)) if (_is_finite_number(pres_hz) and float(pres_hz) > 0) else None
    pres_pass = (
        _is_finite_number(pres_hz)
        and float(pres_hz) >= CANDIDATE_PRESENT_HZ
        and pres_ms is not None
        and pres_ms <= CANDIDATE_PRESENT_FRAME_MS
    )

    return {
        "verdict": "PASS" if not failures else "FAIL",
        "vanilla_parity": "未测",
        "candidate_160hz_new_world_frame": {
            "verdict": "PASS" if nwf_pass else "FAIL",
            "measured_hz": nwf_hz,
            "target_hz": CANDIDATE_NEW_FRAME_HZ,
        },
        "candidate_240hz_present": {
            "verdict": "PASS" if pres_pass else "FAIL",
            "measured_hz": pres_hz,
            "measured_frame_ms": round(pres_ms, 3) if pres_ms is not None else None,
            "target_hz": CANDIDATE_PRESENT_HZ,
            "target_frame_ms_max": CANDIDATE_PRESENT_FRAME_MS,
        },
        "checks": checks,
        "failures": failures,
    }


def render_n3_report(
    data: Dict[str, Any],
    evaluation: Dict[str, Any],
    round_num: int,
    now: Optional[datetime] = None,
) -> str:
    cfg = data.get("config") or {}
    scene = data.get("scene") or {}
    m = data.get("metrics") or {}
    cpu = m.get("cpu_submit_ms") or {}
    gpu = m.get("gpu_pass_ms") or {}
    c160 = evaluation["candidate_160hz_new_world_frame"]
    c240 = evaluation["candidate_240hz_present"]
    prev = data.get("preview") or {}

    lines: List[str] = [
        _round_header(round_num, now=now),
        "",
        "# OpenDST v0.4 N3 Report -- Vulkan Client Presentation (Independent Timing)",
        "",
        f"- **N3 Engine Verdict**: **{evaluation['verdict']}**",
        f"- **160 Hz New-World-Frame Candidate**: **{c160['verdict']}** ({c160['measured_hz']} Hz vs >= {c160['target_hz']} Hz)",
        f"- **240 Hz Present Candidate**: **{c240['verdict']}** ({c240['measured_hz']} Hz / {c240['measured_frame_ms']} ms vs >= {c240['target_hz']} Hz / <= {c240['target_frame_ms_max']} ms)",
        f"- **Vanilla Gameplay Parity**: **{evaluation['vanilla_parity']}** (NOT VERIFIED -- N3 evaluates client rendering pipeline only)",
        f"- **Scene**: renderer={scene.get('renderer')}, resolution={scene.get('resolution')}, entities={scene.get('entity_count')}, frames={m.get('frames_completed')}, fixed_camera={cfg.get('fixed_camera_path')}",
        "",
        "> **Timing Independence Rule**: CPU submit and GPU pass overlap in Vulkan pipelining and MUST NOT be summed as frame time.",
        "",
        "## 1. Independent Frame Rate & Latency Metrics",
        "",
        "| Metric | Value |",
        "|---|---|",
        f"| `world_sim_hz` | {m.get('world_sim_hz')} Hz |",
        f"| `new_world_frame_hz` | {m.get('new_world_frame_hz')} Hz |",
        f"| `present_hz` | {m.get('present_hz')} Hz |",
        f"| `interpolation_frames` | {m.get('interpolation_frames')} |",
        f"| `repeated_present_frames` | {m.get('repeated_present_frames')} |",
        f"| `input_latency_ms` | {m.get('input_latency_ms')} ms |",
        f"| `vram_peak_mb` | {m.get('vram_peak_mb')} MB |",
        "",
        "## 2. Separate CPU Submit vs GPU Pass Percentiles (ms)",
        "",
        "| Stage (Independent -- Do Not Sum) | p50 | p95 | p99 | max |",
        "|---|---|---|---|---|",
        f"| CPU submit | {cpu.get('p50')} | {cpu.get('p95')} | {cpu.get('p99')} | {cpu.get('max')} |",
        f"| GPU pass | {gpu.get('p50')} | {gpu.get('p95')} | {gpu.get('p99')} | {gpu.get('max')} |",
        "",
        "## 3. Gate Summary",
        "",
        "| Check | Status | Detail |",
        "|---|---|---|",
    ]
    for name, info in evaluation["checks"].items():
        status = "PASS" if info["pass"] else "FAIL"
        lines.append(f"| `{name}` | **{status}** | {info['detail']} |")

    lines += [
        "",
        "## 4. Screenshots & Preview",
        "",
        f"- Preview PNG: `{prev.get('path')}` ({prev.get('size_bytes')} B, {prev.get('width')}x{prev.get('height')}, method=`{prev.get('method')}`)",
        "- Raw JSON: `docs/bench/n3_vulkan.json`",
        "- Report: `docs/N3_REPORT.md`",
        "",
    ]
    if evaluation["failures"]:
        lines += ["## Failure Reasons", ""]
        for fail in evaluation["failures"]:
            lines.append(f"- {fail}")
        lines.append("")
    return "\n".join(lines)


# ---------------------------------------------------------------------------
# Self-test
# ---------------------------------------------------------------------------

def _write_solid_gradient_png(path: Path, w: int, h: int, r0: int, g0: int, b0: int) -> None:
    rgb = bytearray(w * h * 3)
    idx = 0
    for y in range(h):
        for x in range(w):
            rgb[idx] = (r0 + (x * 40) // max(1, w)) & 0xFF
            rgb[idx + 1] = (g0 + (y * 40) // max(1, h)) & 0xFF
            rgb[idx + 2] = b0 & 0xFF
            idx += 3
    path.write_bytes(_encode_png_rgb(w, h, rgb))


def _write_mock_client(path: Path, frames: int = 10_000, nwf_hz: float = 172.4, pres_hz: float = 248.0, omit_end: bool = False, corrupt_mid: bool = False) -> None:
    code = f"""
import json, struct, sys, zlib
from pathlib import Path
args = sys.argv[1:]
def opt(name):
    return Path(args[args.index(name) + 1])
def make_png(p, r, g, b):
    w, h = 64, 48
    raw = bytearray()
    for y in range(h):
        raw.append(0)
        for x in range(w):
            raw.extend([(r + x) & 255, (g + y) & 255, b & 255])
    def ck(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
    ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
    idat = zlib.compress(bytes(raw))
    p.write_bytes(b"\\x89PNG\\r\\n\\x1a\\n" + ck(b"IHDR", ihdr) + ck(b"IDAT", idat) + ck(b"IEND", b""))
make_png(opt("--screenshot-start"), 20, 80, 180)
if {corrupt_mid!r}:
    opt("--screenshot-mid").write_bytes(b"not a real png")
else:
    make_png(opt("--screenshot-mid"), 180, 80, 20)
if not {omit_end!r}:
    make_png(opt("--screenshot-end"), 30, 180, 70)
print(json.dumps({{
    "renderer": "vulkan",
    "resolution": "1920x1080",
    "entity_count": 20000,
    "fixed_camera_path": True,
    "frames_completed": {frames},
    "world_sim_hz": 30.0,
    "new_world_frame_hz": {nwf_hz},
    "present_hz": {pres_hz},
    "interpolation_frames": 3040,
    "repeated_present_frames": 0,
    "input_latency_ms": 6.4,
    "vram_peak_mb": 412.5,
    "cpu_submit_ms": {{"p50": 1.1, "p95": 1.8, "p99": 2.4, "max": 3.9}},
    "gpu_pass_ms": {{"p50": 2.2, "p95": 2.9, "p99": 3.5, "max": 4.8}},
}}))
"""
    path.write_text(code, encoding="utf-8")


def run_self_test() -> int:
    passed = 0
    total = 0

    def check(name: str, cond: bool, detail: str = "") -> None:
        nonlocal passed, total
        total += 1
        if cond:
            passed += 1
            print(f"[PASS] {name}")
        else:
            print(f"[FAIL] {name}: {detail}")

    with tempfile.TemporaryDirectory(prefix="n3_selftest_") as td:
        root = Path(td)
        # 1. Positive E2E: 10,000 frames + 3 real PNGs + both candidates PASS
        mock_ok = root / "mock_ok.py"
        _write_mock_client(mock_ok, frames=10_000, nwf_hz=172.4, pres_hz=248.0)
        preview_ok = root / "shots_ok" / "opendst_N3_preview.png"
        data_ok = run_n3_bench(mock_ok, 10_000, root / "shots_ok", preview_ok, timeout_s=30.0)
        ev_ok = evaluate_n3(data_ok)
        rep_ok = render_n3_report(data_ok, ev_ok, round_num=1, now=datetime(2026, 12, 25, 15, 0, tzinfo=timezone.utc))
        prev_meta = inspect_png(preview_ok)
        check("e2e_positive_pass", ev_ok["verdict"] == "PASS" and not ev_ok["failures"], str(ev_ok["failures"]))
        check("e2e_candidates_pass", ev_ok["candidate_160hz_new_world_frame"]["verdict"] == "PASS" and ev_ok["candidate_240hz_present"]["verdict"] == "PASS")
        check("stitched_preview_valid", prev_meta.get("valid") is True and prev_meta.get("size_bytes", 0) <= MAX_PREVIEW_BYTES and prev_meta.get("width", 0) >= 192, str(prev_meta))
        check("report_no_sum_and_parity", "MUST NOT be summed" in rep_ok and "未测" in rep_ok and rep_ok.startswith("Round 1 | 2026-12-25 15:00"))

        # 2. Honest candidate FAIL while N3 plumbing PASS
        mock_slow = root / "mock_slow.py"
        _write_mock_client(mock_slow, frames=10_000, nwf_hz=120.0, pres_hz=185.0)
        data_slow = run_n3_bench(mock_slow, 10_000, root / "shots_slow", root / "shots_slow" / "preview.png", timeout_s=30.0)
        ev_slow = evaluate_n3(data_slow)
        check(
            "honest_candidate_fail",
            ev_slow["verdict"] == "PASS"
            and ev_slow["candidate_160hz_new_world_frame"]["verdict"] == "FAIL"
            and ev_slow["candidate_240hz_present"]["verdict"] == "FAIL",
        )

        # 3. Negative: missing 10,000 frames
        mock_short = root / "mock_short.py"
        _write_mock_client(mock_short, frames=5000)
        data_short = run_n3_bench(mock_short, 10_000, root / "shots_short", root / "shots_short" / "preview.png", timeout_s=30.0)
        ev_short = evaluate_n3(data_short)
        check("neg_missing_10k_frames", ev_short["verdict"] == "FAIL" and any("bench_frames" in f for f in ev_short["failures"]))

        # 4. Negative: missing end screenshot
        mock_noshot = root / "mock_noshot.py"
        _write_mock_client(mock_noshot, omit_end=True)
        data_noshot = run_n3_bench(mock_noshot, 10_000, root / "shots_noshot", root / "shots_noshot" / "preview.png", timeout_s=30.0)
        ev_noshot = evaluate_n3(data_noshot)
        check("neg_missing_screenshot", ev_noshot["verdict"] == "FAIL" and any("screenshots_3x_png" in f for f in ev_noshot["failures"]))

        # 5. Negative: corrupt PNG mid screenshot
        mock_corrupt = root / "mock_corrupt.py"
        _write_mock_client(mock_corrupt, corrupt_mid=True)
        data_corrupt = run_n3_bench(mock_corrupt, 10_000, root / "shots_corrupt", root / "shots_corrupt" / "preview.png", timeout_s=30.0)
        ev_corrupt = evaluate_n3(data_corrupt)
        check("neg_corrupt_png", ev_corrupt["verdict"] == "FAIL" and any("screenshots_3x_png" in f for f in ev_corrupt["failures"]))

        # 6. Negative: non-monotonic percentiles
        bad_pct = json.loads(json.dumps(data_ok))
        bad_pct["metrics"]["gpu_pass_ms"] = {"p50": 5.0, "p95": 3.0, "p99": 4.0, "max": 6.0}
        ev_pct = evaluate_n3(bad_pct)
        check("neg_non_monotonic_percentiles", ev_pct["verdict"] == "FAIL" and any("gpu_pass_timing" in f for f in ev_pct["failures"]))

        # 7. Pure-Python stitch size guard downscales when tight limit given
        p1, p2, p3 = root / "g1.png", root / "g2.png", root / "g3.png"
        _write_solid_gradient_png(p1, 200, 120, 10, 40, 120)
        _write_solid_gradient_png(p2, 200, 120, 120, 40, 10)
        _write_solid_gradient_png(p3, 200, 120, 10, 120, 40)
        p_out = root / "tight_preview.png"
        res = build_stitched_preview([p1, p2, p3], p_out, max_bytes=10_000)
        check("stitch_size_guard", res.get("ok") is True and p_out.stat().st_size <= 10_000, str(res))

    print(f"n3_vulkan_bench self-test: {passed}/{total} PASS")
    return 0 if passed == total else 1


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="OpenDST v0.4 N3 Vulkan client benchmark harness")
    parser.add_argument("--client-bin", type=Path, default=Path("target/release/opendst-client.exe"))
    parser.add_argument("--bench-frames", type=int, default=DEFAULT_BENCH_FRAMES)
    parser.add_argument("--screenshots-dir", type=Path, default=Path("docs/screenshots"))
    parser.add_argument("--preview-out", type=Path, default=Path("docs/screenshots/opendst_N3_preview.png"))
    parser.add_argument("--max-preview-bytes", type=int, default=MAX_PREVIEW_BYTES)
    parser.add_argument("--timeout", type=float, default=1800.0)
    parser.add_argument("--out-json", type=Path, default=Path("docs/bench/n3_vulkan.json"))
    parser.add_argument("--out-report", type=Path, default=Path("docs/N3_REPORT.md"))
    parser.add_argument("--round", type=int, default=1)
    parser.add_argument("--from-json", type=Path, default=None)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    if args.from_json is not None:
        data = json.loads(args.from_json.read_text(encoding="utf-8"))
    else:
        data = run_n3_bench(
            client_bin=args.client_bin,
            bench_frames=args.bench_frames,
            screenshots_dir=args.screenshots_dir,
            preview_out=args.preview_out,
            max_preview_bytes=args.max_preview_bytes,
            timeout_s=args.timeout,
        )
        args.out_json.parent.mkdir(parents=True, exist_ok=True)
        args.out_json.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    evaluation = evaluate_n3(data)
    data["evaluation"] = evaluation
    if args.from_json is None:
        args.out_json.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    report = render_n3_report(data, evaluation, round_num=args.round)
    args.out_report.parent.mkdir(parents=True, exist_ok=True)
    args.out_report.write_text(report, encoding="utf-8")

    print(
        f"N3 verdict: {evaluation['verdict']} | "
        f"160Hz={evaluation['candidate_160hz_new_world_frame']['verdict']} | "
        f"240Hz={evaluation['candidate_240hz_present']['verdict']} | "
        f"vanilla_parity={evaluation['vanilla_parity']}"
    )
    for fail in evaluation["failures"]:
        print(f"  FAIL: {fail}", file=sys.stderr)
    return 0 if evaluation["verdict"] == "PASS" else 1


if __name__ == "__main__":
    raise SystemExit(main())
