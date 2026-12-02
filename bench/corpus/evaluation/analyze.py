#!/usr/bin/env python3
"""Classify corpus evaluation results into categories A-E and aggregate.

Definitions (pre-registered, Issue #25):
  solved(engine) := verdict == 'mate'
  A: (kho or shtsume solved) and rt not solved
  B: rt solved and neither kho nor shtsume solved
  C: rt solved and rt_wall > 10 * min(other solved walls)
  D: rt solved and rt_wall * 10 < min(other solved walls)   [others solved]
  E: no engine solved
  nomate returned by any engine on a corpus work := flagged as suspect
  (corpus works are published mate compositions; a nomate claim needs
   individual follow-up, incl. possible flawed/extra-mate works).
Newly solved by rt := rt mate in this run and corpus ledger rt == '未検証'.
"""
import csv, json, sys, collections

CORPUS = "/home/hatch/workspace/shogi/benchmark-corpus/corpus_full_local.csv"
RESULTS = sys.argv[1] if len(sys.argv) > 1 else "/home/hatch/workspace/shogi/corpus-eval/results/dev_all.csv"
OUTCSV = sys.argv[2] if len(sys.argv) > 2 else "/home/hatch/workspace/shogi/corpus-eval/results/classification.csv"

ledger = {r["id"]: r for r in csv.DictReader(open(CORPUS))}
res = collections.defaultdict(dict)
for r in csv.DictReader(open(RESULTS)):
    res[r["id"]][r["engine"]] = r

def solved(e):
    return e and e.get("verdict") == "mate"

def wall(e):
    try:
        return float(e.get("wall_s") or 1e18)
    except ValueError:
        return 1e18

rows_out = []
agg = collections.Counter()
band_agg = collections.defaultdict(collections.Counter)
newly = []
suspects = []
incomplete = []
for wid, eng in sorted(res.items()):
    if not all(k in eng for k in ("rt", "kho", "shtsume")):
        incomplete.append(wid)
        continue
    led = ledger.get(wid, {})
    rt, kho, sht = eng.get("rt"), eng.get("kho"), eng.get("shtsume")
    s_rt, s_kho, s_sht = solved(rt), solved(kho), solved(sht)
    cats = []
    if (s_kho or s_sht) and not s_rt:
        cats.append("A")
    if s_rt and not s_kho and not s_sht:
        cats.append("B")
    others = [wall(e) for e, s in ((kho, s_kho), (sht, s_sht)) if s]
    if s_rt and others:
        fastest_other = min(others)
        if wall(rt) > 10 * fastest_other:
            cats.append("C")
        if wall(rt) * 10 < fastest_other:
            cats.append("D")
    if not (s_rt or s_kho or s_sht):
        cats.append("E")
    for c in cats:
        agg[c] += 1
        band_agg[led.get("band", "?")][c] += 1
    for name, e in (("rt", rt), ("kho", kho), ("shtsume", sht)):
        if e and e.get("verdict") == "nomate":
            suspects.append((wid, name))
    prior_rt = led.get("rt", "")
    is_new = s_rt and prior_rt == "未検証"
    if is_new:
        newly.append((wid, led.get("author", ""), led.get("title", ""),
                      led.get("nominal_plies_primary", ""), rt.get("found_plies", ""),
                      rt.get("wall_s", "")))
    rows_out.append({
        "id": wid, "title": led.get("title", ""), "author": led.get("author", ""),
        "band": led.get("band", ""), "nominal_plies": led.get("nominal_plies_primary", ""),
        "split": led.get("split", ""),
        "rt_verdict": rt.get("verdict", "") if rt else "not_run",
        "rt_wall_s": rt.get("wall_s", "") if rt else "",
        "rt_found_plies": rt.get("found_plies", "") if rt else "",
        "rt_visits": rt.get("visits", "") if rt else "",
        "rt_rss_mb": rt.get("peak_rss_mb", "") if rt else "",
        "kho_verdict": kho.get("verdict", "") if kho else "not_run",
        "kho_wall_s": kho.get("wall_s", "") if kho else "",
        "kho_found_plies": kho.get("found_plies", "") if kho else "",
        "kho_rss_mb": kho.get("peak_rss_mb", "") if kho else "",
        "shtsume_verdict": sht.get("verdict", "") if sht else "not_run",
        "shtsume_wall_s": sht.get("wall_s", "") if sht else "",
        "shtsume_found_plies": sht.get("found_plies", "") if sht else "",
        "shtsume_rss_mb": sht.get("peak_rss_mb", "") if sht else "",
        "categories": ";".join(cats),
        "rt_newly_solved": "1" if is_new else "",
    })

with open(OUTCSV, "w", newline="") as f:
    w = csv.DictWriter(f, fieldnames=list(rows_out[0].keys()))
    w.writeheader()
    w.writerows(rows_out)

n = len(rows_out)
rates = {}
for name, key in (("rt", "rt_verdict"), ("kho", "kho_verdict"), ("shtsume", "shtsume_verdict")):
    rates[name] = sum(1 for r in rows_out if r[key] == "mate")
print(f"works evaluated (complete, all 3 engines): {n}")
print(f"incomplete works excluded: {incomplete}")
print(f"solved: rt={rates['rt']} kho={rates['kho']} shtsume={rates['shtsume']}")
print("categories:", dict(agg))
print("by band:", {b: dict(c) for b, c in band_agg.items()})
print(f"nomate suspects (engine claimed nomate on a mate work): {suspects}")
print(f"rt newly solved: {len(newly)}")
for t in newly:
    print("  NEW", t)
json.dump({"n": n, "rates": rates, "categories": dict(agg),
           "band_categories": {b: dict(c) for b, c in band_agg.items()},
           "suspects": suspects, "newly": newly},
          open(OUTCSV + ".summary.json", "w"), ensure_ascii=False, indent=1)
