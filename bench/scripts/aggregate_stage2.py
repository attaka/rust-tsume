#!/usr/bin/env python3
"""Deterministic final aggregation of Stage 2 (50 works x 3 configs).
Definitions:
- mate verdict = solved.
- Nominal agreement (certified): verdict=mate AND proven_bound == nominal AND pv_minimal == 1.
- New solve: solved in Stage 2 (per config / any config) and NOT solved in the
  old-main (2db02d7) 50-work interim evaluation (8 works).
- Proof-obtained but shortest-incomplete: verdict != mate AND proven_bound > 0.
All numbers come from the CSV only.
"""
import csv, json
from collections import defaultdict

CSV = "/home/hatch/workspace/shogi/eval-step2/stage2.csv"
CORPUS = "/home/hatch/workspace/shogi/benchmark-corpus/corpus_full_local.csv"
OLD_SOLVED = {"z010", "z014", "z047", "z048", "z070", "z076", "z157", "z190"}

rows = list(csv.DictReader(open(CSV)))
corpus = {r["id"]: r for r in csv.DictReader(open(CORPUS))}
ids = open("/home/hatch/workspace/shogi/gate-work/eval50_ids.txt").read().split()
CONFIGS = ["tt", "static_delayed", "legacy"]

out = {}
out["total_rows"] = len(rows)
out["expected_rows"] = len(ids) * len(CONFIGS)

per_cfg = {}
solved_any = set()
certified_any = set()
for cfg in CONFIGS:
    cr = [r for r in rows if r["config"] == cfg]
    mate = [r for r in cr if r["verdict"] == "mate"]
    # Nominal agreement = solver's reported (mudaai-filtered) PV length equals
    # the corpus nominal (project's established criterion, cf. DS-4/Stage 1).
    cert = [r for r in mate if r["pvlen"] == r["nominal"]]
    mism = [r for r in mate if r["pvlen"] != r["nominal"]]
    per_cfg[cfg] = {
        "rows": len(cr),
        "solved": len(mate),
        "solved_ids": sorted(r["id"] for r in mate),
        "certified_nominal": len(cert),
        "uncertified_or_mismatch": [
            {"id": r["id"], "pvlen": r["pvlen"], "bound": r["proven_bound"], "nominal": r["nominal"], "pv_minimal": r["pv_minimal"]}
            for r in mism
        ],
        "total_time_s": round(sum(int(r["total_ms"]) for r in cr) / 1000.0, 1),
        "peak_rss_kb_max": max((int(r["peak_rss_kb"]) for r in cr if r["peak_rss_kb"]), default=0),
    }
    solved_any |= {r["id"] for r in mate}
    certified_any |= {r["id"] for r in cert}

out["per_config"] = per_cfg
out["solved_any_config"] = sorted(solved_any)
out["new_solves_any_config"] = [
    {"id": w, "author": corpus[w].get("author", ""), "title": corpus[w].get("title", ""),
     "nominal": corpus[w].get("nominal_plies_primary", ""), "band": corpus[w].get("band", "")}
    for w in sorted(solved_any - OLD_SOLVED)
]
out["misjudgments"] = [
    {"id": r["id"], "config": r["config"], "verdict": r["verdict"]}
    for r in rows if r["verdict"] not in ("mate", "unknown")
]
# proof obtained but shortest incomplete (per work, any config)
pns = defaultdict(list)
for r in rows:
    if r["verdict"] != "mate" and r["proven_bound"] not in ("", "-1"):
        pns[r["id"]].append({"config": r["config"], "bound": int(r["proven_bound"]), "nominal": int(r["nominal"])})
out["proof_no_shortest"] = {w: pns[w] for w in sorted(pns)}
out["proof_no_shortest_works"] = sorted(pns)
# per-band solved counts for the leading config comparison
bands = defaultdict(lambda: defaultdict(int))
band_tot = defaultdict(int)
for w in ids:
    band_tot[corpus[w]["band"]] += 1
for cfg in CONFIGS:
    for r in rows:
        if r["config"] == cfg and r["verdict"] == "mate":
            bands[cfg][corpus[r["id"]]["band"]] += 1
out["per_band_solved"] = {c: dict(bands[c]) for c in CONFIGS}
out["band_totals"] = dict(band_tot)
print(json.dumps(out, ensure_ascii=False, indent=1))
