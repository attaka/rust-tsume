#!/usr/bin/env python3
"""Summarize Phase B / B-2 benchmark CSVs into Markdown tables using medians."""
import csv
import statistics
import sys
from collections import defaultdict
from pathlib import Path


def med_float(vals: list[str]) -> float | None:
    nums = [float(v) for v in vals if v != "" and v is not None]
    return statistics.median(nums) if nums else None


def minmax_float(vals: list[str]) -> tuple[float, float] | None:
    nums = [float(v) for v in vals if v != "" and v is not None]
    return (min(nums), max(nums)) if nums else None


def fmt_med(vals: list[str], dec: int = 1) -> str:
    m = med_float(vals)
    return "-" if m is None else f"{m:.{dec}f}"


def main() -> int:
    if len(sys.argv) < 2:
        sys.exit(f"usage: {sys.argv[0]} <results.csv> [...]")

    groups: dict[tuple, list[dict]] = defaultdict(list)
    for arg in sys.argv[1:]:
        with Path(arg).open(newline="") as f:
            for row in csv.DictReader(f):
                key = (
                    row.get("problem", ""),
                    row.get("config", ""),
                    row.get("policy", "default"),
                    row.get("proof_only", "0"),
                    row.get("cache_phase", ""),
                )
                groups[key].append(row)

    headers = [
        "problem", "cfg", "policy", "po", "phase", "n", "verdict",
        "med_total_ms", "min..max_total_ms", "med_proof_ms", "med_post_ms",
        "med_rebuild_ms", "med_clone_ms", "med_clone_nodes",
        "med_andor_ms", "med_rss_mb", "rebuilt_rate",
    ]
    print("| " + " | ".join(headers) + " |")
    print("|" + "|".join(["---"] * 7 + ["---:"] * (len(headers) - 7)) + "|")

    for key, rows in sorted(groups.items()):
        problem, cfg, policy, po, phase = key
        verdicts = "/".join(sorted({r.get("verdict", "") for r in rows}))
        mm = minmax_float([r.get("total_ms", "") for r in rows])
        mm_str = "-" if mm is None else f"{mm[0]:.0f}..{mm[1]:.0f}"
        rebuilt_vals = [int(r["pp_root_rebuilt"]) for r in rows if r.get("pp_root_rebuilt", "") != ""]
        rebuilt_rate = f"{sum(rebuilt_vals)}/{len(rebuilt_vals)}" if rebuilt_vals else "-"
        cols = [
            problem,
            cfg,
            policy,
            po,
            phase,
            str(len(rows)),
            verdicts,
            fmt_med([r.get("total_ms", "") for r in rows], 0),
            mm_str,
            fmt_med([r.get("proof_ms", "") for r in rows], 0),
            fmt_med([r.get("post_ms", "") for r in rows], 0),
            fmt_med([r.get("root_rebuild_ms", "") for r in rows], 2),
            fmt_med([r.get("rebuild_clone_ms", "") for r in rows], 2),
            fmt_med([r.get("rebuild_clone_nodes", "") for r in rows], 0),
            fmt_med([r.get("refine_andor_ms", "") for r in rows], 2),
            fmt_med([r.get("peak_rss_mb", "") for r in rows], 1),
            rebuilt_rate,
        ]
        print("| " + " | ".join(cols) + " |")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
