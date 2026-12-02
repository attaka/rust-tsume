#!/usr/bin/env python3
"""L2 factorized-measurement driver (Issue #19).

Budgets fixed before running:
- Arena runs reuse the L1 conditions exactly (static estimation +
  delayed interpositions, dominance on, ProofOnly, cold process) so
  counters are directly comparable with the L1 17-run dataset.
- TT A/B runs use a FIXED VISIT BUDGET (5,000,000) for all victim
  policies so proven counts / depth / re-derivation are comparable;
  the deadline is only a backstop.
- Every run logs a ps snapshot and free/swap state (contention log).
"""
import os
import subprocess
import sys
import time

RT = os.path.expanduser("~/workspace/shogi/rust-tsume-l2")
BIN = os.path.join(RT, "target/release/examples/l2_measure")
OUTDIR = os.path.expanduser(
    "~/workspace/shogi/integration-research-20261202/l2_raw")
os.makedirs(OUTDIR, exist_ok=True)

Z206 = "l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1"
OKA = "4k4/9/9/9/9/9/9/9/9 b B4G2S9P2rb2s4n4l9p 1"

STATIC = {"RT_EST_MODE": "static", "RT_DELAYED_INTER": "1"}

# name, sfen, extra env, deadline_ms
RUNS = {
    "z206_l2on": (Z206, {**STATIC, "L1_ON": "1", "L1_ARENA_CAP": "3000000"}, 120_000),
    "z206_l2off": (Z206, {**STATIC, "L1_ON": "0", "L1_ARENA_CAP": "3000000"}, 120_000),
    "oka_cap1m_l2on": (OKA, {**STATIC, "L1_ON": "1", "L1_ARENA_CAP": "1000000"}, 240_000),
    "oka_cap3m_l2on": (OKA, {**STATIC, "L1_ON": "1", "L1_ARENA_CAP": "3000000"}, 240_000),
    "z206_tt64_p0": (Z206, {**STATIC, "L1_ON": "1", "L1_TT_ENGINE": "1", "L1_TT_MB": "64",
                            "RT_TT_POLICY": "0"}, 120_000),
    "oka_tt64_p0": (OKA, {**STATIC, "L1_ON": "1", "L1_TT_ENGINE": "1", "L1_TT_MB": "64",
                          "RT_TT_POLICY": "0", "L1_VISIT_BUDGET": "5000000"}, 900_000),
    "oka_tt64_p1": (OKA, {**STATIC, "L1_ON": "1", "L1_TT_ENGINE": "1", "L1_TT_MB": "64",
                          "RT_TT_POLICY": "1", "L1_VISIT_BUDGET": "5000000"}, 900_000),
    "oka_tt64_p2": (OKA, {**STATIC, "L1_ON": "1", "L1_TT_ENGINE": "1", "L1_TT_MB": "64",
                          "RT_TT_POLICY": "2", "L1_VISIT_BUDGET": "5000000"}, 900_000),
    "oka_tt64_p0_v2": (OKA, {**STATIC, "L1_ON": "1", "L1_TT_ENGINE": "1", "L1_TT_MB": "64",
                          "RT_TT_POLICY": "0", "L1_VISIT_BUDGET": "5000000"}, 900_000),
    "oka_tt64_p1_v2": (OKA, {**STATIC, "L1_ON": "1", "L1_TT_ENGINE": "1", "L1_TT_MB": "64",
                          "RT_TT_POLICY": "1", "L1_VISIT_BUDGET": "5000000"}, 900_000),
    "z206_tt64_p0_v2": (Z206, {**STATIC, "L1_ON": "1", "L1_TT_ENGINE": "1", "L1_TT_MB": "64",
                            "RT_TT_POLICY": "0"}, 120_000),
    "oka_tt64_p3": (OKA, {**STATIC, "L1_ON": "1", "L1_TT_ENGINE": "1", "L1_TT_MB": "64",
                          "RT_TT_POLICY": "3", "L1_VISIT_BUDGET": "5000000"}, 900_000),
}


def snapshot():
    r = subprocess.run(["ps", "-eo", "pid,pcpu,rss,etime,comm", "--sort=-pcpu"],
                       capture_output=True, text=True)
    lines = [l for l in r.stdout.splitlines()[1:] if l.strip()][:6]
    ps = " | ".join(l.strip() for l in lines)
    f = subprocess.run(["free", "-m"], capture_output=True, text=True).stdout
    mem = " / ".join(l.strip() for l in f.splitlines()[1:])
    return f"ps: {ps}\nmem: {mem}"


def main():
    names = sys.argv[1:] or list(RUNS)
    log = open(os.path.join(OUTDIR, "driver.log"), "a")
    for name in names:
        sfen, extra, deadline = RUNS[name]
        env = dict(os.environ)
        env.update(extra)
        env["L1_SFEN"] = sfen
        env["L1_DEADLINE_MS"] = str(deadline)
        snap = snapshot()
        log.write(f"\n=== {name} start {time.strftime('%H:%M:%S')}\n{snap}\n")
        log.flush()
        print(f"--- {name} start {time.strftime('%H:%M:%S')}", flush=True)
        t0 = time.time()
        with open(os.path.join(OUTDIR, f"{name}.out"), "w") as out, \
             open(os.path.join(OUTDIR, f"{name}.err"), "w") as err:
            rc = subprocess.run([BIN], env=env, stdout=out, stderr=err).returncode
        dt = time.time() - t0
        log.write(f"=== {name} end rc={rc} wall={dt:.1f}s\n{snapshot()}\n")
        log.flush()
        print(f"--- {name} end rc={rc} wall={dt:.1f}s", flush=True)
    log.close()


if __name__ == "__main__":
    main()
