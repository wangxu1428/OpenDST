#!/usr/bin/env python3
"""OpenDST v4.0 automated `scripts.zip` native C++ API coverage tracker.

Reads the player's local Steam DST `data/databundles/scripts.zip` read-only
(never extracting `.lua` files into the repository) and tallies exact call
frequencies across:
  1. `entity:Add<Component>()` (all 42 native components + dynamic discovery)
  2. Userdata component methods (`Transform`, `AnimState`, `Physics`, `Network`,
     `SoundEmitter`, `MiniMapEntity`, `Light`, `Follower`, `DynamicShadow`,
     `Map`, `Pathfinder`, `GroundCreep`, `VFXEffect`, `Label`, `ImageWidget`,
     `TextWidget`, `UITransform`, `entity`)
  3. Global singletons (`TheSim`, `TheNet`, `WorldSim`, `TheShard`,
     `PostProcessor`, `TheInputProxy`, `TheSystemService`, `TheFocalPoint`,
     `TheGlobalInstance`, `TheInventory`, `TheItems`)

Cross-references `crates/opendst-lua/src/**/*.rs` (gracefully reporting 0% when
`crates/opendst-lua` does not exist yet) for `add_method`, `add_method_mut`,
`add_function`, `set("...")`, and `"Add*" =>` match arms.

Pure Python 3.12 stdlib only.
License: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import collections
import json
import os
import re
import sys
import tempfile
import zipfile
from pathlib import Path
from typing import Any, Counter, Dict, List, Optional, Sequence, Set, Tuple

NATIVE_COMPONENT_ADDS: Tuple[str, ...] = (
    "AddAccountManager",
    "AddAnimState",
    "AddClientSleepable",
    "AddDebugRender",
    "AddDynamicShadow",
    "AddEnvelopeManager",
    "AddFollower",
    "AddFontManager",
    "AddGraphicsOptions",
    "AddGroundCreep",
    "AddGroundCreepEntity",
    "AddImage",
    "AddImageWidget",
    "AddLabel",
    "AddLight",
    "AddLightWatcher",
    "AddMap",
    "AddMapExplorer",
    "AddMapLayerManager",
    "AddMiniMap",
    "AddMiniMapEntity",
    "AddNetwork",
    "AddNineSlice",
    "AddPathfinder",
    "AddPhysics",
    "AddPhysicsWaker",
    "AddPostProcessor",
    "AddRoadManager",
    "AddServerNonSleepable",
    "AddShadowManager",
    "AddShardClient",
    "AddShardNetwork",
    "AddSoundEmitter",
    "AddTag",
    "AddTextEditWidget",
    "AddTextWidget",
    "AddTransform",
    "AddTwitchOptions",
    "AddUITransform",
    "AddVFXEffect",
    "AddVideoWidget",
    "AddWaveComponent",
)

USERDATA_COMPONENTS: Tuple[str, ...] = (
    "Transform",
    "AnimState",
    "Physics",
    "Network",
    "SoundEmitter",
    "MiniMapEntity",
    "Light",
    "Follower",
    "DynamicShadow",
    "Map",
    "Pathfinder",
    "GroundCreep",
    "VFXEffect",
    "Label",
    "ImageWidget",
    "TextWidget",
    "UITransform",
    "entity",
)

GLOBAL_SINGLETONS: Tuple[str, ...] = (
    "TheSim",
    "TheNet",
    "WorldSim",
    "TheShard",
    "PostProcessor",
    "TheInputProxy",
    "TheSystemService",
    "TheFocalPoint",
    "TheGlobalInstance",
    "TheInventory",
    "TheItems",
)

NON_ENTITY_USERDATA: Tuple[str, ...] = tuple(c for c in USERDATA_COMPONENTS if c != "entity")
NON_ENTITY_USERDATA_SET: Set[str] = set(NON_ENTITY_USERDATA)

# Strip Lua comments (--[[...]], --...) and string literals while keeping newlines.
_LUA_LEX_RE = re.compile(
    r"(--\[(=*)\[.*?\]\2\])"       # group 1: long block comment
    r"|(--[^\r\n]*)"               # group 3: line comment
    r"|(\[(=*)\[.*?\]\5\])"        # group 4: long string
    r'|("(?:\\.|[^"\\\r\n])*")'    # group 6: double-quoted string
    r"|('(?:\\.|[^'\\\r\n])*')",   # group 7: single-quoted string
    re.DOTALL,
)

# Entity Add* calls (e.g. inst.entity:AddTransform() or entity:AddPhysics())
_LUA_ENTITY_ADD_RE = re.compile(r"\bentity\s*:\s*(Add[A-Z]\w*)\s*\(")
# Local alias binding: local tr = inst.entity:AddTransform()
_LUA_ALIAS_ADD_RE = re.compile(r"\blocal\s+([A-Za-z_]\w*)\s*=\s*[^\r\n;]*?\bentity\s*:\s*Add([A-Z]\w*)\s*\(")
# Entity method calls (excluding Add* which go in entity_components)
_LUA_ENTITY_METHOD_RE = re.compile(r"\bentity\s*:\s*([A-Za-z_]\w*)\s*\(")
# Userdata component method calls (e.g. inst.Transform:SetPosition(...) or TheWorld.Map:GetTileAtPoint(...))
_LUA_USERDATA_RE = re.compile(
    r"(?<![A-Za-z0-9_])(" + "|".join(re.escape(c) for c in NON_ENTITY_USERDATA) + r")\s*:\s*([A-Za-z_]\w*)\s*\("
)
# Global singleton calls (e.g. TheSim:FindEntities(...) or TheNet.GetIsServer())
_LUA_SINGLETON_RE = re.compile(
    r"\b(" + "|".join(re.escape(s) for s in GLOBAL_SINGLETONS) + r")\s*[:.]\s*([A-Za-z_]\w*)\s*\("
)
# Generic identifier:Method( for alias resolution
_LUA_IDENT_CALL_RE = re.compile(r"\b([A-Za-z_]\w*)\s*:\s*([A-Za-z_]\w*)\s*\(")

# Strip Rust comments while preserving strings, char literals, and newlines.
_RUST_COMMENT_RE = re.compile(
    r'((?:br|cr|r)(#*)"[\s\S]*?"\2)'                                     # raw string literal
    r'|((?:b|c)?"(?:\\.|[^"\\])*")'                                      # normal/byte/c string literal
    r"|((?:b)?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]{1,6}\}|.)|[^'\\\r\n])')"  # char/byte literal
    r"|(/\*[\s\S]*?\*/)"                                                 # block comment
    r"|(//[^\r\n]*)",                                                    # line comment
)

_RUST_IMPL_UD_RE = re.compile(
    r"\bimpl\b[^{};]*?\bUserData\s+for\s+(?:[A-Za-z_]\w*::)*([A-Za-z_]\w*)"
)
_RUST_ADD_BINDING_RE = re.compile(
    r'\badd_(?:async_)?(?:method|function)(?:_mut)?\s*\(\s*"([A-Za-z_]\w*)"'
)
_RUST_SET_BINDING_RE = re.compile(
    r'\.\s*set\s*\(\s*"([A-Za-z_]\w*)"'
)
_RUST_MATCH_ADD_RE = re.compile(
    r'"(Add[A-Z]\w*)"\s*=>'
)
_RUST_FN_TARGET_RE = re.compile(
    r"\bfn\s+(?:register|bind|install|build|create|attach)_([a-z0-9_]+)\s*\("
)

_CANONICAL_TARGETS: Dict[str, str] = {}
for _name in USERDATA_COMPONENTS + GLOBAL_SINGLETONS:
    _CANONICAL_TARGETS[_name.lower()] = _name
    _CANONICAL_TARGETS[re.sub(r"[^a-z0-9]", "", _name.lower())] = _name


def _normalize_target_name(raw: str) -> Optional[str]:
    low = raw.lower()
    if low in _CANONICAL_TARGETS:
        return _CANONICAL_TARGETS[low]
    compact = re.sub(r"[^a-z0-9]", "", low)
    if compact in _CANONICAL_TARGETS:
        return _CANONICAL_TARGETS[compact]
    stripped = low
    for prefix in ("opendst", "lua", "dst", "native"):
        if stripped.startswith(prefix) and len(stripped) > len(prefix):
            cand = stripped[len(prefix) :].lstrip("_")
            if cand in _CANONICAL_TARGETS:
                return _CANONICAL_TARGETS[cand]
            stripped_ns = re.sub(r"[^a-z0-9]", "", cand)
            if stripped_ns in _CANONICAL_TARGETS:
                return _CANONICAL_TARGETS[stripped_ns]
    for suffix in ("userdata", "handle", "wrapper", "binding", "component", "singleton", "api", "state", "proxy"):
        if stripped.endswith(suffix) and len(stripped) > len(suffix):
            cand = stripped[: -len(suffix)].rstrip("_")
            if cand in _CANONICAL_TARGETS:
                return _CANONICAL_TARGETS[cand]
            stripped_ns = re.sub(r"[^a-z0-9]", "", cand)
            if stripped_ns in _CANONICAL_TARGETS:
                return _CANONICAL_TARGETS[stripped_ns]
    compact = re.sub(r"[^a-z0-9]", "", low)
    for prefix in ("opendst", "lua", "dst", "native"):
        if compact.startswith(prefix) and len(compact) > len(prefix):
            rest = compact[len(prefix) :]
            if rest in _CANONICAL_TARGETS:
                return _CANONICAL_TARGETS[rest]
            for suffix in ("userdata", "handle", "wrapper", "binding", "component", "singleton", "api"):
                if rest.endswith(suffix) and rest[: -len(suffix)] in _CANONICAL_TARGETS:
                    return _CANONICAL_TARGETS[rest[: -len(suffix)]]
    for suffix in ("userdata", "handle", "wrapper", "binding", "component", "singleton", "api"):
        if compact.endswith(suffix) and compact[: -len(suffix)] in _CANONICAL_TARGETS:
            return _CANONICAL_TARGETS[compact[: -len(suffix)]]
    return None


def _strip_lua_comments_and_strings(source: str) -> str:
    def repl(m: re.Match[str]) -> str:
        if m.group(1) is not None:
            return "\n" * m.group(1).count("\n")
        if m.group(3) is not None:
            return ""
        if m.group(4) is not None:
            return '""' + ("\n" * m.group(4).count("\n"))
        return '""'

    return _LUA_LEX_RE.sub(repl, source)


def _strip_rust_comments(source: str) -> str:
    def repl(m: re.Match[str]) -> str:
        if m.group(1) is not None:
            return m.group(1)
        if m.group(3) is not None:
            return m.group(3)
        if m.group(4) is not None:
            return m.group(4)
        if m.group(5) is not None:
            return "\n" * m.group(5).count("\n")
        return ""

    return _RUST_COMMENT_RE.sub(repl, source)


def _discover_steam_roots() -> List[Path]:
    roots: List[Path] = []
    vdf_candidates: List[Path] = []

    if os.name == "nt":
        try:
            import winreg

            for hive, subkey in (
                (winreg.HKEY_CURRENT_USER, r"Software\Valve\Steam"),
                (winreg.HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Valve\Steam"),
                (winreg.HKEY_LOCAL_MACHINE, r"SOFTWARE\Valve\Steam"),
            ):
                try:
                    with winreg.OpenKey(hive, subkey) as key:
                        for val_name in ("SteamPath", "InstallPath"):
                            try:
                                val, _ = winreg.QueryValueEx(key, val_name)
                                if isinstance(val, str) and val.strip():
                                    sp = Path(val.strip())
                                    vdf_candidates.append(sp / "steamapps" / "libraryfolders.vdf")
                                    roots.append(sp / "steamapps" / "common" / "Don't Starve Together")
                            except OSError:
                                pass
                except OSError:
                    pass
        except ImportError:
            pass

    for env_key, rel in (
        ("PROGRAMFILES(X86)", Path("Steam") / "steamapps" / "libraryfolders.vdf"),
        ("PROGRAMFILES", Path("Steam") / "steamapps" / "libraryfolders.vdf"),
        ("LOCALAPPDATA", Path("Steam") / "steamapps" / "libraryfolders.vdf"),
    ):
        base = os.environ.get(env_key)
        if base:
            vdf_candidates.append(Path(base) / rel)

    home = Path.home()
    vdf_candidates.extend([
        home / ".local" / "share" / "Steam" / "steamapps" / "libraryfolders.vdf",
        home / ".steam" / "steam" / "steamapps" / "libraryfolders.vdf",
    ])

    seen_vdf: Set[Path] = set()
    for vdf in vdf_candidates:
        if vdf in seen_vdf or not vdf.is_file():
            continue
        seen_vdf.add(vdf)
        try:
            text = vdf.read_text(encoding="utf-8", errors="ignore")
        except OSError:
            continue
        for m in re.finditer(r'"path"\s*"([^"]+)"', text):
            lib_root = Path(m.group(1).replace("\\\\", "\\"))
            roots.append(lib_root / "steamapps" / "common" / "Don't Starve Together")

    roots.extend([
        Path(r"D:\Steam\steamapps\common\Don't Starve Together"),
        Path(r"C:\Program Files (x86)\Steam\steamapps\common\Don't Starve Together"),
        Path(r"D:\SteamLibrary\steamapps\common\Don't Starve Together"),
        Path(r"E:\SteamLibrary\steamapps\common\Don't Starve Together"),
        Path(r"F:\SteamLibrary\steamapps\common\Don't Starve Together"),
    ])

    dedup: List[Path] = []
    seen: Set[str] = set()
    for r in roots:
        key = str(r).lower()
        if key not in seen:
            seen.add(key)
            dedup.append(r)
    return dedup


def locate_scripts_zip(dst_root: Optional[Path] = None, scripts_zip: Optional[Path] = None) -> Path:
    if scripts_zip is not None:
        if not scripts_zip.is_file():
            raise FileNotFoundError(f"scripts.zip not found at --scripts-zip: {scripts_zip}")
        return scripts_zip.resolve()
    if dst_root is not None:
        cand = dst_root / "data" / "databundles" / "scripts.zip"
        if not cand.is_file():
            raise FileNotFoundError(f"scripts.zip not found under --dst-root: {cand}")
        return cand.resolve()
    for root in _discover_steam_roots():
        cand = root / "data" / "databundles" / "scripts.zip"
        if cand.is_file():
            return cand.resolve()
    raise FileNotFoundError(
        "Could not auto-discover Steam DST data/databundles/scripts.zip; pass --dst-root or --scripts-zip"
    )


def scan_scripts_zip(scripts_zip: Path) -> Dict[str, Any]:
    entity_adds: Counter[str] = collections.Counter()
    entity_add_files: Dict[str, Set[str]] = collections.defaultdict(set)
    userdata_counts: Dict[str, Counter[str]] = {c: collections.Counter() for c in USERDATA_COMPONENTS}
    userdata_files: Dict[str, Dict[str, Set[str]]] = {c: collections.defaultdict(set) for c in USERDATA_COMPONENTS}
    singleton_counts: Dict[str, Counter[str]] = {s: collections.Counter() for s in GLOBAL_SINGLETONS}
    singleton_files: Dict[str, Dict[str, Set[str]]] = {s: collections.defaultdict(set) for s in GLOBAL_SINGLETONS}

    lua_files = 0
    with zipfile.ZipFile(scripts_zip, "r") as zf:
        for info in zf.infolist():
            if info.is_dir() or not info.filename.lower().endswith(".lua"):
                continue
            lua_files += 1
            raw = zf.read(info.filename).decode("utf-8", errors="ignore")
            code = _strip_lua_comments_and_strings(raw)
            fname = info.filename

            for m in _LUA_ENTITY_ADD_RE.finditer(code):
                add_name = m.group(1)
                entity_adds[add_name] += 1
                entity_add_files[add_name].add(fname)

            for m in _LUA_ENTITY_METHOD_RE.finditer(code):
                method = m.group(1)
                if not (method.startswith("Add") and len(method) > 3 and method[3].isupper()):
                    userdata_counts["entity"][method] += 1
                    userdata_files["entity"][method].add(fname)

            for m in _LUA_USERDATA_RE.finditer(code):
                comp, method = m.group(1), m.group(2)
                userdata_counts[comp][method] += 1
                userdata_files[comp][method].add(fname)

            for m in _LUA_SINGLETON_RE.finditer(code):
                sg, method = m.group(1), m.group(2)
                singleton_counts[sg][method] += 1
                singleton_files[sg][method].add(fname)

            aliases: Dict[str, str] = {}
            for m in _LUA_ALIAS_ADD_RE.finditer(code):
                var_name, comp_name = m.group(1), m.group(2)
                if comp_name in NON_ENTITY_USERDATA_SET:
                    aliases[var_name] = comp_name
            if aliases:
                for m in _LUA_IDENT_CALL_RE.finditer(code):
                    var_name, method = m.group(1), m.group(2)
                    comp = aliases.get(var_name)
                    if comp is not None:
                        userdata_counts[comp][method] += 1
                        userdata_files[comp][method].add(fname)

    return {
        "lua_files_scanned": lua_files,
        "entity_adds": entity_adds,
        "entity_add_files": entity_add_files,
        "userdata_counts": userdata_counts,
        "userdata_files": userdata_files,
        "singleton_counts": singleton_counts,
        "singleton_files": singleton_files,
    }


def _line_of_offset(text: str, offset: int) -> int:
    return text.count("\n", 0, offset) + 1


_RUST_CHAR_LIT_RE = re.compile(
    r"(?:b)?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]{1,6}\}|.)|[^'\\\r\n])'"
)


def _find_matching_brace(text: str, open_idx: int) -> int:
    depth = 0
    i = open_idx
    n = len(text)
    while i < n:
        ch = text[i]
        # Line comment
        if ch == "/" and i + 1 < n and text[i + 1] == "/":
            nl = text.find("\n", i + 2)
            i = n if nl == -1 else nl + 1
            continue
        # Block comment
        if ch == "/" and i + 1 < n and text[i + 1] == "*":
            end_c = text.find("*/", i + 2)
            i = n if end_c == -1 else end_c + 2
            continue
        # Raw string literal: r"...", r#"..."#, br#"..."#, cr#"..."#
        is_raw_prefix = (
            ch == "r" and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_"))
        )
        is_bcr_prefix = (
            ch in ("b", "c")
            and i + 1 < n
            and text[i + 1] == "r"
            and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_"))
        )
        if is_raw_prefix or is_bcr_prefix:
            j = i + (2 if is_bcr_prefix else 1)
            hashes = 0
            while j < n and text[j] == "#":
                hashes += 1
                j += 1
            if j < n and text[j] == '"':
                close_seq = '"' + ("#" * hashes)
                end_s = text.find(close_seq, j + 1)
                i = n if end_s == -1 else end_s + len(close_seq)
                continue
        # Normal / byte / c string literal
        if ch == '"':
            i += 1
            while i < n:
                if text[i] == "\\":
                    i += 2
                    continue
                if text[i] == '"':
                    i += 1
                    break
                i += 1
            continue
        # Char / byte-char literal (avoids matching Rust lifetimes like 'a or 'static)
        if ch == "'" or (
            ch == "b"
            and i + 1 < n
            and text[i + 1] == "'"
            and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_"))
        ):
            cm = _RUST_CHAR_LIT_RE.match(text, i)
            if cm is not None:
                i = cm.end()
                continue
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                return i
        i += 1
    return n - 1


def scan_rust_bindings(repo: Path) -> Dict[str, Any]:
    lua_src = repo / "crates" / "opendst-lua" / "src"
    if not lua_src.is_dir():
        return {
            "present": False,
            "src_dir": str(lua_src),
            "rust_files_scanned": 0,
            "entity_adds": {},
            "scoped_methods": {},
            "unscoped_methods": {},
        }

    entity_adds: Dict[str, List[str]] = collections.defaultdict(list)
    scoped_methods: Dict[str, Dict[str, List[str]]] = collections.defaultdict(lambda: collections.defaultdict(list))
    unscoped_methods: Dict[str, List[str]] = collections.defaultdict(list)
    rs_files = sorted(lua_src.rglob("*.rs"))

    for rs_path in rs_files:
        try:
            rel = rs_path.resolve().relative_to(repo.resolve()).as_posix()
        except ValueError:
            rel = rs_path.as_posix()
        raw = rs_path.read_text(encoding="utf-8", errors="replace")
        code = _strip_rust_comments(raw)
        file_target = _normalize_target_name(rs_path.stem)

        # Build span list for `impl UserData for <Target> { ... }`
        spans: List[Tuple[int, int, Optional[str]]] = []
        for m in _RUST_IMPL_UD_RE.finditer(code):
            brace = code.find("{", m.end())
            if brace != -1:
                end = _find_matching_brace(code, brace)
                spans.append((brace, end, _normalize_target_name(m.group(1))))

        # Also map `fn register_<target>(...) { ... }` spans if not inside an impl span
        fn_spans: List[Tuple[int, int, Optional[str]]] = []
        for m in _RUST_FN_TARGET_RE.finditer(code):
            cand = _normalize_target_name(m.group(1))
            if cand is not None:
                brace = code.find("{", m.end())
                if brace != -1:
                    end = _find_matching_brace(code, brace)
                    fn_spans.append((brace, end, cand))

        def scope_for(offset: int) -> Optional[str]:
            for s, e, tgt in spans:
                if s <= offset <= e:
                    return tgt
            for s, e, tgt in fn_spans:
                if s <= offset <= e:
                    return tgt
            return file_target

        def add_unique(lst: List[str], loc: str) -> None:
            if loc not in lst and len(lst) < 5:
                lst.append(loc)

        for m in _RUST_MATCH_ADD_RE.finditer(code):
            add_name = m.group(1)
            loc = f"{rel}:{_line_of_offset(code, m.start())}"
            add_unique(entity_adds[add_name], loc)

        for pat in (_RUST_ADD_BINDING_RE, _RUST_SET_BINDING_RE):
            for m in pat.finditer(code):
                name = m.group(1)
                loc = f"{rel}:{_line_of_offset(code, m.start())}"
                if name.startswith("Add") and len(name) > 3 and name[3].isupper() and scope_for(m.start()) in (None, "entity"):
                    add_unique(entity_adds[name], loc)
                tgt = scope_for(m.start())
                if tgt is not None:
                    add_unique(scoped_methods[tgt][name], loc)
                else:
                    add_unique(unscoped_methods[name], loc)

    return {
        "present": True,
        "src_dir": str(lua_src),
        "rust_files_scanned": len(rs_files),
        "entity_adds": dict(entity_adds),
        "scoped_methods": {k: dict(v) for k, v in scoped_methods.items()},
        "unscoped_methods": dict(unscoped_methods),
    }


def _build_group_report(
    counts: Counter[str],
    files_map: Dict[str, Set[str]],
    impl_scoped: Dict[str, List[str]],
    expected_keys: Optional[Sequence[str]] = None,
) -> Dict[str, Any]:
    names: Set[str] = set(counts.keys())
    if expected_keys is not None:
        names.update(expected_keys)

    items: List[Dict[str, Any]] = []
    impl_count = 0
    total_calls = 0
    for name in sorted(names, key=lambda n: (-counts.get(n, 0), n)):
        calls = int(counts.get(name, 0))
        total_calls += calls
        locs = impl_scoped.get(name) or []
        is_impl = len(locs) > 0
        if is_impl:
            impl_count += 1
        items.append({
            "name": name,
            "calls": calls,
            "files": len(files_map.get(name, ())),
            "implemented": is_impl,
            "rust_locations": locs,
        })

    unique = len(items)
    missing = unique - impl_count
    pct = round((impl_count / unique * 100.0), 2) if unique else 0.0
    return {
        "unique": unique,
        "implemented": impl_count,
        "missing": missing,
        "coverage_pct": pct,
        "total_calls": total_calls,
        "items": items,
    }


def build_coverage_report(
    repo: Path,
    scripts_zip: Path,
    top_n: int = 25,
) -> Dict[str, Any]:
    lua_scan = scan_scripts_zip(scripts_zip)
    rust_scan = scan_rust_bindings(repo)

    entity_adds_report = _build_group_report(
        lua_scan["entity_adds"],
        lua_scan["entity_add_files"],
        rust_scan["entity_adds"],
        expected_keys=NATIVE_COMPONENT_ADDS,
    )

    userdata_reports: Dict[str, Dict[str, Any]] = {}
    for comp in USERDATA_COMPONENTS:
        userdata_reports[comp] = _build_group_report(
            lua_scan["userdata_counts"][comp],
            lua_scan["userdata_files"][comp],
            rust_scan["scoped_methods"].get(comp, {}),
        )

    singleton_reports: Dict[str, Dict[str, Any]] = {}
    for sg in GLOBAL_SINGLETONS:
        singleton_reports[sg] = _build_group_report(
            lua_scan["singleton_counts"][sg],
            lua_scan["singleton_files"][sg],
            rust_scan["scoped_methods"].get(sg, {}),
        )

    unscoped_items = [
        {"name": name, "rust_locations": list(locs)}
        for name, locs in sorted(rust_scan["unscoped_methods"].items())
    ]
    unscoped_bindings = {
        "count": len(unscoped_items),
        "items": unscoped_items,
    }

    def rollup(groups: Sequence[Dict[str, Any]]) -> Dict[str, Any]:
        u = sum(g["unique"] for g in groups)
        imp = sum(g["implemented"] for g in groups)
        tc = sum(g["total_calls"] for g in groups)
        return {
            "unique": u,
            "implemented": imp,
            "missing": u - imp,
            "coverage_pct": round((imp / u * 100.0), 2) if u else 0.0,
            "total_calls": tc,
        }

    cat_adds = rollup([entity_adds_report])
    cat_userdata = rollup(list(userdata_reports.values()))
    cat_singletons = rollup(list(singleton_reports.values()))
    overall = rollup([entity_adds_report, *userdata_reports.values(), *singleton_reports.values()])

    unimplemented: List[Dict[str, Any]] = []
    for item in entity_adds_report["items"]:
        if not item["implemented"] and item["calls"] > 0:
            unimplemented.append({
                "category": "entity_components",
                "target": "entity",
                "symbol": f"entity:{item['name']}",
                "calls": item["calls"],
                "files": item["files"],
            })
    for comp, rep in userdata_reports.items():
        for item in rep["items"]:
            if not item["implemented"] and item["calls"] > 0:
                unimplemented.append({
                    "category": "userdata_methods",
                    "target": comp,
                    "symbol": f"{comp}:{item['name']}",
                    "calls": item["calls"],
                    "files": item["files"],
                })
    for sg, rep in singleton_reports.items():
        for item in rep["items"]:
            if not item["implemented"] and item["calls"] > 0:
                unimplemented.append({
                    "category": "global_singletons",
                    "target": sg,
                    "symbol": f"{sg}:{item['name']}",
                    "calls": item["calls"],
                    "files": item["files"],
                })
    unimplemented.sort(key=lambda x: (-x["calls"], x["symbol"]))

    return {
        "tool": "v4_api_coverage.py",
        "repo": str(repo.resolve()),
        "scripts_zip": str(scripts_zip.resolve()),
        "lua_files_scanned": lua_scan["lua_files_scanned"],
        "opendst_lua_present": rust_scan["present"],
        "rust_files_scanned": rust_scan["rust_files_scanned"],
        "summary": {
            "overall": overall,
            "entity_components": cat_adds,
            "userdata_methods": cat_userdata,
            "global_singletons": cat_singletons,
            "native_components_discovered": len(lua_scan["entity_adds"]),
            "unscoped_bindings_count": unscoped_bindings["count"],
        },
        "top_unimplemented": unimplemented[:top_n],
        "entity_components": entity_adds_report,
        "userdata_methods": userdata_reports,
        "global_singletons": singleton_reports,
        "unscoped_bindings": unscoped_bindings,
    }


def render_text_report(report: Dict[str, Any]) -> str:
    s = report["summary"]
    ov = s["overall"]
    lines = [
        "OpenDST v4.0 scripts.zip Native C++ API Coverage Report",
        f"  repo:                {report['repo']}",
        f"  scripts.zip:         {report['scripts_zip']}",
        f"  lua files scanned:   {report['lua_files_scanned']}",
        f"  opendst-lua present: {report['opendst_lua_present']} ({report['rust_files_scanned']} .rs files)",
        f"  overall coverage:    {ov['implemented']}/{ov['unique']} ({ov['coverage_pct']:.2f}%), {ov['total_calls']} total calls",
        "",
        "Category Summary:",
        f"  {'Category':<22} {'Impl':>6} {'Unique':>7} {'Cov%':>7} {'Calls':>8}",
        f"  {'-' * 22} {'-' * 6} {'-' * 7} {'-' * 7} {'-' * 8}",
    ]
    for label, key in (
        ("entity:Add* (42 ref)", "entity_components"),
        ("userdata methods", "userdata_methods"),
        ("global singletons", "global_singletons"),
    ):
        c = s[key]
        lines.append(
            f"  {label:<22} {c['implemented']:>6} {c['unique']:>7} {c['coverage_pct']:>6.2f}% {c['total_calls']:>8}"
        )

    lines.extend([
        "",
        f"  discovered entity:Add* in scripts.zip: {s['native_components_discovered']}",
        f"  unscoped bindings (excluded from coverage): {s.get('unscoped_bindings_count', 0)}",
        "",
        "Userdata Component Breakdown:",
        f"  {'Target':<20} {'Impl':>6} {'Unique':>7} {'Cov%':>7} {'Calls':>8}",
        f"  {'-' * 20} {'-' * 6} {'-' * 7} {'-' * 7} {'-' * 8}",
    ])
    for comp in USERDATA_COMPONENTS:
        g = report["userdata_methods"][comp]
        lines.append(
            f"  {comp:<20} {g['implemented']:>6} {g['unique']:>7} {g['coverage_pct']:>6.2f}% {g['total_calls']:>8}"
        )

    lines.extend([
        "",
        "Global Singleton Breakdown:",
        f"  {'Target':<20} {'Impl':>6} {'Unique':>7} {'Cov%':>7} {'Calls':>8}",
        f"  {'-' * 20} {'-' * 6} {'-' * 7} {'-' * 7} {'-' * 8}",
    ])
    for sg in GLOBAL_SINGLETONS:
        g = report["global_singletons"][sg]
        lines.append(
            f"  {sg:<20} {g['implemented']:>6} {g['unique']:>7} {g['coverage_pct']:>6.2f}% {g['total_calls']:>8}"
        )

    top = report["top_unimplemented"]
    lines.extend([
        "",
        f"Top {len(top)} Highest-Frequency Unimplemented APIs:",
        f"  {'#':>3} {'Symbol':<42} {'Calls':>7} {'Files':>6} {'Category'}",
        f"  {'-' * 3} {'-' * 42} {'-' * 7} {'-' * 6} {'-' * 17}",
    ])
    for idx, item in enumerate(top, 1):
        lines.append(
            f"  {idx:>3} {item['symbol']:<42} {item['calls']:>7} {item['files']:>6} {item['category']}"
        )
    ub = report.get("unscoped_bindings", {"count": 0, "items": []})
    if ub.get("items"):
        lines.extend([
            "",
            f"Unscoped Bindings Excluded From Coverage ({ub['count']}):",
        ])
        for item in ub["items"][:25]:
            locs = ", ".join(item.get("rust_locations", []))
            lines.append(f"  - {item['name']} ({locs})")
    return "\n".join(lines) + "\n"


def run_self_test() -> int:
    print("[self-test] Running v4_api_coverage.py synthetic fixture tests...")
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

    with tempfile.TemporaryDirectory(prefix="v4_cov_test_") as td:
        base = Path(td)
        fake_zip = base / "scripts.zip"
        with zipfile.ZipFile(fake_zip, "w") as zf:
            zf.writestr(
                "scripts/prefabs/wilson.lua",
                "-- inst.entity:AddDebugRender()\n"
                "--[[ TheSim:CommentedCall() ]]\n"
                'local note = "TheNet:StringFake()"\n'
                "local tr = inst.entity:AddTransform()\n"
                "inst.entity:AddAnimState()\n"
                "inst.entity:SetPristine()\n"
                "inst.Transform:SetPosition(0, 0, 0)\n"
                "tr:SetRotation(90)\n"
                "inst.AnimState:PlayAnimation('idle')\n"
                "TheSim:FindEntities(0, 0, 0, 10)\n"
                "TheSim:FindEntities(1, 0, 0, 10)\n"
                "TheNet:GetIsServer()\n",
            )
            zf.writestr(
                "scripts/world.lua",
                "TheWorld.Map:GetTileAtPoint(0, 0, 0)\n"
                "WorldSim:AddChild('a', 'b')\n"
                "inst.UITransform:SetScale(1, 1, 1)\n",
            )

        # Case 1: repo without crates/opendst-lua gracefully reports 0%
        empty_repo = base / "repo_no_lua"
        empty_repo.mkdir()
        r0 = build_coverage_report(empty_repo, fake_zip, top_n=10)
        check("absent_opendst_lua_flag", r0["opendst_lua_present"] is False, str(r0["opendst_lua_present"]))
        check("absent_opendst_lua_zero_cov", r0["summary"]["overall"]["coverage_pct"] == 0.0, str(r0["summary"]["overall"]))
        check("comments_and_strings_ignored", all(
            it["name"] not in ("CommentedCall", "StringFake", "AddDebugRender")
            for it in (
                r0["entity_components"]["items"]
                + r0["global_singletons"]["TheSim"]["items"]
                + r0["global_singletons"]["TheNet"]["items"]
            )
            if it["calls"] > 0
        ), "comment or string leaked into counts")
        # Transform: SetPosition (direct) + SetRotation (alias tr)
        tr_map = {it["name"]: it["calls"] for it in r0["userdata_methods"]["Transform"]["items"]}
        check("direct_and_alias_transform_counted", tr_map.get("SetPosition") == 1 and tr_map.get("SetRotation") == 1, str(tr_map))
        check("entity_add_not_double_counted", all(
            it["name"] != "AddTransform" for it in r0["userdata_methods"]["entity"]["items"]
        ), "AddTransform leaked into entity methods")
        check("top_unimplemented_sorted", r0["top_unimplemented"][0]["symbol"] == "TheSim:FindEntities" and r0["top_unimplemented"][0]["calls"] == 2, str(r0["top_unimplemented"][:3]))

        # Case 2: repo with crates/opendst-lua detects add_method, add_method_mut, add_function, set(), Add* match arm
        lua_repo = base / "repo_with_lua"
        src = lua_repo / "crates" / "opendst-lua" / "src"
        src.mkdir(parents=True)
        (src / "entity.rs").write_text(
            'pub fn dispatch(name: &str) {\n'
            '    match name {\n'
            '        "AddTransform" => {},\n'
            '        "AddAnimState" => {},\n'
            '        _ => {}\n'
            '    }\n'
            '}\n'
            'impl mlua::UserData for LuaEntity {\n'
            '    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {\n'
            '        methods.add_method("SetPristine", |_, _, ()| Ok(()));\n'
            '    }\n'
            '}\n',
            encoding="utf-8",
        )
        (src / "transform.rs").write_text(
            'impl mlua::UserData for TransformHandle {\n'
            '    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {\n'
            '        methods.add_method_mut("SetPosition", |_, _, ()| Ok(()));\n'
            '        // methods.add_method("SetRotation", |_, _, ()| Ok(()));\n'
            '    }\n'
            '}\n',
            encoding="utf-8",
        )
        (src / "the_sim.rs").write_text(
            'pub fn install(tbl: &mlua::Table) {\n'
            '    tbl.set("FindEntities", 1);\n'
            '    tbl.add_function("Unused", 1);\n'
            '}\n',
            encoding="utf-8",
        )
        r1 = build_coverage_report(lua_repo, fake_zip, top_n=10)
        check("present_opendst_lua_flag", r1["opendst_lua_present"] is True)
        adds_impl = {it["name"] for it in r1["entity_components"]["items"] if it["implemented"]}
        check("match_arm_adds_detected", {"AddTransform", "AddAnimState"}.issubset(adds_impl), str(adds_impl))
        tr_impl = {it["name"] for it in r1["userdata_methods"]["Transform"]["items"] if it["implemented"]}
        check("transform_mut_detected_comment_ignored", tr_impl == {"SetPosition"}, str(tr_impl))
        ent_impl = {it["name"] for it in r1["userdata_methods"]["entity"]["items"] if it["implemented"]}
        check("entity_method_detected", ent_impl == {"SetPristine"}, str(ent_impl))
        sim_impl = {it["name"] for it in r1["global_singletons"]["TheSim"]["items"] if it["implemented"]}
        check("singleton_set_detected", sim_impl == {"FindEntities"}, str(sim_impl))
        check("top_unimplemented_excludes_implemented", all(
            it["symbol"] != "TheSim:FindEntities" for it in r1["top_unimplemented"]
        ), str(r1["top_unimplemented"][:3]))
        text_out = render_text_report(r1)
        json_roundtrip = json.loads(json.dumps(r1))
        check("text_and_json_render_ok", "Top " in text_out and json_roundtrip["summary"]["overall"]["implemented"] == 5)

        # Case 3: brace literals (format!("{{}}"), "{}", '{', r#"}"#) must not break scope attribution
        brace_src = (
            'impl<\'a> mlua::UserData for TransformHandle {\n'
            '    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {\n'
            '        let _ = format!("{{}}");\n'
            '        let _ = "{}";\n'
            '        let _ = "{:?}";\n'
            '        let _ = \'{\';\n'
            '        let _ = \'}\';\n'
            '        let _ = r#"{"#;\n'
            '        let _ = r##"}"#"##;\n'
            '        methods.add_method("SetPosition", |_, _, ()| Ok(()));\n'
            '        methods.add_method("SetRotation", |_, _, ()| Ok(()));\n'
            '    }\n'
            '}\n'
            'impl mlua::UserData for AnimStateHandle {\n'
            '    fn add_methods<M: mlua::UserDataMethods<Self>>(methods: &mut M) {\n'
            '        methods.add_method("PlayAnimation", |_, _, ()| Ok(()));\n'
            '    }\n'
            '}\n'
        )
        open_idx = brace_src.index("{")
        close_idx = _find_matching_brace(brace_src, open_idx)
        anim_pos = brace_src.index("impl mlua::UserData for AnimStateHandle")
        check(
            "brace_literals_do_not_break_matching",
            close_idx < anim_pos and brace_src[close_idx] == "}",
            f"close_idx={close_idx}, anim_pos={anim_pos}",
        )
        brace_repo = base / "repo_brace_and_unscoped"
        bsrc = brace_repo / "crates" / "opendst-lua" / "src"
        bsrc.mkdir(parents=True)
        (bsrc / "bindings.rs").write_text(brace_src, encoding="utf-8")
        # Case 4: unscoped method in a non-matching file must NOT leak into Physics or SoundEmitter
        (bsrc / "helpers.rs").write_text(
            'pub fn attach<M: mlua::UserDataMethods<Dummy>>(methods: &mut M) {\n'
            '    methods.add_method("Stop", |_, _, ()| Ok(()));\n'
            '}\n',
            encoding="utf-8",
        )
        unscoped_zip = base / "scripts_unscoped.zip"
        with zipfile.ZipFile(unscoped_zip, "w") as zf:
            zf.writestr(
                "scripts/test.lua",
                "inst.Transform:SetPosition(0, 0, 0)\n"
                "inst.Transform:SetRotation(0)\n"
                "inst.AnimState:PlayAnimation('idle')\n"
                "inst.Physics:Stop()\n"
                "inst.SoundEmitter:Stop()\n",
            )
        r2 = build_coverage_report(brace_repo, unscoped_zip, top_n=10)
        tr_impl2 = {it["name"] for it in r2["userdata_methods"]["Transform"]["items"] if it["implemented"]}
        an_impl2 = {it["name"] for it in r2["userdata_methods"]["AnimState"]["items"] if it["implemented"]}
        ph_stop = next(it for it in r2["userdata_methods"]["Physics"]["items"] if it["name"] == "Stop")
        se_stop = next(it for it in r2["userdata_methods"]["SoundEmitter"]["items"] if it["name"] == "Stop")
        check("brace_literals_scope_preserved", tr_impl2 == {"SetPosition", "SetRotation"} and an_impl2 == {"PlayAnimation"}, f"tr={tr_impl2} an={an_impl2}")
        check(
            "unscoped_method_does_not_leak_into_components",
            (not ph_stop["implemented"]) and (not se_stop["implemented"]) and r2["unscoped_bindings"]["count"] == 1 and r2["unscoped_bindings"]["items"][0]["name"] == "Stop",
            f"ph={ph_stop} se={se_stop} ub={r2['unscoped_bindings']}",
        )
        text_out2 = render_text_report(r2)
        check("unscoped_section_rendered", "Unscoped Bindings Excluded From Coverage (1):" in text_out2 and "- Stop (" in text_out2)

    if failures:
        print(f"[self-test] FAILED ({len(failures)} failures)")
        return 1
    print(f"[self-test] ALL CHECKS PASSED ({passed}/{passed})")
    return 0


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="OpenDST v4.0 scripts.zip native C++ API coverage tracker")
    parser.add_argument("--repo", type=Path, default=Path(__file__).resolve().parent.parent, help="Repository root containing crates/opendst-lua")
    parser.add_argument("--dst-root", type=Path, default=None, help="Steam Don't Starve Together install root")
    parser.add_argument("--scripts-zip", type=Path, default=None, help="Direct path to data/databundles/scripts.zip")
    parser.add_argument("--top", type=int, default=25, help="Number of highest-frequency unimplemented APIs to display (default: 25)")
    parser.add_argument("--json", action="store_true", help="Emit JSON output instead of text report")
    parser.add_argument("--out", type=Path, default=None, help="Write report output to file")
    parser.add_argument("--self-test", action="store_true", help="Run synthetic zip + Rust fixture self-tests")
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    repo = args.repo.resolve()
    try:
        scripts_zip = locate_scripts_zip(dst_root=args.dst_root, scripts_zip=args.scripts_zip)
    except FileNotFoundError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 2

    report = build_coverage_report(repo=repo, scripts_zip=scripts_zip, top_n=max(1, args.top))
    rendered = json.dumps(report, indent=2, ensure_ascii=False) + "\n" if args.json else render_text_report(report)

    if args.out is not None:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(rendered, encoding="utf-8")
        print(f"Wrote {'JSON' if args.json else 'text'} report to {args.out}")
    else:
        sys.stdout.write(rendered)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
