#!/usr/bin/env python3
"""OpenDST v0.4 §8 + cloud-drive-handoff 00_Flash_Box delivery helper.

Automates safe staging to `00_Flash_Box/` (Python 3.12 stdlib only):
  - Refuses any path touching `02_Personal/`.
  - Validates report existence and optional preview PNG size (<= 2 MiB) BEFORE
    moving any prior files.
  - Moves prior `opendst_N*.md` / `opendst_N*.png` from flashbox root into `_Archive/`
    without touching unrelated files or directories.
  - Prepends/updates `Round N | YYYY-MM-DD HH:MM` on line 1 of `opendst_<stage>_report.md`.
  - Prints the exact 4-line cloud-review receipt block ready to copy.

License: LicenseRef-Freeware-Non-Commercial
"""

from __future__ import annotations

import argparse
import re
import shutil
import sys
import tempfile
from datetime import datetime
from pathlib import Path
from typing import List, Optional, Sequence, Tuple

DEFAULT_FLASHBOX = Path(r"G:\我的云端硬盘\00_Flash_Box")
MAX_PREVIEW_BYTES = 2 * 1024 * 1024  # 2 MiB
ARCHIVE_MATCH_RE = re.compile(r"^opendst_N[0-9A-Za-z_-]*\.(md|png)$", re.IGNORECASE)
ROUND_HEADER_RE = re.compile(r"^Round\s+\d+\s*\|\s*\d{4}-\d{2}-\d{2}\s+\d{2}:\d{2}\s*$")
STAGE_RE = re.compile(r"^[A-Za-z0-9_-]+$")


def _is_forbidden_personal_path(path: Path) -> bool:
    return any(part.lower() == "02_personal" for part in path.parts)


def stamp_round_header(markdown_text: str, round_num: int, now: Optional[datetime] = None) -> Tuple[str, str]:
    dt = now or datetime.now()
    header = f"Round {round_num} | {dt.strftime('%Y-%m-%d %H:%M')}"
    lines = markdown_text.splitlines()
    if lines and ROUND_HEADER_RE.match(lines[0].strip()):
        lines[0] = header
        body = "\n".join(lines) + "\n"
    else:
        body = header + "\n\n" + markdown_text.lstrip("\r\n")
        if not body.endswith("\n"):
            body += "\n"
    return body, header


def format_receipt(task_name: str, round_num: int, hhmm: str, rel_dir: str, files: Sequence[str], summary: str) -> str:
    clean_summary = " ".join(summary.splitlines()).strip()
    lines = [
        f"【云审凭条】#{task_name} (Round {round_num} | {hhmm})",
        f"- 路径：{rel_dir}",
        f"- 文件：{', '.join(files)}",
        f"- 摘要：{clean_summary}",
    ]
    return "\n".join(lines)


def deliver_report(
    stage: str,
    round_num: int,
    report_src: Path,
    flashbox_dir: Path,
    summary: str,
    preview_src: Optional[Path] = None,
    task_name: Optional[str] = None,
    dry_run: bool = False,
    now: Optional[datetime] = None,
) -> Tuple[str, List[str], List[str]]:
    if not STAGE_RE.fullmatch(stage):
        raise ValueError(f"Invalid --stage value: {stage!r}")
    if round_num < 1:
        raise ValueError("--round must be >= 1")
    if _is_forbidden_personal_path(flashbox_dir):
        raise ValueError(f"Refusing to touch forbidden personal directory: {flashbox_dir}")
    if not report_src.is_file():
        raise FileNotFoundError(f"Report source not found: {report_src}")
    if preview_src is not None:
        if not preview_src.is_file():
            raise FileNotFoundError(f"Preview image not found: {preview_src}")
        size = preview_src.stat().st_size
        if size > MAX_PREVIEW_BYTES:
            raise ValueError(
                f"Preview image exceeds 2 MB limit: {size} bytes > {MAX_PREVIEW_BYTES} bytes ({preview_src})"
            )

    dt = now or datetime.now()
    hhmm = dt.strftime("%H:%M")
    dst_report_name = f"opendst_{stage}_report.md"
    dst_preview_name = f"opendst_{stage}_preview.png" if preview_src is not None else None
    tname = task_name or f"OpenDST-{stage}"

    raw_md = report_src.read_text(encoding="utf-8")
    stamped_md, _header = stamp_round_header(raw_md, round_num, now=dt)

    archive_candidates: List[Path] = []
    if flashbox_dir.is_dir():
        for entry in sorted(flashbox_dir.iterdir()):
            if entry.is_file() and ARCHIVE_MATCH_RE.match(entry.name):
                archive_candidates.append(entry)

    archived_names: List[str] = []
    if not dry_run:
        flashbox_dir.mkdir(parents=True, exist_ok=True)
        if archive_candidates:
            archive_dir = flashbox_dir / "_Archive"
            archive_dir.mkdir(parents=True, exist_ok=True)
            for src in archive_candidates:
                target = archive_dir / src.name
                if target.exists():
                    stem = src.stem
                    ext = src.suffix
                    ts = dt.strftime("%Y%m%d_%H%M%S")
                    target = archive_dir / f"{stem}_{ts}{ext}"
                    counter = 1
                    while target.exists():
                        target = archive_dir / f"{stem}_{ts}_{counter}{ext}"
                        counter += 1
                shutil.move(str(src), str(target))
                archived_names.append(target.name)
        (flashbox_dir / dst_report_name).write_text(stamped_md, encoding="utf-8")
        if preview_src is not None and dst_preview_name is not None:
            shutil.copy2(str(preview_src), str(flashbox_dir / dst_preview_name))
    else:
        archived_names = [p.name for p in archive_candidates]

    uploaded = [dst_report_name] + ([dst_preview_name] if dst_preview_name else [])
    rel_dir = f"{flashbox_dir.name}/" if flashbox_dir.name else "00_Flash_Box/"
    receipt = format_receipt(tname, round_num, hhmm, rel_dir, uploaded, summary)
    return receipt, archived_names, uploaded


def run_self_test() -> int:
    print("[self-test] Running flashbox_report.py tests (isolated tempdir only)...")
    failures: List[str] = []

    def check(name: str, ok: bool, detail: str = "") -> None:
        if ok:
            print(f"  PASS: {name}")
        else:
            msg = f"  FAIL: {name}" + (f" ({detail})" if detail else "")
            print(msg)
            failures.append(msg)

    fixed_dt = datetime(2026, 12, 25, 22, 45)
    with tempfile.TemporaryDirectory(prefix="flashbox_test_") as td:
        base = Path(td)
        fb = base / "00_Flash_Box"
        personal = base / "02_Personal"
        fb.mkdir()
        personal.mkdir()

        # Seed existing files
        (fb / "opendst_N0_report.md").write_text("Round 1 | 2026-12-25 20:00\n\nold\n", encoding="utf-8")
        (fb / "opendst_N0_preview.png").write_bytes(b"oldpng")
        (fb / "unrelated_note.md").write_text("keep me\n", encoding="utf-8")
        (personal / "secret.txt").write_text("never touch\n", encoding="utf-8")

        src_md = base / "src.md"
        src_md.write_text("# Stage N0 Report\n\nAll gates green.\n", encoding="utf-8")
        small_png = base / "small.png"
        small_png.write_bytes(b"\x89PNG\r\n\x1a\n" + b"0" * 64)
        big_png = base / "big.png"
        big_png.write_bytes(b"x" * (MAX_PREVIEW_BYTES + 1))

        # 1. Refuse 02_Personal
        refused = False
        try:
            deliver_report("N0", 2, src_md, personal, "bad target", now=fixed_dt)
        except ValueError:
            refused = True
        check("refuses_02_personal", refused)

        # 2. Reject oversize PNG BEFORE archiving existing files
        rejected = False
        try:
            deliver_report("N0", 2, src_md, fb, "oversize test", preview_src=big_png, now=fixed_dt)
        except ValueError:
            rejected = True
        check("oversize_png_rejected", rejected and (fb / "opendst_N0_report.md").is_file() and not (fb / "_Archive").exists())

        # 3. Dry-run mutates nothing
        receipt_dry, arch_dry, _ = deliver_report("N0", 2, src_md, fb, "dry run", preview_src=small_png, dry_run=True, now=fixed_dt)
        check("dry_run_no_mutation", "opendst_N0_report.md" in arch_dry and not (fb / "_Archive").exists() and len(receipt_dry.splitlines()) == 4)

        # 4. Real delivery archives old, stamps line 1, copies small PNG, keeps unrelated & 02_Personal intact
        receipt, arch, uploaded = deliver_report("N0", 2, src_md, fb, "N0 isolation green", preview_src=small_png, now=fixed_dt)
        check("archived_old_files", set(arch) == {"opendst_N0_report.md", "opendst_N0_preview.png"} and (fb / "_Archive" / "opendst_N0_report.md").is_file(), str(arch))
        check("unrelated_and_personal_untouched", (fb / "unrelated_note.md").is_file() and (personal / "secret.txt").is_file())
        out_md = (fb / "opendst_N0_report.md").read_text(encoding="utf-8")
        check("round_header_stamped", out_md.startswith("Round 2 | 2026-12-25 22:45\n\n# Stage N0 Report"), repr(out_md[:60]))
        check("uploaded_files_present", uploaded == ["opendst_N0_report.md", "opendst_N0_preview.png"] and (fb / "opendst_N0_preview.png").is_file())

        rlines = receipt.splitlines()
        check(
            "receipt_strict_4_lines",
            len(rlines) == 4
            and rlines[0] == "【云审凭条】#OpenDST-N0 (Round 2 | 22:45)"
            and rlines[1] == "- 路径：00_Flash_Box/"
            and rlines[2] == "- 文件：opendst_N0_report.md, opendst_N0_preview.png"
            and rlines[3] == "- 摘要：N0 isolation green",
            repr(receipt),
        )

        # 5. Existing Round header replaced (no duplicate Round line)
        src_stamped = base / "src_stamped.md"
        src_stamped.write_text("Round 1 | 2026-12-25 19:00\n\n# Body\n", encoding="utf-8")
        deliver_report("N1", 3, src_stamped, fb, "N1 update", now=fixed_dt)
        n1_lines = (fb / "opendst_N1_report.md").read_text(encoding="utf-8").splitlines()
        check("replace_existing_round_header", n1_lines[0] == "Round 3 | 2026-12-25 22:45" and not any(l.startswith("Round 1") for l in n1_lines), str(n1_lines))

    if failures:
        print(f"[self-test] FAILED ({len(failures)} failures)")
        return 1
    print("[self-test] ALL CHECKS PASSED (9/9)")
    return 0


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="OpenDST v0.4 00_Flash_Box report & receipt delivery helper")
    parser.add_argument("--stage", type=str, default=None, help="Stage identifier (e.g. N0, N1, N2)")
    parser.add_argument("--round", type=int, default=None, help="Round number (>= 1)")
    parser.add_argument("--report", type=Path, default=None, help="Source markdown report path")
    parser.add_argument("--preview", type=Path, default=None, help="Optional preview PNG (<= 2 MB)")
    parser.add_argument("--flashbox-dir", type=Path, default=DEFAULT_FLASHBOX, help="Target 00_Flash_Box directory")
    parser.add_argument("--summary", type=str, default=None, help="One-line summary for cloud-review receipt")
    parser.add_argument("--task-name", type=str, default=None, help="Optional receipt task name (default: OpenDST-<stage>)")
    parser.add_argument("--dry-run", action="store_true", help="Validate and preview actions without writing/moving")
    parser.add_argument("--self-test", action="store_true", help="Run isolated temp-directory self-tests")
    args = parser.parse_args(argv)

    if args.self_test:
        return run_self_test()

    missing = [k for k in ("stage", "round", "report", "summary") if getattr(args, k) is None]
    if missing:
        print(f"ERROR: Missing required arguments: {', '.join('--' + m for m in missing)}", file=sys.stderr)
        return 2

    try:
        receipt, archived, uploaded = deliver_report(
            stage=args.stage,
            round_num=args.round,
            report_src=args.report,
            flashbox_dir=args.flashbox_dir,
            summary=args.summary,
            preview_src=args.preview,
            task_name=args.task_name,
            dry_run=args.dry_run,
        )
    except Exception as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1

    if args.dry_run:
        print(f"[DRY-RUN] Would archive: {archived}")
        print(f"[DRY-RUN] Would upload: {uploaded}")
    else:
        if archived:
            print(f"Archived to _Archive/: {', '.join(archived)}")
        print(f"Delivered to {args.flashbox_dir}: {', '.join(uploaded)}")
    print("```text")
    print(receipt)
    print("```")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
