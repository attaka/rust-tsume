import csv
import os
import subprocess
from pathlib import Path

ROOT = Path("/Users/ataka/.gemini/antigravity/scratch/rust-tsume")
RUNNER = ROOT / "target/release/examples/bench_one"


def load_tsv(path: Path):
    items = []
    for line in path.read_text().splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        p = line.split("\t")
        items.append((p[0], int(p[1]), p[2]))
    return items


def run_suite(tsv_path: Path, out_csv: Path, dl_ms: int, thread_list):
    problems = load_tsv(tsv_path)
    rows = []
    for threads in thread_list:
        for prob, stated, sfen in problems:
            env = dict(os.environ)
            env.update(
                {
                    "RT_TT_ENGINE": "1",
                    "RT_DELAYED_INTER": "1",
                    "RT_TT_DCE": "0",
                    "RT_TT_LEMMAS": "0",
                    "RT_TT_THREADS": str(threads),
                    "RT_TT_MB": "256",
                    "RT_BENCH_SFEN": sfen,
                    "RT_BENCH_DEADLINE_MS": str(dl_ms),
                    "RT_BENCH_SOLVE_MODE": "proof_dag_only",
                    "RT_BENCH_VISIT_BUDGET": "1000000000",
                }
            )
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
            total_ms = int(kv.get("total_ms", 0))
            vps = int(visits * 1000 / max(proof_ms, 1))
            row = {
                "problem": prob,
                "stated": stated,
                "threads": threads,
                "tt_mb": 256,
                "deadline_ms": dl_ms,
                "verdict": kv.get("verdict", "err"),
                "pvlen": kv.get("pvlen", "-1"),
                "proof_ms": proof_ms,
                "post_ms": kv.get("post_ms", "0"),
                "total_ms": total_ms,
                "visits": visits,
                "vps": vps,
                "nodes": kv.get("nodes", "0"),
                "max_depth": kv.get("max_depth", "0"),
                "dom_hits": kv.get("dom_hits", "0"),
                "peak_rss_mb": f"{int(kv.get('peak_rss_kb', 0)) / 1024.0:.1f}",
                "has_exact_dag": kv.get("has_exact_dag", "0"),
            }
            rows.append(row)
            print(
                f"[{tsv_path.name}] T={threads} {prob:18s} -> {row['verdict']:7s} "
                f"pv={row['pvlen']:>3s} proof={proof_ms:5d}ms total={total_ms:5d}ms "
                f"visits={visits:10d} vps={vps:9,d}",
                flush=True,
            )
    with out_csv.open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
        w.writeheader()
        w.writerows(rows)


if __name__ == "__main__":
    run_suite(
        ROOT / "bench/problems_phase_t.tsv",
        ROOT / "bench/results/stage6_2_speedup_phase_t.csv",
        30000,
        [1, 8],
    )
    run_suite(
        ROOT / "bench/problems_heldout_stage5.tsv",
        ROOT / "bench/results/stage6_2_speedup_heldout.csv",
        15000,
        [1, 8],
    )
