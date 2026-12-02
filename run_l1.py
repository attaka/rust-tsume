#!/usr/bin/env python3
"""L1 bottleneck-measurement driver (research/l1-measurement).

Pre-fixed budgets (decided before any run):
- Base config: static estimation + delayed interpositions (the default
  candidate from the factorial experiment), dominance on, ProofOnly,
  cold process per run -- identical conditions to FACTORIAL_EVAL.
- z206: deadline 120s (ProofDagOnly 180s), arena caps {250k, 500k, 1M, 3M}
- okamura-2004: deadline 240s, arena caps {500k, 1M, 2M, 3M}
- TT engine: 64MiB / 256MiB, deadline 120s (z206) / 240s (okamura)
- Overhead pairs: identical runs with L1_ON=0.
Each run's stdout/stderr go to separate files; a ps snapshot is taken
before every run to log CPU contention from parallel jobs.
"""
import os
import subprocess
import sys
import time

RT = os.path.expanduser("~/workspace/shogi/rust-tsume-l1")
BIN = os.path.join(RT, "target/release/examples/l1_measure")
OUTDIR = os.path.expanduser(
    "~/workspace/shogi/integration-research-20261202/l1_raw")
os.makedirs(OUTDIR, exist_ok=True)

Z206 = "l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1"
OKA = "4k4/9/9/9/9/9/9/9/9 b B4G2S9P2rb2s4n4l9p 1"

STATIC = {"RT_EST_MODE": "static", "RT_DELAYED_INTER": "1"}
LEGACY = {"RT_DELAYED_INTER": "1"}  # constructor default: legacy, depth/budget defaults

# name, sfen, extra env, deadline_ms
RUNS = [
    ("z206_l1on_r1", Z206, {**STATIC, "L1_ON": "1", "L1_ARENA_CAP": "3000000"}, 120_000),
    ("z206_l1off_r1", Z206, {**STATIC, "L1_ON": "0", "L1_ARENA_CAP": "3000000"}, 120_000),
    ("z206_l1on_r2", Z206, {**STATIC, "L1_ON": "1", "L1_ARENA_CAP": "3000000"}, 120_000),
    ("z206_l1off_r2", Z206, {**STATIC, "L1_ON": "0", "L1_ARENA_CAP": "3000000"}, 120_000),
    ("z206_dagonly", Z206, {**STATIC, "L1_ON": "1", "L1_ARENA_CAP": "3000000",
                            "L1_SOLVE_MODE": "proof_dag_only"}, 180_000),
    ("z206_cap250k", Z206, {**STATIC, "L1_ON": "1", "L1_ARENA_CAP": "250000"}, 120_000),
    ("z206_cap500k", Z206, {**STATIC, "L1_ON": "1", "L1_ARENA_CAP": "500000"}, 120_000),
    ("z206_cap1m", Z206, {**STATIC, "L1_ON": "1", "L1_ARENA_CAP": "1000000"}, 120_000),
    ("oka_cap3m_l1on", OKA, {**STATIC, "L1_ON": "1", "L1_ARENA_CAP": "3000000"}, 240_000),
    ("oka_cap3m_l1off", OKA, {**STATIC, "L1_ON": "0", "L1_ARENA_CAP": "3000000"}, 240_000),
    ("oka_cap500k", OKA, {**STATIC, "L1_ON": "1", "L1_ARENA_CAP": "500000"}, 240_000),
    ("oka_cap1m", OKA, {**STATIC, "L1_ON": "1", "L1_ARENA_CAP": "1000000"}, 240_000),
    ("oka_cap2m", OKA, {**STATIC, "L1_ON": "1", "L1_ARENA_CAP": "2000000"}, 240_000),
    ("oka_legacy", OKA, {**LEGACY, "L1_ON": "1", "L1_ARENA_CAP": "3000000"}, 120_000),
    ("z206_tt64", Z206, {**STATIC, "L1_ON": "1", "L1_TT_ENGINE": "1", "L1_TT_MB": "64"}, 120_000),
    ("oka_tt64", OKA, {**STATIC, "L1_ON": "1", "L1_TT_ENGINE": "1", "L1_TT_MB": "64"}, 240_000),
    ("oka_tt256", OKA, {**STATIC, "L1_ON": "1", "L1_TT_ENGINE": "1", "L1_TT_MB": "256"}, 240_000),
]


def ps_snapshot():
    r = subprocess.run(
        ["ps", "-eo", "pid,pcpu,rss,etime,comm", "--sort=-pcpu"],
        capture_output=True, text=True)
    lines = [l for l in r.stdout.splitlines()[1:] if l.strip()][:6]
    return " | ".join(l.strip() for l in lines)


def main():
    only = sys.argv[1:] or None
    log = open(os.path.join(OUTDIR, "driver.log"), "a")
    for name, sfen, extra, deadline in RUNS:
        if only and name not in only:
            continue
        env = dict(os.environ)
        env.update(extra)
        env["L1_SFEN"] = sfen
        env["L1_DEADLINE_MS"] = str(deadline)
        snap = ps_snapshot()
        log.write(f"[{time.strftime('%H:%M:%S')}] START {name} ps: {snap}\n")
        log.flush()
        t0 = time.time()
        with open(os.path.join(OUTDIR, f"{name}.out"), "w") as fo, \
                open(os.path.join(OUTDIR, f"{name}.err"), "w") as fe:
            rc = subprocess.run([BIN], env=env, stdout=fo, stderr=fe).returncode
        dt = time.time() - t0
        log.write(f"[{time.strftime('%H:%M:%S')}] END   {name} rc={rc} driver_wall={dt:.1f}s\n")
        log.flush()
        print(f"{name}: rc={rc} {dt:.1f}s", flush=True)
    log.close()


if __name__ == "__main__":
    main()
