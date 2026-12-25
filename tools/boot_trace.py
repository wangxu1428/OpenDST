#!/usr/bin/env python3
"""Parse Klei/mlua Lua runtime errors and extract exact Steam DST script context.

Designed for script-driven engine development (M1/M2/M4): run any command via
`--cmd` or inspect a log via `--log`, detect missing Lua methods/fields/globals/
modules, open the user's local Steam DST `scripts.zip` read-only, extract ±N
lines around the exact failing Lua line, infer the calling object/receiver, and
print a structured JSON or Markdown diagnostic pointing to the next binding.

License: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import zipfile
from pathlib import Path
from typing import Dict, List, Optional, Sequence, Tuple

# Reuse scripts.zip auto-detection pattern (standalone stdlib; no external deps).
def _steam_library_roots() -> List[Path]:
    vdf_candidates: List[Path] = []
    pf86 = os.environ.get("ProgramFiles(x86)")
    if pf86:
        vdf_candidates.append(Path(pf86) / "Steam" / "steamapps" / "libraryfolders.vdf")
    local_app = os.environ.get("LOCALAPPDATA")
    if local_app:
        vdf_candidates.append(Path(local_app) / "Steam" / "steamapps" / "libraryfolders.vdf")
    home = Path.home()
    vdf_candidates.extend(
        [
            home / ".local" / "share" / "Steam" / "steamapps" / "libraryfolders.vdf",
            home / ".steam" / "steam" / "steamapps" / "libraryfolders.vdf",
            home / "Library" / "Application Support" / "Steam" / "steamapps" / "libraryfolders.vdf",
        ]
    )
    roots: List[Path] = []
    path_pat = re.compile(r'"path"\s+"([^"]+)"')
    for vdf in vdf_candidates:
        if not vdf.is_file():
            continue
        try:
            text = vdf.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        for m in path_pat.finditer(text):
            roots.append(Path(m.group(1).replace("\\\\", "\\")))
    return roots


def discover_scripts_zip(explicit: Optional[str] = None) -> Optional[Path]:
    """Locate local Steam DST `scripts.zip` (returns None if not installed)."""
    if explicit:
        p = Path(explicit)
        if p.is_file():
            return p
        candidate = p / "data" / "databundles" / "scripts.zip"
        if candidate.is_file():
            return candidate
        raise FileNotFoundError(f"scripts.zip not found at specified path: {explicit}")

    dst_roots: List[Path] = []
    env_root = os.environ.get("OPENDST_DST_ROOT")
    if env_root:
        dst_roots.append(Path(env_root))
    dst_roots.extend(
        [
            Path(r"D:\steam\steamapps\common\Don't Starve Together"),
            Path(r"C:\Program Files (x86)\Steam\steamapps\common\Don't Starve Together"),
            Path(r"D:\SteamLibrary\steamapps\common\Don't Starve Together"),
            Path(r"E:\SteamLibrary\steamapps\common\Don't Starve Together"),
            Path.home() / ".local" / "share" / "Steam" / "steamapps" / "common" / "Don't Starve Together",
            Path.home() / ".steam" / "steam" / "steamapps" / "common" / "Don't Starve Together",
        ]
    )
    for lib in _steam_library_roots():
        dst_roots.append(lib / "steamapps" / "common" / "Don't Starve Together")
    for root in dst_roots:
        zpath = root / "data" / "databundles" / "scripts.zip"
        if zpath.is_file():
            return zpath
    return None


# Location patterns in Lua 5.1 / LuaJIT / mlua errors and stack tracebacks.
LOCATION_RE = re.compile(
    r"""(?:\[string\s+"([^"]+)"\]|@?([A-Za-z0-9_./\\-]+\.lua)):(\d+):"""
)

STACK_FRAME_RE = re.compile(
    r"""^\s*(?:\[string\s+"([^"]+)"\]|@?([A-Za-z0-9_./\\-]+\.lua)):(\d+):\s*(in\s+.+)$"""
)

ERROR_CLASSIFIERS: Tuple[Tuple[str, re.Pattern[str]], ...] = (
    ("missing_method", re.compile(r"attempt to call method '([^']+)'")),
    ("missing_field_call", re.compile(r"attempt to call field '([^']+)'")),
    ("missing_global_call", re.compile(r"attempt to call global '([^']+)'")),
    ("missing_global", re.compile(r"attempt to index global '([^']+)'")),
    ("missing_field_index", re.compile(r"attempt to index field '([^']+)'")),
    ("nil_local_index", re.compile(r"attempt to index local '([^']+)'")),
    ("missing_module", re.compile(r"module '([^']+)' not found")),
)


def _normalize_lua_path(raw_path: str) -> str:
    cleaned = raw_path.strip().lstrip("@").replace("\\", "/")
    while cleaned.startswith("./"):
        cleaned = cleaned[2:]
    return cleaned


class ScriptsZipIndex:
    """Case-insensitive read-only lookup index over Steam DST `scripts.zip`."""

    def __init__(self, zip_path: Optional[Path]) -> None:
        self.zip_path = zip_path
        self._by_lower: Dict[str, str] = {}
        if zip_path is not None and zip_path.is_file():
            with zipfile.ZipFile(zip_path, "r") as zf:
                for name in zf.namelist():
                    self._by_lower[name.lower()] = name

    def resolve_entry(self, raw_path: str) -> Optional[str]:
        if not self._by_lower:
            return None
        norm = _normalize_lua_path(raw_path)
        candidates = [norm]
        if not norm.lower().startswith("scripts/"):
            candidates.append(f"scripts/{norm}")
        if not norm.lower().endswith(".lua"):
            candidates.append(f"{norm}.lua")
            if not norm.lower().startswith("scripts/"):
                candidates.append(f"scripts/{norm}.lua")
        for c in candidates:
            hit = self._by_lower.get(c.lower())
            if hit:
                return hit
        # Suffix match if Lua truncated a leading path prefix (e.g. ".../prefabs/wilson.lua")
        trimmed = norm.lstrip(".")
        if trimmed:
            low = trimmed.lower()
            for k, v in self._by_lower.items():
                if k.endswith(low):
                    return v
        return None

    def extract_context(
        self, raw_path: str, line_no: int, radius: int = 5
    ) -> Tuple[Optional[str], List[Dict[str, object]], Optional[str]]:
        """Return `(matched_zip_entry, context_lines, exact_error_line_text)`."""
        if self.zip_path is None or line_no <= 0:
            return None, [], None
        entry = self.resolve_entry(raw_path)
        if entry is None:
            return None, [], None
        with zipfile.ZipFile(self.zip_path, "r") as zf:
            text = zf.read(entry).decode("utf-8", errors="replace")
        all_lines = text.splitlines()
        if not all_lines:
            return entry, [], None
        start = max(1, line_no - radius)
        end = min(len(all_lines), line_no + radius)
        ctx: List[Dict[str, object]] = []
        exact_line: Optional[str] = None
        for ln in range(start, end + 1):
            content = all_lines[ln - 1]
            is_err = ln == line_no
            if is_err:
                exact_line = content
            ctx.append({"line": ln, "is_error": is_err, "text": content})
        return entry, ctx, exact_line


def infer_receiver_from_line(
    error_kind: str, symbol: str, source_line: Optional[str]
) -> Optional[str]:
    """Infer the Lua receiver expression (e.g. `WorldSim`, `inst.entity`) from the failing line."""
    if not source_line or not symbol:
        return None
    if error_kind == "missing_method":
        m = re.search(rf"([A-Za-z_][A-Za-z0-9_.]*)\s*:\s*{re.escape(symbol)}\b", source_line)
        if m:
            return m.group(1)
    elif error_kind in ("missing_field_call", "missing_field_index"):
        m = re.search(rf"([A-Za-z_][A-Za-z0-9_.]*)\s*\.\s*{re.escape(symbol)}\b", source_line)
        if m:
            return m.group(1)
    return None


def suggest_next_binding(
    error_kind: str,
    symbol: str,
    receiver: Optional[str],
    zip_index: ScriptsZipIndex,
) -> str:
    if error_kind == "missing_method":
        if receiver:
            if receiver.lower().endswith("entity") and symbol.startswith("Add"):
                return f"Expose Entity native component binding `{receiver}:{symbol}()` (Rust NativeComponentKind::{symbol[3:]}) in crates/opendst-lua"
            return f"Implement Lua method `{receiver}:{symbol}()` in crates/opendst-lua"
        return f"Implement Lua method `:{symbol}()` on the receiver userdata/table in crates/opendst-lua"
    if error_kind in ("missing_field_call", "missing_field_index"):
        if receiver:
            return f"Provide field/function `{receiver}.{symbol}` in crates/opendst-lua"
        return f"Provide missing table field `{symbol}` in crates/opendst-lua"
    if error_kind in ("missing_global", "missing_global_call"):
        return f"Register global `{symbol}` in LuaRuntime bootstrap (crates/opendst-lua)"
    if error_kind == "missing_module":
        mod_path = symbol.replace(".", "/") + ".lua"
        resolved = zip_index.resolve_entry(mod_path)
        if resolved:
            return f"Ensure VFS package.loaders resolves `{symbol}` -> `{resolved}`"
        return f"Provide stub or VFS search path for missing Lua module `{symbol}` (`{mod_path}`)"
    if error_kind == "nil_local_index":
        return f"Local `{symbol}` evaluated to nil — inspect preceding call/return value in context"
    return "Inspect extracted Lua source context to identify missing runtime behavior"


def parse_lua_diagnostics(
    log_text: str,
    zip_index: ScriptsZipIndex,
    context_radius: int = 5,
) -> List[Dict[str, object]]:
    """Parse all Klei/mlua Lua runtime errors from `log_text`."""
    lines = log_text.splitlines()
    diagnostics: List[Dict[str, object]] = []
    seen_keys: set[Tuple[str, str, Optional[str], Optional[int]]] = set()

    i = 0
    while i < len(lines):
        line = lines[i]
        matched_kind: Optional[str] = None
        matched_symbol: Optional[str] = None

        for kind, pat in ERROR_CLASSIFIERS:
            cm = pat.search(line)
            if cm:
                matched_kind = kind
                matched_symbol = cm.group(1)
                break

        if matched_kind is None:
            i += 1
            continue

        # Extract primary file:line on the error line itself (if present).
        source_file: Optional[str] = None
        line_no: Optional[int] = None
        lm = LOCATION_RE.search(line)
        if lm:
            source_file = _normalize_lua_path(lm.group(1) or lm.group(2))
            line_no = int(lm.group(3))

        # Collect trailing stack traceback frames (if present within next ~25 lines).
        stack_frames: List[Dict[str, object]] = []
        j = i + 1
        in_tb = False
        while j < min(len(lines), i + 30):
            nxt = lines[j]
            if "stack traceback:" in nxt:
                in_tb = True
                j += 1
                continue
            sm = STACK_FRAME_RE.match(nxt)
            if sm:
                in_tb = True
                fpath = _normalize_lua_path(sm.group(1) or sm.group(2))
                fln = int(sm.group(3))
                stack_frames.append({"file": fpath, "line": fln, "where": sm.group(4).strip()})
                j += 1
                continue
            if in_tb:
                if nxt.strip().startswith("[C]:") or nxt.strip().startswith("no file "):
                    j += 1
                    continue
                if nxt.strip() == "" or not nxt.startswith(("\t", " ")):
                    break
            elif nxt.strip().startswith("no file "):
                j += 1
                continue
            else:
                break
            j += 1

        # If header lacked file:line (common for `module 'Z' not found`), use top Lua stack frame.
        if source_file is None and stack_frames:
            source_file = str(stack_frames[0]["file"])
            line_no = int(stack_frames[0]["line"])

        dedup_key = (matched_kind, matched_symbol or "", source_file, line_no)
        if dedup_key not in seen_keys:
            seen_keys.add(dedup_key)
            zip_entry = None
            ctx_lines: List[Dict[str, object]] = []
            exact_line: Optional[str] = None
            if source_file and line_no:
                zip_entry, ctx_lines, exact_line = zip_index.extract_context(
                    source_file, line_no, radius=context_radius
                )
            receiver = infer_receiver_from_line(matched_kind, matched_symbol or "", exact_line)
            hint = suggest_next_binding(matched_kind, matched_symbol or "", receiver, zip_index)
            diagnostics.append(
                {
                    "error_kind": matched_kind,
                    "symbol": matched_symbol,
                    "receiver_hint": receiver,
                    "raw_error": line.strip(),
                    "source_file": source_file,
                    "zip_entry": zip_entry,
                    "line": line_no,
                    "exact_line": exact_line,
                    "context": ctx_lines,
                    "stack_frames": stack_frames,
                    "next_binding_hint": hint,
                }
            )
        i = max(i + 1, j)

    return diagnostics


def render_text_diagnostics(payload: Dict[str, object]) -> str:
    diags: List[Dict[str, object]] = payload["diagnostics"]  # type: ignore[assignment]
    lines: List[str] = [
        f"OpenDST Boot Trace | Diagnostics: {len(diags)} | scripts.zip: {payload['scripts_zip'] or 'not found'}"
    ]
    if payload.get("command") is not None:
        lines.append(f"Command: {payload['command']} (exit={payload.get('exit_code')})")
    if not diags:
        lines.append("No Lua runtime errors detected.")
        return "\n".join(lines)

    for idx, d in enumerate(diags, start=1):
        lines.append("")
        lines.append("=" * 78)
        loc = f"{d['zip_entry'] or d['source_file'] or '?'}:{d['line'] or '?'}"
        lines.append(f"[{idx}] {d['error_kind']} -> symbol='{d['symbol']}' @ {loc}")
        if d["receiver_hint"]:
            lines.append(f"    Receiver: {d['receiver_hint']}")
        lines.append(f"    Next binding: {d['next_binding_hint']}")
        lines.append(f"    Raw error: {d['raw_error']}")
        ctx: List[Dict[str, object]] = d["context"]  # type: ignore[assignment]
        if ctx:
            lines.append("    Lua context:")
            for cl in ctx:
                marker = ">>>" if cl["is_error"] else "   "
                lines.append(f"    {marker} {int(cl['line']):>5} | {cl['text']}")
    return "\n".join(lines)


def render_markdown_diagnostics(payload: Dict[str, object]) -> str:
    diags: List[Dict[str, object]] = payload["diagnostics"]  # type: ignore[assignment]
    lines: List[str] = [
        "# OpenDST Boot Trace Report",
        "",
        f"- **scripts.zip**: `{payload['scripts_zip'] or 'not found'}`",
        f"- **Diagnostics found**: `{len(diags)}`",
    ]
    if payload.get("command") is not None:
        lines.append(f"- **Command**: `{payload['command']}` (exit `{payload.get('exit_code')}`)")
    if not diags:
        lines.extend(["", "No Lua runtime errors detected.", ""])
        return "\n".join(lines)

    for idx, d in enumerate(diags, start=1):
        loc = f"{d['zip_entry'] or d['source_file'] or '?'}:{d['line'] or '?'}"
        lines.extend(
            [
                "",
                f"## {idx}. `{d['error_kind']}` — `{d['symbol']}` (`{loc}`)",
                "",
                f"- **Next binding**: {d['next_binding_hint']}",
                f"- **Raw error**: `{d['raw_error']}`",
            ]
        )
        if d["receiver_hint"]:
            lines.append(f"- **Inferred receiver**: `{d['receiver_hint']}`")
        ctx: List[Dict[str, object]] = d["context"]  # type: ignore[assignment]
        if ctx:
            lines.extend(["", "```lua"])
            for cl in ctx:
                prefix = ">>> " if cl["is_error"] else "    "
                lines.append(f"{prefix}{int(cl['line']):>5} | {cl['text']}")
            lines.append("```")
    return "\n".join(lines) + "\n"


def run_self_test(scripts_zip: Optional[Path]) -> int:
    """Deterministic unit tests for Lua traceback parsing & scripts.zip ±5 extraction."""
    zip_index = ScriptsZipIndex(scripts_zip)

    # Pick real line numbers if Steam DST scripts.zip is present, otherwise synthetic lines.
    real_sim_file = "scripts/class.lua"
    real_sim_line = 5
    real_worldsim_file: Optional[str] = None
    real_worldsim_line: Optional[int] = None
    real_worldsim_method: Optional[str] = None

    if scripts_zip is not None and scripts_zip.is_file():
        with zipfile.ZipFile(scripts_zip, "r") as zf:
            pat = re.compile(r"\bWorldSim\s*:\s*([A-Za-z_][A-Za-z0-9_]*)\s*\(")
            for name in sorted(zf.namelist()):
                if not name.endswith(".lua"):
                    continue
                txt = zf.read(name).decode("utf-8", errors="replace")
                if "WorldSim:" not in txt:
                    continue
                for idx, ln in enumerate(txt.splitlines(), start=1):
                    if ln.lstrip().startswith("--"):
                        continue
                    m = pat.search(ln)
                    if m:
                        real_worldsim_file = name
                        real_worldsim_line = idx
                        real_worldsim_method = m.group(1)
                        break
                if real_worldsim_file:
                    break

    sample_method_file = real_worldsim_file or "scripts/map/graphnode.lua"
    sample_method_line = real_worldsim_line or 42
    sample_method_name = real_worldsim_method or "SetTile"

    sample_log = "\n".join(
        [
            f'runtime error: [string "{sample_method_file}"]:{sample_method_line}: attempt to call method \'{sample_method_name}\' (a nil value)',
            "stack traceback:",
            f'\t[string "{sample_method_file}"]:{sample_method_line}: in function \'PopulateWorld\'',
            f'\t[string "{real_sim_file}"]:{real_sim_line}: in main chunk',
            "",
            'scripts/tuning.lua:15: attempt to call field \'GetTuningOverride\' (a nil value)',
            "",
            '[string "scripts/constants.lua"]:10: attempt to index global \'TheShard\' (a nil value)',
            "",
            "module 'map/custom_missing_mod' not found:",
            "\tno file 'scripts/map/custom_missing_mod.lua'",
            "stack traceback:",
            f'\t[string "{real_sim_file}"]:{real_sim_line}: in main chunk',
        ]
    )

    diags = parse_lua_diagnostics(sample_log, zip_index, context_radius=5)
    assert len(diags) == 4, f"Expected 4 diagnostics, got {len(diags)}"

    kinds = [d["error_kind"] for d in diags]
    assert kinds == [
        "missing_method",
        "missing_field_call",
        "missing_global",
        "missing_module",
    ], f"Unexpected kinds: {kinds}"

    assert diags[0]["symbol"] == sample_method_name
    assert diags[1]["symbol"] == "GetTuningOverride"
    assert diags[2]["symbol"] == "TheShard"
    assert diags[3]["symbol"] == "map/custom_missing_mod"
    assert diags[3]["source_file"] == real_sim_file
    assert diags[3]["line"] == real_sim_line

    context_verified = False
    if real_worldsim_file is not None:
        assert diags[0]["zip_entry"] == real_worldsim_file
        assert diags[0]["receiver_hint"] == "WorldSim", (
            f"Expected receiver WorldSim, got {diags[0]['receiver_hint']} "
            f"(line={diags[0]['exact_line']!r})"
        )
        assert len(diags[0]["context"]) >= 3, "Expected ±5 context lines from scripts.zip"
        assert any(c["is_error"] for c in diags[0]["context"])
        context_verified = True

    result = {
        "self_test": "PASS",
        "diagnostics_parsed": len(diags),
        "kinds": kinds,
        "scripts_zip_verified": context_verified,
        "sample_receiver_inferred": diags[0]["receiver_hint"],
        "sample_context_lines": len(diags[0]["context"]),
        "sample_next_binding_hint": diags[0]["next_binding_hint"],
    }
    print(json.dumps(result, indent=2, ensure_ascii=False))
    return 0


def parse_args(argv: Optional[Sequence[str]] = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Parse Klei/mlua Lua runtime errors with ±N Steam DST scripts.zip context."
    )
    source = parser.add_mutually_exclusive_group()
    source.add_argument(
        "--cmd",
        nargs="+",
        help="Command to execute and trace (pass a single shell string or argv tokens).",
    )
    source.add_argument(
        "--log",
        help="Path to an existing log file to parse (or '-' to read stdin).",
    )
    source.add_argument(
        "--self-test",
        action="store_true",
        help="Run built-in deterministic unit tests against sample Lua tracebacks.",
    )
    parser.add_argument(
        "--scripts-zip",
        default=None,
        help="Path to Steam DST scripts.zip (or DST install root). Auto-detected if omitted.",
    )
    parser.add_argument(
        "--context",
        type=int,
        default=5,
        help="Lines of surrounding Lua context before/after error line (default: 5).",
    )
    parser.add_argument(
        "--format",
        choices=("text", "json", "markdown"),
        default="text",
        help="Stdout output format (default: text).",
    )
    parser.add_argument("--json", dest="json_out", default=None, help="Write JSON output file.")
    parser.add_argument("--md", dest="md_out", default=None, help="Write Markdown output file.")
    return parser.parse_args(argv)


def main(argv: Optional[Sequence[str]] = None) -> int:
    args = parse_args(argv)
    try:
        scripts_zip = discover_scripts_zip(args.scripts_zip)
    except FileNotFoundError as exc:
        print(f"[boot_trace] ERROR: {exc}", file=sys.stderr)
        return 2

    if args.self_test:
        return run_self_test(scripts_zip)

    command_str: Optional[str] = None
    exit_code: Optional[int] = None

    if args.cmd:
        if len(args.cmd) == 1:
            command_str = args.cmd[0]
            proc = subprocess.run(
                command_str,
                shell=True,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
                encoding="utf-8",
                errors="replace",
            )
        else:
            command_str = " ".join(args.cmd)
            proc = subprocess.run(
                args.cmd,
                shell=False,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
                encoding="utf-8",
                errors="replace",
            )
        exit_code = proc.returncode
        log_text = proc.stdout
    elif args.log:
        if args.log == "-":
            log_text = sys.stdin.read()
        else:
            log_text = Path(args.log).read_text(encoding="utf-8", errors="replace")
    else:
        print("[boot_trace] Provide --cmd, --log, or --self-test.", file=sys.stderr)
        return 2

    zip_index = ScriptsZipIndex(scripts_zip)
    diags = parse_lua_diagnostics(log_text, zip_index, context_radius=max(0, args.context))

    payload: Dict[str, object] = {
        "scripts_zip": str(scripts_zip) if scripts_zip else None,
        "command": command_str,
        "exit_code": exit_code,
        "diagnostic_count": len(diags),
        "diagnostics": diags,
    }

    if args.json_out:
        out_p = Path(args.json_out)
        out_p.parent.mkdir(parents=True, exist_ok=True)
        out_p.write_text(json.dumps(payload, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    if args.md_out:
        out_p = Path(args.md_out)
        out_p.parent.mkdir(parents=True, exist_ok=True)
        out_p.write_text(render_markdown_diagnostics(payload), encoding="utf-8")

    if args.format == "json":
        print(json.dumps(payload, indent=2, ensure_ascii=False))
    elif args.format == "markdown":
        print(render_markdown_diagnostics(payload))
    else:
        print(render_text_diagnostics(payload))

    if exit_code is not None and exit_code != 0:
        return exit_code
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
