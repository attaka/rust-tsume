#!/usr/bin/env python3
"""L3 TT-memory driver (Issue #26; follow-up to L2 P6).

Run groups are selected on the command line (default: all). Every run
logs a ps snapshot and free/swap state (contention log) and writes
stdout/stderr to the l3_raw folder next to the L1/L2 raw data.

Groups:
  cold    single cold solves of the sequence-A problems (cost survey)
  fact    capacity x associativity factorial (okamura fixed budget,
          z206 full solve)
  seqA    multi-solve heterogeneous sequence x boundary modes
  seqB    multi-solve same-problem repetition (okamura x2)
  seqC    multi-solve interleave (z206, okamura, z206)
"""
import os
import subprocess
import sys
import time

RT = os.path.expanduser("~/workspace/shogi/rust-tsume-l3")
BIN = os.path.join(RT, "target/release/examples/l3_tt_memory")
OUTDIR = os.path.expanduser(
    "~/workspace/shogi/integration-research-20261202/l3_raw")
os.makedirs(OUTDIR, exist_ok=True)

OKA_BUDGET = {"L3_VISIT_BUDGET": "5000001", "L3_OKA_BUDGET": "5000001"}


def single(name, sfen_name, env):
    return ({"L3_MODE": "single", "L3_NAME": sfen_name, **env}, 900)


def seq(seq_names, boundary, env):
    return ({"L3_MODE": "seq", "L3_SEQ": seq_names,
             "L3_BOUNDARY": boundary, **env}, 1800)


RUNS = {
    # --- cold cost survey (64 MiB, ways 8, policy 0) ---
    "cold_z010": single("z010", "z010", {}),
    "cold_z027": single("z027", "z027", {}),
    "cold_z147": single("z147", "z147", {}),
    "cold_muso": single("muso", "muso", {}),
    # --- factorial: okamura, fixed visit budget 5,000,001 ---
    "oka_mb16_w8": single("oka", "oka", {**OKA_BUDGET, "L3_TT_MB": "16"}),
    "oka_mb64_w8": single("oka", "oka", {**OKA_BUDGET, "L3_TT_MB": "64"}),
    "oka_mb256_w8": single("oka", "oka", {**OKA_BUDGET, "L3_TT_MB": "256"}),
    "oka_mb64_w1": single("oka", "oka", {**OKA_BUDGET, "RT_TT_WAYS": "1"}),
    "oka_mb64_w2": single("oka", "oka", {**OKA_BUDGET, "RT_TT_WAYS": "2"}),
    "oka_mb64_w4": single("oka", "oka", {**OKA_BUDGET, "RT_TT_WAYS": "4"}),
    "oka_mb64_w16": single("oka", "oka", {**OKA_BUDGET, "RT_TT_WAYS": "16"}),
    "oka_mb16_w16": single("oka", "oka", {**OKA_BUDGET, "L3_TT_MB": "16",
                                         "RT_TT_WAYS": "16"}),
    "oka_mb256_w1": single("oka", "oka", {**OKA_BUDGET, "L3_TT_MB": "256",
                                          "RT_TT_WAYS": "1"}),
    # --- factorial: z206, full solve ---
    "z206_mb16_w8": single("z206", "z206", {"L3_TT_MB": "16"}),
    "z206_mb256_w8": single("z206", "z206", {"L3_TT_MB": "256"}),
    "z206_mb64_w1": single("z206", "z206", {"RT_TT_WAYS": "1"}),
    "z206_mb64_w2": single("z206", "z206", {"RT_TT_WAYS": "2"}),
    "z206_mb64_w4": single("z206", "z206", {"RT_TT_WAYS": "4"}),
    "z206_mb64_w16": single("z206", "z206", {"RT_TT_WAYS": "16"}),
    # --- multi-solve sequence A: heterogeneous ---
    "seqA_clear": seq("z010,z027,z147,muso,z206", "clear", {}),
    "seqA_retain_gen": seq("z010,z027,z147,muso,z206", "retain_gen", {}),
    "seqA_retain_nogen": seq("z010,z027,z147,muso,z206", "retain_nogen", {}),
    "seqA_retain_decided": seq("z010,z027,z147,muso,z206", "retain_decided", {}),
    "seqA_retain_gen_p2": seq("z010,z027,z147,muso,z206", "retain_gen",
                              {"RT_TT_POLICY": "2"}),
    # --- multi-solve sequence B: okamura twice ---
    "seqB_clear": seq("oka,oka", "clear", {}),
    "seqB_retain_gen": seq("oka,oka", "retain_gen", {}),
    "seqB_retain_decided": seq("oka,oka", "retain_decided", {}),
    # --- multi-solve sequence C: interleave ---
    "seqC_clear": seq("z206,oka,z206", "clear", {}),
    "seqC_retain_gen": seq("z206,oka,z206", "retain_gen", {}),
    "seqC_retain_decided": seq("z206,oka,z206", "retain_decided", {}),
}

GROUPS = {
    "cold": ["cold_z010", "cold_z027", "cold_z147", "cold_muso"],
    "fact": [k for k in RUNS if k.startswith(("oka_", "z206_"))],
    "seqA": [k for k in RUNS if k.startswith("seqA")],
    "seqB": [k for k in RUNS if k.startswith("seqB")],
    "seqC": [k for k in RUNS if k.startswith("seqC")],
}


def snapshot():
    ps = subprocess.run(["ps", "aux", "--sort=-%cpu"],
                        capture_output=True, text=True).stdout
    top = "\n".join(ps.splitlines()[:6])
    free = subprocess.run(["free", "-m"], capture_output=True, text=True).stdout
    return f"{top}\n{free}"


def main():
    names = []
    for arg in sys.argv[1:]:
        if arg in GROUPS:
            names.extend(GROUPS[arg])
        elif arg in RUNS:
            names.append(arg)
        else:
            print(f"unknown run/group: {arg}", file=sys.stderr)
            return 2
    if not names:
        names = list(RUNS)
    log = open(os.path.join(OUTDIR, "driver.log"), "a")
    for name in names:
        env_extra, timeout = RUNS[name]
        env = dict(os.environ)
        env.update(env_extra)
        log.write(f"=== {name} start env={env_extra}\n{snapshot()}\n")
        log.flush()
        t0 = time.time()
        with open(os.path.join(OUTDIR, f"{name}.out"), "w") as out, \
                open(os.path.join(OUTDIR, f"{name}.err"), "w") as err:
            rc = subprocess.run([BIN], env=env, stdout=out, stderr=err,
                                timeout=timeout).returncode
        dt = time.time() - t0
        log.write(f"=== {name} end rc={rc} wall={dt:.1f}s\n{snapshot()}\n")
        log.flush()
        print(f"{name}: rc={rc} wall={dt:.1f}s")
    log.close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
