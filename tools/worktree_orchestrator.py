#!/usr/bin/env python3
"""OpenDST git worktree orchestrator, build-job tuner, and Rust export conflict helper.

Pure Python 3.12 stdlib-only tool providing:
  - Worktree lifecycle: create, status, merge, cleanup, prune.
  - Safe CARGO_BUILD_JOBS calculation from CPU cores and system RAM (auto-jobs).
  - Rust-aware conflict resolver for balanced `pub mod` / `pub use` items in lib.rs.
  - JSON output mode (--json) and isolated regression suite (--self-test).

SPDX-License-Identifier: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import ctypes
import json
import os
import re
import subprocess
import sys
import tempfile
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple


@dataclass
class CommandResult:
    cmd: List[str]
    returncode: int
    stdout: str
    stderr: str


@dataclass
class ConflictResolutionBlock:
    index: int
    start_line: int
    end_line: int
    status: str  # "resolved" or "unresolved"
    reason: str
    ours_items: int = 0
    theirs_items: int = 0
    kept_items: int = 0
    deduped_items: int = 0


@dataclass
class ResolveExportsReport:
    path: str
    changed: bool
    total_conflicts: int
    resolved_conflicts: int
    unresolved_conflicts: int
    blocks: List[ConflictResolutionBlock] = field(default_factory=list)


def _run_git(args: Sequence[str], cwd: Path, check: bool = False) -> CommandResult:
    cmd = ["git", *args]
    proc = subprocess.run(
        cmd,
        cwd=str(cwd),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    if check and proc.returncode != 0:
        raise RuntimeError(
            f"git command failed ({proc.returncode}): {' '.join(cmd)}\n{proc.stderr.strip()}"
        )
    return CommandResult(cmd=cmd, returncode=proc.returncode, stdout=proc.stdout, stderr=proc.stderr)


def _detect_repo_root(explicit: Optional[Path]) -> Path:
    base = explicit.resolve() if explicit else Path.cwd().resolve()
    res = _run_git(["rev-parse", "--show-toplevel"], cwd=base)
    if res.returncode == 0 and res.stdout.strip():
        return Path(res.stdout.strip()).resolve()
    return base


def _detect_main_repo_root(repo: Path) -> Path:
    res = _run_git(["rev-parse", "--git-common-dir"], cwd=repo)
    if res.returncode == 0 and res.stdout.strip():
        common = Path(res.stdout.strip())
        if not common.is_absolute():
            common = (repo / common).resolve()
        else:
            common = common.resolve()
        if common.name == ".git":
            return common.parent
    return repo


def _parse_worktrees(repo: Path) -> List[Dict[str, Any]]:
    res = _run_git(["worktree", "list", "--porcelain"], cwd=repo, check=True)
    entries: List[Dict[str, Any]] = []
    cur: Dict[str, Any] = {}
    for raw_line in res.stdout.splitlines():
        line = raw_line.strip()
        if not line:
            if cur:
                entries.append(cur)
                cur = {}
            continue
        if line.startswith("worktree "):
            cur["path"] = str(Path(line[9:].strip()).resolve())
        elif line.startswith("HEAD "):
            cur["head"] = line[5:].strip()
        elif line.startswith("branch "):
            ref = line[7:].strip()
            cur["branch_ref"] = ref
            cur["branch"] = ref.removeprefix("refs/heads/")
        elif line == "detached":
            cur["detached"] = True
        elif line == "bare":
            cur["bare"] = True
        elif line.startswith("locked"):
            cur["locked"] = True
        elif line.startswith("prunable"):
            cur["prunable"] = True
    if cur:
        entries.append(cur)

    main_root = _detect_main_repo_root(repo)
    for idx, entry in enumerate(entries):
        wt_path = Path(entry["path"])
        entry["is_main"] = wt_path.resolve() == main_root.resolve() or idx == 0
        entry["name"] = wt_path.name
        entry["exists"] = wt_path.exists()
        if wt_path.exists() and not entry.get("bare"):
            st = _run_git(["status", "--porcelain"], cwd=wt_path)
            if st.returncode == 0:
                lines = [ln for ln in st.stdout.splitlines() if ln.strip()]
                entry["dirty_count"] = len(lines)
                entry["clean"] = len(lines) == 0
            else:
                entry["dirty_count"] = -1
                entry["clean"] = False
        else:
            entry["dirty_count"] = -1
            entry["clean"] = False
    return entries


def _detect_memory_bytes() -> Tuple[Optional[int], Optional[int]]:
    """Return (total_bytes, available_bytes) using stdlib only."""
    if os.name == "nt":
        class MEMORYSTATUSEX(ctypes.Structure):
            _fields_ = [
                ("dwLength", ctypes.c_ulong),
                ("dwMemoryLoad", ctypes.c_ulong),
                ("ullTotalPhys", ctypes.c_ulonglong),
                ("ullAvailPhys", ctypes.c_ulonglong),
                ("ullTotalPageFile", ctypes.c_ulonglong),
                ("ullAvailPageFile", ctypes.c_ulonglong),
                ("ullTotalVirtual", ctypes.c_ulonglong),
                ("ullAvailVirtual", ctypes.c_ulonglong),
                ("ullAvailExtendedVirtual", ctypes.c_ulonglong),
            ]

        try:
            stat = MEMORYSTATUSEX()
            stat.dwLength = ctypes.sizeof(MEMORYSTATUSEX)
            if ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(stat)):
                return int(stat.ullTotalPhys), int(stat.ullAvailPhys)
        except Exception:
            return None, None
        return None, None

    meminfo = Path("/proc/meminfo")
    if meminfo.is_file():
        total_kb: Optional[int] = None
        avail_kb: Optional[int] = None
        for line in meminfo.read_text(encoding="utf-8", errors="replace").splitlines():
            if line.startswith("MemTotal:"):
                parts = line.split()
                if len(parts) >= 2 and parts[1].isdigit():
                    total_kb = int(parts[1])
            elif line.startswith("MemAvailable:"):
                parts = line.split()
                if len(parts) >= 2 and parts[1].isdigit():
                    avail_kb = int(parts[1])
        return (
            total_kb * 1024 if total_kb is not None else None,
            avail_kb * 1024 if avail_kb is not None else None,
        )
    return None, None


def compute_auto_jobs(
    reserve_gb: float = 2.5,
    per_job_gb: float = 1.5,
    max_cap: int = 32,
) -> Dict[str, Any]:
    cpu_cores = max(1, os.cpu_count() or 1)
    total_b, avail_b = _detect_memory_bytes()
    gib = 1024 ** 3

    total_gb = round(total_b / gib, 2) if total_b is not None else None
    avail_gb = round(avail_b / gib, 2) if avail_b is not None else None

    if avail_b is not None and total_b is not None:
        usable_avail = max(0.0, (avail_b / gib) - reserve_gb)
        usable_total = max(0.0, (total_b / gib) * 0.75)
        ram_budget_gb = max(per_job_gb, min(usable_avail, usable_total) if usable_avail > 0 else usable_total * 0.5)
        ram_jobs = max(1, int(ram_budget_gb // per_job_gb))
        basis = "available_and_total_ram"
    elif total_b is not None:
        ram_budget_gb = max(per_job_gb, (total_b / gib) - reserve_gb)
        ram_jobs = max(1, int(ram_budget_gb // per_job_gb))
        basis = "total_ram_only"
    else:
        ram_budget_gb = None
        ram_jobs = max(1, cpu_cores // 2)
        basis = "cpu_fallback"

    # Leave 1 core free on machines with >= 4 logical cores to avoid UI/OS thrash.
    cpu_jobs = cpu_cores - 1 if cpu_cores >= 4 else cpu_cores
    recommended = max(1, min(cpu_jobs, ram_jobs, max_cap))
    parallel_worktrees = max(1, min(4, recommended // 2)) if recommended >= 4 else 1

    return {
        "cargo_build_jobs": recommended,
        "cpu_cores": cpu_cores,
        "cpu_cap": cpu_jobs,
        "ram_cap": ram_jobs,
        "total_ram_gb": total_gb,
        "available_ram_gb": avail_gb,
        "reserve_gb": reserve_gb,
        "per_job_gb": per_job_gb,
        "recommended_parallel_worktrees": parallel_worktrees,
        "basis": basis,
    }


def _scan_rust_raw_string_end(text: str, pos: int) -> Optional[int]:
    """If text[pos:] starts a Rust raw string (r\"...\" / r#\"...\"#), return end index."""
    n = len(text)
    if text[pos] == "r":
        i = pos + 1
    elif text[pos : pos + 2] == "br" or text[pos : pos + 2] == "cr":
        i = pos + 2
    else:
        return None
    hashes = 0
    while i < n and text[i] == "#":
        hashes += 1
        i += 1
    if i >= n or text[i] != '"':
        return None
    closer = '"' + ("#" * hashes)
    end = text.find(closer, i + 1)
    if end == -1:
        return n
    return end + len(closer)


def _split_top_level_rust_items(text: str) -> Optional[List[str]]:
    """Split Rust text into balanced top-level items terminated by ';' at depth 0.

    Preserves leading attributes (#[...]), doc comments (///, //!), and whitespace
    attached to each item. Returns None if braces/parens/brackets are unbalanced or
    a non-semicolon top-level block item (e.g. fn/struct/impl) is encountered.
    """
    n = len(text)
    i = 0
    item_start = 0
    brace = 0
    paren = 0
    bracket = 0
    has_code = False
    items: List[str] = []

    while i < n:
        ch = text[i]
        nxt = text[i + 1] if i + 1 < n else ""

        # Line comment
        if ch == "/" and nxt == "/":
            nl = text.find("\n", i + 2)
            i = n if nl == -1 else nl + 1
            continue

        # Block comment (nestable in Rust)
        if ch == "/" and nxt == "*":
            depth = 1
            i += 2
            while i < n and depth > 0:
                if text[i : i + 2] == "/*":
                    depth += 1
                    i += 2
                elif text[i : i + 2] == "*/":
                    depth -= 1
                    i += 2
                else:
                    i += 1
            if depth != 0:
                return None
            continue

        # Raw string literal
        if ch in ("r", "b", "c"):
            prev_is_ident = i > 0 and (text[i - 1].isalnum() or text[i - 1] == "_")
            if not prev_is_ident:
                raw_end = _scan_rust_raw_string_end(text, i)
                if raw_end is not None:
                    has_code = True
                    i = raw_end
                    continue

        # Normal string literal
        if ch == '"':
            has_code = True
            i += 1
            while i < n:
                if text[i] == "\\":
                    i += 2
                elif text[i] == '"':
                    i += 1
                    break
                else:
                    i += 1
            continue

        # Char literal (avoid confusing lifetimes like 'a)
        if ch == "'":
            if i + 2 < n and text[i + 1] == "\\":
                end_q = text.find("'", i + 3)
                if end_q != -1 and end_q - i <= 10:
                    has_code = True
                    i = end_q + 1
                    continue
            elif i + 2 < n and text[i + 2] == "'":
                has_code = True
                i += 3
                continue

        if ch == "{":
            has_code = True
            brace += 1
        elif ch == "}":
            brace -= 1
            if brace < 0:
                return None
        elif ch == "(":
            has_code = True
            paren += 1
        elif ch == ")":
            paren -= 1
            if paren < 0:
                return None
        elif ch == "[":
            has_code = True
            bracket += 1
        elif ch == "]":
            bracket -= 1
            if bracket < 0:
                return None
        elif ch == ";" and brace == 0 and paren == 0 and bracket == 0:
            chunk = text[item_start : i + 1]
            # Consume trailing horizontal whitespace + single newline so item preserves layout
            j = i + 1
            while j < n and text[j] in (" ", "\t", "\r"):
                j += 1
            if j < n and text[j] == "\n":
                chunk = text[item_start : j + 1]
                i = j
            items.append(chunk)
            item_start = i + 1
            has_code = False
        elif not ch.isspace():
            has_code = True

        i += 1

    if brace != 0 or paren != 0 or bracket != 0:
        return None

    tail = text[item_start:]
    if has_code and tail.strip():
        # Non-semicolon top-level code (e.g. fn body or incomplete statement).
        return None
    return items


_EXPORT_HEAD_RE = re.compile(
    r"^\s*pub(?:\s*\(\s*(?:crate|super|self|in\s+[^)]+)\s*\))?\s+(?:mod|use)\b",
    re.DOTALL,
)


def _strip_leading_attrs_and_comments(item: str) -> str:
    """Strip leading comments and outer attributes to inspect the declaration keyword."""
    n = len(item)
    i = 0
    while i < n:
        if item[i].isspace():
            i += 1
        elif item[i : i + 2] == "//":
            nl = item.find("\n", i + 2)
            i = n if nl == -1 else nl + 1
        elif item[i : i + 2] == "/*":
            depth = 1
            i += 2
            while i < n and depth > 0:
                if item[i : i + 2] == "/*":
                    depth += 1
                    i += 2
                elif item[i : i + 2] == "*/":
                    depth -= 1
                    i += 2
                else:
                    i += 1
        elif item[i : i + 2] == "#[" or item[i : i + 3] == "#![":
            bracket = 0
            while i < n:
                if item[i] == "[":
                    bracket += 1
                elif item[i] == "]":
                    bracket -= 1
                    if bracket == 0:
                        i += 1
                        break
                i += 1
        else:
            break
    return item[i:]


def _is_rust_export_item(item: str) -> bool:
    head = _strip_leading_attrs_and_comments(item)
    return bool(_EXPORT_HEAD_RE.match(head))


def _canonical_export_key(item: str) -> str:
    """Build whitespace-normalized key for exact top-level export item deduplication."""
    # Remove single-line whitespace variations while preserving tokens, braces, commas, attrs.
    stripped = re.sub(r"\s+", " ", item).strip()
    # Normalize spaces immediately inside/around punctuation for multi-line vs single-line equality.
    stripped = re.sub(r"\s*([{}(),;:])\s*", r"\1", stripped)
    return stripped


def _parse_conflict_blocks(content: str) -> List[Tuple[str, Any]]:
    """Split file content into ('text', str) and ('conflict', dict) segments."""
    lines = content.splitlines(keepends=True)
    segments: List[Tuple[str, Any]] = []
    text_buf: List[str] = []
    i = 0
    n = len(lines)
    conflict_idx = 0

    while i < n:
        line = lines[i]
        if line.startswith("<<<<<<< "):
            start_line = i + 1
            j = i + 1
            ours: List[str] = []
            base: List[str] = []
            theirs: List[str] = []
            state = "ours"
            found_sep = False
            found_end = False
            while j < n:
                cur = lines[j]
                if state == "ours" and cur.startswith("||||||| "):
                    state = "base"
                    j += 1
                    continue
                if state in ("ours", "base") and cur.rstrip("\r\n") == "=======":
                    found_sep = True
                    state = "theirs"
                    j += 1
                    continue
                if state == "theirs" and cur.startswith(">>>>>>> "):
                    found_end = True
                    j += 1
                    break
                if state == "ours":
                    ours.append(cur)
                elif state == "base":
                    base.append(cur)
                else:
                    theirs.append(cur)
                j += 1

            if found_sep and found_end:
                if text_buf:
                    segments.append(("text", "".join(text_buf)))
                    text_buf = []
                conflict_idx += 1
                segments.append(
                    (
                        "conflict",
                        {
                            "index": conflict_idx,
                            "start_line": start_line,
                            "end_line": j,
                            "raw": "".join(lines[i:j]),
                            "ours": "".join(ours),
                            "base": "".join(base),
                            "theirs": "".join(theirs),
                        },
                    )
                )
                i = j
                continue

        text_buf.append(line)
        i += 1

    if text_buf:
        segments.append(("text", "".join(text_buf)))
    return segments


def resolve_rust_exports_text(content: str, path_label: str = "<memory>") -> Tuple[str, ResolveExportsReport]:
    segments = _parse_conflict_blocks(content)
    out_parts: List[str] = []
    blocks: List[ConflictResolutionBlock] = []
    total = 0
    resolved = 0
    unresolved = 0

    for kind, payload in segments:
        if kind == "text":
            out_parts.append(payload)
            continue

        total += 1
        ours_text = payload["ours"]
        theirs_text = payload["theirs"]
        ours_items = _split_top_level_rust_items(ours_text)
        theirs_items = _split_top_level_rust_items(theirs_text)

        if ours_items is None or theirs_items is None:
            unresolved += 1
            out_parts.append(payload["raw"])
            blocks.append(
                ConflictResolutionBlock(
                    index=payload["index"],
                    start_line=payload["start_line"],
                    end_line=payload["end_line"],
                    status="unresolved",
                    reason="unbalanced or non-semicolon top-level Rust items",
                )
            )
            continue

        all_items = ours_items + theirs_items
        if not all_items or not all(_is_rust_export_item(it) for it in all_items):
            unresolved += 1
            out_parts.append(payload["raw"])
            blocks.append(
                ConflictResolutionBlock(
                    index=payload["index"],
                    start_line=payload["start_line"],
                    end_line=payload["end_line"],
                    status="unresolved",
                    reason="contains non-export items (only pub mod / pub use supported)",
                    ours_items=len(ours_items),
                    theirs_items=len(theirs_items),
                )
            )
            continue

        seen: set[str] = set()
        kept: List[str] = []
        deduped = 0
        for item in all_items:
            key = _canonical_export_key(item)
            if key in seen:
                deduped += 1
                continue
            seen.add(key)
            # Ensure item ends with newline so concatenated items never merge lines.
            normalized_item = item if item.endswith("\n") else item + "\n"
            kept.append(normalized_item)

        resolved += 1
        out_parts.append("".join(kept))
        blocks.append(
            ConflictResolutionBlock(
                index=payload["index"],
                start_line=payload["start_line"],
                end_line=payload["end_line"],
                status="resolved",
                reason="merged balanced top-level exports with exact-item dedup",
                ours_items=len(ours_items),
                theirs_items=len(theirs_items),
                kept_items=len(kept),
                deduped_items=deduped,
            )
        )

    new_content = "".join(out_parts)
    report = ResolveExportsReport(
        path=path_label,
        changed=(new_content != content),
        total_conflicts=total,
        resolved_conflicts=resolved,
        unresolved_conflicts=unresolved,
        blocks=blocks,
    )
    return new_content, report


def _emit_output(data: Dict[str, Any], as_json: bool, lines: Sequence[str]) -> None:
    if as_json:
        print(json.dumps(data, indent=2, ensure_ascii=False))
    else:
        for line in lines:
            print(line)


def cmd_create(args: argparse.Namespace, repo: Path) -> int:
    main_root = _detect_main_repo_root(repo)
    raw_name = Path(args.name)
    if raw_name.is_absolute():
        target_path = raw_name.resolve()
    else:
        target_path = (main_root.parent / args.name).resolve()

    if target_path.exists():
        data = {"ok": False, "error": f"target path already exists: {target_path}"}
        _emit_output(data, args.json, [f"ERROR: {data['error']}"])
        return 1

    branch_check = _run_git(["show-ref", "--verify", "--quiet", f"refs/heads/{args.branch}"], cwd=main_root)
    if branch_check.returncode == 0:
        wt_args = ["worktree", "add", str(target_path), args.branch]
    else:
        wt_args = ["worktree", "add", "-b", args.branch, str(target_path), args.base]

    res = _run_git(wt_args, cwd=main_root)
    ok = res.returncode == 0
    data = {
        "ok": ok,
        "name": target_path.name,
        "path": str(target_path),
        "branch": args.branch,
        "base": args.base,
        "stdout": res.stdout.strip(),
        "stderr": res.stderr.strip(),
    }
    lines = (
        [f"Created worktree {target_path} on branch {args.branch} (base={args.base})"]
        if ok
        else [f"ERROR creating worktree: {res.stderr.strip() or res.stdout.strip()}"]
    )
    _emit_output(data, args.json, lines)
    return 0 if ok else res.returncode


def cmd_status(args: argparse.Namespace, repo: Path) -> int:
    wts = _parse_worktrees(repo)
    data = {"ok": True, "repo": str(repo), "count": len(wts), "worktrees": wts}
    lines = [f"Worktrees ({len(wts)}):"]
    for wt in wts:
        role = "main" if wt.get("is_main") else "linked"
        br = wt.get("branch", "DETACHED")
        state = "clean" if wt.get("clean") else f"dirty({wt.get('dirty_count')})"
        head = str(wt.get("head", ""))[:7]
        lines.append(f"  [{role}] {wt['name']} | {br} @ {head} | {state} | {wt['path']}")
    _emit_output(data, args.json, lines)
    return 0


def cmd_merge(args: argparse.Namespace, repo: Path) -> int:
    main_root = _detect_main_repo_root(repo)
    st = _run_git(["status", "--porcelain"], cwd=main_root, check=True)
    if st.stdout.strip():
        data = {"ok": False, "error": f"main repo has uncommitted changes: {main_root}"}
        _emit_output(data, args.json, [f"ERROR: {data['error']}"])
        return 1

    cur_branch = _run_git(["rev-parse", "--abbrev-ref", "HEAD"], cwd=main_root, check=True).stdout.strip()
    if cur_branch != args.into:
        co = _run_git(["checkout", args.into], cwd=main_root)
        if co.returncode != 0:
            data = {"ok": False, "error": co.stderr.strip() or co.stdout.strip()}
            _emit_output(data, args.json, [f"ERROR checking out {args.into}: {data['error']}"])
            return co.returncode

    mg = _run_git(["merge", "--no-ff", args.branch], cwd=main_root)
    if mg.returncode != 0:
        unmerged = _run_git(["diff", "--name-only", "--diff-filter=U"], cwd=main_root).stdout.splitlines()
        lib_rs = [p for p in unmerged if p.endswith("lib.rs")]
        data = {
            "ok": False,
            "merged": False,
            "branch": args.branch,
            "into": args.into,
            "conflicts": unmerged,
            "rust_export_candidates": lib_rs,
            "stderr": mg.stderr.strip(),
            "stdout": mg.stdout.strip(),
        }
        lines = [f"CONFLICT merging {args.branch} into {args.into}: {len(unmerged)} file(s)"]
        for c in unmerged:
            lines.append(f"  - {c}")
        if lib_rs:
            lines.append(f"Hint: run resolve-rust-exports on: {', '.join(lib_rs)}")
        _emit_output(data, args.json, lines)
        return mg.returncode

    cleaned_wt: Optional[str] = None
    deleted_branch = False
    if args.delete_after:
        for wt in _parse_worktrees(main_root):
            if not wt.get("is_main") and wt.get("branch") == args.branch:
                rm = _run_git(["worktree", "remove", wt["path"]], cwd=main_root)
                if rm.returncode == 0:
                    cleaned_wt = wt["path"]
        db = _run_git(["branch", "-d", args.branch], cwd=main_root)
        deleted_branch = db.returncode == 0

    head = _run_git(["rev-parse", "--short", "HEAD"], cwd=main_root, check=True).stdout.strip()
    data = {
        "ok": True,
        "merged": True,
        "branch": args.branch,
        "into": args.into,
        "merge_commit": head,
        "removed_worktree": cleaned_wt,
        "deleted_branch": deleted_branch,
    }
    lines = [f"Merged {args.branch} into {args.into} -> {head}"]
    if cleaned_wt:
        lines.append(f"Removed worktree: {cleaned_wt}")
    if deleted_branch:
        lines.append(f"Deleted branch: {args.branch}")
    _emit_output(data, args.json, lines)
    return 0


def cmd_cleanup(args: argparse.Namespace, repo: Path) -> int:
    main_root = _detect_main_repo_root(repo)
    wts = _parse_worktrees(main_root)
    match: Optional[Dict[str, Any]] = None
    for wt in wts:
        if wt["name"] == args.name or wt.get("branch") == args.name or Path(wt["path"]).resolve() == Path(args.name).resolve():
            match = wt
            break
    if match is None:
        data = {"ok": False, "error": f"worktree not found: {args.name}"}
        _emit_output(data, args.json, [f"ERROR: {data['error']}"])
        return 1
    if match.get("is_main"):
        data = {"ok": False, "error": "refusing to remove main worktree"}
        _emit_output(data, args.json, [f"ERROR: {data['error']}"])
        return 1

    rm_args = ["worktree", "remove"]
    if args.force:
        rm_args.append("--force")
    rm_args.append(match["path"])
    res = _run_git(rm_args, cwd=main_root)
    ok = res.returncode == 0
    data = {"ok": ok, "removed": match["path"], "branch": match.get("branch"), "stderr": res.stderr.strip()}
    lines = [f"Removed worktree {match['path']}"] if ok else [f"ERROR: {res.stderr.strip()}"]
    _emit_output(data, args.json, lines)
    return 0 if ok else res.returncode


def cmd_prune(args: argparse.Namespace, repo: Path) -> int:
    main_root = _detect_main_repo_root(repo)
    res = _run_git(["worktree", "prune", "-v"], cwd=main_root)
    ok = res.returncode == 0
    data = {"ok": ok, "stdout": res.stdout.strip(), "stderr": res.stderr.strip()}
    lines = [res.stdout.strip() or "No stale worktree metadata to prune."] if ok else [f"ERROR: {res.stderr.strip()}"]
    _emit_output(data, args.json, lines)
    return 0 if ok else res.returncode


def cmd_auto_jobs(args: argparse.Namespace, _repo: Path) -> int:
    info = compute_auto_jobs(reserve_gb=args.reserve_gb, per_job_gb=args.per_job_gb)
    data = {"ok": True, **info}
    lines = [
        f"CARGO_BUILD_JOBS={info['cargo_build_jobs']}",
        f"cpu_cores={info['cpu_cores']} (cap={info['cpu_cap']}), ram_cap={info['ram_cap']} ({info['basis']})",
        f"total_ram_gb={info['total_ram_gb']}, available_ram_gb={info['available_ram_gb']}",
        f"recommended_parallel_worktrees={info['recommended_parallel_worktrees']}",
    ]
    _emit_output(data, args.json, lines)
    return 0


def cmd_resolve_rust_exports(args: argparse.Namespace, _repo: Path) -> int:
    path = Path(args.file).resolve()
    if not path.is_file():
        data = {"ok": False, "error": f"file not found: {path}"}
        _emit_output(data, args.json, [f"ERROR: {data['error']}"])
        return 1

    original = path.read_text(encoding="utf-8")
    resolved_text, report = resolve_rust_exports_text(original, path_label=str(path))

    if args.stdout:
        if args.json:
            _emit_output(
                {"ok": report.unresolved_conflicts == 0, **asdict(report), "output": resolved_text},
                True,
                [],
            )
        else:
            sys.stdout.write(resolved_text)
        return 0 if report.unresolved_conflicts == 0 else 2

    if not args.check and report.changed:
        path.write_text(resolved_text, encoding="utf-8", newline="")

    ok = report.unresolved_conflicts == 0 and (not args.check or not report.changed)
    data = {"ok": ok, **asdict(report)}
    lines = [
        f"{path}: conflicts={report.total_conflicts}, resolved={report.resolved_conflicts}, unresolved={report.unresolved_conflicts}, changed={report.changed}"
    ]
    for blk in report.blocks:
        lines.append(
            f"  [#{blk.index} L{blk.start_line}-L{blk.end_line}] {blk.status}: {blk.reason} "
            f"(ours={blk.ours_items}, theirs={blk.theirs_items}, kept={blk.kept_items}, deduped={blk.deduped_items})"
        )
    _emit_output(data, args.json, lines)
    return 0 if ok else 2


def run_self_test(as_json: bool) -> int:
    checks: List[Dict[str, Any]] = []

    def assert_check(name: str, cond: bool, detail: str = "") -> None:
        checks.append({"name": name, "passed": bool(cond), "detail": detail})
        if not cond:
            raise AssertionError(f"Self-test failed [{name}]: {detail}")

    # 1. auto-jobs sanity
    jobs = compute_auto_jobs()
    assert_check(
        "auto_jobs_bounds",
        1 <= jobs["cargo_build_jobs"] <= jobs["cpu_cores"],
        f"jobs={jobs['cargo_build_jobs']}, cpu={jobs['cpu_cores']}",
    )

    # 2. Multi-line pub use conflict with identical block + distinct exports + untouched header/footer
    sample_multiline = (
        "//! Module root header.\n"
        "pub mod base;\n"
        "\n"
        "<<<<<<< HEAD\n"
        "pub mod alpha;\n"
        "pub use foo::{\n"
        "    A,\n"
        "    B,\n"
        "};\n"
        "=======\n"
        "pub mod beta;\n"
        "pub use foo::{\n"
        "    A,\n"
        "    B,\n"
        "};\n"
        ">>>>>>> feat/branch\n"
        "\n"
        "pub fn untouched() -> usize { 42 }\n"
    )
    resolved_1, rep_1 = resolve_rust_exports_text(sample_multiline, "synthetic_lib_1.rs")
    assert_check("multiline_resolved", rep_1.resolved_conflicts == 1 and rep_1.unresolved_conflicts == 0, str(rep_1))
    assert_check("multiline_deduped_once", rep_1.blocks[0].deduped_items == 1, str(rep_1.blocks[0]))
    assert_check("multiline_single_pub_use", resolved_1.count("pub use foo::{") == 1, resolved_1)
    assert_check("multiline_braces_intact", resolved_1.count("};") == 1 and resolved_1.count("    A,") == 1 and resolved_1.count("    B,") == 1, resolved_1)
    assert_check("multiline_both_mods_kept", "pub mod alpha;" in resolved_1 and "pub mod beta;" in resolved_1, resolved_1)
    assert_check("multiline_non_conflict_preserved", "//! Module root header.\n" in resolved_1 and "pub fn untouched() -> usize { 42 }\n" in resolved_1, resolved_1)

    # 3. Two distinct multi-line pub use blocks sharing identical '};' lines must NEVER strip braces
    sample_two_blocks = (
        "<<<<<<< HEAD\n"
        "#[cfg(feature = \"extra\")]\n"
        "pub use foo::{\n"
        "    A,\n"
        "    B,\n"
        "};\n"
        "=======\n"
        "pub use bar::{\n"
        "    C,\n"
        "    D,\n"
        "};\n"
        ">>>>>>> feat/other\n"
    )
    resolved_2, rep_2 = resolve_rust_exports_text(sample_two_blocks, "synthetic_lib_2.rs")
    assert_check("distinct_multiline_resolved", rep_2.resolved_conflicts == 1 and rep_2.unresolved_conflicts == 0, str(rep_2))
    assert_check("distinct_multiline_zero_dedup", rep_2.blocks[0].deduped_items == 0, str(rep_2.blocks[0]))
    assert_check("distinct_multiline_keeps_both_closers", resolved_2.count("};") == 2 and resolved_2.count("{") == 2, resolved_2)
    assert_check("distinct_multiline_keeps_attr", '#[cfg(feature = "extra")]' in resolved_2, resolved_2)

    # 4. Non-export conflict must remain untouched
    sample_fn = (
        "pub mod keep;\n"
        "<<<<<<< HEAD\n"
        "pub fn value() -> u32 { 1 }\n"
        "=======\n"
        "pub fn value() -> u32 { 2 }\n"
        ">>>>>>> feat/fn\n"
    )
    resolved_3, rep_3 = resolve_rust_exports_text(sample_fn, "synthetic_lib_3.rs")
    assert_check("non_export_unresolved", rep_3.unresolved_conflicts == 1 and resolved_3 == sample_fn, str(rep_3))

    # 5. Balanced-brace invariant on all resolved outputs
    for label, txt in (("s1", resolved_1), ("s2", resolved_2)):
        assert_check(
            f"balanced_braces_{label}",
            txt.count("{") == txt.count("}") and txt.count("(") == txt.count(")"),
            txt,
        )

    # 6. Isolated temp git repo worktree lifecycle (create -> status -> cleanup -> prune)
    with tempfile.TemporaryDirectory(prefix="opendst_wt_selftest_") as tmp:
        tmp_root = Path(tmp)
        main_repo = tmp_root / "repo"
        main_repo.mkdir()
        _run_git(["init", "-b", "main"], cwd=main_repo, check=True)
        _run_git(["config", "user.name", "OpenDST Test"], cwd=main_repo, check=True)
        _run_git(["config", "user.email", "test@opendst.local"], cwd=main_repo, check=True)
        (main_repo / "README.md").write_text("seed\n", encoding="utf-8")
        _run_git(["add", "README.md"], cwd=main_repo, check=True)
        _run_git(["commit", "-m", "init"], cwd=main_repo, check=True)

        wt_dir = tmp_root / "wt-check"
        _run_git(["worktree", "add", "-b", "feat/selftest", str(wt_dir), "HEAD"], cwd=main_repo, check=True)
        wts = _parse_worktrees(main_repo)
        assert_check("wt_lifecycle_created", len(wts) == 2 and any(w["branch"] == "feat/selftest" for w in wts), str(wts))
        _run_git(["worktree", "remove", str(wt_dir)], cwd=main_repo, check=True)
        _run_git(["worktree", "prune"], cwd=main_repo, check=True)
        wts_after = _parse_worktrees(main_repo)
        assert_check("wt_lifecycle_cleaned", len(wts_after) == 1, str(wts_after))

    data = {"ok": True, "passed": len(checks), "failed": 0, "checks": checks}
    lines = [f"PASS: worktree_orchestrator self-test ({len(checks)}/{len(checks)} checks)"]
    for chk in checks:
        lines.append(f"  [PASS] {chk['name']}")
    _emit_output(data, as_json, lines)
    return 0


def _build_parser() -> argparse.ArgumentParser:
    common = argparse.ArgumentParser(add_help=False)
    common.add_argument("--json", action="store_true", help="Emit JSON output")
    common.add_argument("--repo", type=Path, default=None, help="Repository path override")

    parser = argparse.ArgumentParser(
        description="OpenDST git worktree orchestrator and Rust export conflict resolver",
        parents=[common],
    )
    parser.add_argument("--self-test", action="store_true", help="Run isolated self-tests")

    sub = parser.add_subparsers(dest="command")

    p_create = sub.add_parser("create", help="Create a linked worktree", parents=[common])
    p_create.add_argument("name", help="Sibling directory name or absolute path")
    p_create.add_argument("--branch", required=True, help="Branch name for the worktree")
    p_create.add_argument("--base", default="HEAD", help="Base ref when creating a new branch")

    sub.add_parser("status", help="List all git worktrees", parents=[common])

    p_merge = sub.add_parser("merge", help="Merge a branch into target branch in main repo", parents=[common])
    p_merge.add_argument("branch", help="Source branch to merge")
    p_merge.add_argument("--into", default="main", help="Target branch (default: main)")
    p_merge.add_argument("--delete-after", action="store_true", help="Remove linked worktree and branch after merge")

    p_cleanup = sub.add_parser("cleanup", help="Remove a linked worktree", parents=[common])
    p_cleanup.add_argument("name", help="Worktree directory name, path, or branch")
    p_cleanup.add_argument("--force", action="store_true", help="Pass --force to git worktree remove")

    sub.add_parser("prune", help="Prune stale git worktree metadata", parents=[common])

    p_jobs = sub.add_parser("auto-jobs", help="Compute safe CARGO_BUILD_JOBS", parents=[common])
    p_jobs.add_argument("--reserve-gb", type=float, default=2.5, help="RAM reserved for OS (GiB)")
    p_jobs.add_argument("--per-job-gb", type=float, default=1.5, help="RAM budget per rustc/lld job (GiB)")

    p_res = sub.add_parser("resolve-rust-exports", help="Resolve pub mod / pub use conflicts in lib.rs", parents=[common])
    p_res.add_argument("file", help="Path to conflicted Rust module file")
    p_res.add_argument("--check", action="store_true", help="Dry-run check without modifying file")
    p_res.add_argument("--stdout", action="store_true", help="Write resolved content to stdout")

    return parser


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = _build_parser()
    args = parser.parse_args(argv)

    if args.self_test:
        try:
            return run_self_test(args.json)
        except AssertionError as exc:
            _emit_output({"ok": False, "error": str(exc)}, args.json, [f"FAIL: {exc}"])
            return 1

    if not args.command:
        parser.print_help()
        return 1

    repo = _detect_repo_root(args.repo)
    dispatch = {
        "create": cmd_create,
        "status": cmd_status,
        "merge": cmd_merge,
        "cleanup": cmd_cleanup,
        "prune": cmd_prune,
        "auto-jobs": cmd_auto_jobs,
        "resolve-rust-exports": cmd_resolve_rust_exports,
    }
    return dispatch[args.command](args, repo)


if __name__ == "__main__":
    sys.exit(main())
