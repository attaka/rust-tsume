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
                    row.get("dominance", "1"),
                    row.get("keep_proofs", "1"),
                    row.get("root_rebuild_nodes", ""),
                    row.get("root_rebuild_ms_cap", ""),
                    row.get("solve_mode", ""),
                    row.get("min_policy", ""),
                    row.get("disproof_seed", ""),
                    row.get("cache_phase", ""),
                )
                groups[key].append(row)

    headers = [
        "problem", "cfg", "policy", "mode", "po", "kp", "rrb", "min_pol", "seed", "phase", "n", "verdict",
        "med_total_ms", "min..max_total_ms", "med_proof_ms", "med_post_ms",
        "med_rebuild_ms", "med_andor_ms", "med_min_iters", "med_min_visits",
        "med_min_d_hits", "med_seeded", "med_dag_nodes", "med_dag_kb",
        "med_rss_mb", "direct_rate", "rebuilt_rate", "warm_hit_rate",
    ]
    print("| " + " | ".join(headers) + " |")
    print("|" + "|".join(["---"] * 12 + ["---:"] * (len(headers) - 12)) + "|")

    def rate(rows: list[dict], col: str) -> str:
        vals = [int(r[col]) for r in rows if r.get(col, "") != ""]
        return f"{sum(vals)}/{len(vals)}" if vals else "-"

    for key, rows in sorted(groups.items()):
        problem, cfg, policy, po, _dom, kp, rrb, _rrb_ms, solve_mode, min_policy, disproof_seed, phase = key
        verdicts = "/".join(sorted({r.get("verdict", "") for r in rows}))
        mm = minmax_float([r.get("total_ms", "") for r in rows])
        mm_str = "-" if mm is None else f"{mm[0]:.0f}..{mm[1]:.0f}"
        dag_kb_vals = [
            f"{float(r['proof_dag_bytes']) / 1024.0:.2f}"
            for r in rows
            if r.get("proof_dag_bytes", "") != ""
        ]
        cols = [
            problem,
            cfg,
            policy,
            solve_mode or ("proof_only" if po == "1" else "full"),
            po,
            kp,
            rrb or "-",
            min_policy or "-",
            disproof_seed or "-",
            phase,
            str(len(rows)),
            verdicts,
            fmt_med([r.get("total_ms", "") for r in rows], 0),
            mm_str,
            fmt_med([r.get("proof_ms", "") for r in rows], 0),
            fmt_med([r.get("post_ms", "") for r in rows], 0),
            fmt_med([r.get("root_rebuild_ms", "") for r in rows], 2),
            fmt_med([r.get("refine_andor_ms", "") for r in rows], 2),
            fmt_med([r.get("min_iters", "") for r in rows], 0),
            fmt_med([r.get("min_visits", "") for r in rows], 0),
            fmt_med([r.get("min_disproof_hits", "") for r in rows], 0),
            fmt_med([r.get("min_seeded_disproofs", "") for r in rows], 0),
            fmt_med([r.get("proof_dag_nodes", "") for r in rows], 0),
            fmt_med(dag_kb_vals, 1),
            fmt_med([r.get("peak_rss_mb", "") for r in rows], 1),
            rate(rows, "root_extracted_direct"),
            rate(rows, "pp_root_rebuilt"),
            rate(rows, "warm_pp_hit"),
        ]
        print("| " + " | ".join(cols) + " |")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
