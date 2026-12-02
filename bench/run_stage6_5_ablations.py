import csv
import os
import subprocess
import time
from pathlib import Path

ROOT = Path("/Users/ataka/.gemini/antigravity/scratch/rust-tsume")
RUNNER = ROOT / "target/release/examples/bench_one"
OUT_DCE = ROOT / "bench/results/stage6_5_ablation_dce.csv"
OUT_LEMMAS = ROOT / "bench/results/stage6_5_ablation_lemmas.csv"
OUT_CYCLE = ROOT / "bench/results/stage6_5_ablation_cycle.csv"

SUITES = [
    ("phase_t", ROOT / "bench/problems_phase_t.tsv", 30000),
    ("heldout", ROOT / "bench/problems_heldout_stage5.tsv", 15000),
]


def load_suite(path: Path):
    items = []
    for line in path.read_text().splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split("\t")
        items.append((parts[0], parts[1], parts[2]))
    return items


def run_one(suite: str, problem: str, stated: str, sfen: str, dl_ms: int, label: str, extra_env: dict):
    env = dict(os.environ)
    env.update({
        "RT_TT_ENGINE": "1",
        "RT_DELAYED_INTER": "1",
        "RT_TT_DCE": "0",
        "RT_TT_DCE_ADAPTIVE": "0",
        "RT_TT_LEMMAS": "0",
        "RT_TT_LEMMAS_ADAPTIVE": "0",
        "RT_TT_CYCLE_RESOLVE": "0",
        "RT_TT_THREADS": "1",
        "RT_TT_MB": "256",
        "RT_BENCH_SFEN": sfen,
        "RT_BENCH_DEADLINE_MS": str(dl_ms),
        "RT_BENCH_SOLVE_MODE": "proof_dag_only",
        "RT_BENCH_VISIT_BUDGET": "2000000000",
    })
    env.update(extra_env)
    t0 = time.monotonic()
    res = subprocess.run(
        [str(RUNNER)],
        env=env,
        capture_output=True,
        text=True,
        timeout=(dl_ms // 1000) + 30,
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
        "suite": suite,
        "problem": problem,
        "stated": stated,
        "config": label,
        "threads": env["RT_TT_THREADS"],
        "deadline_ms": dl_ms,
        "verdict": kv.get("verdict", "err"),
        "pvlen": kv.get("pvlen", "-1"),
        "proof_ms": proof_ms,
        "total_ms": int(kv.get("total_ms", wall_ms)),
        "visits": visits,
        "vps": int(visits * 1000 / max(proof_ms, 1)),
        "nodes": kv.get("nodes", "0"),
        "max_depth": kv.get("max_depth", "0"),
        "dce_triggers": kv.get("dce_triggers", "0"),
        "lemma_stores": kv.get("lemma_stores", "0"),
        "lemma_hits": kv.get("lemma_hits", "0"),
        "has_exact_dag": kv.get("has_exact_dag", "0"),
        "peak_rss_kb": kv.get("peak_rss_kb", "0"),
    }


def write_csv(path: Path, rows: list):
    with path.open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
        w.writeheader()
        w.writerows(rows)
    print(f"WROTE {path} ({len(rows)} rows)", flush=True)


def main():
    base_1t = []
    base_8t = []
    dce_rows = []
    lemma_rows = []
    cycle_rows = []

    problems = []
    for suite, path, dl_ms in SUITES:
        for prob, stated, sfen in load_suite(path):
            problems.append((suite, prob, stated, sfen, dl_ms))

    # 1. Baseline 1T & 8T (shared across comparisons)
    for suite, prob, stated, sfen, dl_ms in problems:
        r1 = run_one(suite, prob, stated, sfen, dl_ms, "baseline_1T", {"RT_TT_THREADS": "1"})
        base_1t.append(r1)
        print(f"[base1T] {suite:7s} {prob:18s} {r1['verdict']:7s} p_ms={r1['proof_ms']:6d} v={r1['visits']:9d}", flush=True)
        r8 = run_one(suite, prob, stated, sfen, dl_ms, "baseline_8T", {"RT_TT_THREADS": "8"})
        base_8t.append(r8)
        print(f"[base8T] {suite:7s} {prob:18s} {r8['verdict']:7s} p_ms={r8['proof_ms']:6d} v={r8['visits']:9d}", flush=True)

    dce_rows.extend(base_1t)
    lemma_rows.extend(base_1t)
    cycle_rows.extend(base_1t)
    cycle_rows.extend(base_8t)

    # 2. DCE: fixed vs adaptive (1T)
    for cfg, extra in [
        ("dce_fixed_1T", {"RT_TT_DCE": "1"}),
        ("dce_adaptive_1T", {"RT_TT_DCE_ADAPTIVE": "1"}),
    ]:
        for suite, prob, stated, sfen, dl_ms in problems:
            r = run_one(suite, prob, stated, sfen, dl_ms, cfg, extra)
            dce_rows.append(r)
            print(f"[{cfg}] {suite:7s} {prob:18s} {r['verdict']:7s} p_ms={r['proof_ms']:6d} dce={r['dce_triggers']:>6s} v={r['visits']:9d}", flush=True)
    write_csv(OUT_DCE, dce_rows)

    # 3. Lemmas: fixed vs adaptive (1T)
    for cfg, extra in [
        ("lemmas_fixed_1T", {"RT_TT_LEMMAS": "1"}),
        ("lemmas_adaptive_1T", {"RT_TT_LEMMAS_ADAPTIVE": "1"}),
    ]:
        for suite, prob, stated, sfen, dl_ms in problems:
            r = run_one(suite, prob, stated, sfen, dl_ms, cfg, extra)
            lemma_rows.append(r)
            print(f"[{cfg}] {suite:7s} {prob:18s} {r['verdict']:7s} p_ms={r['proof_ms']:6d} ls={r['lemma_stores']}/{r['lemma_hits']} v={r['visits']:9d}", flush=True)
    write_csv(OUT_LEMMAS, lemma_rows)

    # 4. Cycle resolve: 1T and 8T
    for cfg, extra in [
        ("cycle_resolve_1T", {"RT_TT_THREADS": "1", "RT_TT_CYCLE_RESOLVE": "1"}),
        ("cycle_resolve_8T", {"RT_TT_THREADS": "8", "RT_TT_CYCLE_RESOLVE": "1"}),
    ]:
        for suite, prob, stated, sfen, dl_ms in problems:
            r = run_one(suite, prob, stated, sfen, dl_ms, cfg, extra)
            cycle_rows.append(r)
            print(f"[{cfg}] {suite:7s} {prob:18s} {r['verdict']:7s} p_ms={r['proof_ms']:6d} v={r['visits']:9d}", flush=True)
    write_csv(OUT_CYCLE, cycle_rows)


if __name__ == "__main__":
    main()
