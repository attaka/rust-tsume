import csv
import os
import subprocess
import time
from pathlib import Path

ROOT = Path("/Users/ataka/.gemini/antigravity/scratch/rust-tsume")
RUNNER = ROOT / "target/release/examples/bench_one"
HELD = ROOT / "bench/problems_heldout_stage5.tsv"
PHASE_T = ROOT / "bench/problems_phase_t.tsv"
OUT = ROOT / "bench/results/stage6_6_long_mates.csv"


def load_map(path: Path):
    out = {}
    for line in path.read_text().splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        p, stated, sfen = line.split("\t")[:3]
        out[p] = (stated, sfen)
    return out


def run_job(problem: str, stated: str, sfen: str, mode: str, threads: int, tt_mb: int, dl_ms: int, extra_env: dict, label: str):
    env = dict(os.environ)
    env.update({
        "RT_TT_ENGINE": "1",
        "RT_DELAYED_INTER": "1",
        "RT_TT_DCE": "0",
        "RT_TT_DCE_ADAPTIVE": "0",
        "RT_TT_LEMMAS": "0",
        "RT_TT_LEMMAS_ADAPTIVE": "0",
        "RT_TT_CYCLE_RESOLVE": "0",
        "RT_TT_THREADS": str(threads),
        "RT_TT_MB": str(tt_mb),
        "RT_BENCH_SFEN": sfen,
        "RT_BENCH_DEADLINE_MS": str(dl_ms),
        "RT_BENCH_SOLVE_MODE": mode,
        "RT_BENCH_VISIT_BUDGET": "20000000000",
    })
    env.update(extra_env)
    t0 = time.monotonic()
    res = subprocess.run(
        [str(RUNNER)],
        env=env,
        capture_output=True,
        text=True,
        timeout=(dl_ms // 1000) + 60,
    )
    wall_ms = int((time.monotonic() - t0) * 1000)
    kv = {}
    for line in res.stdout.splitlines():
        if line.startswith("BENCH1\t"):
            kv = dict(p.split("=", 1) for p in line.split("\t")[1:])
            break
    proof_ms = int(kv.get("proof_ms", wall_ms))
    visits = int(kv.get("visits", 0))
    return {
        "problem": problem,
        "stated": stated,
        "config": label,
        "mode": mode,
        "threads": threads,
        "tt_mb": tt_mb,
        "deadline_ms": dl_ms,
        "verdict": kv.get("verdict", "err"),
        "pvlen": kv.get("pvlen", "-1"),
        "proven_bound": kv.get("proven_bound", "-1"),
        "pv_minimal": kv.get("pv_minimal", "0"),
        "proof_ms": proof_ms,
        "post_ms": kv.get("post_ms", "0"),
        "total_ms": kv.get("total_ms", wall_ms),
        "visits": visits,
        "vps": int(visits * 1000 / max(proof_ms, 1)),
        "nodes": kv.get("nodes", "0"),
        "max_depth": kv.get("max_depth", "0"),
        "min_iters": kv.get("min_iters", "0"),
        "min_visits": kv.get("min_visits", "0"),
        "min_proof_hits": kv.get("min_proof_hits", "0"),
        "min_disproof_hits": kv.get("min_disproof_hits", "0"),
        "has_exact_dag": kv.get("has_exact_dag", "0"),
        "proof_dag_nodes": kv.get("proof_dag_nodes", "0"),
        "proof_dag_bytes": kv.get("proof_dag_bytes", "0"),
        "peak_rss_kb": kv.get("peak_rss_kb", "0"),
    }


def main():
    probs = {}
    probs.update(load_map(PHASE_T))
    probs.update(load_map(HELD))

    jobs = [
        ("zuko_100_kotobuki", "611", "proof_dag_only", 8, 1024, 60_000, {}, "rt_8T_1024M_init"),
        ("zuko_100_kotobuki", "611", "full", 8, 1024, 240_000, {}, "rt_8T_1024M_full"),
        ("hard_fg01_minusR", "0", "proof_dag_only", 8, 1024, 120_000, {}, "rt_8T_1024M_default"),
        ("hard_fg01_minusR", "0", "proof_dag_only", 8, 1024, 120_000, {"RT_TT_CYCLE_RESOLVE": "1"}, "rt_8T_1024M_cycle"),
        ("hard_fg02_minusB", "0", "proof_dag_only", 8, 1024, 120_000, {}, "rt_8T_1024M_default"),
        ("hard_fg02_minusB", "0", "proof_dag_only", 8, 1024, 120_000, {"RT_TT_CYCLE_RESOLVE": "1"}, "rt_8T_1024M_cycle"),
        ("hard_fg04_minusB", "0", "proof_dag_only", 8, 1024, 120_000, {}, "rt_8T_1024M_default"),
        ("hard_fg04_minusB", "0", "proof_dag_only", 8, 1024, 120_000, {"RT_TT_CYCLE_RESOLVE": "1"}, "rt_8T_1024M_cycle"),
        ("okamura-2004", "59", "proof_dag_only", 8, 1024, 300_000, {}, "rt_8T_1024M_300s"),
    ]

    rows = []
    for p, stated_override, mode, th, mb, dl, extra, label in jobs:
        stated, sfen = probs[p]
        st = stated_override if stated == "0" else stated
        r = run_job(p, st, sfen, mode, th, mb, dl, extra, label)
        rows.append(r)
        print(
            f"{p:18s} {label:22s} {r['verdict']:7s} pv={r['pvlen']:>3s} "
            f"bound={r['proven_bound']:>3s} min={r['pv_minimal']} p_ms={r['proof_ms']:6d} "
            f"post={r['post_ms']:>6s} tot={r['total_ms']:>6s} v={r['visits']:10d} "
            f"vps={r['vps']:8d} rss_kb={r['peak_rss_kb']}",
            flush=True,
        )

    with OUT.open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
        w.writeheader()
        w.writerows(rows)
    print(f"WROTE {OUT} ({len(rows)} rows)", flush=True)


if __name__ == "__main__":
    main()
