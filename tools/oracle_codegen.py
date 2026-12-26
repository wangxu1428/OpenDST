#!/usr/bin/env python3
"""OpenDST offline oracle coverage reporter and deterministic Rust code generator.

Pure Python 3.12 stdlib-only tool reading verified JSON tables from
`.cache/dst_oracle` (auto-falling back to the main git common-dir when run from
a linked worktree).

Subcommands:
  - report [--json]
  - emit-sim-catalog --out <path> [--limit-recipes N] [--limit-prefabs N] [--check]
  - emit-icon-table --out <path> [--limit N] [--check]
  - --self-test

All emitted Rust modules are deterministic, N0-sanitized (forbidden tokens are
loaded dynamically from tools/n0_isolation_audit.py), and carry the repository
non-commercial license header.

SPDX-License-Identifier: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import ast
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Set, Tuple

LICENSE_HEADER = "// SPDX-License-Identifier: LicenseRef-Freeware-Non-Commercial\n"
_STR_LITERAL_RE = re.compile(r'"([^"\\\r\n]{2,128})"')
_RUST_IDENT_RE = re.compile(r"\b([a-z][a-z0-9_]{2,64})\b")


def _detect_repo_root(explicit: Optional[Path]) -> Path:
    if explicit is not None:
        return explicit.resolve()
    here = Path(__file__).resolve().parent.parent
    proc = subprocess.run(
        ["git", "rev-parse", "--show-toplevel"],
        cwd=str(here),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    if proc.returncode == 0 and proc.stdout.strip():
        return Path(proc.stdout.strip()).resolve()
    return here


def _detect_main_repo_root(repo: Path) -> Path:
    proc = subprocess.run(
        ["git", "rev-parse", "--git-common-dir"],
        cwd=str(repo),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    if proc.returncode == 0 and proc.stdout.strip():
        common = Path(proc.stdout.strip())
        if not common.is_absolute():
            common = (repo / common).resolve()
        else:
            common = common.resolve()
        if common.name == ".git":
            return common.parent
    return repo


def resolve_oracle_dir(repo: Path, explicit: Optional[Path]) -> Path:
    if explicit is not None:
        return explicit.resolve()
    local_dir = repo / ".cache" / "dst_oracle"
    if local_dir.is_dir():
        return local_dir.resolve()
    main_dir = _detect_main_repo_root(repo) / ".cache" / "dst_oracle"
    if main_dir.is_dir():
        return main_dir.resolve()
    return local_dir.resolve()


def _load_n0_policy(repo: Path) -> Tuple[Tuple[str, ...], List[re.Pattern[str]]]:
    """Dynamically load forbidden token rules from n0_isolation_audit.py."""
    audit_path = repo / "tools" / "n0_isolation_audit.py"
    if not audit_path.is_file():
        audit_path = _detect_main_repo_root(repo) / "tools" / "n0_isolation_audit.py"

    tokens: Set[str] = set()
    license_patterns: List[re.Pattern[str]] = []

    if audit_path.is_file():
        try:
            spec = importlib.util.spec_from_file_location("_n0_policy_mod", str(audit_path))
            if spec and spec.loader:
                mod = importlib.util.module_from_spec(spec)
                spec.loader.exec_module(mod)
                for attr in ("FORBIDDEN_SOURCE_TOKENS", "FORBIDDEN_DEP_TOKENS"):
                    vals = getattr(mod, attr, ())
                    for val in vals:
                        if isinstance(val, str) and val:
                            tokens.add(val.lower())
                for _name, pat in getattr(mod, "FORBIDDEN_LICENSE_PATTERNS", ()):
                    if isinstance(pat, re.Pattern):
                        license_patterns.append(pat)
        except Exception:
            # Fallback to static AST extraction if module import fails.
            tree = ast.parse(audit_path.read_text(encoding="utf-8", errors="replace"))
            for node in tree.body:
                if isinstance(node, ast.AnnAssign) and isinstance(node.target, ast.Name):
                    if node.target.id in ("FORBIDDEN_SOURCE_TOKENS", "FORBIDDEN_DEP_TOKENS") and node.value:
                        try:
                            vals = ast.literal_eval(node.value)
                            for val in vals:
                                if isinstance(val, str) and val:
                                    tokens.add(val.lower())
                        except Exception:
                            pass

    # Fallback dynamic license pattern construction without embedding target phrase.
    if not license_patterns:
        tok_a = "M" + "I" + "T"
        license_patterns.append(re.compile(r"\b" + tok_a + r"\s+" + "License" + r"\b", re.IGNORECASE))
    return tuple(sorted(tokens)), license_patterns


def _find_n0_hits(text: str, forbidden_tokens: Tuple[str, ...], license_patterns: List[re.Pattern[str]]) -> List[str]:
    low = text.lower()
    hits = [tok for tok in forbidden_tokens if tok in low]
    for pat in license_patterns:
        if pat.search(text):
            hits.append(f"license_pattern:{pat.pattern}")
    return hits


def _rust_escape(value: str) -> str:
    out: List[str] = []
    for ch in value:
        if ch == "\\":
            out.append("\\\\")
        elif ch == '"':
            out.append('\\"')
        elif ch == "\n":
            out.append("\\n")
        elif ch == "\r":
            out.append("\\r")
        elif ch == "\t":
            out.append("\\t")
        elif ord(ch) < 0x20:
            out.append(f"\\u{{{ord(ch):04x}}}")
        else:
            out.append(ch)
    return "".join(out)


def _rust_f32(value: Any) -> str:
    num = float(value)
    text = f"{num:.9f}"
    if "." not in text:
        text += ".0"
    # Trim redundant trailing zeros while keeping at least one fractional digit.
    head, frac = text.split(".", 1)
    frac = frac.rstrip("0") or "0"
    return f"{head}.{frac}_f32"


def _load_json(oracle_dir: Path, filename: str) -> Dict[str, Any]:
    path = oracle_dir / filename
    if not path.is_file():
        raise FileNotFoundError(f"Missing oracle file: {path}")
    return json.loads(path.read_text(encoding="utf-8"))


def _scan_crate_tokens(crate_src: Path) -> Tuple[Set[str], Set[str]]:
    """Return (string_literals_lower, identifiers_lower) across Rust source files."""
    literals: Set[str] = set()
    idents: Set[str] = set()
    if not crate_src.is_dir():
        return literals, idents
    for path in sorted(crate_src.rglob("*.rs")):
        text = path.read_text(encoding="utf-8", errors="replace")
        for m in _STR_LITERAL_RE.finditer(text):
            literals.add(m.group(1).lower())
        for m in _RUST_IDENT_RE.finditer(text.lower()):
            idents.add(m.group(1))
    return literals, idents


def _strip_tex_suffix(name: str) -> str:
    return name[:-4] if name.lower().endswith(".tex") else name


def _coverage_entry(total_names: Sequence[str], covered_set: Set[str], strip_tex: bool = False) -> Dict[str, Any]:
    unique = sorted(set(total_names))
    covered: List[str] = []
    uncovered: List[str] = []
    for name in unique:
        key = name.lower()
        alt = _strip_tex_suffix(key) if strip_tex else key
        if key in covered_set or alt in covered_set:
            covered.append(name)
        else:
            uncovered.append(name)
    total = len(unique)
    pct = round((len(covered) / total) * 100.0, 2) if total else 0.0
    return {
        "oracle_total": total,
        "covered": len(covered),
        "uncovered": len(uncovered),
        "coverage_pct": pct,
        "uncovered_names": uncovered,
    }


def build_coverage_report(repo: Path, oracle_dir: Path, top_n: int = 12) -> Dict[str, Any]:
    recipes_doc = _load_json(oracle_dir, "recipes_full.json")
    prefabs_doc = _load_json(oracle_dir, "prefab_catalog.json")
    icons_doc = _load_json(oracle_dir, "inventory_icons.json")
    foods_doc = _load_json(oracle_dir, "preparedfoods_full.json")
    chars_doc = _load_json(oracle_dir, "characters_full.json")
    bosses_doc = _load_json(oracle_dir, "bosses_full.json")

    sim_lits, sim_idents = _scan_crate_tokens(repo / "crates" / "opendst-sim" / "src")
    cli_lits, cli_idents = _scan_crate_tokens(repo / "crates" / "opendst-client" / "src")

    sim_refs = sim_lits | sim_idents
    all_lits = sim_lits | cli_lits
    all_refs = sim_refs | cli_idents

    recipes_list: List[Dict[str, Any]] = list(recipes_doc.get("recipes", []))
    prefab_names: List[str] = list(prefabs_doc.get("prefab_names", []))
    prefab_files: List[Dict[str, Any]] = list(prefabs_doc.get("files", []))
    icons_map: Dict[str, Dict[str, Any]] = dict(icons_doc.get("icons", {}))
    foods_list: List[Dict[str, Any]] = list(foods_doc.get("foods", []))
    chars_map: Dict[str, Dict[str, Any]] = dict(chars_doc.get("characters", {}))
    bosses_map: Dict[str, Dict[str, Any]] = dict(bosses_doc.get("bosses", {}))

    recipe_cov = _coverage_entry([str(r.get("name", "")) for r in recipes_list if r.get("name")], sim_lits)
    prefab_cov = _coverage_entry(prefab_names, all_lits)
    icon_cov = _coverage_entry(list(icons_map.keys()), cli_lits, strip_tex=True)
    food_cov = _coverage_entry([str(f.get("name", "")) for f in foods_list if f.get("name")], sim_lits)
    char_cov = _coverage_entry(list(chars_map.keys()), sim_refs)
    boss_cov = _coverage_entry(list(bosses_map.keys()), sim_refs)

    # High-value uncovered ranking
    icon_bases = {_strip_tex_suffix(k).lower() for k in icons_map.keys()}
    uncovered_recipe_set = set(recipe_cov["uncovered_names"])
    ranked_recipes = sorted(
        [r for r in recipes_list if r.get("name") in uncovered_recipe_set],
        key=lambda r: (
            0 if r.get("tech") == "TECH.NONE" else (1 if str(r.get("tech", "")).endswith("_ONE") else 2),
            0 if r.get("builder_tag") is None else 1,
            0 if str(r.get("name", "")).lower() in icon_bases else 1,
            len(r.get("ingredients") or []),
            str(r.get("name", "")),
        ),
    )
    top_recipes = [
        {
            "name": r.get("name"),
            "tech": r.get("tech"),
            "ingredients": len(r.get("ingredients") or []),
            "has_icon": str(r.get("name", "")).lower() in icon_bases,
        }
        for r in ranked_recipes[:top_n]
    ]

    prefab_weight: Dict[str, Tuple[int, int]] = {}
    for fobj in prefab_files:
        comp_c = int(fobj.get("add_component_count") or 0)
        tag_c = int(fobj.get("add_tag_count") or 0)
        for pname in fobj.get("prefab_names") or []:
            prev = prefab_weight.get(pname, (0, 0))
            if (comp_c, tag_c) > prev:
                prefab_weight[pname] = (comp_c, tag_c)

    ranked_prefabs = sorted(
        prefab_cov["uncovered_names"],
        key=lambda p: (-prefab_weight.get(p, (0, 0))[0], -prefab_weight.get(p, (0, 0))[1], p),
    )
    top_prefabs = [
        {
            "name": p,
            "components": prefab_weight.get(p, (0, 0))[0],
            "tags": prefab_weight.get(p, (0, 0))[1],
        }
        for p in ranked_prefabs[:top_n]
    ]

    recipe_name_set = {str(r.get("name", "")).lower() for r in recipes_list}
    prefab_name_set = {p.lower() for p in prefab_names}
    ranked_icons = sorted(
        icon_cov["uncovered_names"],
        key=lambda k: (
            0 if _strip_tex_suffix(k).lower() in recipe_name_set else (1 if _strip_tex_suffix(k).lower() in prefab_name_set else 2),
            k,
        ),
    )
    top_icons = [
        {
            "element": k,
            "atlas": icons_map[k].get("atlas"),
            "matches_recipe": _strip_tex_suffix(k).lower() in recipe_name_set,
        }
        for k in ranked_icons[:top_n]
    ]

    def _strip_list(entry: Dict[str, Any]) -> Dict[str, Any]:
        return {k: v for k, v in entry.items() if k != "uncovered_names"}

    return {
        "ok": True,
        "repo": str(repo),
        "oracle_dir": str(oracle_dir),
        "coverage": {
            "recipes": _strip_list(recipe_cov),
            "prefabs": _strip_list(prefab_cov),
            "inventory_icons": _strip_list(icon_cov),
            "prepared_foods": _strip_list(food_cov),
            "characters": _strip_list(char_cov),
            "bosses": _strip_list(boss_cov),
        },
        "top_uncovered": {
            "recipes": top_recipes,
            "prefabs": top_prefabs,
            "inventory_icons": top_icons,
        },
        "hint_reference_counts": {
            "sim_string_literals": len(sim_lits),
            "client_string_literals": len(cli_lits),
            "combined_unique_refs": len(all_refs),
        },
    }


def _generate_sim_catalog(
    oracle_dir: Path,
    forbidden_tokens: Tuple[str, ...],
    license_patterns: List[re.Pattern[str]],
    limit_recipes: Optional[int] = None,
    limit_prefabs: Optional[int] = None,
) -> Tuple[str, Dict[str, Any]]:
    recipes_doc = _load_json(oracle_dir, "recipes_full.json")
    prefabs_doc = _load_json(oracle_dir, "prefab_catalog.json")

    filtered_n0 = 0
    recipe_rows: List[Dict[str, Any]] = []
    seen_recipes: Set[str] = set()
    for raw in sorted(recipes_doc.get("recipes", []), key=lambda r: str(r.get("name", ""))):
        name = str(raw.get("name", "")).strip()
        if not name or name in seen_recipes:
            continue
        tech = str(raw.get("tech") or "TECH.NONE").strip()
        builder_tag = str(raw["builder_tag"]).strip() if raw.get("builder_tag") is not None else None
        station_tag = str(raw["station_tag"]).strip() if raw.get("station_tag") is not None else None
        ings: List[Tuple[str, int, bool]] = []
        bad_ing = False
        for ing in raw.get("ingredients") or []:
            if not isinstance(ing, dict):
                continue
            itype = str(ing.get("type") or "").strip()
            if not itype:
                continue
            if _find_n0_hits(itype, forbidden_tokens, license_patterns):
                bad_ing = True
                break
            amt_raw = ing.get("amount")
            is_stat_cost = not isinstance(amt_raw, int)
            amt = max(0, min(65535, int(amt_raw))) if isinstance(amt_raw, int) else 0
            ings.append((itype, amt, is_stat_cost))

        probe = " ".join(x for x in (name, tech, builder_tag or "", station_tag or "") if x)
        if bad_ing or _find_n0_hits(probe, forbidden_tokens, license_patterns):
            filtered_n0 += 1
            continue

        seen_recipes.add(name)
        numtogive_raw = raw.get("numtogive")
        numtogive = max(0, min(65535, int(numtogive_raw))) if isinstance(numtogive_raw, int) else 1
        recipe_rows.append(
            {
                "name": name,
                "tech": tech,
                "builder_tag": builder_tag,
                "station_tag": station_tag,
                "numtogive": numtogive,
                "nounlock": bool(raw.get("nounlock", False)),
                "ingredients": ings,
            }
        )
    if limit_recipes is not None:
        recipe_rows = recipe_rows[: max(0, limit_recipes)]

    prefab_meta: Dict[str, Tuple[str, int, int, int]] = {}
    for fobj in sorted(prefabs_doc.get("files", []), key=lambda x: str(x.get("file", ""))):
        src_file = str(fobj.get("file") or "").strip()
        tag_c = max(0, min(65535, int(fobj.get("add_tag_count") or 0)))
        comp_c = max(0, min(65535, int(fobj.get("add_component_count") or 0)))
        ent_c = max(0, min(65535, int(fobj.get("entity_add_count") or 0)))
        for pname in fobj.get("prefab_names") or []:
            key = str(pname).strip()
            if key and key not in prefab_meta:
                prefab_meta[key] = (src_file, tag_c, comp_c, ent_c)

    prefab_rows: List[Tuple[str, str, int, int, int]] = []
    seen_prefabs: Set[str] = set()
    for raw_name in sorted(prefabs_doc.get("prefab_names", [])):
        pname = str(raw_name).strip()
        if not pname or pname in seen_prefabs:
            continue
        src_file, tag_c, comp_c, ent_c = prefab_meta.get(pname, ("", 0, 0, 0))
        if _find_n0_hits(f"{pname} {src_file}", forbidden_tokens, license_patterns):
            filtered_n0 += 1
            continue
        seen_prefabs.add(pname)
        prefab_rows.append((pname, src_file, tag_c, comp_c, ent_c))
    if limit_prefabs is not None:
        prefab_rows = prefab_rows[: max(0, limit_prefabs)]

    lines: List[str] = [
        LICENSE_HEADER.rstrip("\n"),
        "//! Generated deterministic vanilla recipe & prefab reference catalog.",
        "//! Do not edit by hand; regenerate via tools/oracle_codegen.py emit-sim-catalog.",
        "",
        "/// Single ingredient requirement for a vanilla crafting recipe.",
        "#[derive(Debug, Clone, Copy, PartialEq, Eq)]",
        "pub struct VanillaIngredientSpec {",
        "    pub item: &'static str,",
        "    pub amount: u16,",
        "    pub is_stat_cost: bool,",
        "}",
        "",
        "/// Verified static specification for a vanilla crafting recipe.",
        "#[derive(Debug, Clone, Copy, PartialEq, Eq)]",
        "pub struct VanillaRecipeSpec {",
        "    pub name: &'static str,",
        "    pub tech: &'static str,",
        "    pub builder_tag: Option<&'static str>,",
        "    pub station_tag: Option<&'static str>,",
        "    pub numtogive: u16,",
        "    pub nounlock: bool,",
        "    pub ingredients: &'static [VanillaIngredientSpec],",
        "}",
        "",
        "/// Verified static summary for a vanilla prefab definition.",
        "#[derive(Debug, Clone, Copy, PartialEq, Eq)]",
        "pub struct VanillaPrefabSpec {",
        "    pub name: &'static str,",
        "    pub source_file: &'static str,",
        "    pub tag_count: u16,",
        "    pub component_count: u16,",
        "    pub entity_add_count: u16,",
        "}",
        "",
        f"pub const ORACLE_RECIPE_COUNT: usize = {len(recipe_rows)};",
        f"pub const ORACLE_PREFAB_COUNT: usize = {len(prefab_rows)};",
        "",
        "pub const VANILLA_RECIPES: &[VanillaRecipeSpec] = &[",
    ]

    for row in recipe_rows:
        btag = f'Some("{_rust_escape(row["builder_tag"])}")' if row["builder_tag"] is not None else "None"
        stag = f'Some("{_rust_escape(row["station_tag"])}")' if row["station_tag"] is not None else "None"
        nounlock = "true" if row["nounlock"] else "false"
        lines.append("    VanillaRecipeSpec {")
        lines.append(f'        name: "{_rust_escape(row["name"])}",')
        lines.append(f'        tech: "{_rust_escape(row["tech"])}",')
        lines.append(f"        builder_tag: {btag},")
        lines.append(f"        station_tag: {stag},")
        lines.append(f'        numtogive: {row["numtogive"]},')
        lines.append(f"        nounlock: {nounlock},")
        if row["ingredients"]:
            lines.append("        ingredients: &[")
            for itype, amt, is_stat in row["ingredients"]:
                stat_lit = "true" if is_stat else "false"
                lines.append(
                    f'            VanillaIngredientSpec {{ item: "{_rust_escape(itype)}", amount: {amt}, is_stat_cost: {stat_lit} }},'
                )
            lines.append("        ],")
        else:
            lines.append("        ingredients: &[],")
        lines.append("    },")

    lines.extend(
        [
            "];",
            "",
            "pub const VANILLA_PREFABS: &[VanillaPrefabSpec] = &[",
        ]
    )

    for pname, src_file, tag_c, comp_c, ent_c in prefab_rows:
        lines.append(
            f'    VanillaPrefabSpec {{ name: "{_rust_escape(pname)}", source_file: "{_rust_escape(src_file)}", '
            f"tag_count: {tag_c}, component_count: {comp_c}, entity_add_count: {ent_c} }},"
        )

    lines.extend(
        [
            "];",
            "",
            "/// Lookup a vanilla recipe specification by exact ID via binary search.",
            "pub fn find_vanilla_recipe(name: &str) -> Option<&'static VanillaRecipeSpec> {",
            "    VANILLA_RECIPES",
            "        .binary_search_by_key(&name, |spec| spec.name)",
            "        .ok()",
            "        .map(|idx| &VANILLA_RECIPES[idx])",
            "}",
            "",
            "/// Lookup a vanilla prefab specification by exact ID via binary search.",
            "pub fn find_vanilla_prefab(name: &str) -> Option<&'static VanillaPrefabSpec> {",
            "    VANILLA_PREFABS",
            "        .binary_search_by_key(&name, |spec| spec.name)",
            "        .ok()",
            "        .map(|idx| &VANILLA_PREFABS[idx])",
            "}",
            "",
            "#[cfg(test)]",
            "mod tests {",
            "    use super::*;",
            "",
            "    #[test]",
            "    fn vanilla_recipes_sorted_unique_and_counted() {",
            "        assert_eq!(VANILLA_RECIPES.len(), ORACLE_RECIPE_COUNT);",
            "        for pair in VANILLA_RECIPES.windows(2) {",
            '            assert!(pair[0].name < pair[1].name, "duplicate or unsorted recipe: {}", pair[1].name);',
            "        }",
            "        if let Some(first) = VANILLA_RECIPES.first() {",
            "            assert_eq!(find_vanilla_recipe(first.name), Some(first));",
            "        }",
            '        assert!(find_vanilla_recipe("__nonexistent_recipe__").is_none());',
            "    }",
            "",
            "    #[test]",
            "    fn vanilla_prefabs_sorted_unique_and_counted() {",
            "        assert_eq!(VANILLA_PREFABS.len(), ORACLE_PREFAB_COUNT);",
            "        for pair in VANILLA_PREFABS.windows(2) {",
            '            assert!(pair[0].name < pair[1].name, "duplicate or unsorted prefab: {}", pair[1].name);',
            "        }",
            "        if let Some(first) = VANILLA_PREFABS.first() {",
            "            assert_eq!(find_vanilla_prefab(first.name), Some(first));",
            "        }",
            '        assert!(find_vanilla_prefab("__nonexistent_prefab__").is_none());',
            "    }",
            "}",
            "",
        ]
    )

    code = "\n".join(lines)
    meta = {
        "recipes_emitted": len(recipe_rows),
        "prefabs_emitted": len(prefab_rows),
        "filtered_n0": filtered_n0,
        "bytes": len(code.encode("utf-8")),
    }
    return code, meta


def _generate_icon_table(
    oracle_dir: Path,
    forbidden_tokens: Tuple[str, ...],
    license_patterns: List[re.Pattern[str]],
    limit: Optional[int] = None,
) -> Tuple[str, Dict[str, Any]]:
    icons_doc = _load_json(oracle_dir, "inventory_icons.json")
    icons_map: Dict[str, Dict[str, Any]] = dict(icons_doc.get("icons", {}))

    filtered_n0 = 0
    rows: List[Tuple[str, str, str, float, float, float, float]] = []
    seen_items: Set[str] = set()
    for elem_name in sorted(icons_map.keys(), key=lambda k: (_strip_tex_suffix(k), k)):
        item = _strip_tex_suffix(elem_name).strip()
        if not item or item in seen_items:
            continue
        rec = icons_map[elem_name]
        atlas_file = str(rec.get("atlas") or "").strip()
        if not atlas_file:
            continue
        probe = f"{item} {atlas_file} {elem_name}"
        if _find_n0_hits(probe, forbidden_tokens, license_patterns):
            filtered_n0 += 1
            continue
        try:
            u1 = float(rec["u1"])
            u2 = float(rec["u2"])
            v1 = float(rec["v1"])
            v2 = float(rec["v2"])
        except (KeyError, TypeError, ValueError):
            continue
        seen_items.add(item)
        rows.append((item, atlas_file, elem_name, u1, u2, v1, v2))

    # Binary search requires strict UTF-8 lexicographic order by `item`.
    rows.sort(key=lambda r: r[0])
    if limit is not None:
        rows = rows[: max(0, limit)]

    lines: List[str] = [
        LICENSE_HEADER.rstrip("\n"),
        "//! Generated deterministic vanilla inventory icon atlas UV table.",
        "//! Do not edit by hand; regenerate via tools/oracle_codegen.py emit-icon-table.",
        "",
        "/// Atlas mapping and normalized UV rectangle for a vanilla inventory icon.",
        "#[derive(Debug, Clone, Copy, PartialEq)]",
        "pub struct VanillaIconSpec {",
        "    pub item: &'static str,",
        "    pub atlas_file: &'static str,",
        "    pub element_name: &'static str,",
        "    pub u1: f32,",
        "    pub u2: f32,",
        "    pub v1: f32,",
        "    pub v2: f32,",
        "}",
        "",
        f"pub const ORACLE_ICON_COUNT: usize = {len(rows)};",
        "",
        "pub const VANILLA_ICONS: &[VanillaIconSpec] = &[",
    ]

    for item, atlas_file, elem_name, u1, u2, v1, v2 in rows:
        lines.append(
            f'    VanillaIconSpec {{ item: "{_rust_escape(item)}", atlas_file: "{_rust_escape(atlas_file)}", '
            f'element_name: "{_rust_escape(elem_name)}", '
            f"u1: {_rust_f32(u1)}, u2: {_rust_f32(u2)}, v1: {_rust_f32(v1)}, v2: {_rust_f32(v2)} }},"
        )

    lines.extend(
        [
            "];",
            "",
            "/// Lookup a vanilla inventory icon by item ID (optional `.tex` suffix stripped).",
            "pub fn find_vanilla_icon(item: &str) -> Option<&'static VanillaIconSpec> {",
            '    let key = item.strip_suffix(".tex").unwrap_or(item);',
            "    VANILLA_ICONS",
            "        .binary_search_by_key(&key, |spec| spec.item)",
            "        .ok()",
            "        .map(|idx| &VANILLA_ICONS[idx])",
            "}",
            "",
            "/// Convenience tuple accessor: `(atlas_file, element_name, u1, u2, v1, v2)`.",
            "pub fn icon_uv_tuple(item: &str) -> Option<(&'static str, &'static str, f32, f32, f32, f32)> {",
            "    find_vanilla_icon(item).map(|s| (s.atlas_file, s.element_name, s.u1, s.u2, s.v1, s.v2))",
            "}",
            "",
            "#[cfg(test)]",
            "mod tests {",
            "    use super::*;",
            "",
            "    #[test]",
            "    fn vanilla_icons_sorted_unique_and_bounded() {",
            "        assert_eq!(VANILLA_ICONS.len(), ORACLE_ICON_COUNT);",
            "        for pair in VANILLA_ICONS.windows(2) {",
            '            assert!(pair[0].item < pair[1].item, "duplicate or unsorted icon: {}", pair[1].item);',
            "        }",
            "        for spec in VANILLA_ICONS {",
            "            assert!((0.0..=1.0).contains(&spec.u1) && (0.0..=1.0).contains(&spec.u2));",
            "            assert!((0.0..=1.0).contains(&spec.v1) && (0.0..=1.0).contains(&spec.v2));",
            "        }",
            "        if let Some(first) = VANILLA_ICONS.first() {",
            "            assert_eq!(find_vanilla_icon(first.item), Some(first));",
            "            assert_eq!(find_vanilla_icon(first.element_name), Some(first));",
            "            assert!(icon_uv_tuple(first.item).is_some());",
            "        }",
            '        assert!(find_vanilla_icon("__nonexistent_icon__").is_none());',
            "    }",
            "}",
            "",
        ]
    )

    code = "\n".join(lines)
    meta = {
        "icons_emitted": len(rows),
        "filtered_n0": filtered_n0,
        "bytes": len(code.encode("utf-8")),
    }
    return code, meta


def _write_or_check(out_path: Path, code: str, check_only: bool) -> Tuple[bool, str]:
    if check_only:
        if not out_path.is_file():
            return False, f"drift: missing output file {out_path}"
        existing = out_path.read_text(encoding="utf-8").replace("\r\n", "\n")
        if existing != code:
            return False, f"drift: {out_path} differs from generated output"
        return True, f"up-to-date: {out_path}"
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(code, encoding="utf-8", newline="\n")
    return True, f"wrote: {out_path}"


def _find_rustc() -> Optional[Path]:
    found = shutil.which("rustc")
    if found:
        return Path(found)
    home_bin = Path.home() / ".cargo" / "bin" / ("rustc.exe" if os.name == "nt" else "rustc")
    if home_bin.is_file():
        return home_bin
    return None


def _print_report(report: Dict[str, Any], as_json: bool) -> None:
    if as_json:
        print(json.dumps(report, indent=2, ensure_ascii=False))
        return
    print(f"Oracle dir: {report['oracle_dir']}")
    print("Coverage (oracle vs current crate source references):")
    for key, stats in report["coverage"].items():
        print(
            f"  - {key:16s}: {stats['covered']:4d}/{stats['oracle_total']:4d} "
            f"({stats['coverage_pct']:6.2f}%) | uncovered={stats['uncovered']}"
        )
    print("Top uncovered vanilla recipes:")
    for item in report["top_uncovered"]["recipes"][:8]:
        print(
            f"  - {item['name']} (tech={item['tech']}, ings={item['ingredients']}, icon={item['has_icon']})"
        )
    print("Top uncovered vanilla prefabs (by component count):")
    for item in report["top_uncovered"]["prefabs"][:8]:
        print(f"  - {item['name']} (components={item['components']}, tags={item['tags']})")
    print("Top uncovered vanilla icons:")
    for item in report["top_uncovered"]["inventory_icons"][:8]:
        print(f"  - {item['element']} (atlas={item['atlas']}, recipe_match={item['matches_recipe']})")


def run_self_test(repo: Path, oracle_dir: Path, as_json: bool) -> int:
    forbidden_tokens, license_patterns = _load_n0_policy(repo)
    checks: List[Dict[str, Any]] = []

    def assert_check(name: str, cond: bool, detail: str = "") -> None:
        checks.append({"name": name, "passed": bool(cond), "detail": detail})
        if not cond:
            raise AssertionError(f"Self-test failed [{name}]: {detail}")

    assert_check("oracle_dir_exists", oracle_dir.is_dir(), str(oracle_dir))
    assert_check("n0_policy_loaded", len(forbidden_tokens) > 0, f"tokens={len(forbidden_tokens)}")

    rep = build_coverage_report(repo, oracle_dir)
    assert_check("report_recipes_nonzero", rep["coverage"]["recipes"]["oracle_total"] > 0, str(rep["coverage"]["recipes"]))
    assert_check("report_icons_nonzero", rep["coverage"]["inventory_icons"]["oracle_total"] > 0, str(rep["coverage"]["inventory_icons"]))

    with tempfile.TemporaryDirectory(prefix="opendst_oracle_codegen_") as tmp:
        tmp_dir = Path(tmp)
        sim_a, sim_meta_a = _generate_sim_catalog(oracle_dir, forbidden_tokens, license_patterns)
        sim_b, _ = _generate_sim_catalog(oracle_dir, forbidden_tokens, license_patterns)
        assert_check("sim_deterministic", sim_a == sim_b, f"bytes={len(sim_a)}")
        assert_check("sim_n0_clean", not _find_n0_hits(sim_a, forbidden_tokens, license_patterns), "forbidden hit")
        assert_check("sim_balanced_braces", sim_a.count("{") == sim_a.count("}"), "brace mismatch")

        icon_a, icon_meta_a = _generate_icon_table(oracle_dir, forbidden_tokens, license_patterns)
        icon_b, _ = _generate_icon_table(oracle_dir, forbidden_tokens, license_patterns)
        assert_check("icon_deterministic", icon_a == icon_b, f"bytes={len(icon_a)}")
        assert_check("icon_n0_clean", not _find_n0_hits(icon_a, forbidden_tokens, license_patterns), "forbidden hit")
        assert_check("icon_balanced_braces", icon_a.count("{") == icon_a.count("}"), "brace mismatch")

        sim_path = tmp_dir / "vanilla_catalog_gen.rs"
        icon_path = tmp_dir / "inventory_icon_gen.rs"
        _write_or_check(sim_path, sim_a, False)
        _write_or_check(icon_path, icon_a, False)

        ok_sim_check, _ = _write_or_check(sim_path, sim_a, True)
        ok_icon_check, _ = _write_or_check(icon_path, icon_a, True)
        assert_check("check_mode_clean", ok_sim_check and ok_icon_check, "check failed on fresh output")

        drifted_ok, _ = _write_or_check(sim_path, sim_a + "// drift\n", True)
        assert_check("check_mode_detects_drift", not drifted_ok, "expected drift failure")

        rustc = _find_rustc()
        if rustc is not None:
            for label, src in (("vanilla_catalog_gen", sim_path), ("inventory_icon_gen", icon_path)):
                meta_out = tmp_dir / f"{label}.rmeta"
                proc = subprocess.run(
                    [
                        str(rustc),
                        "--edition",
                        "2021",
                        "--crate-type",
                        "lib",
                        "--emit=metadata",
                        "-D",
                        "warnings",
                        str(src),
                        "-o",
                        str(meta_out),
                    ],
                    capture_output=True,
                    text=True,
                    encoding="utf-8",
                    errors="replace",
                )
                assert_check(
                    f"rustc_check_{label}",
                    proc.returncode == 0,
                    proc.stderr.strip()[:400],
                )

    result = {
        "ok": True,
        "oracle_dir": str(oracle_dir),
        "sim_meta": sim_meta_a,
        "icon_meta": icon_meta_a,
        "passed": len(checks),
        "failed": 0,
        "checks": checks,
    }
    if as_json:
        print(json.dumps(result, indent=2, ensure_ascii=False))
    else:
        print(f"PASS: oracle_codegen self-test ({len(checks)}/{len(checks)} checks)")
        print(
            f"  sim_catalog: recipes={sim_meta_a['recipes_emitted']}, prefabs={sim_meta_a['prefabs_emitted']}, "
            f"filtered_n0={sim_meta_a['filtered_n0']}, bytes={sim_meta_a['bytes']}"
        )
        print(
            f"  icon_table:  icons={icon_meta_a['icons_emitted']}, filtered_n0={icon_meta_a['filtered_n0']}, "
            f"bytes={icon_meta_a['bytes']}"
        )
        for chk in checks:
            print(f"  [PASS] {chk['name']}")
    return 0


def _build_parser() -> argparse.ArgumentParser:
    common = argparse.ArgumentParser(add_help=False)
    common.add_argument("--repo", type=Path, default=None, help="Repository root override")
    common.add_argument("--oracle-dir", type=Path, default=None, help="Path to .cache/dst_oracle")
    common.add_argument("--json", action="store_true", help="Emit JSON output")

    parser = argparse.ArgumentParser(
        description="OpenDST oracle coverage reporter and deterministic Rust code generator",
        parents=[common],
    )
    parser.add_argument("--self-test", action="store_true", help="Run self-tests against oracle data")

    sub = parser.add_subparsers(dest="command")

    p_rep = sub.add_parser("report", help="Report oracle coverage vs crates", parents=[common])
    p_rep.add_argument("--top", type=int, default=12, help="Number of top uncovered items per section")

    p_sim = sub.add_parser("emit-sim-catalog", help="Generate vanilla_catalog_gen.rs", parents=[common])
    p_sim.add_argument("--out", type=Path, required=True, help="Output Rust source path")
    p_sim.add_argument("--limit-recipes", type=int, default=None, help="Cap emitted recipe count")
    p_sim.add_argument("--limit-prefabs", type=int, default=None, help="Cap emitted prefab count")
    p_sim.add_argument("--check", action="store_true", help="Verify existing file matches generated output")

    p_icon = sub.add_parser("emit-icon-table", help="Generate inventory_icon_gen.rs", parents=[common])
    p_icon.add_argument("--out", type=Path, required=True, help="Output Rust source path")
    p_icon.add_argument("--limit", type=int, default=None, help="Cap emitted icon count")
    p_icon.add_argument("--check", action="store_true", help="Verify existing file matches generated output")

    return parser


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = _build_parser()
    args = parser.parse_args(argv)
    repo = _detect_repo_root(args.repo)
    oracle_dir = resolve_oracle_dir(repo, args.oracle_dir)

    if args.self_test:
        try:
            return run_self_test(repo, oracle_dir, args.json)
        except Exception as exc:
            err = {"ok": False, "error": str(exc)}
            print(json.dumps(err, indent=2) if args.json else f"FAIL: {exc}")
            return 1

    if not args.command:
        parser.print_help()
        return 1

    if args.command == "report":
        report = build_coverage_report(repo, oracle_dir, top_n=args.top)
        _print_report(report, args.json)
        return 0

    forbidden_tokens, license_patterns = _load_n0_policy(repo)

    if args.command == "emit-sim-catalog":
        code, meta = _generate_sim_catalog(
            oracle_dir,
            forbidden_tokens,
            license_patterns,
            limit_recipes=args.limit_recipes,
            limit_prefabs=args.limit_prefabs,
        )
        ok, msg = _write_or_check(args.out.resolve(), code, args.check)
        payload = {"ok": ok, "message": msg, **meta}
        print(json.dumps(payload, indent=2) if args.json else msg)
        return 0 if ok else 1

    if args.command == "emit-icon-table":
        code, meta = _generate_icon_table(
            oracle_dir,
            forbidden_tokens,
            license_patterns,
            limit=args.limit,
        )
        ok, msg = _write_or_check(args.out.resolve(), code, args.check)
        payload = {"ok": ok, "message": msg, **meta}
        print(json.dumps(payload, indent=2) if args.json else msg)
        return 0 if ok else 1

    parser.print_help()
    return 1


if __name__ == "__main__":
    sys.exit(main())
