#!/usr/bin/env python3
"""Sakui-restoration agreement measurement (Issue #59).

Blind-solves each corpus work with the current rt (bench_one, config
"tt" = RT_TT_ENGINE=1, band time limits, serial) and compares the
solver's own principal variation against the composer's line
(作意, kanju-database kif_line) -- the sakui is used ONLY for scoring,
never as search input.

Two comparisons per work:
  * nominal: rt's mudaai-filtered PV (FILTERED_PV, public-count
    semantics) vs the sakui line.
  * strict:  rt's raw PV vs the sakui line.

Inputs : a LOCAL corpus CSV with sfen + sakui_usi columns
         (never published; SFEN / sakui full text stay local).
Outputs: a LOCAL results CSV (includes rt PVs) and a SUMMARY CSV
         (ids + metadata + metrics only; safe to publish).

Usage:
  sakui_agreement.py --corpus sakui_corpus_v1_local.csv \
      --bin /path/to/examples/bench_one \
      --out-local sakui_v1_results_local.csv \
      --out-summary sakui_agreement_v1.csv [--only z076,z147]
"""
import argparse, csv, os, subprocess, sys, time

BAND_LIMIT = {"短編": 60, "中編": 120, "長編": 180, "超長編": 300}


def compare(rt_line, sakui):
    """Index-wise comparison of two USI move sequences from the same
    initial position. Returns (matches, common_prefix, first_divergence,
    side) where first_divergence is 1-based, None when identical, and
    side is attacker (odd ply) / defender (even ply) / length (one line
    is a strict prefix of the other)."""
    n = min(len(rt_line), len(sakui))
    matches = sum(1 for i in range(n) if rt_line[i] == sakui[i])
    prefix = 0
    for i in range(n):
        if rt_line[i] == sakui[i]:
            prefix += 1
        else:
            break
    if len(rt_line) == len(sakui) and prefix == len(sakui):
        return matches, prefix, None, "none"
    if prefix == n:  # one is a prefix of the other
        return matches, prefix, n + 1, "length"
    div = prefix + 1
    return matches, prefix, div, ("attacker" if div % 2 == 1 else "defender")


def classify(exact_nominal, side):
    if exact_nominal:
        return "exact"
    if side == "length":
        return "prefix"
    return "diverge_" + side  # diverge_attacker / diverge_defender


def run_one(binpath, row, limit_s):
    env = dict(os.environ)
    for k in list(env):
        if k.startswith("RT_"):
            env.pop(k)
    env["RT_TT_ENGINE"] = "1"
    env["RT_BENCH_SFEN"] = row["sfen"]
    env["RT_BENCH_DEADLINE_MS"] = str(limit_s * 1000)
    env["RT_BENCH_PRINT_PV"] = "1"
    t0 = time.time()
    try:
        p = subprocess.run([binpath], env=env, capture_output=True, text=True,
                           timeout=limit_s + 90)
        text = p.stdout + p.stderr
    except subprocess.TimeoutExpired:
        text = ""
    wall = time.time() - t0
    bench, raw_pv, filt = {}, None, None
    for line in text.splitlines():
        if line.startswith("BENCH1"):
            bench = dict(kv.split("=", 1) for kv in line.split("\t")[1:] if "=" in kv)
        elif line.startswith("PV\t"):
            raw_pv = line.split("\t")[2].split() if len(line.split("\t")) > 2 else []
        elif line.startswith("FILTERED_PV\t"):
            parts = line.split("\t")
            meta = dict(kv.split("=", 1) for kv in parts[1:-1] if "=" in kv)
            filt = (parts[-1].split() if parts[-1] else [], meta)
    return bench, raw_pv, filt, wall


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--corpus", required=True)
    ap.add_argument("--bin", required=True)
    ap.add_argument("--out-local", required=True)
    ap.add_argument("--out-summary", required=True)
    ap.add_argument("--only", default="")
    args = ap.parse_args()

    rows = [r for r in csv.DictReader(open(args.corpus)) if r["v1_run"] == "1"]
    if args.only:
        keep = set(args.only.split(","))
        rows = [r for r in rows if r["id"] in keep]
    local_rows, summary_rows = [], []
    for row in rows:
        limit = BAND_LIMIT.get(row["band"], 120)
        bench, raw_pv, filt, wall = run_one(args.bin, row, limit)
        sakui = row["sakui_usi"].split()
        verdict = bench.get("verdict", "error/timeout")
        rec = {"id": row["id"], "title": row["title"], "author": row["author"],
               "band": row["band"], "split": row["split"], "nominal": row["nominal"],
               "uniqueness_class": row["uniqueness_class"], "verdict": verdict,
               "limit_s": limit, "wall_s": f"{wall:.1f}"}
        if verdict == "mate" and raw_pv is not None and filt is not None:
            filt_pv, fmeta = filt
            m_n, cp_n, div_n, side_n = compare(filt_pv, sakui)
            m_s, cp_s, div_s, side_s = compare(raw_pv, sakui)
            exact_n = (filt_pv == sakui)
            rec.update({
                "len_rt_raw": len(raw_pv), "len_rt_filtered": len(filt_pv),
                "removed_pairs": fmeta.get("removed", ""),
                "filtered_verified": fmeta.get("verified", ""),
                "proven_bound": bench.get("proven_bound", ""),
                "pv_minimal": bench.get("pv_minimal", ""),
                "total_ms": bench.get("total_ms", ""), "visits": bench.get("visits", ""),
                "exact_nominal": int(exact_n), "exact_strict": int(raw_pv == sakui),
                "ply_match_rate_nominal_pct": f"{100.0 * m_n / len(sakui):.1f}",
                "ply_match_rate_strict_pct": f"{100.0 * m_s / len(sakui):.1f}",
                "common_prefix_len": cp_n,
                "first_divergence_ply": (div_n if div_n is not None else ""),
                "divergence_side": side_n,
                "class": classify(exact_n, side_n),
                "rt_raw_usi": " ".join(raw_pv), "rt_filtered_usi": " ".join(filt_pv),
            })
        else:
            rec.update({"len_rt_raw": "", "len_rt_filtered": "", "removed_pairs": "",
                        "filtered_verified": "", "proven_bound": bench.get("proven_bound", ""),
                        "pv_minimal": "", "total_ms": bench.get("total_ms", ""),
                        "visits": bench.get("visits", ""), "exact_nominal": "",
                        "exact_strict": "", "ply_match_rate_nominal_pct": "",
                        "ply_match_rate_strict_pct": "", "common_prefix_len": "",
                        "first_divergence_ply": "", "divergence_side": "",
                        "class": "not_solved", "rt_raw_usi": "", "rt_filtered_usi": ""})
        local_rows.append(rec)
        summary_rows.append({k: v for k, v in rec.items()
                             if k not in ("rt_raw_usi", "rt_filtered_usi")})
        print(rec["id"], rec["verdict"], "class=" + rec["class"],
              "exact_nominal=" + str(rec["exact_nominal"]),
              "rate=" + str(rec["ply_match_rate_nominal_pct"]), flush=True)

    with open(args.out_local, "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(local_rows[0].keys()))
        w.writeheader(); w.writerows(local_rows)
    with open(args.out_summary, "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(summary_rows[0].keys()))
        w.writeheader(); w.writerows(summary_rows)

    solved = [r for r in summary_rows if r["class"] != "not_solved"]
    if solved:
        exact = sum(1 for r in solved if r["exact_nominal"] == 1)
        mean_rate = sum(float(r["ply_match_rate_nominal_pct"]) for r in solved) / len(solved)
        print(f"SUMMARY solved={len(solved)}/{len(summary_rows)} "
              f"exact_nominal={exact} ({100.0*exact/len(solved):.1f}%) "
              f"mean_ply_match_nominal={mean_rate:.1f}%")
    else:
        print("SUMMARY no solved works")


if __name__ == "__main__":
    main()
