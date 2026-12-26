#!/usr/bin/env python3
"""OpenDST isolation, clean-room, binary import, and boot-smoke auditor.

Supports two policies via `--policy`:
  - `v4-hybrid` (default): OpenDST v4.0 hybrid clean-room policy. Allows
    `mlua`/`luajit`/`lua-src`/`opendst-lua`/`lua51` ONLY in root `Cargo.toml`,
    `crates/opendst-lua`, `crates/opendst-server`, `crates/opendst-client`, and
    `crates/opendst-bench` (and `Cargo.lock` entries transitively required by
    `opendst-lua`). Keeps pure-Rust foundation crates Lua-free, keeps
    `opendst-server` free of GUI/audio deps (`lewton`/`wgpu`/`winit`/`vorbis`),
    forbids committed `.lua` and `.dyn` files alongside Klei binary assets,
    enforces `LicenseRef-Freeware-Non-Commercial` and zero permissive-copy text,
    forbids dynamic Lua DLL/SO imports, and enforces static Linux `musl` ELF.
  - `v04-pure-rust`: Preserves OpenDST v0.4 §1, §5, §6 (N0) zero-Lua /
    zero-workshop hard gates 100% intact for auditing `archive/v3.4-pure-rust`.

Pure Python 3.12 stdlib only.
License: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import struct
import subprocess
import sys
import tempfile
import tomllib
from collections import deque
from dataclasses import asdict, dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, Iterable, List, Optional, Sequence, Set, Tuple

POLICIES: Tuple[str, ...] = ("v4-hybrid", "v04-pure-rust")
DEFAULT_POLICY = "v4-hybrid"

FORBIDDEN_DEP_TOKENS: Tuple[str, ...] = (
    "mlua",
    "rlua",
    "hlua",
    "luajit",
    "lua-src",
    "opendst-lua",
    "lua51",
    "lua52",
    "lua53",
    "lua54",
    "workshop",
)

V4_ALLOWED_LUA_DEP_TOKENS: Tuple[str, ...] = (
    "mlua",
    "luajit",
    "lua-src",
    "opendst-lua",
    "lua51",
)

V4_DISALLOWED_LUA_DEP_TOKENS: Tuple[str, ...] = (
    "rlua",
    "hlua",
    "lua52",
    "lua53",
    "lua54",
)

V4_LUA_ALLOWED_TOMLS: Set[str] = {
    "Cargo.toml",
    "crates/opendst-lua/Cargo.toml",
    "crates/opendst-server/Cargo.toml",
    "crates/opendst-client/Cargo.toml",
    "crates/opendst-bench/Cargo.toml",
}

V4_LUA_ALLOWED_LOCK_CONSUMERS: Set[str] = {
    "opendst-lua",
    "opendst-server",
    "opendst-client",
    "opendst-bench",
}

V4_PURE_RUST_CRATES: Set[str] = {
    "opendst-formats",
    "opendst-world",
    "opendst-sim",
    "opendst-persistence",
    "opendst-net",
    "opendst-vfs",
}

V4_GATE2_CORE_CRATES: Tuple[str, ...] = tuple(sorted(V4_PURE_RUST_CRATES))

V4_GATE2_FORBIDDEN_TOKENS: Tuple[str, ...] = (
    "mlua",
    "rlua",
    "hlua",
    "luajit",
    "lua-src",
    "opendst-lua",
    "lua51",
    "lua52",
    "lua53",
    "lua54",
    "libluajit",
)

V4_SERVER_FORBIDDEN_DEP_TOKENS: Tuple[str, ...] = (
    "lewton",
    "wgpu",
    "winit",
)

V4_SERVER_FORBIDDEN_FEATURE_TOKENS: Tuple[str, ...] = (
    "vorbis",
)

FORBIDDEN_SOURCE_TOKENS: Tuple[str, ...] = (
    "mlua",
    "luajit",
    "workshop",
    "modinfo",
    "modmanifest",
    "dirty_hook",
    "dirtyhooktracker",
    "lua_hook_mask",
    "lua_fallback",
    "discover_workshop_mods",
    "mount_mod_root",
    "mounted_mod_roots",
    "workshopmoddir",
    "modlistmanifest",
    "modentry",
    "packetkind::modmanifest",
    "luajit_make",
    "libluajit",
)

# Constructed dynamically so this script itself never embeds the contiguous target phrase.
FORBIDDEN_LICENSE_PATTERNS: Tuple[Tuple[str, re.Pattern[str]], ...] = (
    ("spdx_or_title_mit", re.compile(r"\b" + "MIT" + r"\s+" + "License" + r"\b", re.IGNORECASE)),
    (
        "mit_grant_clause",
        re.compile(
            "Permission is hereby granted, " + "free of charge",
            re.IGNORECASE,
        ),
    ),
)

ALLOWED_LICENSE = "LicenseRef-Freeware-Non-Commercial"

FORBIDDEN_ASSET_EXTS: Set[str] = {
    ".tex",
    ".ktex",
    ".fev",
    ".fsb",
    ".scml",
    ".ksh",
    ".zip",
    ".bin",
    ".dyn",
    ".luac",
}

EXCLUDED_DIRS: Set[str] = {".git", "target", ".cache", "__pycache__", "node_modules"}
EXCLUDED_REL_PREFIXES: Tuple[Tuple[str, ...], ...] = (("tools", "bin"),)

FORBIDDEN_LUA_BIN_RE = re.compile(r"luajit|lua(?:5[0-9._-]*)?(?:[^a-z]|$)", re.IGNORECASE)
FORBIDDEN_LINUX_GUI_RE = re.compile(
    r"^(?:libvulkan|libx11|libwayland|libasound|libegl|libgl)(?:[-_.0-9x]|$)",
    re.IGNORECASE,
)

ELF_PT_LOAD = 1
ELF_PT_DYNAMIC = 2
ELF_PT_INTERP = 3
ELF_DT_NULL = 0
ELF_DT_NEEDED = 1
ELF_DT_STRTAB = 5
ELF_EM_X86_64 = 62

REA_CMD_PATH = Path(r"D:\agy-plugins\rea\rea.cmd")


@dataclass
class GateResult:
    gate: str
    status: str  # "PASS", "FAIL", "SKIPPED"
    summary: str
    findings: List[Dict[str, Any]] = field(default_factory=list)
    details: Dict[str, Any] = field(default_factory=dict)


def _norm_rel(path: Path, root: Path) -> str:
    try:
        return path.resolve().relative_to(root.resolve()).as_posix()
    except ValueError:
        return path.as_posix()


def _sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def _match_tokens(text: str, tokens: Sequence[str]) -> List[str]:
    low = text.lower()
    return [tok for tok in tokens if tok in low]


def _match_forbidden_dep(text: str) -> List[str]:
    return _match_tokens(text, FORBIDDEN_DEP_TOKENS)


def _scan_cargo_toml_tokens(
    doc: Dict[str, Any],
    rel: str,
    tokens: Sequence[str],
    findings: List[Dict[str, Any]],
    kind_prefix: str = "forbidden",
    check_package_name: bool = True,
    check_workspace_members: bool = True,
) -> None:
    if check_package_name:
        pkg = doc.get("package")
        if isinstance(pkg, dict) and isinstance(pkg.get("name"), str):
            for tok in _match_tokens(pkg["name"], tokens):
                findings.append({"kind": f"{kind_prefix}_package_name", "path": rel, "name": pkg["name"], "token": tok})

    if check_workspace_members:
        ws = doc.get("workspace")
        if isinstance(ws, dict):
            for member in ws.get("members", []) if isinstance(ws.get("members"), list) else []:
                if isinstance(member, str):
                    for tok in _match_tokens(member, tokens):
                        findings.append({"kind": f"{kind_prefix}_workspace_member", "path": rel, "member": member, "token": tok})

    features = doc.get("features")
    if isinstance(features, dict):
        for fname, fvals in features.items():
            for tok in _match_tokens(fname, tokens):
                findings.append({"kind": f"{kind_prefix}_feature_name", "path": rel, "feature": fname, "token": tok})
            if isinstance(fvals, list):
                for fv in fvals:
                    if isinstance(fv, str):
                        for tok in _match_tokens(fv, tokens):
                            findings.append({"kind": f"{kind_prefix}_feature_target", "path": rel, "feature": fname, "value": fv, "token": tok})

    for section, dep_tbl in _iter_dep_tables(doc):
        for dep_key, dep_spec in dep_tbl.items():
            for tok in _match_tokens(dep_key, tokens):
                findings.append({"kind": f"{kind_prefix}_dependency", "path": rel, "section": section, "dep": dep_key, "token": tok})
            if isinstance(dep_spec, dict):
                pkg_rename = dep_spec.get("package")
                if isinstance(pkg_rename, str):
                    for tok in _match_tokens(pkg_rename, tokens):
                        findings.append({"kind": f"{kind_prefix}_dep_package", "path": rel, "section": section, "dep": dep_key, "package": pkg_rename, "token": tok})
                dep_path = dep_spec.get("path")
                if isinstance(dep_path, str):
                    for tok in _match_tokens(dep_path, tokens):
                        findings.append({"kind": f"{kind_prefix}_dep_path", "path": rel, "section": section, "dep": dep_key, "dep_path": dep_path, "token": tok})
                for feat in dep_spec.get("features", []) if isinstance(dep_spec.get("features"), list) else []:
                    if isinstance(feat, str):
                        for tok in _match_tokens(feat, tokens):
                            findings.append({"kind": f"{kind_prefix}_dep_feature", "path": rel, "section": section, "dep": dep_key, "feature": feat, "token": tok})


def _lock_dep_name(dep_spec: str) -> str:
    return dep_spec.split()[0].strip() if dep_spec.strip() else ""


def _bfs_reachable(adj: Dict[str, Set[str]], starts: Iterable[str]) -> Set[str]:
    visited: Set[str] = set()
    q: deque[str] = deque()
    for s in starts:
        if s in adj and s not in visited:
            visited.add(s)
            q.append(s)
    while q:
        cur = q.popleft()
        for nxt in adj.get(cur, ()):
            if nxt not in visited:
                visited.add(nxt)
                q.append(nxt)
    return visited


def _iter_dep_tables(doc: Dict[str, Any], prefix: str = "") -> Iterable[Tuple[str, Dict[str, Any]]]:
    for key in ("dependencies", "dev-dependencies", "build-dependencies"):
        tbl = doc.get(key)
        if isinstance(tbl, dict):
            yield f"{prefix}{key}", tbl
    target = doc.get("target")
    if isinstance(target, dict):
        for tname, tdoc in target.items():
            if isinstance(tdoc, dict):
                yield from _iter_dep_tables(tdoc, prefix=f"{prefix}target.{tname}.")
    ws = doc.get("workspace")
    if isinstance(ws, dict):
        wdeps = ws.get("dependencies")
        if isinstance(wdeps, dict):
            yield f"{prefix}workspace.dependencies", wdeps


def _collect_cargo_toml_files(repo: Path) -> List[Path]:
    files: List[Path] = []
    root_toml = repo / "Cargo.toml"
    if root_toml.is_file():
        files.append(root_toml)
    crates_dir = repo / "crates"
    if crates_dir.is_dir():
        for p in sorted(crates_dir.rglob("Cargo.toml")):
            if not any(part in EXCLUDED_DIRS for part in p.parts):
                files.append(p)
    return files


def audit_gate1_cargo(
    repo: Path,
    run_cargo_tree: bool = False,
    policy: str = DEFAULT_POLICY,
) -> GateResult:
    findings: List[Dict[str, Any]] = []
    toml_files = _collect_cargo_toml_files(repo)
    scanned_tomls = [_norm_rel(p, repo) for p in toml_files]

    if not toml_files:
        return GateResult(
            gate="gate1_cargo_lockfile",
            status="FAIL",
            summary="No Cargo.toml found in repository root or crates/",
            findings=[{"kind": "missing_cargo_toml", "path": "Cargo.toml"}],
        )

    is_v4 = policy == "v4-hybrid"
    present_pure_crates: List[str] = []
    has_server_crate = False
    root_ws_deps: Dict[str, Dict[str, Any]] = {}
    if is_v4:
        root_toml = repo / "Cargo.toml"
        if root_toml.is_file():
            try:
                root_doc = tomllib.loads(root_toml.read_text(encoding="utf-8-sig"))
                ws_tbl = root_doc.get("workspace")
                ws_deps_tbl = ws_tbl.get("dependencies") if isinstance(ws_tbl, dict) else None
                if isinstance(ws_deps_tbl, dict):
                    for ws_key, ws_spec in ws_deps_tbl.items():
                        ws_target = ws_key
                        ws_use_default = True
                        ws_feats: Set[str] = set()
                        if isinstance(ws_spec, dict):
                            if isinstance(ws_spec.get("package"), str):
                                ws_target = ws_spec["package"]
                            if "default-features" in ws_spec:
                                ws_use_default = bool(ws_spec["default-features"])
                            if isinstance(ws_spec.get("features"), list):
                                ws_feats = {str(f) for f in ws_spec["features"] if isinstance(f, str)}
                        root_ws_deps[ws_key] = {
                            "package": ws_target,
                            "use_default": ws_use_default,
                            "features": ws_feats,
                        }
            except Exception:
                # Parse errors are reported in the main Cargo.toml loop below.
                pass

    ws_non_opt_deps: Dict[str, Set[str]] = {}
    ws_opt_deps: Dict[str, Dict[str, Set[str]]] = {}  # crate -> {dep_key: {target_pkg_name}}
    ws_features: Dict[str, Dict[str, List[str]]] = {}  # crate -> {feat: [vals]}
    # crate -> dep_key -> {"targets": Set[str], "use_default": bool, "req_feats": Set[str], "is_opt": bool}
    ws_dep_edge_map: Dict[str, Dict[str, Dict[str, Any]]] = {}

    for toml_path in toml_files:
        rel = _norm_rel(toml_path, repo)
        try:
            doc = tomllib.loads(toml_path.read_text(encoding="utf-8-sig"))
        except Exception as exc:
            findings.append({"kind": "toml_parse_error", "path": rel, "error": str(exc)})
            continue

        pkg = doc.get("package")
        pkg_name = pkg.get("name") if isinstance(pkg, dict) and isinstance(pkg.get("name"), str) else None
        if pkg_name in V4_PURE_RUST_CRATES:
            present_pure_crates.append(pkg_name)
        if pkg_name == "opendst-server" or rel == "crates/opendst-server/Cargo.toml":
            has_server_crate = True

        if is_v4 and pkg_name:
            non_opt = ws_non_opt_deps.setdefault(pkg_name, set())
            opt_map = ws_opt_deps.setdefault(pkg_name, {})
            fmap = ws_features.setdefault(pkg_name, {})
            raw_feats = doc.get("features")
            if isinstance(raw_feats, dict):
                for fname, fvals in raw_feats.items():
                    if isinstance(fvals, list):
                        fmap[str(fname)] = [str(v) for v in fvals if isinstance(v, str)]
            agg_edges = ws_dep_edge_map.setdefault(pkg_name, {})
            for section, dep_tbl in _iter_dep_tables(doc):
                # workspace.dependencies is already resolved into root_ws_deps;
                # dev-dependencies are not linked into the runtime server binary.
                if section.endswith("workspace.dependencies") or section.endswith("dev-dependencies"):
                    continue
                for dep_key, dep_spec in dep_tbl.items():
                    target_pkg = dep_key
                    is_opt = False
                    use_default = True
                    req_feats: Set[str] = set()
                    if isinstance(dep_spec, dict):
                        if dep_spec.get("workspace") is True and dep_key in root_ws_deps:
                            ws_info = root_ws_deps[dep_key]
                            target_pkg = str(ws_info["package"])
                            use_default = bool(ws_info["use_default"]) or bool(dep_spec.get("default-features", False))
                            req_feats.update(ws_info["features"])
                        else:
                            if "default-features" in dep_spec:
                                use_default = bool(dep_spec["default-features"])
                        if isinstance(dep_spec.get("package"), str):
                            target_pkg = dep_spec["package"]
                        is_opt = bool(dep_spec.get("optional", False))
                        if isinstance(dep_spec.get("features"), list):
                            req_feats.update(str(f) for f in dep_spec["features"] if isinstance(f, str))
                    if not is_opt:
                        non_opt.add(target_pkg)
                    if dep_key not in agg_edges:
                        agg_edges[dep_key] = {
                            "targets": {target_pkg},
                            "use_default": use_default,
                            "req_feats": set(req_feats),
                            "is_opt": is_opt,
                        }
                    else:
                        entry = agg_edges[dep_key]
                        entry["targets"].add(target_pkg)
                        entry["use_default"] = bool(entry["use_default"]) or use_default
                        entry["req_feats"].update(req_feats)
                        entry["is_opt"] = bool(entry["is_opt"]) and is_opt
            # Rebuild optional map strictly from aggregated edges where ALL occurrences are optional.
            for dk, entry in agg_edges.items():
                if entry["is_opt"]:
                    opt_map[dk] = set(entry["targets"])

        if is_v4:
            # Disallow non-LuaJIT Lua bindings everywhere.
            _scan_cargo_toml_tokens(doc, rel, V4_DISALLOWED_LUA_DEP_TOKENS, findings, kind_prefix="forbidden")
            # Forbid ALL Lua deps outside the 5 allowed Cargo.toml locations.
            if rel not in V4_LUA_ALLOWED_TOMLS:
                _scan_cargo_toml_tokens(doc, rel, V4_ALLOWED_LUA_DEP_TOKENS, findings, kind_prefix="forbidden_lua_boundary")
            # Keep opendst-server strictly headless (no lewton/wgpu/winit/vorbis).
            if rel == "crates/opendst-server/Cargo.toml" or pkg_name == "opendst-server":
                _scan_cargo_toml_tokens(
                    doc,
                    rel,
                    V4_SERVER_FORBIDDEN_DEP_TOKENS + V4_SERVER_FORBIDDEN_FEATURE_TOKENS,
                    findings,
                    kind_prefix="forbidden_server",
                    check_package_name=False,
                    check_workspace_members=False,
                )
        else:
            _scan_cargo_toml_tokens(doc, rel, FORBIDDEN_DEP_TOKENS, findings, kind_prefix="forbidden")

    lock_path = repo / "Cargo.lock"
    lock_packages = 0
    lua_reachable_count = 0
    pruned_server_opt_edges: List[List[str]] = []
    if lock_path.is_file():
        try:
            lock_doc = tomllib.loads(lock_path.read_text(encoding="utf-8-sig"))
            pkgs = lock_doc.get("package", [])
            if isinstance(pkgs, list):
                lock_packages = len(pkgs)
                if is_v4:
                    pkg_adj: Dict[str, Set[str]] = {}
                    for p in pkgs:
                        if not isinstance(p, dict):
                            continue
                        name = str(p.get("name", ""))
                        deps = pkg_adj.setdefault(name, set())
                        for dep in p.get("dependencies", []) if isinstance(p.get("dependencies"), list) else []:
                            if isinstance(dep, str):
                                dname = _lock_dep_name(dep)
                                if dname:
                                    deps.add(dname)
                    lua_reachable = _bfs_reachable(pkg_adj, ("opendst-lua",))
                    lua_reachable_count = len(lua_reachable)

                    for p in pkgs:
                        if not isinstance(p, dict):
                            continue
                        name = str(p.get("name", ""))
                        ver = p.get("version", "")
                        for tok in _match_tokens(name, V4_DISALLOWED_LUA_DEP_TOKENS):
                            findings.append({"kind": "forbidden_lock_package", "path": "Cargo.lock", "package": name, "version": ver, "token": tok})
                        lua_name_hits = _match_tokens(name, V4_ALLOWED_LUA_DEP_TOKENS)
                        if lua_name_hits and name not in lua_reachable:
                            for tok in lua_name_hits:
                                findings.append({"kind": "unscoped_lock_lua_package", "path": "Cargo.lock", "package": name, "version": ver, "token": tok})
                        for dep in p.get("dependencies", []) if isinstance(p.get("dependencies"), list) else []:
                            if not isinstance(dep, str):
                                continue
                            dname = _lock_dep_name(dep)
                            for tok in _match_tokens(dname, V4_DISALLOWED_LUA_DEP_TOKENS):
                                findings.append({"kind": "forbidden_lock_dependency", "path": "Cargo.lock", "package": name, "dep": dep, "token": tok})
                            if name in V4_PURE_RUST_CRATES:
                                for tok in _match_tokens(dname, V4_ALLOWED_LUA_DEP_TOKENS):
                                    findings.append({"kind": "pure_rust_lock_lua_dep", "path": "Cargo.lock", "package": name, "dep": dep, "token": tok})
                            elif name == "opendst-server":
                                for tok in _match_tokens(dname, V4_SERVER_FORBIDDEN_DEP_TOKENS + V4_SERVER_FORBIDDEN_FEATURE_TOKENS):
                                    findings.append({"kind": "forbidden_server_lock_dep", "path": "Cargo.lock", "package": name, "dep": dep, "token": tok})
                            elif name not in V4_LUA_ALLOWED_LOCK_CONSUMERS and name not in lua_reachable:
                                for tok in _match_tokens(dname, V4_ALLOWED_LUA_DEP_TOKENS):
                                    findings.append({"kind": "unscoped_lock_lua_dep", "path": "Cargo.lock", "package": name, "dep": dep, "token": tok})

                    # Transitive guard for pure-Rust foundation crates inside Cargo.lock.
                    for pure_name in sorted(V4_PURE_RUST_CRATES):
                        if pure_name in pkg_adj:
                            reachable = _bfs_reachable(pkg_adj, (pure_name,))
                            for rpkg in sorted(reachable):
                                if rpkg == pure_name:
                                    continue
                                for tok in _match_tokens(rpkg, V4_ALLOWED_LUA_DEP_TOKENS):
                                    findings.append({"kind": "pure_rust_transitive_lock_lua", "path": "Cargo.lock", "package": pure_name, "dep": rpkg, "token": tok})

                    # Transitive guard for headless opendst-server inside Cargo.lock.
                    # Cargo.lock lists optional workspace deps unconditionally; prune only
                    # edges declared `optional = true` in ALL local Cargo.toml sections whose
                    # gating features are provably inactive even when ALL declared features
                    # on opendst-server are enabled.
                    if "opendst-server" in pkg_adj:
                        server_seed_feats: Set[str] = {"default"}
                        server_seed_feats.update(ws_features.get("opendst-server", {}).keys())
                        server_seed_feats.update(ws_opt_deps.get("opendst-server", {}).keys())
                        active_feats: Dict[str, Set[str]] = {"opendst-server": server_seed_feats}
                        active_opt_keys: Dict[str, Set[str]] = {}
                        changed = True
                        while changed:
                            changed = False
                            for cname in list(active_feats.keys()):
                                fmap = ws_features.get(cname, {})
                                cfeats = active_feats[cname]
                                agg_edges = ws_dep_edge_map.get(cname, {})
                                opt_keys = ws_opt_deps.get(cname, {})
                                # Expand declared features inside crate `cname`.
                                feat_q = deque(list(cfeats))
                                seen_q: Set[str] = set()
                                while feat_q:
                                    fn = feat_q.popleft()
                                    if fn in seen_q:
                                        continue
                                    seen_q.add(fn)
                                    # Implicit Cargo feature matching an optional dep name.
                                    if fn in opt_keys and fn not in active_opt_keys.setdefault(cname, set()):
                                        active_opt_keys[cname].add(fn)
                                        changed = True
                                    for val in fmap.get(fn, ()):
                                        if val.startswith("dep:"):
                                            dk = val[4:]
                                            if dk in opt_keys and dk not in active_opt_keys.setdefault(cname, set()):
                                                active_opt_keys[cname].add(dk)
                                                changed = True
                                        elif "/" in val:
                                            dep_part, sub_feat = val.split("/", 1)
                                            weak = dep_part.endswith("?")
                                            dk = dep_part[:-1] if weak else dep_part
                                            if dk in agg_edges:
                                                entry = agg_edges[dk]
                                                is_opt = bool(entry["is_opt"])
                                                if not weak and is_opt and dk not in active_opt_keys.setdefault(cname, set()):
                                                    active_opt_keys[cname].add(dk)
                                                    changed = True
                                                if not is_opt or dk in active_opt_keys.get(cname, ()):
                                                    for tp in entry["targets"]:
                                                        if tp in ws_features and sub_feat not in active_feats.setdefault(tp, set()):
                                                            active_feats[tp].add(sub_feat)
                                                            changed = True
                                        else:
                                            if val not in cfeats:
                                                cfeats.add(val)
                                                feat_q.append(val)
                                                changed = True
                                # Propagate active non-optional and activated optional dependency edges.
                                for dk, entry in agg_edges.items():
                                    if entry["is_opt"] and dk not in active_opt_keys.get(cname, ()):
                                        continue
                                    use_default = bool(entry["use_default"])
                                    req_feats = entry["req_feats"]
                                    for tp in entry["targets"]:
                                        if tp in ws_features:
                                            if tp not in active_feats:
                                                active_feats[tp] = set()
                                                changed = True
                                            tfeats = active_feats[tp]
                                            if use_default and "default" not in tfeats:
                                                tfeats.add("default")
                                                changed = True
                                            for rf in req_feats:
                                                if rf not in tfeats:
                                                    tfeats.add(rf)
                                                    changed = True

                        server_adj: Dict[str, Set[str]] = {}
                        for src_pkg, dsts in pkg_adj.items():
                            non_opt = ws_non_opt_deps.get(src_pkg, set())
                            opt_map = ws_opt_deps.get(src_pkg, {})
                            opt_targets: Set[str] = set()
                            for tset in opt_map.values():
                                opt_targets.update(tset)
                            act_keys = active_opt_keys.get(src_pkg, set())
                            act_opt_targets: Set[str] = set()
                            for k in act_keys:
                                if k in opt_map:
                                    act_opt_targets.update(opt_map[k])
                            kept: Set[str] = set()
                            for d in dsts:
                                if (
                                    src_pkg in ws_opt_deps
                                    and d in opt_targets
                                    and d not in non_opt
                                    and d not in act_opt_targets
                                ):
                                    pruned_server_opt_edges.append([src_pkg, d])
                                    continue
                                kept.add(d)
                            server_adj[src_pkg] = kept

                        server_reachable = _bfs_reachable(server_adj, ("opendst-server",))
                        for rpkg in sorted(server_reachable):
                            if rpkg == "opendst-server":
                                continue
                            for tok in _match_tokens(rpkg, V4_SERVER_FORBIDDEN_DEP_TOKENS + V4_SERVER_FORBIDDEN_FEATURE_TOKENS):
                                findings.append({"kind": "server_transitive_lock_forbidden_dep", "path": "Cargo.lock", "package": "opendst-server", "dep": rpkg, "token": tok})
                else:
                    for p in pkgs:
                        if not isinstance(p, dict):
                            continue
                        name = str(p.get("name", ""))
                        for tok in _match_forbidden_dep(name):
                            findings.append({"kind": "forbidden_lock_package", "path": "Cargo.lock", "package": name, "version": p.get("version", ""), "token": tok})
                        for dep in p.get("dependencies", []) if isinstance(p.get("dependencies"), list) else []:
                            if isinstance(dep, str):
                                for tok in _match_forbidden_dep(dep):
                                    findings.append({"kind": "forbidden_lock_dependency", "path": "Cargo.lock", "package": name, "dep": dep, "token": tok})
        except Exception as exc:
            findings.append({"kind": "lockfile_parse_error", "path": "Cargo.lock", "error": str(exc)})
    else:
        lock_packages = 0

    cargo_tree_info: Dict[str, Any] = {"executed": False}
    if run_cargo_tree:
        cargo_run = repo / "tools" / "cargo_run.ps1"
        base_cmd = (
            ["powershell", "-ExecutionPolicy", "Bypass", "-File", str(cargo_run)]
            if cargo_run.is_file()
            else ["cargo"]
        )
        checks: List[Tuple[str, List[str], Sequence[str]]] = []
        if is_v4:
            checks.append(("workspace", base_cmd + ["tree", "--workspace", "--all-features"], V4_DISALLOWED_LUA_DEP_TOKENS))
            for cname in sorted(set(present_pure_crates)):
                checks.append((cname, base_cmd + ["tree", "-p", cname, "--all-features"], V4_ALLOWED_LUA_DEP_TOKENS + V4_DISALLOWED_LUA_DEP_TOKENS))
            if has_server_crate:
                checks.append((
                    "opendst-server",
                    base_cmd + ["tree", "-p", "opendst-server", "--all-features"],
                    V4_SERVER_FORBIDDEN_DEP_TOKENS + V4_SERVER_FORBIDDEN_FEATURE_TOKENS + V4_DISALLOWED_LUA_DEP_TOKENS,
                ))
        else:
            checks.append(("workspace", base_cmd + ["tree", "--workspace", "--all-features"], FORBIDDEN_DEP_TOKENS))

        runs: List[Dict[str, Any]] = []
        for label, cmd, tokens in checks:
            try:
                proc = subprocess.run(cmd, cwd=str(repo), capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=180)
                runs.append({"label": label, "returncode": proc.returncode, "cmd": cmd})
                if proc.returncode != 0:
                    findings.append({"kind": "cargo_tree_failed", "target": label, "returncode": proc.returncode, "stderr": proc.stderr[-1000:]})
                else:
                    for line_no, line in enumerate(proc.stdout.splitlines(), 1):
                        for tok in _match_tokens(line, tokens):
                            findings.append({"kind": "forbidden_cargo_tree_entry", "target": label, "line": line_no, "text": line.strip(), "token": tok})
            except Exception as exc:
                runs.append({"label": label, "error": str(exc)})
                findings.append({"kind": "cargo_tree_error", "target": label, "error": str(exc)})
        cargo_tree_info = {"executed": True, "runs": runs}

    status = "PASS" if not findings else "FAIL"
    summary = (
        f"Clean [{policy}] ({len(scanned_tomls)} Cargo.toml, {lock_packages} Cargo.lock packages)"
        if status == "PASS"
        else f"{len(findings)} forbidden/error findings across Cargo metadata [{policy}]"
    )
    return GateResult(
        gate="gate1_cargo_lockfile",
        status=status,
        summary=summary,
        findings=findings,
        details={
            "policy": policy,
            "cargo_tomls": scanned_tomls,
            "lockfile_present": lock_path.is_file(),
            "lockfile_packages": lock_packages,
            "lua_reachable_packages": lua_reachable_count,
            "pruned_inactive_optional_server_edges": sorted(pruned_server_opt_edges),
            "cargo_tree": cargo_tree_info,
        },
    )


def audit_gate2_source_hygiene(repo: Path, policy: str = DEFAULT_POLICY) -> GateResult:
    targets: List[Path] = []
    crates_dir = repo / "crates"
    if policy == "v4-hybrid":
        tokens = V4_GATE2_FORBIDDEN_TOKENS
        for crate_name in V4_GATE2_CORE_CRATES:
            cdir = crates_dir / crate_name
            if cdir.is_dir():
                for p in sorted(cdir.rglob("*.rs")):
                    if not any(part in EXCLUDED_DIRS for part in p.parts):
                        targets.append(p)
    else:
        tokens = FORBIDDEN_SOURCE_TOKENS
        if crates_dir.is_dir():
            for p in sorted(crates_dir.rglob("*.rs")):
                if not any(part in EXCLUDED_DIRS for part in p.parts):
                    targets.append(p)
        root_build = repo / "build.rs"
        if root_build.is_file():
            targets.append(root_build)
        tools_dir = repo / "tools"
        if tools_dir.is_dir():
            cargo_run = tools_dir / "cargo_run.ps1"
            if cargo_run.is_file():
                targets.append(cargo_run)
            for p in sorted(tools_dir.glob("*.rs")):
                targets.append(p)

    findings: List[Dict[str, Any]] = []
    for path in targets:
        rel = _norm_rel(path, repo)
        try:
            text = path.read_text(encoding="utf-8", errors="replace")
        except OSError as exc:
            findings.append({"kind": "read_error", "path": rel, "error": str(exc)})
            continue
        for line_no, line in enumerate(text.splitlines(), 1):
            low = line.lower()
            for tok in tokens:
                if tok in low:
                    findings.append({
                        "kind": "forbidden_source_token",
                        "path": rel,
                        "line": line_no,
                        "token": tok,
                        "snippet": line.strip()[:160],
                    })

    status = "PASS" if not findings else "FAIL"
    summary = (
        f"Clean [{policy}] ({len(targets)} source/build files scanned)"
        if status == "PASS"
        else f"{len(findings)} forbidden runtime/build tokens found [{policy}]"
    )
    return GateResult(
        gate="gate2_source_hygiene",
        status=status,
        summary=summary,
        findings=findings,
        details={"policy": policy, "files_scanned": len(targets)},
    )


def _is_excluded_rel(rel_parts: Tuple[str, ...]) -> bool:
    if any(part in EXCLUDED_DIRS for part in rel_parts):
        return True
    for prefix in EXCLUDED_REL_PREFIXES:
        if len(rel_parts) >= len(prefix) and rel_parts[: len(prefix)] == prefix:
            return True
    return False


def _list_repo_files(repo: Path) -> List[Path]:
    """Walk ALL non-excluded files in repo (both tracked and untracked)."""
    files: List[Path] = []
    for root, dirs, names in os.walk(repo):
        rel_root = Path(root).resolve().relative_to(repo.resolve()).parts
        pruned: List[str] = []
        for d in sorted(dirs):
            if not _is_excluded_rel(rel_root + (d,)):
                pruned.append(d)
        dirs[:] = pruned
        root_p = Path(root)
        for name in sorted(names):
            p = root_p / name
            if p.is_file():
                files.append(p)
    return files


def audit_gate3_license_cleanroom(repo: Path, policy: str = DEFAULT_POLICY) -> GateResult:
    findings: List[Dict[str, Any]] = []
    toml_files = _collect_cargo_toml_files(repo)

    root_ws_license: Optional[str] = None
    root_toml = repo / "Cargo.toml"
    if root_toml.is_file():
        try:
            rdoc = tomllib.loads(root_toml.read_text(encoding="utf-8-sig"))
            ws = rdoc.get("workspace")
            if isinstance(ws, dict) and isinstance(ws.get("package"), dict):
                lic = ws["package"].get("license")
                if isinstance(lic, str):
                    root_ws_license = lic
        except Exception:
            pass

    for toml_path in toml_files:
        rel = _norm_rel(toml_path, repo)
        try:
            doc = tomllib.loads(toml_path.read_text(encoding="utf-8-sig"))
        except Exception as exc:
            findings.append({"kind": "toml_parse_error", "path": rel, "error": str(exc)})
            continue
        pkg = doc.get("package")
        if isinstance(pkg, dict):
            lic = pkg.get("license")
            if isinstance(lic, str):
                if lic != ALLOWED_LICENSE:
                    findings.append({"kind": "invalid_license", "path": rel, "license": lic, "expected": ALLOWED_LICENSE})
            elif isinstance(lic, dict) and lic.get("workspace") is True:
                if root_ws_license != ALLOWED_LICENSE:
                    findings.append({
                        "kind": "invalid_workspace_license",
                        "path": rel,
                        "workspace_license": root_ws_license,
                        "expected": ALLOWED_LICENSE,
                    })
            else:
                findings.append({"kind": "missing_license", "path": rel, "expected": ALLOWED_LICENSE})
        elif toml_path == root_toml:
            if root_ws_license != ALLOWED_LICENSE:
                findings.append({
                    "kind": "invalid_or_missing_workspace_license",
                    "path": rel,
                    "workspace_license": root_ws_license,
                    "expected": ALLOWED_LICENSE,
                })

    repo_files = _list_repo_files(repo)
    self_path = Path(__file__).resolve()
    text_scanned = 0
    for p in repo_files:
        rel = _norm_rel(p, repo)
        ext = p.suffix.lower()
        if policy == "v4-hybrid" and ext == ".lua":
            findings.append({"kind": "forbidden_lua_file", "path": rel, "ext": ext, "size": p.stat().st_size})
            continue
        if ext in FORBIDDEN_ASSET_EXTS:
            findings.append({"kind": "forbidden_asset_file", "path": rel, "ext": ext, "size": p.stat().st_size})
            continue
        if p.resolve() == self_path:
            continue
        try:
            if p.stat().st_size > 4 * 1024 * 1024:
                continue
            raw = p.read_bytes()
        except OSError:
            continue
        if b"\x00" in raw[:4096]:
            continue
        text = raw.decode("utf-8", errors="ignore")
        text_scanned += 1
        for line_no, line in enumerate(text.splitlines(), 1):
            for pat_name, pat in FORBIDDEN_LICENSE_PATTERNS:
                if pat.search(line):
                    findings.append({
                        "kind": "forbidden_mit_license_text",
                        "path": rel,
                        "line": line_no,
                        "pattern": pat_name,
                        "snippet": line.strip()[:160],
                    })

    status = "PASS" if not findings else "FAIL"
    summary = (
        f"Clean [{policy}] ({len(toml_files)} Cargo.toml verified, {text_scanned} text files scanned (tracked+untracked), 0 Klei assets)"
        if status == "PASS"
        else f"{len(findings)} license/clean-room violations found [{policy}]"
    )
    return GateResult(
        gate="gate3_license_cleanroom",
        status=status,
        summary=summary,
        findings=findings,
        details={
            "policy": policy,
            "cargo_tomls_checked": len(toml_files),
            "workspace_license": root_ws_license,
            "files_text_scanned": text_scanned,
            "repo_files_scanned": len(repo_files),
        },
    )


def _read_cstr(data: bytes, offset: int) -> str:
    if offset < 0 or offset >= len(data):
        return ""
    end = data.find(b"\x00", offset)
    if end == -1:
        end = min(len(data), offset + 512)
    return data[offset:end].decode("ascii", errors="replace")


def parse_pe_imports(path: Path) -> Dict[str, Any]:
    data = path.read_bytes()
    if len(data) < 64 or data[:2] != b"MZ":
        raise ValueError("Not a valid PE file (missing MZ header)")
    e_lfanew = struct.unpack_from("<I", data, 0x3C)[0]
    if e_lfanew + 24 > len(data) or data[e_lfanew : e_lfanew + 4] != b"PE\x00\x00":
        raise ValueError("Invalid PE signature")

    coff_off = e_lfanew + 4
    machine, num_sections, _ts, _sym_ptr, _num_syms, opt_size, _chars = struct.unpack_from("<HHIIIHH", data, coff_off)
    opt_off = coff_off + 20
    if opt_off + opt_size > len(data) or opt_size < 2:
        raise ValueError("Truncated PE optional header")
    magic = struct.unpack_from("<H", data, opt_off)[0]
    if magic == 0x20B:
        pe_kind = "PE32+"
        dd_off = opt_off + 112
        num_rva_off = opt_off + 108
    elif magic == 0x10B:
        pe_kind = "PE32"
        dd_off = opt_off + 96
        num_rva_off = opt_off + 92
    else:
        raise ValueError(f"Unsupported PE optional header magic: {hex(magic)}")

    num_rva = struct.unpack_from("<I", data, num_rva_off)[0] if num_rva_off + 4 <= opt_off + opt_size else 0
    sections_off = opt_off + opt_size
    sections: List[Tuple[int, int, int, int]] = []
    for i in range(num_sections):
        so = sections_off + i * 40
        if so + 40 > len(data):
            break
        vsize, vaddr, raw_size, raw_ptr = struct.unpack_from("<IIII", data, so + 8)
        sections.append((vaddr, max(vsize, raw_size), raw_ptr, raw_size))

    def rva_to_off(rva: int) -> Optional[int]:
        if rva == 0:
            return None
        for vaddr, span, raw_ptr, raw_size in sections:
            if vaddr <= rva < vaddr + span:
                delta = rva - vaddr
                if delta < raw_size and raw_ptr + delta < len(data):
                    return raw_ptr + delta
        if rva < len(data):
            return rva
        return None

    imports: List[str] = []
    if num_rva > 1 and dd_off + 16 <= opt_off + opt_size:
        imp_rva, imp_size = struct.unpack_from("<II", data, dd_off + 8)
        if imp_rva and imp_size:
            imp_off = rva_to_off(imp_rva)
            if imp_off is not None:
                idx = 0
                while imp_off + (idx + 1) * 20 <= len(data) and idx < 4096:
                    orig_ft, _ts, _fwd, name_rva, ft = struct.unpack_from("<IIIII", data, imp_off + idx * 20)
                    if orig_ft == 0 and name_rva == 0 and ft == 0:
                        break
                    name_off = rva_to_off(name_rva)
                    if name_off is not None:
                        dll = _read_cstr(data, name_off)
                        if dll:
                            imports.append(dll)
                    idx += 1

    delay_imports: List[str] = []
    if num_rva > 13 and dd_off + 14 * 8 <= opt_off + opt_size:
        d_rva, d_size = struct.unpack_from("<II", data, dd_off + 13 * 8)
        if d_rva and d_size:
            d_off = rva_to_off(d_rva)
            if d_off is not None:
                idx = 0
                while d_off + (idx + 1) * 32 <= len(data) and idx < 4096:
                    attrs, dll_name_rva = struct.unpack_from("<II", data, d_off + idx * 32)
                    if attrs == 0 and dll_name_rva == 0:
                        break
                    name_off = rva_to_off(dll_name_rva)
                    if name_off is not None:
                        dll = _read_cstr(data, name_off)
                        if dll:
                            delay_imports.append(dll)
                    idx += 1

    return {
        "format": pe_kind,
        "machine": hex(machine),
        "imports": imports,
        "delay_imports": delay_imports,
        "size_bytes": len(data),
        "sha256": hashlib.sha256(data).hexdigest(),
    }


def parse_elf64(path: Path) -> Dict[str, Any]:
    data = path.read_bytes()
    if len(data) < 64 or data[:4] != b"\x7fELF":
        raise ValueError("Not a valid ELF binary (missing ELF magic)")
    ei_class = data[4]
    ei_data = data[5]
    if ei_class != 2:
        raise ValueError(f"Expected ELF64 (EI_CLASS=2), got {ei_class}")
    endian = "<" if ei_data == 1 else ">" if ei_data == 2 else None
    if endian is None:
        raise ValueError(f"Invalid ELF endianness byte: {ei_data}")

    e_type, e_machine, _e_version, e_entry, e_phoff, _e_shoff, _e_flags, _e_ehsize, e_phentsize, e_phnum = struct.unpack_from(
        f"{endian}HHIQQQIHHH", data, 16
    )

    loads: List[Tuple[int, int, int, int]] = []
    interp: Optional[str] = None
    dyn_range: Optional[Tuple[int, int]] = None

    for i in range(e_phnum):
        po = e_phoff + i * e_phentsize
        if po + 56 > len(data):
            raise ValueError(f"Truncated ELF64 program header at index {i}")
        p_type, _p_flags, p_offset, p_vaddr, _p_paddr, p_filesz, p_memsz, _p_align = struct.unpack_from(
            f"{endian}IIQQQQQQ", data, po
        )
        if p_type == ELF_PT_LOAD:
            loads.append((p_vaddr, p_memsz, p_offset, p_filesz))
        elif p_type == ELF_PT_INTERP:
            raw = data[p_offset : p_offset + p_filesz]
            interp = raw.split(b"\x00", 1)[0].decode("ascii", errors="replace")
        elif p_type == ELF_PT_DYNAMIC:
            dyn_range = (p_offset, p_filesz)

    def vaddr_to_off(va: int) -> Optional[int]:
        for p_vaddr, p_memsz, p_offset, p_filesz in loads:
            if p_vaddr <= va < p_vaddr + max(p_memsz, p_filesz):
                delta = va - p_vaddr
                if delta < p_filesz and p_offset + delta < len(data):
                    return p_offset + delta
        if 0 <= va < len(data):
            return va
        return None

    needed_offsets: List[int] = []
    strtab_va: Optional[int] = None
    if dyn_range is not None:
        d_off, d_sz = dyn_range
        if d_off + d_sz > len(data):
            raise ValueError("Truncated PT_DYNAMIC segment")
        pos = d_off
        while pos + 16 <= d_off + d_sz:
            d_tag, d_val = struct.unpack_from(f"{endian}qQ", data, pos)
            pos += 16
            if d_tag == ELF_DT_NULL:
                break
            elif d_tag == ELF_DT_NEEDED:
                needed_offsets.append(d_val)
            elif d_tag == ELF_DT_STRTAB:
                strtab_va = d_val

    dt_needed: List[str] = []
    if needed_offsets and strtab_va is not None:
        strtab_off = vaddr_to_off(strtab_va)
        if strtab_off is None:
            raise ValueError(f"Could not map DT_STRTAB vaddr {hex(strtab_va)} to file offset")
        for name_idx in needed_offsets:
            dt_needed.append(_read_cstr(data, strtab_off + name_idx))

    return {
        "format": "ELF64",
        "e_type": e_type,
        "e_machine": e_machine,
        "is_x86_64": e_machine == ELF_EM_X86_64,
        "entry": hex(e_entry),
        "pt_interp": interp,
        "has_pt_dynamic": dyn_range is not None,
        "dt_needed": dt_needed,
        "is_static_musl": interp is None and len(dt_needed) == 0,
        "size_bytes": len(data),
        "sha256": hashlib.sha256(data).hexdigest(),
    }


def _optional_rea_check(bin_path: Path) -> Dict[str, Any]:
    if not REA_CMD_PATH.is_file():
        return {"available": False}
    try:
        proc = subprocess.run(
            [str(REA_CMD_PATH), "inspect", str(bin_path)],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=30,
        )
        return {
            "available": True,
            "returncode": proc.returncode,
            "stdout_head": proc.stdout[:300].strip(),
            "stderr_head": proc.stderr[:300].strip(),
        }
    except Exception as exc:
        return {"available": True, "error": str(exc)}


def audit_gate4_binaries(
    linux_bin: Optional[Path] = None,
    linux_bins: Sequence[Path] = (),
    win_bins: Sequence[Path] = (),
    use_rea: bool = False,
    allow_dynamic_linux: bool = False,
    policy: str = DEFAULT_POLICY,
) -> GateResult:
    all_linux: List[Path] = []
    if linux_bin is not None:
        all_linux.append(linux_bin)
    for lb in linux_bins:
        if lb not in all_linux:
            all_linux.append(lb)

    if not all_linux and not win_bins:
        return GateResult(
            gate="gate4_binary_imports",
            status="SKIPPED",
            summary="No binaries supplied (--linux-bin/--linux-bins / --win-bins)",
        )

    findings: List[Dict[str, Any]] = []
    details: Dict[str, Any] = {"windows": {}, "linux": {}}

    for wb in win_bins:
        key = str(wb)
        if not wb.is_file():
            findings.append({"kind": "missing_binary", "target": "windows", "path": key})
            continue
        try:
            info = parse_pe_imports(wb)
            if use_rea:
                info["rea"] = _optional_rea_check(wb)
            details["windows"][key] = info
            for dll in info["imports"] + info["delay_imports"]:
                if FORBIDDEN_LUA_BIN_RE.search(dll):
                    findings.append({"kind": "forbidden_pe_import", "path": key, "dll": dll})
        except Exception as exc:
            findings.append({"kind": "pe_parse_error", "path": key, "error": str(exc)})

    for lb in all_linux:
        key = str(lb)
        if not lb.is_file():
            findings.append({"kind": "missing_binary", "target": "linux", "path": key})
            continue
        try:
            info = parse_elf64(lb)
            if use_rea:
                info["rea"] = _optional_rea_check(lb)
            details["linux"][key] = info
            if not info["is_x86_64"]:
                findings.append({"kind": "invalid_elf_arch", "path": key, "e_machine": info["e_machine"]})
            if not allow_dynamic_linux and not info["is_static_musl"]:
                findings.append({
                    "kind": "non_static_linux_elf",
                    "path": key,
                    "pt_interp": info["pt_interp"],
                    "dt_needed": info["dt_needed"],
                })
            for lib in info["dt_needed"]:
                if FORBIDDEN_LUA_BIN_RE.search(lib):
                    findings.append({"kind": "forbidden_elf_lua_lib", "path": key, "lib": lib})
                if FORBIDDEN_LINUX_GUI_RE.search(lib):
                    findings.append({"kind": "forbidden_elf_gui_lib", "path": key, "lib": lib})
        except Exception as exc:
            findings.append({"kind": "elf_parse_error", "path": key, "error": str(exc)})

    status = "PASS" if not findings else "FAIL"
    summary = (
        f"Clean ({len(win_bins)} Windows PE, {len(all_linux)} Linux ELF audited)"
        if status == "PASS"
        else f"{len(findings)} binary import/format violations found"
    )
    return GateResult(
        gate="gate4_binary_imports",
        status=status,
        summary=summary,
        findings=findings,
        details=details,
    )


def audit_gate5_boot_smoke(
    win_server: Optional[Path] = None,
    ticks: int = 5,
    policy: str = DEFAULT_POLICY,
) -> GateResult:
    if win_server is None:
        return GateResult(
            gate="gate5_headless_boot_smoke",
            status="SKIPPED",
            summary="No server binary supplied (--win-server)",
        )
    if not win_server.is_file():
        return GateResult(
            gate="gate5_headless_boot_smoke",
            status="FAIL",
            summary=f"Server binary not found: {win_server}",
            findings=[{"kind": "missing_server_bin", "path": str(win_server)}],
        )

    cmd = [str(win_server), "--check-boot", "--ticks", str(ticks)]
    findings: List[Dict[str, Any]] = []
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=30)
    except Exception as exc:
        return GateResult(
            gate="gate5_headless_boot_smoke",
            status="FAIL",
            summary=f"Failed to execute server smoke: {exc}",
            findings=[{"kind": "exec_error", "error": str(exc)}],
        )

    if proc.returncode != 0:
        findings.append({"kind": "nonzero_exit", "returncode": proc.returncode, "stderr": proc.stderr[-1000:]})

    parsed_json: Optional[Dict[str, Any]] = None
    try:
        obj = json.loads(proc.stdout.strip())
        if isinstance(obj, dict):
            parsed_json = obj
    except Exception:
        for line in reversed(proc.stdout.splitlines()):
            line = line.strip()
            if line.startswith("{") and line.endswith("}"):
                try:
                    obj = json.loads(line)
                    if isinstance(obj, dict):
                        parsed_json = obj
                        break
                except Exception:
                    pass
    if parsed_json is None:
        findings.append({"kind": "invalid_boot_json", "stdout_tail": proc.stdout[-500:]})
    else:
        if parsed_json.get("runtime") != "native-rust-v0.4":
            findings.append({
                "kind": "unexpected_runtime",
                "expected": "native-rust-v0.4",
                "observed": parsed_json.get("runtime"),
            })
        if parsed_json.get("ticks_executed") != ticks:
            findings.append({
                "kind": "unexpected_ticks_executed",
                "expected": ticks,
                "observed": parsed_json.get("ticks_executed"),
            })
        shard_count = parsed_json.get("shard_count")
        if not isinstance(shard_count, int) or shard_count < 2:
            findings.append({
                "kind": "insufficient_shard_count",
                "expected_min": 2,
                "observed": shard_count,
            })
        shards = parsed_json.get("shards")
        if not isinstance(shards, list) or len(shards) < 2:
            findings.append({"kind": "missing_shards_array", "observed_len": len(shards) if isinstance(shards, list) else None})
        else:
            if isinstance(shard_count, int) and len(shards) != shard_count:
                findings.append({"kind": "shard_count_mismatch", "shard_count": shard_count, "shards_len": len(shards)})
            for idx, sh in enumerate(shards):
                digest = sh.get("digest") if isinstance(sh, dict) else None
                if not isinstance(digest, str) or not digest.strip():
                    findings.append({"kind": "empty_shard_digest", "shard_index": idx, "observed": digest})

    for tok in ("lua", "workshop"):
        if re.search(rf"\b{tok}\b", proc.stderr, re.IGNORECASE):
            findings.append({"kind": "stderr_forbidden_warning", "token": tok, "stderr": proc.stderr[-500:]})

    status = "PASS" if not findings else "FAIL"
    return GateResult(
        gate="gate5_headless_boot_smoke",
        status=status,
        summary="Boot smoke passed with clean JSON and stderr" if status == "PASS" else f"{len(findings)} boot smoke issues",
        findings=findings,
        details={"policy": policy, "cmd": cmd, "returncode": proc.returncode, "boot_json": parsed_json, "stderr": proc.stderr[:500]},
    )


def render_markdown(report: Dict[str, Any]) -> str:
    policy = report.get("policy", DEFAULT_POLICY)
    lines = [
        f"# OpenDST Isolation Audit ({policy})",
        "",
        f"- **Overall**: `{report['overall']}`",
        f"- **Policy**: `{policy}`",
        f"- **Repo**: `{report['repo']}`",
        f"- **Timestamp (UTC)**: `{report['timestamp_utc']}`",
        "",
        "| Gate | Status | Summary |",
        "|---|---|---|",
    ]
    for g in report["gates"]:
        lines.append(f"| `{g['gate']}` | **{g['status']}** | {g['summary']} |")
    any_findings = [g for g in report["gates"] if g["findings"]]
    if any_findings:
        lines.extend(["", "## Findings", ""])
        for g in any_findings:
            lines.append(f"### `{g['gate']}`")
            for f in g["findings"][:50]:
                lines.append(f"- `{json.dumps(f, ensure_ascii=False)}`")
            if len(g["findings"]) > 50:
                lines.append(f"- ... ({len(g['findings']) - 50} more findings in JSON output)")
            lines.append("")
    return "\n".join(lines) + "\n"


def _build_synthetic_elf64(dt_needed: Sequence[str], pt_interp: Optional[str] = None, e_machine: int = ELF_EM_X86_64) -> bytes:
    """Build a minimal valid ELF64 binary with optional PT_INTERP and DT_NEEDED entries."""
    ph_entries: List[Tuple[int, int, int, int, int, int, int, int]] = []
    header_size = 64
    ph_size = 56
    num_ph = 1 + (1 if pt_interp else 0) + (1 if dt_needed else 0)
    cursor = header_size + ph_size * num_ph

    interp_bytes = (pt_interp.encode("ascii") + b"\x00") if pt_interp else b""
    interp_off = cursor
    cursor += len(interp_bytes)

    strtab = b"\x00"
    needed_offs: List[int] = []
    for lib in dt_needed:
        needed_offs.append(len(strtab))
        strtab += lib.encode("ascii") + b"\x00"

    dyn_entries: List[Tuple[int, int]] = []
    strtab_off = cursor
    strtab_va = 0x400000 + strtab_off
    cursor += len(strtab)
    if cursor % 8:
        pad = 8 - (cursor % 8)
    else:
        pad = 0
    cursor += pad

    if dt_needed:
        for off in needed_offs:
            dyn_entries.append((ELF_DT_NEEDED, off))
        dyn_entries.append((ELF_DT_STRTAB, strtab_va))
        dyn_entries.append((ELF_DT_NULL, 0))
    dyn_bytes = b"".join(struct.pack("<qQ", t, v) for t, v in dyn_entries)
    dyn_off = cursor
    total_size = cursor + len(dyn_bytes)

    ph_entries.append((ELF_PT_LOAD, 5, 0, 0x400000, 0x400000, total_size, total_size, 0x1000))
    if pt_interp:
        ph_entries.append((ELF_PT_INTERP, 4, interp_off, 0x400000 + interp_off, 0x400000 + interp_off, len(interp_bytes), len(interp_bytes), 1))
    if dt_needed:
        ph_entries.append((ELF_PT_DYNAMIC, 6, dyn_off, 0x400000 + dyn_off, 0x400000 + dyn_off, len(dyn_bytes), len(dyn_bytes), 8))

    ehdr = struct.pack(
        "<16sHHIQQQIHHHHHH",
        b"\x7fELF\x02\x01\x01" + b"\x00" * 9,
        2,  # ET_EXEC
        e_machine,
        1,
        0x400000,
        header_size,
        0,
        0,
        header_size,
        ph_size,
        len(ph_entries),
        0,
        0,
        0,
    )
    phdrs = b"".join(struct.pack("<IIQQQQQQ", *e) for e in ph_entries)
    buf = ehdr + phdrs + interp_bytes + strtab + (b"\x00" * pad) + dyn_bytes
    assert len(buf) == total_size
    return buf


def _build_synthetic_pe32plus(dlls: Sequence[str]) -> bytes:
    """Build a minimal valid PE32+ file with an import directory listing `dlls`."""
    dos = bytearray(0x80)
    dos[:2] = b"MZ"
    struct.pack_into("<I", dos, 0x3C, 0x80)

    pe_sig = b"PE\x00\x00"
    opt_size = 240
    coff = struct.pack("<HHIIIHH", 0x8664, 1, 0, 0, 0, opt_size, 0x0022)
    opt = bytearray(opt_size)
    struct.pack_into("<H", opt, 0, 0x20B)  # PE32+
    struct.pack_into("<I", opt, 108, 16)  # NumberOfRvaAndSizes

    sec_rva = 0x1000
    sec_raw = 0x200
    # Build import descriptors + DLL names
    desc_table_size = (len(dlls) + 1) * 20
    name_cursor = sec_rva + desc_table_size
    descs = bytearray()
    names = bytearray()
    for dll in dlls:
        descs += struct.pack("<IIIII", 0, 0, 0, name_cursor, 0)
        enc = dll.encode("ascii") + b"\x00"
        names += enc
        name_cursor += len(enc)
    descs += b"\x00" * 20
    rdata = bytes(descs + names)

    struct.pack_into("<II", opt, 112 + 8, sec_rva, desc_table_size)
    sec_hdr = struct.pack("<8sIIIIIIHHI", b".rdata\x00\x00", len(rdata), sec_rva, len(rdata), sec_raw, 0, 0, 0, 0, 0x40000040)

    head = bytes(dos) + pe_sig + coff + bytes(opt) + sec_hdr
    assert len(head) <= sec_raw
    return head + b"\x00" * (sec_raw - len(head)) + rdata


def _write_clean_fixture(root: Path) -> None:
    (root / "crates" / "opendst-world" / "src").mkdir(parents=True)
    (root / "tools").mkdir(parents=True)
    (root / "Cargo.toml").write_text(
        '[workspace]\nmembers = ["crates/opendst-world"]\nresolver = "2"\n\n'
        f'[workspace.package]\nversion = "0.4.0"\nlicense = "{ALLOWED_LICENSE}"\n',
        encoding="utf-8",
    )
    (root / "crates" / "opendst-world" / "Cargo.toml").write_text(
        '[package]\nname = "opendst-world"\nversion = "0.4.0"\nlicense.workspace = true\n',
        encoding="utf-8",
    )
    (root / "crates" / "opendst-world" / "src" / "lib.rs").write_text(
        "pub fn tick(n: u64) -> u64 { n + 1 }\n",
        encoding="utf-8",
    )
    (root / "Cargo.lock").write_text(
        'version = 3\n\n[[package]]\nname = "opendst-world"\nversion = "0.4.0"\n',
        encoding="utf-8",
    )
    (root / "tools" / "cargo_run.ps1").write_text(
        'Write-Output "native build"\n',
        encoding="utf-8",
    )
    (root / "README.md").write_text("# Clean Native Fixture\n", encoding="utf-8")


def _write_clean_hybrid_fixture(root: Path) -> None:
    for crate in ("opendst-world", "opendst-vfs", "opendst-lua", "opendst-server"):
        (root / "crates" / crate / "src").mkdir(parents=True)
    (root / "tools").mkdir(parents=True)
    (root / "Cargo.toml").write_text(
        '[workspace]\nmembers = ["crates/opendst-world", "crates/opendst-vfs", "crates/opendst-lua", "crates/opendst-server"]\nresolver = "2"\n\n'
        f'[workspace.package]\nversion = "0.4.0"\nlicense = "{ALLOWED_LICENSE}"\n\n'
        '[workspace.dependencies]\nmlua = { version = "0.10", features = ["luajit", "vendored"] }\n',
        encoding="utf-8",
    )
    (root / "crates" / "opendst-world" / "Cargo.toml").write_text(
        '[package]\nname = "opendst-world"\nversion = "0.4.0"\nlicense.workspace = true\n',
        encoding="utf-8",
    )
    (root / "crates" / "opendst-world" / "src" / "lib.rs").write_text(
        "pub fn tick(n: u64) -> u64 { n + 1 }\n",
        encoding="utf-8",
    )
    (root / "crates" / "opendst-vfs" / "Cargo.toml").write_text(
        '[package]\nname = "opendst-vfs"\nversion = "0.4.0"\nlicense.workspace = true\n',
        encoding="utf-8",
    )
    (root / "crates" / "opendst-vfs" / "src" / "lib.rs").write_text(
        "pub fn mount_scripts_zip() {}\n",
        encoding="utf-8",
    )
    (root / "crates" / "opendst-lua" / "Cargo.toml").write_text(
        '[package]\nname = "opendst-lua"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
        '[dependencies]\nmlua = { workspace = true, features = ["luajit"] }\n',
        encoding="utf-8",
    )
    (root / "crates" / "opendst-lua" / "src" / "lib.rs").write_text(
        "pub fn boot() { /* mlua luajit bridge */ }\n",
        encoding="utf-8",
    )
    (root / "crates" / "opendst-server" / "Cargo.toml").write_text(
        '[package]\nname = "opendst-server"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
        '[dependencies]\nopendst-world = { path = "../opendst-world" }\n'
        'opendst-vfs = { path = "../opendst-vfs" }\n'
        'opendst-lua = { path = "../opendst-lua" }\n',
        encoding="utf-8",
    )
    (root / "crates" / "opendst-server" / "src" / "main.rs").write_text(
        "fn main() {}\n",
        encoding="utf-8",
    )
    (root / "Cargo.lock").write_text(
        'version = 3\n\n'
        '[[package]]\nname = "opendst-world"\nversion = "0.4.0"\n\n'
        '[[package]]\nname = "opendst-vfs"\nversion = "0.4.0"\n\n'
        '[[package]]\nname = "luajit-src"\nversion = "210.5.0"\n\n'
        '[[package]]\nname = "mlua-sys"\nversion = "0.6.0"\ndependencies = ["luajit-src"]\n\n'
        '[[package]]\nname = "mlua"\nversion = "0.10.0"\ndependencies = ["mlua-sys"]\n\n'
        '[[package]]\nname = "opendst-lua"\nversion = "0.4.0"\ndependencies = ["mlua"]\n\n'
        '[[package]]\nname = "opendst-server"\nversion = "0.4.0"\ndependencies = ["opendst-world", "opendst-vfs", "opendst-lua"]\n',
        encoding="utf-8",
    )
    (root / "tools" / "cargo_run.ps1").write_text('Write-Output "hybrid build"\n', encoding="utf-8")
    (root / "README.md").write_text("# Clean Hybrid Fixture\n", encoding="utf-8")


def run_self_test() -> int:
    print("[self-test] Running n0_isolation_audit.py regression suite (v04-pure-rust + v4-hybrid)...")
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

    with tempfile.TemporaryDirectory(prefix="n0_audit_test_") as td:
        base = Path(td)

        # ---- v04-pure-rust suite (must stay 100% intact) ----
        clean = base / "clean"
        _write_clean_fixture(clean)
        clean_elf = base / "clean_server.elf"
        clean_elf.write_bytes(_build_synthetic_elf64([], pt_interp=None))
        clean_pe = base / "clean_server.exe"
        clean_pe.write_bytes(_build_synthetic_pe32plus(["KERNEL32.dll", "WS2_32.dll"]))
        g1 = audit_gate1_cargo(clean, policy="v04-pure-rust")
        g2 = audit_gate2_source_hygiene(clean, policy="v04-pure-rust")
        g3 = audit_gate3_license_cleanroom(clean, policy="v04-pure-rust")
        g4 = audit_gate4_binaries(linux_bin=clean_elf, win_bins=[clean_pe], policy="v04-pure-rust")
        check("v04_clean_gate1_pass", g1.status == "PASS", g1.summary)
        check("v04_clean_gate2_pass", g2.status == "PASS", g2.summary)
        check("v04_clean_gate3_pass", g3.status == "PASS", g3.summary)
        check("v04_clean_gate4_pass", g4.status == "PASS", g4.summary)

        neg_a = base / "neg_mlua_lock"
        _write_clean_fixture(neg_a)
        (neg_a / "Cargo.lock").write_text(
            'version = 3\n\n[[package]]\nname = "mlua"\nversion = "0.9.9"\n',
            encoding="utf-8",
        )
        r = audit_gate1_cargo(neg_a, policy="v04-pure-rust")
        check("v04_neg_a_mlua_in_lock_fails", r.status == "FAIL" and any(f.get("token") == "mlua" for f in r.findings), r.summary)

        neg_b = base / "neg_dirty_hook"
        _write_clean_fixture(neg_b)
        (neg_b / "crates" / "opendst-world" / "src" / "lib.rs").write_text(
            "pub struct DirtyHookTracker;\n",
            encoding="utf-8",
        )
        r = audit_gate2_source_hygiene(neg_b, policy="v04-pure-rust")
        check("v04_neg_b_dirty_hook_fails", r.status == "FAIL" and any(f.get("token") == "dirtyhooktracker" for f in r.findings), r.summary)

        neg_b2 = base / "neg_modinfo_lower"
        _write_clean_fixture(neg_b2)
        (neg_b2 / "crates" / "opendst-world" / "src" / "lib.rs").write_text(
            'pub const FILE: &str = "modinfo.lua";\n',
            encoding="utf-8",
        )
        r = audit_gate2_source_hygiene(neg_b2, policy="v04-pure-rust")
        check("v04_neg_b2_modinfo_case_insensitive_fails", r.status == "FAIL" and any(f.get("token") == "modinfo" for f in r.findings), r.summary)

        neg_a2 = base / "neg_lua54_lock"
        _write_clean_fixture(neg_a2)
        (neg_a2 / "Cargo.lock").write_text(
            'version = 3\n\n[[package]]\nname = "lua54-sys"\nversion = "0.1.0"\n',
            encoding="utf-8",
        )
        r = audit_gate1_cargo(neg_a2, policy="v04-pure-rust")
        check("v04_neg_a2_lua54_in_lock_fails", r.status == "FAIL" and any(f.get("token") == "lua54" for f in r.findings), r.summary)

        neg_c = base / "neg_mit"
        _write_clean_fixture(neg_c)
        (neg_c / "README.md").write_text(
            "This file uses the " + "MIT" + " " + "License" + ".\n" + "Permission is hereby granted, " + "free of charge.\n",
            encoding="utf-8",
        )
        r = audit_gate3_license_cleanroom(neg_c, policy="v04-pure-rust")
        check("v04_neg_c_mit_text_fails", r.status == "FAIL" and any(f.get("kind") == "forbidden_mit_license_text" for f in r.findings), r.summary)

        neg_c2 = base / "neg_mit_untracked"
        _write_clean_fixture(neg_c2)
        subprocess.run(["git", "init", "-q"], cwd=str(neg_c2), check=False)
        subprocess.run(["git", "add", "Cargo.toml", "Cargo.lock", "README.md"], cwd=str(neg_c2), check=False)
        (neg_c2 / "crates" / "opendst-world" / "src" / "untracked.rs").write_text(
            "// " + "MIT" + " " + "License\n",
            encoding="utf-8",
        )
        r = audit_gate3_license_cleanroom(neg_c2, policy="v04-pure-rust")
        check(
            "v04_neg_c2_untracked_mit_fails",
            r.status == "FAIL" and any(f.get("kind") == "forbidden_mit_license_text" and f.get("path", "").endswith("untracked.rs") for f in r.findings),
            r.summary,
        )

        neg_d = base / "neg_tex"
        _write_clean_fixture(neg_d)
        (neg_d / "assets").mkdir()
        (neg_d / "assets" / "wilson.tex").write_bytes(b"KTEXfake")
        r = audit_gate3_license_cleanroom(neg_d, policy="v04-pure-rust")
        check("v04_neg_d_tex_asset_fails", r.status == "FAIL" and any(f.get("kind") == "forbidden_asset_file" for f in r.findings), r.summary)

        bad_elf_lua = base / "bad_lua.elf"
        bad_elf_lua.write_bytes(_build_synthetic_elf64(["libc.so.6", "liblua5.1.so"], pt_interp="/lib64/ld-linux-x86-64.so.2"))
        r = audit_gate4_binaries(linux_bin=bad_elf_lua, policy="v04-pure-rust")
        check("v04_neg_e_elf_liblua_fails", r.status == "FAIL" and any(f.get("kind") == "forbidden_elf_lua_lib" for f in r.findings), r.summary)

        bad_elf_gpu = base / "bad_gpu.elf"
        bad_elf_gpu.write_bytes(_build_synthetic_elf64(["libc.so.6", "libvulkan.so.1"], pt_interp="/lib64/ld-linux-x86-64.so.2"))
        r = audit_gate4_binaries(linux_bin=bad_elf_gpu, policy="v04-pure-rust")
        check("v04_neg_f_elf_vulkan_fails", r.status == "FAIL" and any(f.get("kind") == "forbidden_elf_gui_lib" for f in r.findings), r.summary)

        dyn_clean_elf = base / "dyn_clean.elf"
        dyn_clean_elf.write_bytes(_build_synthetic_elf64(["libc.so.6"], pt_interp="/lib64/ld-linux-x86-64.so.2"))
        r = audit_gate4_binaries(linux_bins=[dyn_clean_elf], policy="v04-pure-rust")
        check("v04_neg_f2_dynamic_elf_rejected", r.status == "FAIL" and any(f.get("kind") == "non_static_linux_elf" for f in r.findings), r.summary)

        bad_pe = base / "bad_lua.exe"
        bad_pe.write_bytes(_build_synthetic_pe32plus(["KERNEL32.dll", "lua51.dll"]))
        r = audit_gate4_binaries(win_bins=[bad_pe], policy="v04-pure-rust")
        check("v04_neg_g_pe_lua51_fails", r.status == "FAIL" and any(f.get("kind") == "forbidden_pe_import" for f in r.findings), r.summary)

        neg_h = base / "neg_no_license"
        _write_clean_fixture(neg_h)
        (neg_h / "crates" / "opendst-world" / "Cargo.toml").write_text(
            '[package]\nname = "opendst-world"\nversion = "0.4.0"\n',
            encoding="utf-8",
        )
        r = audit_gate3_license_cleanroom(neg_h, policy="v04-pure-rust")
        check("v04_neg_h_missing_license_fails", r.status == "FAIL" and any(f.get("kind") == "missing_license" for f in r.findings), r.summary)

        # ---- v4-hybrid suite ----
        hyb = base / "hyb_clean"
        _write_clean_hybrid_fixture(hyb)
        hg1 = audit_gate1_cargo(hyb, policy="v4-hybrid")
        hg2 = audit_gate2_source_hygiene(hyb, policy="v4-hybrid")
        hg3 = audit_gate3_license_cleanroom(hyb, policy="v4-hybrid")
        hg4 = audit_gate4_binaries(linux_bin=clean_elf, win_bins=[clean_pe], policy="v4-hybrid")
        check("v4_clean_gate1_pass", hg1.status == "PASS", hg1.summary)
        check("v4_clean_gate2_pass", hg2.status == "PASS", hg2.summary)
        check("v4_clean_gate3_pass", hg3.status == "PASS", hg3.summary)
        check("v4_clean_gate4_pass", hg4.status == "PASS", hg4.summary)

        # Lua dep leaked into opendst-world (Cargo.toml + Cargo.lock)
        hyb_leak = base / "hyb_world_lua"
        _write_clean_hybrid_fixture(hyb_leak)
        (hyb_leak / "crates" / "opendst-world" / "Cargo.toml").write_text(
            '[package]\nname = "opendst-world"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
            '[dependencies]\nmlua = { workspace = true }\n',
            encoding="utf-8",
        )
        r = audit_gate1_cargo(hyb_leak, policy="v4-hybrid")
        check("v4_neg_lua_in_world_toml_fails", r.status == "FAIL" and any(f.get("token") == "mlua" and "opendst-world" in f.get("path", "") for f in r.findings), r.summary)

        # Lua dep leaked into opendst-vfs
        hyb_vfs = base / "hyb_vfs_lua"
        _write_clean_hybrid_fixture(hyb_vfs)
        (hyb_vfs / "crates" / "opendst-vfs" / "Cargo.toml").write_text(
            '[package]\nname = "opendst-vfs"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
            '[dependencies]\nopendst-lua = { path = "../opendst-lua" }\n',
            encoding="utf-8",
        )
        r = audit_gate1_cargo(hyb_vfs, policy="v4-hybrid")
        check("v4_neg_lua_in_vfs_toml_fails", r.status == "FAIL" and any(f.get("token") == "opendst-lua" for f in r.findings), r.summary)

        # Lua dep leaked into opendst-world in Cargo.lock
        hyb_lock = base / "hyb_lock_world"
        _write_clean_hybrid_fixture(hyb_lock)
        lock_txt = (hyb_lock / "Cargo.lock").read_text(encoding="utf-8")
        (hyb_lock / "Cargo.lock").write_text(
            lock_txt.replace(
                'name = "opendst-world"\nversion = "0.4.0"\n',
                'name = "opendst-world"\nversion = "0.4.0"\ndependencies = ["mlua"]\n',
            ),
            encoding="utf-8",
        )
        r = audit_gate1_cargo(hyb_lock, policy="v4-hybrid")
        check("v4_neg_lua_in_world_lock_fails", r.status == "FAIL" and any(f.get("kind") == "pure_rust_lock_lua_dep" for f in r.findings), r.summary)

        # Unscoped Lua package in Cargo.lock without opendst-lua
        hyb_unscoped = base / "hyb_lock_unscoped"
        _write_clean_fixture(hyb_unscoped)
        (hyb_unscoped / "Cargo.lock").write_text(
            'version = 3\n\n[[package]]\nname = "mlua"\nversion = "0.10.0"\n',
            encoding="utf-8",
        )
        r = audit_gate1_cargo(hyb_unscoped, policy="v4-hybrid")
        check("v4_neg_unscoped_lock_mlua_fails", r.status == "FAIL" and any(f.get("kind") == "unscoped_lock_lua_package" for f in r.findings), r.summary)

        # lewton in opendst-server
        hyb_lewton = base / "hyb_server_lewton"
        _write_clean_hybrid_fixture(hyb_lewton)
        (hyb_lewton / "crates" / "opendst-server" / "Cargo.toml").write_text(
            '[package]\nname = "opendst-server"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
            '[dependencies]\nlewton = "0.10"\n',
            encoding="utf-8",
        )
        r = audit_gate1_cargo(hyb_lewton, policy="v4-hybrid")
        check("v4_neg_lewton_in_server_fails", r.status == "FAIL" and any(f.get("token") == "lewton" for f in r.findings), r.summary)

        # vorbis feature in opendst-server
        hyb_vorbis = base / "hyb_server_vorbis"
        _write_clean_hybrid_fixture(hyb_vorbis)
        (hyb_vorbis / "crates" / "opendst-server" / "Cargo.toml").write_text(
            '[package]\nname = "opendst-server"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
            '[dependencies]\nopendst-formats = { path = "../opendst-formats", features = ["vorbis"] }\n',
            encoding="utf-8",
        )
        r = audit_gate1_cargo(hyb_vorbis, policy="v4-hybrid")
        check("v4_neg_vorbis_in_server_fails", r.status == "FAIL" and any(f.get("token") == "vorbis" for f in r.findings), r.summary)

        # Transitive lewton dep via opendst-server -> opendst-formats -> lewton in Cargo.lock
        hyb_srv_trans = base / "hyb_server_trans_lewton"
        _write_clean_hybrid_fixture(hyb_srv_trans)
        lock_txt = (hyb_srv_trans / "Cargo.lock").read_text(encoding="utf-8")
        lock_txt = lock_txt.replace(
            'name = "opendst-server"\nversion = "0.4.0"\ndependencies = ["opendst-world", "opendst-vfs", "opendst-lua"]\n',
            'name = "opendst-server"\nversion = "0.4.0"\ndependencies = ["opendst-world", "opendst-vfs", "opendst-lua", "opendst-formats"]\n',
        )
        lock_txt += (
            '\n[[package]]\nname = "opendst-formats"\nversion = "0.4.0"\ndependencies = ["lewton"]\n'
            '\n[[package]]\nname = "lewton"\nversion = "0.10.2"\n'
        )
        (hyb_srv_trans / "Cargo.lock").write_text(lock_txt, encoding="utf-8")
        r = audit_gate1_cargo(hyb_srv_trans, policy="v4-hybrid")
        check(
            "v4_neg_transitive_server_lewton_lock_fails",
            r.status == "FAIL" and any(f.get("kind") == "server_transitive_lock_forbidden_dep" and f.get("token") == "lewton" for f in r.findings),
            r.summary,
        )

        # Optional lewton behind inactive vorbis feature passes, while enabling vorbis transitively fails
        hyb_srv_opt = base / "hyb_server_opt_lewton"
        _write_clean_hybrid_fixture(hyb_srv_opt)
        (hyb_srv_opt / "crates" / "opendst-formats" / "src").mkdir(parents=True)
        (hyb_srv_opt / "crates" / "opendst-formats" / "Cargo.toml").write_text(
            '[package]\nname = "opendst-formats"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
            '[features]\ndefault = []\nvorbis = ["dep:lewton"]\n\n'
            '[dependencies]\nlewton = { version = "0.10", optional = true }\n',
            encoding="utf-8",
        )
        (hyb_srv_opt / "crates" / "opendst-formats" / "src" / "lib.rs").write_text("pub fn ok() {}\n", encoding="utf-8")
        (hyb_srv_opt / "crates" / "opendst-world" / "Cargo.toml").write_text(
            '[package]\nname = "opendst-world"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
            '[dependencies]\nopendst-formats = { path = "../opendst-formats" }\n',
            encoding="utf-8",
        )
        lock_opt = (hyb_srv_opt / "Cargo.lock").read_text(encoding="utf-8").replace(
            'name = "opendst-world"\nversion = "0.4.0"\n',
            'name = "opendst-world"\nversion = "0.4.0"\ndependencies = ["opendst-formats"]\n',
        ) + (
            '\n[[package]]\nname = "opendst-formats"\nversion = "0.4.0"\ndependencies = ["lewton"]\n'
            '\n[[package]]\nname = "lewton"\nversion = "0.10.2"\n'
        )
        (hyb_srv_opt / "Cargo.lock").write_text(lock_opt, encoding="utf-8")
        r_opt_ok = audit_gate1_cargo(hyb_srv_opt, policy="v4-hybrid")
        check(
            "v4_clean_inactive_optional_vorbis_passes",
            r_opt_ok.status == "PASS" and ["opendst-formats", "lewton"] in r_opt_ok.details.get("pruned_inactive_optional_server_edges", []),
            r_opt_ok.summary,
        )
        (hyb_srv_opt / "crates" / "opendst-world" / "Cargo.toml").write_text(
            '[package]\nname = "opendst-world"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
            '[dependencies]\nopendst-formats = { path = "../opendst-formats", features = ["vorbis"] }\n',
            encoding="utf-8",
        )
        r_opt_bad = audit_gate1_cargo(hyb_srv_opt, policy="v4-hybrid")
        check(
            "v4_neg_activated_optional_vorbis_fails",
            r_opt_bad.status == "FAIL" and any(f.get("kind") == "server_transitive_lock_forbidden_dep" and f.get("token") == "lewton" for f in r_opt_bad.findings),
            r_opt_bad.summary,
        )

        # Bypass (a): inherited [workspace.dependencies] features = ["vorbis"] via `.workspace = true`
        hyb_ws_inh = base / "hyb_ws_inherited_vorbis"
        _write_clean_hybrid_fixture(hyb_ws_inh)
        (hyb_ws_inh / "Cargo.toml").write_text(
            '[workspace]\nmembers = ["crates/opendst-world", "crates/opendst-formats", "crates/opendst-vfs", "crates/opendst-lua", "crates/opendst-server"]\nresolver = "2"\n\n'
            f'[workspace.package]\nversion = "0.4.0"\nlicense = "{ALLOWED_LICENSE}"\n\n'
            '[workspace.dependencies]\n'
            'mlua = { version = "0.10", features = ["luajit", "vendored"] }\n'
            'opendst-formats = { path = "crates/opendst-formats", features = ["vorbis"] }\n',
            encoding="utf-8",
        )
        (hyb_ws_inh / "crates" / "opendst-formats" / "src").mkdir(parents=True)
        (hyb_ws_inh / "crates" / "opendst-formats" / "Cargo.toml").write_text(
            '[package]\nname = "opendst-formats"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
            '[features]\ndefault = []\nvorbis = ["dep:lewton"]\n\n'
            '[dependencies]\nlewton = { version = "0.10", optional = true }\n',
            encoding="utf-8",
        )
        (hyb_ws_inh / "crates" / "opendst-formats" / "src" / "lib.rs").write_text("pub fn ok() {}\n", encoding="utf-8")
        (hyb_ws_inh / "crates" / "opendst-world" / "Cargo.toml").write_text(
            '[package]\nname = "opendst-world"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
            '[dependencies]\nopendst-formats = { workspace = true }\n',
            encoding="utf-8",
        )
        (hyb_ws_inh / "Cargo.lock").write_text(lock_opt, encoding="utf-8")
        r_ws_inh = audit_gate1_cargo(hyb_ws_inh, policy="v4-hybrid")
        check(
            "v4_neg_ws_inherited_vorbis_fails",
            r_ws_inh.status == "FAIL" and any(f.get("kind") == "server_transitive_lock_forbidden_dep" and f.get("token") == "lewton" for f in r_ws_inh.findings),
            r_ws_inh.summary,
        )

        # Bypass (b): duplicate dep_key across [dependencies] and [target.*.dependencies]
        hyb_dup_key = base / "hyb_dup_dep_key"
        _write_clean_hybrid_fixture(hyb_dup_key)
        (hyb_dup_key / "crates" / "opendst-formats" / "src").mkdir(parents=True)
        (hyb_dup_key / "crates" / "opendst-formats" / "Cargo.toml").write_text(
            '[package]\nname = "opendst-formats"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
            '[features]\ndefault = []\nvorbis = ["dep:lewton"]\n\n'
            '[dependencies]\nlewton = { version = "0.10", optional = true }\n',
            encoding="utf-8",
        )
        (hyb_dup_key / "crates" / "opendst-formats" / "src" / "lib.rs").write_text("pub fn ok() {}\n", encoding="utf-8")
        (hyb_dup_key / "crates" / "opendst-world" / "Cargo.toml").write_text(
            '[package]\nname = "opendst-world"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
            '[features]\ndefault = ["enable_fmt"]\nenable_fmt = ["fmt/vorbis"]\n\n'
            '[dependencies]\nfmt = { package = "opendst-formats", path = "../opendst-formats" }\n\n'
            "[target.'cfg(unix)'.dependencies]\n"
            'fmt = { package = "opendst-formats", path = "../opendst-formats", optional = true }\n',
            encoding="utf-8",
        )
        (hyb_dup_key / "Cargo.lock").write_text(lock_opt, encoding="utf-8")
        r_dup_key = audit_gate1_cargo(hyb_dup_key, policy="v4-hybrid")
        check(
            "v4_neg_dup_dep_key_target_overwrite_fails",
            r_dup_key.status == "FAIL" and any(f.get("kind") == "server_transitive_lock_forbidden_dep" and f.get("token") == "lewton" for f in r_dup_key.findings),
            r_dup_key.summary,
        )

        # Bypass (c): non-default feature on opendst-server activating vorbis/lewton indirectly
        hyb_srv_feat = base / "hyb_server_non_default_feat"
        _write_clean_hybrid_fixture(hyb_srv_feat)
        (hyb_srv_feat / "crates" / "opendst-formats" / "src").mkdir(parents=True)
        (hyb_srv_feat / "crates" / "opendst-formats" / "Cargo.toml").write_text(
            '[package]\nname = "opendst-formats"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
            '[features]\ndefault = []\nvorbis = ["dep:lewton"]\n\n'
            '[dependencies]\nlewton = { version = "0.10", optional = true }\n',
            encoding="utf-8",
        )
        (hyb_srv_feat / "crates" / "opendst-formats" / "src" / "lib.rs").write_text("pub fn ok() {}\n", encoding="utf-8")
        (hyb_srv_feat / "crates" / "opendst-world" / "Cargo.toml").write_text(
            '[package]\nname = "opendst-world"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
            '[features]\ndefault = []\naudio = ["opendst-formats/vorbis"]\n\n'
            '[dependencies]\nopendst-formats = { path = "../opendst-formats" }\n',
            encoding="utf-8",
        )
        (hyb_srv_feat / "crates" / "opendst-server" / "Cargo.toml").write_text(
            '[package]\nname = "opendst-server"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
            '[features]\ndefault = []\nextra = ["opendst-world/audio"]\n\n'
            '[dependencies]\nopendst-world = { path = "../opendst-world" }\n'
            'opendst-vfs = { path = "../opendst-vfs" }\n'
            'opendst-lua = { path = "../opendst-lua" }\n',
            encoding="utf-8",
        )
        (hyb_srv_feat / "Cargo.lock").write_text(lock_opt, encoding="utf-8")
        r_srv_feat = audit_gate1_cargo(hyb_srv_feat, policy="v4-hybrid")
        check(
            "v4_neg_server_non_default_feature_vorbis_fails",
            r_srv_feat.status == "FAIL" and any(f.get("kind") == "server_transitive_lock_forbidden_dep" and f.get("token") == "lewton" for f in r_srv_feat.findings),
            r_srv_feat.summary,
        )

        # Bypass (d): multi-hop default-features = false edge activating transitive vorbis/lewton
        hyb_def_false = base / "hyb_default_features_false_multihop"
        _write_clean_hybrid_fixture(hyb_def_false)
        (hyb_def_false / "crates" / "opendst-formats" / "src").mkdir(parents=True)
        (hyb_def_false / "crates" / "opendst-formats" / "Cargo.toml").write_text(
            '[package]\nname = "opendst-formats"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
            '[features]\ndefault = []\nvorbis = ["dep:lewton"]\n\n'
            '[dependencies]\nlewton = { version = "0.10", optional = true }\n',
            encoding="utf-8",
        )
        (hyb_def_false / "crates" / "opendst-formats" / "src" / "lib.rs").write_text("pub fn ok() {}\n", encoding="utf-8")
        (hyb_def_false / "crates" / "opendst-world" / "Cargo.toml").write_text(
            '[package]\nname = "opendst-world"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
            '[dependencies]\nopendst-formats = { path = "../opendst-formats", features = ["vorbis"] }\n',
            encoding="utf-8",
        )
        (hyb_def_false / "crates" / "opendst-vfs" / "Cargo.toml").write_text(
            '[package]\nname = "opendst-vfs"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
            '[dependencies]\nopendst-world = { path = "../opendst-world", default-features = false }\n',
            encoding="utf-8",
        )
        (hyb_def_false / "crates" / "opendst-server" / "Cargo.toml").write_text(
            '[package]\nname = "opendst-server"\nversion = "0.4.0"\nlicense.workspace = true\n\n'
            '[dependencies]\nopendst-vfs = { path = "../opendst-vfs", default-features = false }\n'
            'opendst-lua = { path = "../opendst-lua", default-features = false }\n',
            encoding="utf-8",
        )
        lock_def_false = (
            'version = 3\n\n'
            '[[package]]\nname = "opendst-server"\nversion = "0.4.0"\ndependencies = ["opendst-vfs", "opendst-lua"]\n\n'
            '[[package]]\nname = "opendst-vfs"\nversion = "0.4.0"\ndependencies = ["opendst-world"]\n\n'
            '[[package]]\nname = "opendst-world"\nversion = "0.4.0"\ndependencies = ["opendst-formats"]\n\n'
            '[[package]]\nname = "opendst-formats"\nversion = "0.4.0"\ndependencies = ["lewton"]\n\n'
            '[[package]]\nname = "lewton"\nversion = "0.10.2"\n\n'
            '[[package]]\nname = "opendst-lua"\nversion = "0.4.0"\ndependencies = ["mlua"]\n\n'
            '[[package]]\nname = "mlua"\nversion = "0.10.5"\n'
        )
        (hyb_def_false / "Cargo.lock").write_text(lock_def_false, encoding="utf-8")
        r_def_false = audit_gate1_cargo(hyb_def_false, policy="v4-hybrid")
        check(
            "v4_neg_default_features_false_multihop_vorbis_fails",
            r_def_false.status == "FAIL" and any(f.get("kind") == "server_transitive_lock_forbidden_dep" and f.get("token") == "lewton" for f in r_def_false.findings),
            r_def_false.summary,
        )

        # mlua token inside pure-Rust core crate source
        hyb_src = base / "hyb_world_src"
        _write_clean_hybrid_fixture(hyb_src)
        (hyb_src / "crates" / "opendst-world" / "src" / "lib.rs").write_text(
            "use mlua::Lua;\npub fn tick(n: u64) -> u64 { n + 1 }\n",
            encoding="utf-8",
        )
        r = audit_gate2_source_hygiene(hyb_src, policy="v4-hybrid")
        check("v4_neg_mlua_in_world_src_fails", r.status == "FAIL" and any(f.get("token") == "mlua" for f in r.findings), r.summary)

        # rlua token inside pure-Rust core crate source
        hyb_rlua = base / "hyb_world_rlua"
        _write_clean_hybrid_fixture(hyb_rlua)
        (hyb_rlua / "crates" / "opendst-world" / "src" / "lib.rs").write_text(
            "use rlua::Lua;\npub fn tick(n: u64) -> u64 { n + 1 }\n",
            encoding="utf-8",
        )
        r = audit_gate2_source_hygiene(hyb_rlua, policy="v4-hybrid")
        check("v4_neg_rlua_in_world_src_fails", r.status == "FAIL" and any(f.get("token") == "rlua" for f in r.findings), r.summary)

        # Lua token inside opendst-vfs source (must be scanned in Gate 2 under v4-hybrid)
        hyb_vfs_src = base / "hyb_vfs_src"
        _write_clean_hybrid_fixture(hyb_vfs_src)
        (hyb_vfs_src / "crates" / "opendst-vfs" / "src" / "lib.rs").write_text(
            "use mlua::Lua;\npub fn mount_scripts_zip() {}\n",
            encoding="utf-8",
        )
        r = audit_gate2_source_hygiene(hyb_vfs_src, policy="v4-hybrid")
        check(
            "v4_neg_mlua_in_vfs_src_fails",
            r.status == "FAIL" and any(f.get("token") == "mlua" and "opendst-vfs/src/lib.rs" in f.get("path", "") for f in r.findings),
            r.summary,
        )

        # .dyn Klei asset in repo
        hyb_dyn = base / "hyb_dyn"
        _write_clean_hybrid_fixture(hyb_dyn)
        (hyb_dyn / "assets").mkdir()
        (hyb_dyn / "assets" / "wilson.dyn").write_bytes(b"DYNfake")
        r = audit_gate3_license_cleanroom(hyb_dyn, policy="v4-hybrid")
        check("v4_neg_dyn_asset_fails", r.status == "FAIL" and any(f.get("kind") == "forbidden_asset_file" and f.get("ext") == ".dyn" for f in r.findings), r.summary)

        # Compiled .luac bytecode in repo
        hyb_luac = base / "hyb_luac_file"
        _write_clean_hybrid_fixture(hyb_luac)
        (hyb_luac / "scripts").mkdir()
        (hyb_luac / "scripts" / "main.luac").write_bytes(b"\x1bLuaQ\x00")
        r = audit_gate3_license_cleanroom(hyb_luac, policy="v4-hybrid")
        check("v4_neg_luac_file_in_repo_fails", r.status == "FAIL" and any(f.get("kind") == "forbidden_asset_file" and f.get("ext") == ".luac" for f in r.findings), r.summary)

        # Committed .lua file in repo
        hyb_lua = base / "hyb_lua_file"
        _write_clean_hybrid_fixture(hyb_lua)
        (hyb_lua / "scripts").mkdir()
        (hyb_lua / "scripts" / "main.lua").write_text("print('leaked')\n", encoding="utf-8")
        r = audit_gate3_license_cleanroom(hyb_lua, policy="v4-hybrid")
        check("v4_neg_lua_file_in_repo_fails", r.status == "FAIL" and any(f.get("kind") == "forbidden_lua_file" for f in r.findings), r.summary)

        # MIT text under v4-hybrid
        hyb_mit = base / "hyb_mit"
        _write_clean_hybrid_fixture(hyb_mit)
        (hyb_mit / "README.md").write_text(
            "Licensed under the " + "MIT" + " " + "License" + ".\n",
            encoding="utf-8",
        )
        r = audit_gate3_license_cleanroom(hyb_mit, policy="v4-hybrid")
        check("v4_neg_mit_text_fails", r.status == "FAIL" and any(f.get("kind") == "forbidden_mit_license_text" for f in r.findings), r.summary)

        # Dynamic Lua DLL in PE + dynamic ELF under v4-hybrid
        r_pe = audit_gate4_binaries(win_bins=[bad_pe], policy="v4-hybrid")
        check("v4_neg_pe_lua51_fails", r_pe.status == "FAIL" and any(f.get("kind") == "forbidden_pe_import" for f in r_pe.findings), r_pe.summary)
        r_elf = audit_gate4_binaries(linux_bin=bad_elf_gpu, policy="v4-hybrid")
        check("v4_neg_elf_dynamic_gpu_fails", r_elf.status == "FAIL" and any(f.get("kind") == "non_static_linux_elf" for f in r_elf.findings), r_elf.summary)

    if failures:
        print(f"[self-test] FAILED ({len(failures)} failures)")
        return 1
    print(f"[self-test] ALL CHECKS PASSED ({passed}/{passed})")
    return 0


def _flatten_paths(values: Optional[Sequence[str]]) -> List[Path]:
    if not values:
        return []
    out: List[Path] = []
    for item in values:
        for part in item.split(","):
            s = part.strip()
            if s:
                out.append(Path(s))
    return out


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="OpenDST isolation and clean-room auditor")
    parser.add_argument("--repo", type=Path, default=Path(__file__).resolve().parent.parent, help="Repository root to audit")
    parser.add_argument("--policy", choices=POLICIES, default=DEFAULT_POLICY, help="Audit policy (default: v4-hybrid)")
    parser.add_argument("--out-json", type=Path, default=None, help="Write structured JSON report to path")
    parser.add_argument("--out-md", type=Path, default=None, help="Write Markdown report to path")
    parser.add_argument("--linux-bin", nargs="*", default=None, help="Linux ELF64 binary/binaries (space or comma separated)")
    parser.add_argument("--linux-bins", nargs="*", default=None, help="Alias for --linux-bin (space or comma separated)")
    parser.add_argument("--win-bins", nargs="*", default=None, help="Windows PE binaries (space or comma separated)")
    parser.add_argument("--win-server", type=Path, default=None, help="Windows opendst-server.exe for Gate 5 boot smoke")
    parser.add_argument("--boot-ticks", type=int, default=5, help="Tick count for Gate 5 boot smoke (default: 5)")
    parser.add_argument("--allow-dynamic-linux", action="store_true", help="Allow dynamically linked Linux ELF64 (default requires static musl)")
    parser.add_argument("--allow-skipped", action="store_true", help="Allow SKIPPED gates to report overall PASS (default reports INCOMPLETE, exit 2)")
    parser.add_argument("--run-cargo-tree", action="store_true", help="Run cargo tree checks for Gate 1")
    parser.add_argument("--use-rea", action="store_true", help="Run optional D:\\agy-plugins\\rea\\rea.cmd check on binaries")
    parser.add_argument("--self-test", action="store_true", help="Run positive and negative regression self-tests")
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    repo = args.repo.resolve()
    policy = args.policy
    win_bins = _flatten_paths(args.win_bins)
    linux_bins = _flatten_paths(args.linux_bin) + _flatten_paths(args.linux_bins)
    gates = [
        audit_gate1_cargo(repo, run_cargo_tree=args.run_cargo_tree, policy=policy),
        audit_gate2_source_hygiene(repo, policy=policy),
        audit_gate3_license_cleanroom(repo, policy=policy),
        audit_gate4_binaries(
            linux_bins=linux_bins,
            win_bins=win_bins,
            use_rea=args.use_rea,
            allow_dynamic_linux=args.allow_dynamic_linux,
            policy=policy,
        ),
        audit_gate5_boot_smoke(win_server=args.win_server, ticks=args.boot_ticks, policy=policy),
    ]
    if any(g.status == "FAIL" for g in gates):
        overall = "FAIL"
        exit_code = 1
    elif not args.allow_skipped and any(g.status == "SKIPPED" for g in gates):
        overall = "INCOMPLETE"
        exit_code = 2
    else:
        overall = "PASS"
        exit_code = 0
    report: Dict[str, Any] = {
        "tool": "n0_isolation_audit.py",
        "policy": policy,
        "overall": overall,
        "repo": str(repo),
        "timestamp_utc": datetime.now(timezone.utc).isoformat(),
        "gates": [asdict(g) for g in gates],
    }

    if args.out_json:
        args.out_json.parent.mkdir(parents=True, exist_ok=True)
        args.out_json.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    if args.out_md:
        args.out_md.parent.mkdir(parents=True, exist_ok=True)
        args.out_md.write_text(render_markdown(report), encoding="utf-8")

    print(f"N0 Isolation Audit [{policy}]: {overall} ({repo})")
    for g in gates:
        print(f"  [{g.status}] {g.gate}: {g.summary}")
    return exit_code


if __name__ == "__main__":
    raise SystemExit(main())
