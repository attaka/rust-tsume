#!/usr/bin/env python3
"""Factorial 2x2 driver: est {none, static} x delayed {off, on}.

Same binary (bench_one @ c85f1f3), same conditions as PHASE_T_EVAL
(ProofOnly, 60s deadline, 100M visit budget, cold process per run).
Run order shuffled with fixed seed 20261202. Raw rows are appended
and flushed per run so partial progress survives.
"""
import os
import random
import re
import subprocess
import sys

RT = os.path.expanduser("~/workspace/shogi/phase-t-eval/rt")
BIN = os.path.join(RT, "target/release/examples/bench_one")
OUT = os.path.expanduser(
    "~/workspace/shogi/integration-research-20261202/factorial_raw.tsv")
COMMIT = "c85f1f3"

PROBLEMS = [
    # id, nominal, category, sfen
    ("z076", 3, "core-small",
     "9/9/3pp4/+r2k1p3/2L1+p4/2+R6/B8/B8/9 b 4g4s4n3l14p 1"),
    ("z010", 19, "core-mid",
     "9/9/9/1lll5/2S1+rSL2/4pk1S1/4N1N2/2gB2G2/1N1+R+B4 b 2gsn17p 1"),
    ("z147", 7, "core-interposition",
     "9/9/np7/pk4+BR1/4n4/2R6/+p1L6/9/9 b b4g4s2n3l15p 1"),
    ("z206", 43, "core-long",
     "l3S1nb1/g3S4/2g3kSr/2+P1n3+P/1+pPn1L+p2/2n1+P+P3/2KGGs3/R2+p+p4/B2L5 b l9p 1"),
    ("muso_030", 29, "added-low-hand",
     "3+P5/5s1k1/5p3/7b1/3L1B3/3L5/3L5/3R5/9 b G2Pr3g3s4nl14p 1"),
    ("z027", 11, "added-interposition",
     "3n1kBn1/3+P1n3/4g1g1R/7s1/9/6+p2/9/9/9 b RBS2g2sn4l16p 1"),
    ("okamura-2004", 59, "added-long-hard",
     "4k4/9/9/9/9/9/9/9/9 b B4G2S9P2rb2s4n4l9p 1"),
]

CONFIGS = {
    "none_off":   {"RT_EST_BUDGET": "0", "RT_DELAYED_INTER": "0"},
    "none_on":    {"RT_EST_BUDGET": "0", "RT_DELAYED_INTER": "1"},
    "static_off": {"RT_EST_MODE": "static", "RT_DELAYED_INTER": "0"},
    "static_on":  {"RT_EST_MODE": "static", "RT_DELAYED_INTER": "1"},
}

REPS = 3
HEADER = [
    "run_idx", "rep", "config", "problem", "category", "nominal",
    "verdict", "pvlen", "proven_bound", "proof_ms", "total_ms",
    "visits", "nodes", "est_nodes", "peak_rss_kb",
    "prof_proof_s", "prof_est_s", "prof_est_calls", "prof_expand_s",
    "prof_apply_s", "prof_rest_s", "est_pct_same_source",
    "est_mode_echo", "delayed_echo", "commit",
]

BENCH_KV = re.compile(r"(\w+)=([^\t]*)")
PROF = re.compile(
    r"profile: proof=([\d.]+)s estimate=([\d.]+)s \((\d+) calls\) "
    r"expand_gen=([\d.]+)s apply=([\d.]+)s rest=(-?[\d.]+)s")


def parse_bench(line):
    d = dict(BENCH_KV.findall(line))
    return d


def main():
    runs = []
    idx = 0
    for rep in range(1, REPS + 1):
        for cfg in CONFIGS:
            for prob in PROBLEMS:
                runs.append((idx, rep, cfg, prob))
                idx += 1
    rng = random.Random(20261202)
    rng.shuffle(runs)

    done = set()
    if os.path.exists(OUT):
        with open(OUT) as f:
            lines = f.read().splitlines()
        if lines and lines[0].split("\t") == HEADER:
            for ln in lines[1:]:
                parts = ln.split("\t")
                if len(parts) >= 4:
                    done.add((int(parts[1]), parts[2], parts[3]))
    else:
        with open(OUT, "w") as f:
            f.write("\t".join(HEADER) + "\n")

    for run_idx, rep, cfg, (pid, nominal, cat, sfen) in runs:
        if (rep, cfg, pid) in done:
            print(f"skip done rep{rep} {cfg} {pid}", flush=True)
            continue
        env = dict(os.environ)
        env.update(CONFIGS[cfg])
        env.update({
            "RT_BENCH_SFEN": sfen,
            "RT_BENCH_DEADLINE_MS": "60000",
            "RT_BENCH_PROOF_ONLY": "1",
            "RT_BENCH_VISIT_BUDGET": "100000000",
            "RT_DFPN_PROFILE": "1",
        })
        # Ensure config env from other configs does not leak.
        if "RT_EST_MODE" not in CONFIGS[cfg]:
            env.pop("RT_EST_MODE", None)
        if "RT_EST_BUDGET" not in CONFIGS[cfg]:
            env.pop("RT_EST_BUDGET", None)
        try:
            p = subprocess.run([BIN], env=env, capture_output=True,
                               text=True, timeout=120)
            out, err = p.stdout, p.stderr
        except subprocess.TimeoutExpired:
            out, err = "", ""
        bench_lines = [ln for ln in out.splitlines()
                       if ln.startswith("BENCH1")]
        profs = PROF.findall(err)
        if bench_lines:
            d = parse_bench(bench_lines[0])
            row = [run_idx, rep, cfg, pid, cat, nominal,
                   d.get("verdict", "?"), d.get("pvlen", ""),
                   d.get("proven_bound", ""), d.get("proof_ms", ""),
                   d.get("total_ms", ""), d.get("visits", ""),
                   d.get("nodes", ""), d.get("est_nodes", ""),
                   d.get("peak_rss_kb", "")]
            echo_mode = d.get("est_mode", "")
            echo_delay = d.get("delayed_inter", "")
        else:
            row = [run_idx, rep, cfg, pid, cat, nominal,
                   "process_timeout", "", "", "", "", "", "", "", ""]
            echo_mode = echo_delay = ""
        if profs:
            pr, es, calls, exp, app, rest = profs[0]
            pct = (float(es) / float(pr) * 100.0) if float(pr) > 0 else 0.0
            row += [pr, es, calls, exp, app, rest, f"{pct:.2f}"]
        else:
            row += ["", "", "", "", "", "", ""]
        row += [echo_mode, echo_delay, COMMIT]
        with open(OUT, "a") as f:
            f.write("\t".join(str(x) for x in row) + "\n")
            f.flush()
            os.fsync(f.fileno())
        print(f"done {run_idx} rep{rep} {cfg} {pid}: "
              f"{row[6]} total_ms={row[10]} visits={row[11]}",
              flush=True)
    print("ALL DONE", flush=True)


if __name__ == "__main__":
    main()
