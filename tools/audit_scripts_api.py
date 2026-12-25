#!/usr/bin/env python3
"""Audit official Steam DST Lua scripts against OpenDST Rust bindings.

Reads the user's locally installed Steam DST `scripts.zip` read-only at runtime
(zero Klei assets are copied or embedded in this repository) and compares all
engine C++ global calls (`WorldSim`, `TheSim`, `TheNet`, `TheShard`,
`TheInputProxy`, `TheMixer`, `TheInventory`, `TheSystemService`) plus native
`Entity:Add*()` components against implementations in `crates/opendst-lua/src`
and `crates/opendst-engine/src`.

License: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import collections
import json
import os
import re
import sys
import zipfile
from pathlib import Path
from typing import Dict, Iterable, List, Optional, Sequence, Set, Tuple

GLOBAL_TARGETS: Tuple[str, ...] = (
    "WorldSim",
    "TheSim",
    "TheNet",
    "TheShard",
    "TheInputProxy",
    "TheMixer",
    "TheInventory",
    "TheSystemService",
)

ALL_TARGETS: Tuple[str, ...] = GLOBAL_TARGETS + ("Entity",)

# Targets for which local variable aliases (`local sim = ... WorldSim ...`,
# `world = world or WorldSim`) and cross-file function-parameter passing
# (`Ocean_SetWorldForOceanGen(WorldSim)`, etc.) are resolved statically.
ALIAS_TRACKED_TARGETS: Tuple[str, ...] = ("WorldSim",)

# Builtin/utility calls that pass a global by value without aliasing its methods.
ALIAS_CALL_IGNORE: Set[str] = {
    "global",
    "print",
    "assert",
    "type",
    "tostring",
    "rawget",
    "rawset",
    "pcall",
    "xpcall",
}

# Strip Lua comments (--[[...]] and --...) while preserving strings and exact newline count.
LUA_TOKEN_RE = re.compile(
    r"(--\[(=*)\[[\s\S]*?\]\2\])"
    r"|(--[^\n]*)"
    r"|(\"(?:\\.|[^\"\\])*\")"
    r"|('(?:\\.|[^'\\])*')"
)

# Match native Entity:AddX() calls (inst.entity:AddTransform(), self.entity:AddLight(), Entity:AddNetwork()).
ENTITY_ADD_RE = re.compile(
    r"\b(?:[A-Za-z_][A-Za-z0-9_]*\.)?[Ee]ntity\s*:\s*Add([A-Z][A-Za-z0-9_]*)\s*\("
)

# Detect local aliases bound directly to a `.entity` handle (e.g. `local ent = inst.entity`),
# NOT `local inst = CreateEntity()` (EntityScript wrapper) or `local fx = inst.entity:AddVFXEffect()`.
ENTITY_ALIAS_RE = re.compile(
    r"\blocal\s+([A-Za-z_][A-Za-z0-9_]*)\s*=\s*[A-Za-z_][A-Za-z0-9_.]*\.entity(?=[ \t]*(?:$|[\r\n;]))",
    re.MULTILINE,
)


def strip_lua_comments_preserve_lines(source: str) -> str:
    """Replace Lua comments with spaces while keeping newlines and line numbers exact."""

    def _repl(match: re.Match[str]) -> str:
        if match.group(1) is not None:
            return "\n" * match.group(1).count("\n")
        if match.group(3) is not None:
            return ""
        return match.group(0)

    return LUA_TOKEN_RE.sub(_repl, source)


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
            raw = m.group(1).replace("\\\\", "\\")
            roots.append(Path(raw))
    return roots


def discover_scripts_zip(explicit: Optional[str] = None) -> Path:
    """Locate local Steam DST `data/databundles/scripts.zip`."""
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

    raise FileNotFoundError(
        "Unable to auto-detect Steam DST scripts.zip. "
        "Pass --scripts-zip <path> or set OPENDST_DST_ROOT."
    )


def _strip_cfg_test_sections(rust_source: str) -> str:
    """Exclude `#[cfg(test)] mod ... { ... }` blocks from implementation scans."""
    out_chars: List[str] = []
    i = 0
    n = len(rust_source)
    cfg_re = re.compile(r"#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]")
    while i < n:
        m = cfg_re.search(rust_source, i)
        if not m:
            out_chars.append(rust_source[i:])
            break
        out_chars.append(rust_source[i : m.start()])
        brace_open = rust_source.find("{", m.end())
        if brace_open == -1:
            break
        # Keep newlines so line numbers stay accurate.
        depth = 0
        j = brace_open
        while j < n:
            ch = rust_source[j]
            if ch == "{":
                depth += 1
            elif ch == "}":
                depth -= 1
                if depth == 0:
                    j += 1
                    break
            j += 1
        skipped = rust_source[m.start() : j]
        out_chars.append("\n" * skipped.count("\n"))
        i = j
    return "".join(out_chars)


def _camel_to_snake(name: str) -> str:
    s1 = re.sub(r"(.)([A-Z][a-z]+)", r"\1_\2", name)
    return re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", s1).lower()


def _line_number_at(text: str, offset: int) -> int:
    return text.count("\n", 0, offset) + 1


def scan_rust_implementations(repo_root: Path) -> Dict[str, Dict[str, List[str]]]:
    """Scan `crates/opendst-lua/src` and `crates/opendst-engine/src` for implemented APIs.

    Returns `{target_name: {method_or_component_name: ["rel/path.rs:line", ...]}}`.
    """
    implemented: Dict[str, Dict[str, List[str]]] = {
        target: collections.defaultdict(list) for target in ALL_TARGETS
    }

    scan_dirs = [
        repo_root / "crates" / "opendst-lua" / "src",
        repo_root / "crates" / "opendst-engine" / "src",
    ]
    rust_files: List[Path] = []
    for d in scan_dirs:
        if d.is_dir():
            rust_files.extend(sorted(d.rglob("*.rs")))

    # Regexes for Rust extraction
    enum_re = re.compile(r"pub\s+enum\s+NativeComponentKind\s*\{([\s\S]*?)\}")
    klei_arm_re = re.compile(r'"([A-Z][A-Za-z0-9_]*)"\s*=>\s*Some\s*\(\s*Self::')
    global_var_re = re.compile(
        r'globals\s*\.\s*set\s*\(\s*"('
        + "|".join(GLOBAL_TARGETS)
        + r')"\s*,\s*([A-Za-z_][A-Za-z0-9_]*)\s*\)'
    )
    userdata_impl_re = re.compile(
        r"impl(?:\s*<[^>]*>)?\s+(?:[A-Za-z0-9_:]+::)?UserData\s+for\s+([A-Za-z_][A-Za-z0-9_]*)[^{]*\{"
    )
    userdata_helper_re = re.compile(
        r"\bfn\s+[A-Za-z_][A-Za-z0-9_]*[^{]*UserData(?:Methods|Registry)\s*<\s*([A-Za-z0-9_:<>]+)\s*>[^{]*\{"
    )
    userdata_method_re = re.compile(
        r'\.\s*add_(?:async_)?(?:method|function)(?:_mut)?\s*\(\s*"([A-Za-z_][A-Za-z0-9_]*)"'
    )

    def _extract_brace_block(src: str, open_pos: int) -> Tuple[str, int]:
        depth = 0
        pos = open_pos
        while pos < len(src):
            ch = src[pos]
            if ch == "{":
                depth += 1
            elif ch == "}":
                depth -= 1
                if depth == 0:
                    pos += 1
                    break
            pos += 1
        return src[open_pos:pos], pos

    def _match_target_name(ident: str) -> Optional[str]:
        norm = ident.lower().replace("_", "")
        for g in GLOBAL_TARGETS:
            if g.lower() in norm:
                return g
        if "entity" in norm:
            return "Entity"
        return None

    def _record_userdata_methods(block: str, base_offset: int, target: str, code: str, rel: str) -> None:
        for mm in userdata_method_re.finditer(block):
            mname = mm.group(1)
            ln = _line_number_at(code, base_offset + mm.start(1))
            loc = f"{rel}:{ln}"
            if target == "Entity":
                if mname.startswith("Add") and len(mname) > 3:
                    comp = mname[3:]
                    if loc not in implemented["Entity"][comp]:
                        implemented["Entity"][comp].append(loc)
            else:
                if loc not in implemented[target][mname]:
                    implemented[target][mname].append(loc)

    for rs_path in rust_files:
        try:
            raw = rs_path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        code = _strip_cfg_test_sections(raw)
        rel = rs_path.relative_to(repo_root).as_posix()

        # 1. NativeComponentKind enum variants & from_klei_name mappings
        for em in enum_re.finditer(code):
            body = em.group(1)
            body_start = em.start(1)
            for vm in re.finditer(r"^\s*([A-Z][A-Za-z0-9_]*)\s*,", body, re.MULTILINE):
                comp = vm.group(1)
                ln = _line_number_at(code, body_start + vm.start(1))
                loc = f"{rel}:{ln}"
                if loc not in implemented["Entity"][comp]:
                    implemented["Entity"][comp].append(loc)

        for km in klei_arm_re.finditer(code):
            comp = km.group(1)
            ln = _line_number_at(code, km.start(1))
            loc = f"{rel}:{ln}"
            if loc not in implemented["Entity"][comp]:
                implemented["Entity"][comp].append(loc)

        # 2. Lua table globals (`the_sim.set("Method", ...)` paired with `globals.set("TheSim", the_sim)`)
        target_vars: Dict[str, Set[str]] = {
            g: {_camel_to_snake(g)} for g in GLOBAL_TARGETS
        }
        for gm in global_var_re.finditer(code):
            target_vars[gm.group(1)].add(gm.group(2))

        for g, var_names in target_vars.items():
            for var in var_names:
                set_re = re.compile(
                    rf'\b{re.escape(var)}\s*\.\s*set\s*\(\s*"([A-Za-z_][A-Za-z0-9_]*)"'
                )
                for sm in set_re.finditer(code):
                    method = sm.group(1)
                    ln = _line_number_at(code, sm.start(1))
                    loc = f"{rel}:{ln}"
                    if loc not in implemented[g][method]:
                        implemented[g][method].append(loc)

        # 3. mlua UserData method registrations (`impl UserData for WorldSim { ... add_method("X", ...) }`,
        # helper functions taking `UserDataMethods<WorldSim...>`, or dedicated `<target>.rs` modules).
        for um in userdata_impl_re.finditer(code):
            matched_target = _match_target_name(um.group(1))
            if matched_target is None:
                continue
            brace_pos = um.end() - 1
            block, _ = _extract_brace_block(code, brace_pos)
            _record_userdata_methods(block, brace_pos, matched_target, code, rel)

        for hm in userdata_helper_re.finditer(code):
            matched_target = _match_target_name(hm.group(1))
            if matched_target is None:
                continue
            brace_pos = hm.end() - 1
            block, _ = _extract_brace_block(code, brace_pos)
            _record_userdata_methods(block, brace_pos, matched_target, code, rel)

        stem_norm = rs_path.stem.lower().replace("_", "")
        for g in GLOBAL_TARGETS:
            if stem_norm == g.lower():
                _record_userdata_methods(code, 0, g, code, rel)
                break

    return {t: dict(m) for t, m in implemented.items()}


def _resolve_global_aliases(
    cleaned_files: Dict[str, str],
    target: str,
) -> Dict[str, Set[str]]:
    """Resolve local variable aliases and cross-file parameter aliases for a Lua global.

    Handles patterns used across DST worldgen scripts:
      - `local sim = USE_SAVEBUFFER and (WorldSim or TheSim) or nil` (dumper.lua)
      - `world = world or WorldSim` (object_layout.lua)
      - `Ocean_SetWorldForOceanGen(WorldSim)` -> `function Ocean_SetWorldForOceanGen(w) world = w end`
      - `MonkeyIsland_GenerateDocks(WorldSim, ...)`, `BunchSpawnerRun(WorldSim)`, `AncientArchivePass(..., WorldSim)`
    """
    fn_arg_indices: Dict[str, Set[int]] = collections.defaultdict(set)
    call_re = re.compile(rf"\b([A-Za-z_][A-Za-z0-9_]*)\s*\(([^()\n]*\b{re.escape(target)}\b[^()\n]*)\)")
    direct_alias_re = re.compile(
        rf"(?:^|[;\n])\s*(?:local\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=\s*[^\n;]*\b{re.escape(target)}\b(?![\s]*[:.])"
    )

    for text in cleaned_files.values():
        if target not in text:
            continue
        for m in call_re.finditer(text):
            fn = m.group(1)
            if fn in ALIAS_CALL_IGNORE:
                continue
            args = [a.strip() for a in m.group(2).split(",")]
            for idx, arg in enumerate(args):
                if arg == target:
                    fn_arg_indices[fn].add(idx)

    file_aliases: Dict[str, Set[str]] = {}
    for entry, text in cleaned_files.items():
        aliases: Set[str] = set()
        if target in text:
            for m in direct_alias_re.finditer(text):
                alias = m.group(1)
                if alias != target:
                    aliases.add(alias)
        for fn, idxs in fn_arg_indices.items():
            if fn not in text:
                continue
            fdef = re.search(
                rf"\bfunction\s+(?:[A-Za-z0-9_.:]+[.:])?{re.escape(fn)}\s*\(([^)]*)\)",
                text,
            )
            if not fdef:
                continue
            params = [p.strip() for p in fdef.group(1).split(",")]
            for idx in idxs:
                if idx < len(params) and re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", params[idx]):
                    param = params[idx]
                    aliases.add(param)
                    # Track single-hop assignment `module_var = param` (e.g. `world = w` in ocean_gen.lua).
                    for hm in re.finditer(
                        rf"(?:^|[;\n])\s*(?:local\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=\s*{re.escape(param)}\s*(?:$|[;\n])",
                        text,
                    ):
                        aliases.add(hm.group(1))
        aliases.discard(target)
        if aliases:
            file_aliases[entry] = aliases
    return file_aliases


def scan_scripts_zip(
    scripts_zip: Path,
    targets: Sequence[str],
    max_samples: int = 5,
) -> Tuple[int, Dict[str, Dict[str, Dict[str, object]]]]:
    """Scan all `.lua` entries inside `scripts.zip` for requested targets.

    Returns `(lua_file_count, {target: {symbol: {count, files, samples}}})`.
    """
    global_targets = [t for t in targets if t in GLOBAL_TARGETS]
    scan_entity = "Entity" in targets
    alias_targets = [t for t in global_targets if t in ALIAS_TRACKED_TARGETS]

    global_patterns: Dict[str, re.Pattern[str]] = {
        g: re.compile(rf"\b{g}\s*[:.]\s*([A-Za-z_][A-Za-z0-9_]*)\s*(?:\(|[\"'{{])")
        for g in global_targets
    }

    counts: Dict[str, Dict[str, int]] = {t: collections.Counter() for t in targets}
    file_sets: Dict[str, Dict[str, Set[str]]] = {
        t: collections.defaultdict(set) for t in targets
    }
    samples: Dict[str, Dict[str, List[str]]] = {
        t: collections.defaultdict(list) for t in targets
    }

    cleaned_files: Dict[str, str] = {}
    with zipfile.ZipFile(scripts_zip, "r") as zf:
        lua_entries = [n for n in zf.namelist() if n.lower().endswith(".lua")]
        lua_file_count = len(lua_entries)
        for entry in lua_entries:
            raw = zf.read(entry).decode("utf-8", errors="replace")
            cleaned_files[entry] = strip_lua_comments_preserve_lines(raw)

    resolved_aliases: Dict[str, Dict[str, Set[str]]] = {
        g: _resolve_global_aliases(cleaned_files, g) for g in alias_targets
    }

    for entry, cleaned in cleaned_files.items():
        # Fast pre-filter before running regexes per target
        for g, pat in global_patterns.items():
            matched_offsets: Set[int] = set()
            if g in cleaned:
                for m in pat.finditer(cleaned):
                    matched_offsets.add(m.start())
                    sym = m.group(1)
                    counts[g][sym] += 1
                    file_sets[g][sym].add(entry)
                    if len(samples[g][sym]) < max_samples:
                        ln = _line_number_at(cleaned, m.start())
                        loc = f"{entry}:{ln}"
                        if loc not in samples[g][sym]:
                            samples[g][sym].append(loc)

            aliases = resolved_aliases.get(g, {}).get(entry)
            if aliases:
                joined = "|".join(re.escape(a) for a in sorted(aliases))
                alias_pat = re.compile(rf"\b(?:{joined})\s*:\s*([A-Za-z_][A-Za-z0-9_]*)\s*\(")
                for m in alias_pat.finditer(cleaned):
                    if m.start() in matched_offsets:
                        continue
                    sym = m.group(1)
                    counts[g][sym] += 1
                    file_sets[g][sym].add(entry)
                    if len(samples[g][sym]) < max_samples:
                        ln = _line_number_at(cleaned, m.start())
                        loc = f"{entry}:{ln}"
                        if loc not in samples[g][sym]:
                            samples[g][sym].append(loc)

        if scan_entity and ":Add" in cleaned:
            alias_names = {
                am.group(1)
                for am in ENTITY_ALIAS_RE.finditer(cleaned)
                if am.group(1) not in ("entity", "Entity")
            }
            alias_pat_ent: Optional[re.Pattern[str]] = None
            if alias_names:
                joined = "|".join(re.escape(a) for a in sorted(alias_names))
                alias_pat_ent = re.compile(
                    rf"\b(?:{joined})\s*:\s*Add([A-Z][A-Za-z0-9_]*)\s*\("
                )

            matched_offsets_ent: Set[int] = set()
            for m in ENTITY_ADD_RE.finditer(cleaned):
                matched_offsets_ent.add(m.start())
                comp = m.group(1)
                counts["Entity"][comp] += 1
                file_sets["Entity"][comp].add(entry)
                if len(samples["Entity"][comp]) < max_samples:
                    ln = _line_number_at(cleaned, m.start())
                    loc = f"{entry}:{ln}"
                    if loc not in samples["Entity"][comp]:
                        samples["Entity"][comp].append(loc)

            if alias_pat_ent is not None:
                for m in alias_pat_ent.finditer(cleaned):
                    if m.start() in matched_offsets_ent:
                        continue
                    comp = m.group(1)
                    counts["Entity"][comp] += 1
                    file_sets["Entity"][comp].add(entry)
                    if len(samples["Entity"][comp]) < max_samples:
                        ln = _line_number_at(cleaned, m.start())
                        loc = f"{entry}:{ln}"
                        if loc not in samples["Entity"][comp]:
                            samples["Entity"][comp].append(loc)

    results: Dict[str, Dict[str, Dict[str, object]]] = {}
    for t in targets:
        target_map: Dict[str, Dict[str, object]] = {}
        for sym, cnt in sorted(counts[t].items(), key=lambda kv: (-kv[1], kv[0])):
            target_map[sym] = {
                "calls": cnt,
                "files": len(file_sets[t][sym]),
                "samples": samples[t][sym],
            }
        results[t] = target_map

    return lua_file_count, results


def build_audit_report(
    scripts_zip: Path,
    repo_root: Path,
    targets: Sequence[str],
    max_samples: int = 5,
) -> Dict[str, object]:
    lua_file_count, lua_usage = scan_scripts_zip(scripts_zip, targets, max_samples=max_samples)
    rust_impl = scan_rust_implementations(repo_root)

    target_reports: Dict[str, object] = {}
    total_unique = 0
    total_implemented = 0

    for t in targets:
        usage_map = lua_usage.get(t, {})
        impl_map = rust_impl.get(t, {})

        implemented_items: List[Dict[str, object]] = []
        missing_items: List[Dict[str, object]] = []

        for sym, info in usage_map.items():
            entry = {
                "name": sym,
                "calls": info["calls"],
                "files": info["files"],
                "samples": info["samples"],
                "implemented": sym in impl_map,
                "rust_locations": impl_map.get(sym, []),
            }
            if sym in impl_map:
                implemented_items.append(entry)
            else:
                missing_items.append(entry)

        extra_in_rust = sorted(sym for sym in impl_map if sym not in usage_map)
        unique_cnt = len(usage_map)
        impl_cnt = len(implemented_items)
        total_unique += unique_cnt
        total_implemented += impl_cnt
        coverage_pct = round((impl_cnt / unique_cnt * 100.0), 2) if unique_cnt else 100.0

        target_reports[t] = {
            "unique_in_scripts": unique_cnt,
            "implemented_count": impl_cnt,
            "missing_count": len(missing_items),
            "coverage_pct": coverage_pct,
            "total_callsites": sum(int(v["calls"]) for v in usage_map.values()),
            "implemented": implemented_items,
            "missing": missing_items,
            "extra_in_rust": extra_in_rust,
        }

    overall_pct = round((total_implemented / total_unique * 100.0), 2) if total_unique else 100.0
    return {
        "scripts_zip": str(scripts_zip),
        "repo_root": str(repo_root),
        "lua_files_scanned": lua_file_count,
        "targets_audited": list(targets),
        "summary": {
            "total_unique_symbols": total_unique,
            "total_implemented": total_implemented,
            "total_missing": total_unique - total_implemented,
            "coverage_pct": overall_pct,
        },
        "targets": target_reports,
    }


def render_text_report(report: Dict[str, object], top_n: int = 20) -> str:
    lines: List[str] = []
    summary = report["summary"]
    lines.append(
        f"OpenDST Scripts API Audit | Lua files: {report['lua_files_scanned']} | "
        f"Coverage: {summary['total_implemented']}/{summary['total_unique_symbols']} "
        f"({summary['coverage_pct']}%)"
    )
    lines.append(f"scripts.zip: {report['scripts_zip']}")
    lines.append("-" * 78)
    lines.append(f"{'Target':<18} {'Unique':>7} {'Impl':>6} {'Missing':>8} {'Calls':>8} {'Cov%':>7}")
    lines.append("-" * 78)

    targets: Dict[str, Dict[str, object]] = report["targets"]  # type: ignore[assignment]
    for name, data in targets.items():
        lines.append(
            f"{name:<18} {data['unique_in_scripts']:>7} {data['implemented_count']:>6} "
            f"{data['missing_count']:>8} {data['total_callsites']:>8} {data['coverage_pct']:>6.1f}%"
        )

    for name, data in targets.items():
        lines.append("")
        lines.append(f"=== {name} ({data['implemented_count']}/{data['unique_in_scripts']} implemented) ===")
        impl_list: List[Dict[str, object]] = data["implemented"]  # type: ignore[assignment]
        if impl_list:
            lines.append(f"  Implemented (top {min(len(impl_list), top_n)}):")
            for item in impl_list[:top_n]:
                locs = ", ".join(item["rust_locations"][:2])  # type: ignore[index]
                lines.append(
                    f"    [OK] {item['name']:<32} calls={item['calls']:<5} files={item['files']:<4} rust={locs}"
                )
        missing_list: List[Dict[str, object]] = data["missing"]  # type: ignore[assignment]
        if missing_list:
            lines.append(f"  Missing (top {min(len(missing_list), top_n)} by frequency):")
            for item in missing_list[:top_n]:
                sample = item["samples"][0] if item["samples"] else "-"  # type: ignore[index]
                lines.append(
                    f"    [--] {item['name']:<32} calls={item['calls']:<5} files={item['files']:<4} ex={sample}"
                )
        extra: List[str] = data["extra_in_rust"]  # type: ignore[assignment]
        if extra:
            lines.append(f"  Extra in Rust (not matched in scripts.zip): {', '.join(extra[:12])}")
    return "\n".join(lines)


def render_markdown_report(report: Dict[str, object]) -> str:
    summary = report["summary"]
    lines: List[str] = [
        "# OpenDST v0.3 Official Scripts API Audit",
        "",
        f"- **scripts.zip**: `{report['scripts_zip']}`",
        f"- **Lua files scanned**: `{report['lua_files_scanned']}`",
        f"- **Overall coverage**: `{summary['total_implemented']}/{summary['total_unique_symbols']}` ({summary['coverage_pct']}%)",
        "",
        "## Summary by Target",
        "",
        "| Target | Unique in DST | Implemented | Missing | Callsites | Coverage |",
        "| --- | ---: | ---: | ---: | ---: | ---: |",
    ]
    targets: Dict[str, Dict[str, object]] = report["targets"]  # type: ignore[assignment]
    for name, data in targets.items():
        lines.append(
            f"| `{name}` | {data['unique_in_scripts']} | {data['implemented_count']} | "
            f"{data['missing_count']} | {data['total_callsites']} | {data['coverage_pct']}% |"
        )

    for name, data in targets.items():
        lines.extend(["", f"## {name}", ""])
        impl_list: List[Dict[str, object]] = data["implemented"]  # type: ignore[assignment]
        missing_list: List[Dict[str, object]] = data["missing"]  # type: ignore[assignment]
        if impl_list:
            lines.extend(
                [
                    f"### Implemented ({len(impl_list)})",
                    "",
                    "| Symbol | Calls | Files | Rust Location | Sample Callsite |",
                    "| --- | ---: | ---: | --- | --- |",
                ]
            )
            for item in impl_list:
                rloc = ", ".join(f"`{x}`" for x in item["rust_locations"][:2])  # type: ignore[index]
                sample = f"`{item['samples'][0]}`" if item["samples"] else "-"  # type: ignore[index]
                lines.append(
                    f"| `{item['name']}` | {item['calls']} | {item['files']} | {rloc} | {sample} |"
                )
            lines.append("")
        if missing_list:
            lines.extend(
                [
                    f"### Missing ({len(missing_list)})",
                    "",
                    "| Symbol | Calls | Files | Sample Callsites |",
                    "| --- | ---: | ---: | --- |",
                ]
            )
            for item in missing_list:
                samps = ", ".join(f"`{x}`" for x in item["samples"][:3])  # type: ignore[index]
                lines.append(f"| `{item['name']}` | {item['calls']} | {item['files']} | {samps} |")
            lines.append("")
    return "\n".join(lines) + "\n"


def resolve_targets(raw_target: str) -> List[str]:
    lookup = {t.lower(): t for t in ALL_TARGETS}
    parts = [p.strip() for p in raw_target.split(",") if p.strip()]
    if not parts or any(p.lower() == "all" for p in parts):
        return list(ALL_TARGETS)
    resolved: List[str] = []
    for p in parts:
        key = p.lower()
        if key not in lookup:
            valid = ", ".join(ALL_TARGETS + ("all",))
            raise ValueError(f"Unknown target '{p}'. Valid targets: {valid}")
        canon = lookup[key]
        if canon not in resolved:
            resolved.append(canon)
    return resolved


def parse_args(argv: Optional[Sequence[str]] = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Audit Steam DST scripts.zip API calls vs OpenDST Rust implementations."
    )
    parser.add_argument(
        "--scripts-zip",
        default=None,
        help="Path to Steam DST scripts.zip (or DST install root). Auto-detected if omitted.",
    )
    parser.add_argument(
        "--repo-root",
        default=str(Path(__file__).resolve().parent.parent),
        help="Path to OpenDST repository root (default: auto-detected).",
    )
    parser.add_argument(
        "--target",
        default="all",
        help="Target to audit: WorldSim|TheSim|TheNet|TheShard|TheInputProxy|TheMixer|TheInventory|TheSystemService|Entity|all (comma-separated allowed).",
    )
    parser.add_argument(
        "--max-samples",
        type=int,
        default=5,
        help="Maximum sample file:line callsites recorded per symbol (default: 5).",
    )
    parser.add_argument(
        "--top",
        type=int,
        default=25,
        help="Maximum implemented/missing rows printed per target in text mode (default: 25).",
    )
    parser.add_argument(
        "--format",
        choices=("text", "json"),
        default="text",
        help="Stdout output format (default: text).",
    )
    parser.add_argument(
        "--json",
        dest="json_out",
        default=None,
        help="Write full structured JSON audit report to this file path.",
    )
    parser.add_argument(
        "--md",
        dest="md_out",
        default=None,
        help="Write full Markdown audit report to this file path.",
    )
    return parser.parse_args(argv)


def main(argv: Optional[Sequence[str]] = None) -> int:
    args = parse_args(argv)
    try:
        targets = resolve_targets(args.target)
        scripts_zip = discover_scripts_zip(args.scripts_zip)
    except (ValueError, FileNotFoundError) as exc:
        print(f"[audit_scripts_api] ERROR: {exc}", file=sys.stderr)
        return 2

    repo_root = Path(args.repo_root).resolve()
    report = build_audit_report(
        scripts_zip=scripts_zip,
        repo_root=repo_root,
        targets=targets,
        max_samples=max(1, args.max_samples),
    )

    if args.json_out:
        out_p = Path(args.json_out)
        out_p.parent.mkdir(parents=True, exist_ok=True)
        out_p.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    if args.md_out:
        out_p = Path(args.md_out)
        out_p.parent.mkdir(parents=True, exist_ok=True)
        out_p.write_text(render_markdown_report(report), encoding="utf-8")

    if args.format == "json":
        print(json.dumps(report, indent=2, ensure_ascii=False))
    else:
        print(render_text_report(report, top_n=max(1, args.top)))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
