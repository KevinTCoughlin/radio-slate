#!/usr/bin/env python3
"""Summarize per-crate and per-module line & region coverage from llvm-cov JSON.

Modeled after ShoutKit iOS's coverage_summary.py and ShoutKit Android's JaCoCo
line-coverage gate: renders a Markdown step-summary table for GitHub Actions and
optionally enforces a minimum workspace or core-crate coverage threshold.
"""

from __future__ import annotations

import argparse
import json
import pathlib
import sys

GROUPS: list[tuple[str, str]] = [
    ("shoutkit-core", "crates/shoutkit-core/src/"),
    ("shoutkit-core-ffi", "crates/shoutkit-core-ffi/src/"),
    ("radio-slate / domain", "src/domain/"),
    ("radio-slate / application", "src/application/"),
    ("radio-slate / infrastructure", "src/infrastructure/"),
    ("radio-slate / ui", "src/ui/"),
    ("radio-slate / desktop", "src/desktop/"),
    ("radio-slate / config", "src/config.rs"),
]


def classify(filename: str, repo_root: str) -> str | None:
    rel = filename
    if filename.startswith(repo_root):
        rel = filename[len(repo_root) :].lstrip("/")
    for label, prefix in GROUPS:
        if prefix.endswith("/") and rel.startswith(prefix):
            return label
        if not prefix.endswith("/") and rel == prefix:
            return label
    if rel.startswith("src/"):
        return "radio-slate / other"
    return None


def summarize(payload: dict, repo_root: str) -> dict[str, list[int]]:
    # [lines_covered, lines_total, regions_covered, regions_total]
    stats: dict[str, list[int]] = {label: [0, 0, 0, 0] for label, _ in GROUPS}
    for datum in payload.get("data", []):
        for entry in datum.get("files", []):
            group = classify(entry.get("filename", ""), repo_root)
            if group is None:
                continue
            bucket = stats.setdefault(group, [0, 0, 0, 0])
            summary = entry.get("summary", {})
            lines = summary.get("lines", {})
            regions = summary.get("regions", {})
            bucket[0] += lines.get("covered", 0)
            bucket[1] += lines.get("count", 0)
            bucket[2] += regions.get("covered", 0)
            bucket[3] += regions.get("count", 0)
    return stats


def pct(covered: int, total: int) -> float:
    return (covered / total * 100.0) if total else 0.0


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("json_path", type=pathlib.Path, help="Path to llvm-cov JSON export")
    parser.add_argument("--repo-root", default=str(pathlib.Path.cwd()), help="Workspace root")
    parser.add_argument("--min-pct", type=float, default=0.0, help="Minimum workspace line %% gate")
    parser.add_argument("--min-core-pct", type=float, default=0.0, help="Minimum shoutkit-core line %% gate")
    args = parser.parse_args(argv)

    with args.json_path.open() as handle:
        payload = json.load(handle)

    repo_root = str(pathlib.Path(args.repo_root).resolve())
    stats = summarize(payload, repo_root)

    print("### Rust Test Coverage")
    print()
    print("| Crate / Module | Lines Covered | Lines Total | Line % | Region % |")
    print("|---|---:|---:|---:|---:|")

    total_lc = total_lt = total_rc = total_rt = 0
    for label, (lc, lt, rc, rt) in stats.items():
        if lt == 0 and label == "radio-slate / other":
            continue
        total_lc += lc
        total_lt += lt
        total_rc += rc
        total_rt += rt
        line_str = f"{pct(lc, lt):.1f}%" if lt else "no data"
        reg_str = f"{pct(rc, rt):.1f}%" if rt else "no data"
        print(f"| {label} | {lc} | {lt} | {line_str} | {reg_str} |")

    total_line_pct = pct(total_lc, total_lt)
    total_reg_pct = pct(total_rc, total_rt)
    print(f"| **Total** | **{total_lc}** | **{total_lt}** | **{total_line_pct:.1f}%** | **{total_reg_pct:.1f}%** |")

    if total_lt == 0:
        print("::error::No executable line coverage data recorded", file=sys.stderr)
        return 1

    core_lc, core_lt = stats.get("shoutkit-core", [0, 0, 0, 0])[:2]
    core_pct = pct(core_lc, core_lt)

    if args.min_pct > 0 and total_line_pct < args.min_pct:
        print(
            f"::error::Workspace line coverage {total_line_pct:.1f}% is below {args.min_pct:.1f}% gate",
            file=sys.stderr,
        )
        return 1
    if args.min_core_pct > 0 and core_pct < args.min_core_pct:
        print(
            f"::error::shoutkit-core line coverage {core_pct:.1f}% is below {args.min_core_pct:.1f}% gate",
            file=sys.stderr,
        )
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
