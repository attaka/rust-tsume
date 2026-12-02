import csv
import os
import subprocess
from pathlib import Path

ROOT = Path("/Users/ataka/.gemini/antigravity/scratch/rust-tsume")
RUNNER = ROOT / "target/release/examples/bench_one"
OUT = ROOT / "bench/results/stage5_5_tt_long.csv"

def load_sfens():
    sfens = {}
    for tsv in [ROOT / "bench/problems_phase_t.tsv", ROOT / "bench/problems_heldout_stage5.tsv"]:
        for line in tsv.read_text().splitlines():
            line = line.strip()
            if not line or line.startswith("#"):
                continue
            parts = line.split("\t")
            sfens[parts[0]] = parts[2]
    return sfens

SFENS = load_sfens()

RUNS = [
    ("okamura-2004", 256, 60000),
    ("okamura-2004", 1024, 60000),
    ("okamura-2004", 2048, 60000),
    ("okamura-2004", 1024, 120000),
    ("zuko_100_kotobuki", 1024, 60000),
    ("hard_fg01_minusR", 1024, 30000),
    ("hard_fg02_minusB", 1024, 30000),
    ("hard_fg04_minusB", 1024, 30000),
]

rows = []
for prob, tt_mb, dl_ms in RUNS:
    env = dict(os.environ)
    env.update({
        "RT_TT_ENGINE": "1",
        "RT_DELAYED_INTER": "1",
        "RT_TT_DCE": "0",
        "RT_TT_LEMMAS": "0",
        "RT_TT_THREADS": "8",
        "RT_TT_MB": str(tt_mb),
        "RT_BENCH_SFEN": SFENS[prob],
        "RT_BENCH_DEADLINE_MS": str(dl_ms),
        "RT_BENCH_SOLVE_MODE": "proof_dag_only",
        "RT_BENCH_VISIT_BUDGET": "2000000000",
    })
    res = subprocess.run(
        [str(RUNNER)],
        env=env,
        capture_output=True,
        text=True,
        timeout=(dl_ms // 1000) + 30,
    )
    kv = {}
    for line in res.stdout.splitlines():
        if line.startswith("BENCH1\t"):
            kv = dict(p.split("=", 1) for p in line.split("\t")[1:])
            break
    visits = int(kv.get("visits", 0))
    proof_ms = int(kv.get("proof_ms", 0))
    vps = int(visits * 1000 / max(proof_ms, 1))
    row = {
        "problem": prob,
        "threads": 8,
        "tt_mb": tt_mb,
        "deadline_ms": dl_ms,
        "verdict": kv.get("verdict", "err"),
        "pvlen": kv.get("pvlen", "-1"),
        "proof_ms": proof_ms,
        "visits": visits,
        "vps": vps,
        "tt_entries": kv.get("nodes", "0"),
        "max_depth": kv.get("max_depth", "0"),
        "dom_hits": kv.get("dom_hits", "0"),
        "peak_rss_mb": f"{int(kv.get('peak_rss_kb', 0)) / 1024.0:.1f}",
    }
    rows.append(row)
    print(
        f"DONE {prob:18s} tt={tt_mb:4d}MB dl={dl_ms:6d}ms -> "
        f"{row['verdict']:7s} proof_ms={proof_ms:6d} visits={visits:10d} vps={vps:8d} "
        f"entries={row['tt_entries']} depth={row['max_depth']} rss={row['peak_rss_mb']}MB",
        flush=True,
    )

with OUT.open("w", newline="") as f:
    w = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
    w.writeheader()
    w.writerows(rows)
print(f"WROTE {OUT}", flush=True)
