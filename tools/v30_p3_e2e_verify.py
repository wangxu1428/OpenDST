#!/usr/bin/env python3
"""OpenDST Phase 3 (v3.0-v3.3) live visual E2E verifier and 3x2 preview stitcher.

Drives real live `opendst-server` (`--scenario full_dst --allow-scenario-commands`)
and `opendst-client` (`--play-v30-e2e` + cold-restart `--play-v30-reconnect-check`),
verifies 12 strict gates (including real Steam FSB5 Mode-15 Vorbis PCM decoding,
real UDP loopback LAN discovery, 18-survivor 3-page CharacterSelect, interactive
4-slot Crockpot prediction, full-screen WorldMap overlay zoom/markers, multi-entity
Boss/Mob/Structure BILD/ANIM skeletons, Boss HUD, ODSV v9 save, and bit-exact
cold-restart digest parity), and stitches `docs/screenshots/opendst_v30_preview.png`
with 22px title bars ABOVE each tile (<= 2 MiB).
"""
from __future__ import annotations

import argparse
from datetime import datetime
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import unittest
from typing import Any, Dict, List, Optional, Sequence, Tuple
import zlib

try:
    from PIL import Image, ImageDraw, ImageFont
except Exception:
    Image = None
    ImageDraw = None
    ImageFont = None

EXPECTED_ODSV_VERSION = 9
MAX_PREVIEW_BYTES = 2 * 1024 * 1024
FRAME_W = 1280
FRAME_H = 720
TILE_LABEL_H = 22

EXPECTED_SHOTS: List[Tuple[str, str]] = [
    ("01_18char_select_page3.png", "1. 18-CHAR SELECT PAGE 3/3 (WARLY..WANDA)"),
    ("02_lan_server_browser.png", "2. LIVE UDP LAN SERVER BROWSER"),
    ("03_crockpot_4slot_panel.png", "3. 4-SLOT CROCKPOT PANEL & PREDICTION"),
    ("04_world_map_overlay.png", "4. INTERACTIVE WORLD MAP OVERLAY"),
    ("05_multi_boss_skeletons_hud.png", "5. MULTI-BOSS SKELETONS & BOSS HUD"),
    ("06_vorbis_audio_reconnected.png", "6. REAL VORBIS PCM & RECONNECTED DIGEST"),
]


def _round_header(round_num: int, now: Optional[datetime] = None) -> str:
    ts = (now or datetime.now()).strftime("%Y-%m-%d %H:%M")
    return f"OpenDST Phase 3 (v3.0-v3.3) Live E2E  |  Round {round_num}  |  {ts}"


def _is_int(val: Any) -> bool:
    return isinstance(val, int) and not isinstance(val, bool)


def _is_finite_number(val: Any) -> bool:
    return isinstance(val, (int, float)) and not isinstance(val, bool) and math.isfinite(float(val))


def _sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def pick_free_udp_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def _parse_last_json_object(stdout: str) -> Optional[Dict[str, Any]]:
    text = stdout.strip()
    if not text:
        return None
    try:
        parsed = json.loads(text)
        if isinstance(parsed, dict):
            return parsed
    except json.JSONDecodeError:
        pass
    decoder = json.JSONDecoder()
    last_obj: Optional[Dict[str, Any]] = None
    for idx, ch in enumerate(text):
        if ch != "{":
            continue
        try:
            obj, _ = decoder.raw_decode(text[idx:])
            if isinstance(obj, dict):
                last_obj = obj
        except json.JSONDecodeError:
            continue
    return last_obj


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


def _png_chunk(ctype: bytes, data: bytes) -> bytes:
    crc = zlib.crc32(ctype + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + ctype + data + struct.pack(">I", crc)


def _encode_rgb_png(width: int, height: int, rgb: bytes) -> bytes:
    raw = bytearray()
    stride = width * 3
    for y in range(height):
        raw.append(0)
        raw.extend(rgb[y * stride : (y + 1) * stride])
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + _png_chunk(b"IHDR", ihdr)
        + _png_chunk(b"IDAT", zlib.compress(bytes(raw), level=6))
        + _png_chunk(b"IEND", b"")
    )


def validate_png(path: Path) -> Dict[str, Any]:
    if not path.is_file():
        return {"ok": False, "path": str(path), "error": "missing"}
    raw = path.read_bytes()
    if len(raw) < 24 or raw[:8] != b"\x89PNG\r\n\x1a\n":
        return {"ok": False, "path": str(path), "error": "invalid_png_header"}
    width, height = struct.unpack(">II", raw[16:24])
    if width != FRAME_W or height != FRAME_H:
        return {"ok": False, "path": str(path), "width": width, "height": height, "error": "unexpected_dimensions"}
    if Image is None:
        return {"ok": False, "path": str(path), "error": "pillow_unavailable"}
    with Image.open(path) as img:
        gray = img.convert("L").resize((160, 90))
        px = list(gray.getdata())
        mean_luma = sum(px) / len(px)
        luma_var = sum((v - mean_luma) ** 2 for v in px) / len(px)
    sha = _sha256_file(path)
    return {
        "ok": luma_var >= 8.0 and mean_luma > 2.0,
        "path": str(path),
        "bytes": len(raw),
        "width": width,
        "height": height,
        "mean_luma": round(mean_luma, 3),
        "luma_var": round(luma_var, 3),
        "sha256": sha,
    }


def _load_font(size: int) -> Any:
    if ImageFont is None:
        return None
    for cand in (
        "C:/Windows/Fonts/consola.ttf",
        "C:/Windows/Fonts/arial.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    ):
        if Path(cand).is_file():
            try:
                return ImageFont.truetype(cand, size=size)
            except Exception:
                pass
    return ImageFont.load_default()


def build_stitched_preview(
    shot_paths: Sequence[Path],
    labels: Sequence[str],
    preview_out: Path,
    header_text: str,
    max_bytes: int = MAX_PREVIEW_BYTES,
) -> Dict[str, Any]:
    preview_out.parent.mkdir(parents=True, exist_ok=True)
    if Image is None or ImageDraw is None:
        return {"ok": False, "path": str(preview_out), "bytes": 0, "error": "pillow_unavailable"}
    imgs = [Image.open(p).convert("RGB") for p in shot_paths]
    try:
        cols, rows = 3, 2
        pad = 12
        header_h = 38
        font_hdr = _load_font(18)
        font_lbl = _load_font(13)
        for tw, th in [(640, 360), (560, 315), (480, 270), (420, 236)]:
            cw = cols * tw + (cols + 1) * pad
            ch = header_h + rows * (TILE_LABEL_H + th) + (rows + 1) * pad
            canvas = Image.new("RGB", (cw, ch), (18, 22, 28))
            draw = ImageDraw.Draw(canvas)
            draw.rectangle([0, 0, cw, header_h], fill=(12, 16, 22))
            draw.text((pad, 9), header_text, fill=(238, 212, 140), font=font_hdr)
            for idx, (img, lbl) in enumerate(zip(imgs, labels)):
                r, c = divmod(idx, cols)
                x0 = pad + c * (tw + pad)
                y0 = header_h + pad + r * (TILE_LABEL_H + th + pad)
                # 22px title bar sits strictly ABOVE the resized screenshot (never covering HUD).
                draw.rectangle([x0, y0, x0 + tw, y0 + TILE_LABEL_H], fill=(12, 16, 22))
                draw.text((x0 + 8, y0 + 4), lbl, fill=(190, 220, 255), font=font_lbl)
                resized = img.resize((tw, th), Image.Resampling.LANCZOS)
                canvas.paste(resized, (x0, y0 + TILE_LABEL_H))
            canvas.save(preview_out, format="PNG", optimize=True, compress_level=9)
            size = preview_out.stat().st_size
            if size <= max_bytes:
                return {"ok": True, "path": str(preview_out), "bytes": size, "width": cw, "height": ch}
        return {
            "ok": False,
            "path": str(preview_out),
            "bytes": preview_out.stat().st_size,
            "error": "preview_exceeds_max_bytes",
        }
    finally:
        for img in imgs:
            img.close()


def inspect_save_dir(save_dir: Path, expected_schema: int = EXPECTED_ODSV_VERSION) -> Dict[str, Any]:
    if not save_dir.is_dir():
        return {"ok": False, "error": "missing_save_dir", "files": []}
    matched: List[str] = []
    for path in sorted(save_dir.rglob("*")):
        if not path.is_file():
            continue
        raw = path.read_bytes()
        if len(raw) >= 8 and raw[:4] == b"ODSV":
            ver = struct.unpack("<I", raw[4:8])[0]
            if ver == expected_schema:
                matched.append(path.name)
    return {"ok": len(matched) > 0, "schema_version": expected_schema, "files": matched}


def evaluate_gates(
    play_doc: Dict[str, Any],
    reconn_doc: Dict[str, Any],
    save_check: Dict[str, Any],
    frame_checks: Sequence[Dict[str, Any]],
    preview_info: Dict[str, Any],
    exit_codes: Dict[str, int],
) -> Dict[str, Any]:
    digest_before = str(play_doc.get("world_digest_before") or play_doc.get("world_digest") or "")
    digest_after = str(reconn_doc.get("world_digest_after") or reconn_doc.get("world_digest") or "")
    vorbis_real = int(play_doc.get("vorbis_decoded_real_count") or 0)
    reconn_vorbis = int(reconn_doc.get("vorbis_decoded_real_count") or 0)
    audio_rms = float(play_doc.get("audio_rms") or 0.0)
    fsb_banks = int(play_doc.get("fsb_banks_indexed") or 0)
    lan_count = int(play_doc.get("lan_servers_discovered") or 0)
    lan_ping = play_doc.get("lan_ping_ms")
    pages = int(play_doc.get("char_select_pages_verified") or 0)
    char_id = play_doc.get("selected_character_id")
    dish = str(play_doc.get("crockpot_predicted_dish") or "").strip()
    cooked = int(play_doc.get("cooked_dishes_count") or 0)
    map_zoom_ok = bool(play_doc.get("world_map_zoom_tested"))
    map_markers = int(play_doc.get("world_map_markers_count") or 0)
    skel_layers = int(play_doc.get("multi_entity_skeleton_layers") or 0)
    boss_skels = int(play_doc.get("boss_skeletons_rendered") or 0)
    boss_hud_ok = bool(play_doc.get("boss_hud_visible"))
    boss_max_hp = play_doc.get("active_boss_max_hp")
    swaps = int(play_doc.get("equipment_swaps") or 0)
    unique_hashes = {fc.get("sha256") for fc in frame_checks if fc.get("ok") and fc.get("sha256")}
    all_frames_ok = len(frame_checks) == 6 and all(bool(fc.get("ok")) for fc in frame_checks)
    all_zero_exit = all(code == 0 for code in exit_codes.values())
    play_ok = play_doc.get("ok") is True
    reconn_ok = reconn_doc.get("ok") is True
    preview_bytes = int(preview_info.get("bytes") or 0)
    bit_exact = (
        reconn_ok
        and bool(digest_before)
        and digest_before.lower() == digest_after.lower()
        and bool(reconn_doc.get("reconnected"))
    )

    gates: Dict[str, bool] = {
        "vorbis_real_pcm_decoded": (
            vorbis_real > 0 and reconn_vorbis > 0 and _is_finite_number(audio_rms) and audio_rms > 0.0 and fsb_banks > 0
        ),
        "lan_discovery_live": lan_count >= 1 and _is_finite_number(lan_ping) and float(lan_ping) >= 0.0,
        "char18_select_verified": pages == 3 and _is_int(char_id) and 0 <= int(char_id) <= 17,
        "crockpot_4slot_predicted": len(dish) > 0 and cooked >= 1,
        "world_map_overlay_verified": map_zoom_ok and map_markers >= 2,
        "multi_entity_boss_skeletons": skel_layers > 0 and boss_skels >= 1,
        "boss_hud_rendered": boss_hud_ok and _is_finite_number(boss_max_hp) and float(boss_max_hp) > 0.0,
        "paperdoll_equipment_swaps": swaps >= 1,
        "odsv_save_valid": bool(save_check.get("ok")),
        "cold_restart_bit_exact": bit_exact,
        "preview_under_2mib": bool(preview_info.get("ok")) and 0 < preview_bytes <= MAX_PREVIEW_BYTES,
        "six_unique_frames_zero_crash": all_frames_ok and len(unique_hashes) == 6 and all_zero_exit and play_ok and reconn_ok,
    }
    passed = sum(1 for v in gates.values() if v)
    return {
        "ok": passed == len(gates) and play_ok and reconn_ok,
        "gates_passed": passed,
        "gates_total": len(gates),
        "gates": gates,
        "world_digest_before": digest_before,
        "world_digest_after": digest_after,
        "digest_bit_exact": bit_exact,
    }


def _default_bins(repo_root: Path) -> Tuple[Path, Path]:
    ext = ".exe" if os.name == "nt" else ""
    return (
        repo_root / "target" / "release" / f"opendst-server{ext}",
        repo_root / "target" / "release" / f"opendst-client{ext}",
    )


def _normalize_server_rc(rc: int, was_alive: bool) -> int:
    if not was_alive:
        return rc if rc != 0 else -1
    return 0 if rc in (0, -15, 1, 15) else rc


def run_live_e2e(
    server_bin: Path,
    client_bin: Path,
    save_dir: Path,
    shot_dir: Path,
    preview_out: Path,
    round_num: int,
    server_warmup_s: float = 0.8,
) -> Dict[str, Any]:
    if save_dir.exists():
        shutil.rmtree(save_dir)
    save_dir.mkdir(parents=True, exist_ok=True)
    shot_dir.mkdir(parents=True, exist_ok=True)

    port1 = pick_free_udp_port()
    addr1 = f"127.0.0.1:{port1}"
    lan_port = pick_free_udp_port()
    while lan_port == port1:
        lan_port = pick_free_udp_port()
    lan_addr = f"127.0.0.1:{lan_port}"
    srv1 = subprocess.Popen(
        _cmd_for_bin(
            server_bin,
            [
                "--serve", addr1,
                "--scenario", "full_dst",
                "--allow-scenario-commands",
                "--lan-beacon",
                "--lan-bind", lan_addr,
                "--server-name", "OpenDST Full DST LAN",
                "--save-dir", str(save_dir),
                "--seed", "4242",
                "--json",
            ],
        ),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    time.sleep(server_warmup_s)
    cli1 = subprocess.run(
        _cmd_for_bin(
            client_bin,
            [
                "--connect", addr1,
                "--play-v30-e2e",
                "--lan-probe-addr", lan_addr,
                "--screenshot-dir", str(shot_dir),
                "--json",
            ],
        ),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        timeout=120,
    )
    srv1_was_alive = srv1.poll() is None
    _, _, srv1_rc = _stop_process(srv1)
    play_doc = _parse_last_json_object(cli1.stdout) or {"ok": False, "stderr": cli1.stderr[-1000:]}
    save_check = inspect_save_dir(save_dir, expected_schema=EXPECTED_ODSV_VERSION)
    expected_digest = str(play_doc.get("world_digest_before") or play_doc.get("world_digest") or "")

    port2 = pick_free_udp_port()
    addr2 = f"127.0.0.1:{port2}"
    srv2 = subprocess.Popen(
        _cmd_for_bin(
            server_bin,
            [
                "--serve", addr2,
                "--scenario", "full_dst",
                "--allow-scenario-commands",
                "--save-dir", str(save_dir),
                "--resume-day1",
                "--seed", "4242",
                "--json",
            ],
        ),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    time.sleep(server_warmup_s)
    reconn_args = [
        "--connect", addr2,
        "--play-v30-reconnect-check",
        "--screenshot-dir", str(shot_dir),
        "--json",
    ]
    if expected_digest:
        reconn_args.extend(["--expected-digest", expected_digest])
    cli2 = subprocess.run(
        _cmd_for_bin(client_bin, reconn_args),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        timeout=120,
    )
    srv2_was_alive = srv2.poll() is None
    _, _, srv2_rc = _stop_process(srv2)
    reconn_doc = _parse_last_json_object(cli2.stdout) or {"ok": False, "stderr": cli2.stderr[-1000:]}

    shot_paths = [shot_dir / name for name, _ in EXPECTED_SHOTS]
    labels = [label for _, label in EXPECTED_SHOTS]
    frame_checks = [validate_png(p) for p in shot_paths]
    if all(bool(fc.get("ok")) for fc in frame_checks):
        preview_info = build_stitched_preview(shot_paths, labels, preview_out, _round_header(round_num))
    else:
        preview_info = {"ok": False, "path": str(preview_out), "bytes": 0, "error": "invalid_frames"}

    # Only normalize termination signal codes when the server process was still alive until stop.
    exit_codes = {
        "client_play": int(cli1.returncode),
        "client_reconnect": int(cli2.returncode),
        "server_play_alive_until_stop": _normalize_server_rc(srv1_rc, srv1_was_alive),
        "server_reconn_alive_until_stop": _normalize_server_rc(srv2_rc, srv2_was_alive),
    }
    eval_res = evaluate_gates(play_doc, reconn_doc, save_check, frame_checks, preview_info, exit_codes)
    # Mirror cold-restart fields onto top-level report for easy inspection.
    merged = {
        "ok": eval_res["ok"],
        "round": round_num,
        "gates_passed": eval_res["gates_passed"],
        "gates_total": eval_res["gates_total"],
        "gates": eval_res["gates"],
        "exit_codes": exit_codes,
        "play": {
            **play_doc,
            "world_digest_after": reconn_doc.get("world_digest_after") or reconn_doc.get("world_digest"),
            "digest_bit_exact": eval_res["digest_bit_exact"],
        },
        "reconnect": reconn_doc,
        "save_check": save_check,
        "frame_checks": frame_checks,
        "preview": preview_info,
    }
    return merged


def _make_test_png(path: Path, r0: int, g0: int, b0: int) -> None:
    rgb = bytearray(FRAME_W * FRAME_H * 3)
    for y in range(FRAME_H):
        for x in range(FRAME_W):
            idx = (y * FRAME_W + x) * 3
            rgb[idx] = (r0 + (x // 8)) & 0xFF
            rgb[idx + 1] = (g0 + (y // 6)) & 0xFF
            rgb[idx + 2] = (b0 + ((x + y) // 16)) & 0xFF
    path.write_bytes(_encode_rgb_png(FRAME_W, FRAME_H, bytes(rgb)))


class SelfTest(unittest.TestCase):
    def test_mock_e2e_12_gates_and_negative_vorbis_check(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            mock_srv = root / "mock_server.py"
            mock_cli = root / "mock_client.py"
            save_dir = root / "save"
            shot_dir = root / "shots"
            preview_out = root / "preview.png"
            digest = "a1b2c3d4e5f60718293a4b5c6d7e8f90"
            mock_srv.write_text(
                "import argparse, pathlib, struct, time\n"
                "p = argparse.ArgumentParser()\n"
                "p.add_argument('--serve'); p.add_argument('--scenario')\n"
                "p.add_argument('--allow-scenario-commands', action='store_true')\n"
                "p.add_argument('--lan-beacon', action='store_true')\n"
                "p.add_argument('--lan-bind'); p.add_argument('--server-name')\n"
                "p.add_argument('--save-dir'); p.add_argument('--resume-day1', action='store_true')\n"
                "p.add_argument('--seed', type=int); p.add_argument('--json', action='store_true')\n"
                "a = p.parse_args()\n"
                "d = pathlib.Path(a.save_dir); d.mkdir(parents=True, exist_ok=True)\n"
                "(d / 'world.odsv').write_bytes(b'ODSV' + struct.pack('<I', 9) + b'ok')\n"
                "time.sleep(5)\n",
                encoding="utf-8",
            )
            mock_cli.write_text(
                "import argparse, json, pathlib, struct, zlib\n"
                "def wpng(path, r0, g0, b0):\n"
                "    w, h = 1280, 720\n"
                "    raw = bytearray()\n"
                "    for y in range(h):\n"
                "        raw.append(0)\n"
                "        row = bytearray(w * 3)\n"
                "        for x in range(w):\n"
                "            i = x * 3\n"
                "            row[i] = (r0 + (x >> 3)) & 255\n"
                "            row[i+1] = (g0 + (y >> 3)) & 255\n"
                "            row[i+2] = (b0 + ((x ^ y) >> 3)) & 255\n"
                "        raw.extend(row)\n"
                "    def ch(t, d): return struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t+d)&0xffffffff)\n"
                "    path.write_bytes(b'\\x89PNG\\r\\n\\x1a\\n' + ch(b'IHDR', struct.pack('>IIBBBBB',w,h,8,2,0,0,0)) + ch(b'IDAT', zlib.compress(bytes(raw),1)) + ch(b'IEND', b''))\n"
                "p = argparse.ArgumentParser()\n"
                "p.add_argument('--connect'); p.add_argument('--play-v30-e2e', action='store_true')\n"
                "p.add_argument('--lan-probe-addr')\n"
                "p.add_argument('--play-v30-reconnect-check', action='store_true')\n"
                "p.add_argument('--expected-digest'); p.add_argument('--screenshot-dir'); p.add_argument('--json', action='store_true')\n"
                "a = p.parse_args()\n"
                "sd = pathlib.Path(a.screenshot_dir); sd.mkdir(parents=True, exist_ok=True)\n"
                f"digest = '{digest}'\n"
                "if a.play_v30_e2e:\n"
                "    for idx, name in enumerate(['01_18char_select_page3.png','02_lan_server_browser.png','03_crockpot_4slot_panel.png','04_world_map_overlay.png','05_multi_boss_skeletons_hud.png']):\n"
                "        wpng(sd / name, idx * 40, idx * 25, 90)\n"
                "    print(json.dumps({'ok':True,'world_digest':digest,'world_digest_before':digest,'selected_character_id':12,'char_select_pages_verified':3,'lan_servers_discovered':1,'lan_ping_ms':0.5,'crockpot_predicted_dish':'Fistful of Jam','cooked_dishes_count':1,'world_map_zoom_tested':True,'world_map_markers_count':4,'multi_entity_skeleton_layers':240,'boss_skeletons_rendered':2,'boss_hud_visible':True,'active_boss_max_hp':27500.0,'equipment_swaps':1,'fsb_banks_indexed':143,'vorbis_decoded_real_count':8,'foley_fallback_count':0,'audio_rms':0.082}))\n"
                "else:\n"
                "    wpng(sd / '06_vorbis_audio_reconnected.png', 20, 140, 180)\n"
                "    print(json.dumps({'ok':True,'world_digest':digest,'world_digest_after':digest,'digest_bit_exact':True,'reconnected':True,'vorbis_decoded_real_count':8,'audio_rms':0.082}))\n",
                encoding="utf-8",
            )
            res = run_live_e2e(mock_srv, mock_cli, save_dir, shot_dir, preview_out, round_num=1, server_warmup_s=0.2)
            self.assertTrue(res["ok"], f"expected all gates pass: {res['gates']}")
            self.assertEqual(res["gates_passed"], 12)
            self.assertTrue(preview_out.is_file())
            self.assertLessEqual(preview_out.stat().st_size, MAX_PREVIEW_BYTES)

            # Negative check: zero real Vorbis decoded must fail vorbis_real_pcm_decoded gate.
            bad_play = dict(res["play"])
            bad_play["vorbis_decoded_real_count"] = 0
            neg = evaluate_gates(
                bad_play,
                res["reconnect"],
                res["save_check"],
                res["frame_checks"],
                res["preview"],
                res["exit_codes"],
            )
            self.assertFalse(neg["gates"]["vorbis_real_pcm_decoded"])
            self.assertFalse(neg["ok"])

            # Negative check: play_doc["ok"] = False must fail gate & overall ok.
            bad_play_ok = dict(res["play"])
            bad_play_ok["ok"] = False
            neg_play_ok = evaluate_gates(
                bad_play_ok, res["reconnect"], res["save_check"], res["frame_checks"], res["preview"], res["exit_codes"]
            )
            self.assertFalse(neg_play_ok["gates"]["six_unique_frames_zero_crash"])
            self.assertFalse(neg_play_ok["ok"])

            # Negative check: reconn_doc["ok"] = False must fail gate & overall ok.
            bad_reconn_ok = dict(res["reconnect"])
            bad_reconn_ok["ok"] = False
            neg_reconn_ok = evaluate_gates(
                res["play"], bad_reconn_ok, res["save_check"], res["frame_checks"], res["preview"], res["exit_codes"]
            )
            self.assertFalse(neg_reconn_ok["gates"]["six_unique_frames_zero_crash"])
            self.assertFalse(neg_reconn_ok["gates"]["cold_restart_bit_exact"])
            self.assertFalse(neg_reconn_ok["ok"])

            # Negative check: early server exit before stop (even rc=0 or rc=1) must fail.
            self.assertEqual(_normalize_server_rc(1, True), 0)
            self.assertNotEqual(_normalize_server_rc(1, False), 0)
            self.assertNotEqual(_normalize_server_rc(0, False), 0)
            crash_srv = root / "crash_server.py"
            crash_srv.write_text("import sys; sys.exit(1)\n", encoding="utf-8")
            crash_res = run_live_e2e(
                crash_srv, mock_cli, root / "save_crash", root / "shots_crash", root / "preview_crash.png", round_num=1, server_warmup_s=0.2
            )
            self.assertFalse(crash_res["gates"]["six_unique_frames_zero_crash"])
            self.assertFalse(crash_res["ok"])

            # Negative check: missing Pillow must return ok=False rather than fabricated luma.
            global Image
            saved_image = Image
            try:
                Image = None
                no_pil = validate_png(shot_dir / "01_18char_select_page3.png")
                self.assertFalse(no_pil["ok"])
                self.assertEqual(no_pil.get("error"), "pillow_unavailable")
            finally:
                Image = saved_image


def run_self_test() -> int:
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(SelfTest)
    runner = unittest.TextTestRunner(verbosity=2)
    return 0 if runner.run(suite).wasSuccessful() else 1


def main(argv: Optional[Sequence[str]] = None) -> int:
    default_root = Path(__file__).resolve().parent.parent
    parser = argparse.ArgumentParser(description="OpenDST Phase 3 (v3.0-v3.3) Live Visual E2E Verifier")
    parser.add_argument("--self-test", action="store_true", help="Run offline mock E2E self-tests")
    parser.add_argument("--round", type=int, default=1, help="Verification round label")
    parser.add_argument("--repo", type=Path, default=default_root, help="OpenDST repository root")
    parser.add_argument("--server-bin", type=Path, default=None)
    parser.add_argument("--client-bin", type=Path, default=None)
    parser.add_argument("--screenshot-dir", type=Path, default=None)
    parser.add_argument("--preview-out", type=Path, default=None)
    parser.add_argument("--out", type=Path, default=None, help="Optional JSON report output path")
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    repo_root = args.repo.resolve()
    def_srv, def_cli = _default_bins(repo_root)
    server_bin = (args.server_bin or def_srv).resolve()
    client_bin = (args.client_bin or def_cli).resolve()
    shot_dir = (args.screenshot_dir or (repo_root / "docs" / "screenshots" / "v30_raw")).resolve()
    preview_out = (args.preview_out or (repo_root / "docs" / "screenshots" / "opendst_v30_preview.png")).resolve()
    save_dir = Path(tempfile.mkdtemp(prefix="opendst_v30_save_"))
    try:
        report = run_live_e2e(server_bin, client_bin, save_dir, shot_dir, preview_out, round_num=args.round)
    finally:
        shutil.rmtree(save_dir, ignore_errors=True)

    payload = json.dumps(report, indent=2)
    if args.out is not None:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(payload + "\n", encoding="utf-8")
    print(payload)
    return 0 if report.get("ok") else 1


if __name__ == "__main__":
    raise SystemExit(main())
