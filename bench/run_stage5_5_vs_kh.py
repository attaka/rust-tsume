import csv
import os
import re
import subprocess
import time
from pathlib import Path

ROOT = Path("/Users/ataka/.gemini/antigravity/scratch/rust-tsume")
RT_RUNNER = ROOT / "target/release/examples/bench_one"
KH_BIN = Path("/Users/ataka/.gemini/antigravity/scratch/KomoringHeights/source/KomoringHeights-by-gcc")
OUT = ROOT / "bench/results/stage5_5_vs_kh.csv"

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

def run_rt(sfen: str, threads: int, dl_ms: int):
    env = dict(os.environ)
    env.update({
        "RT_TT_ENGINE": "1",
        "RT_DELAYED_INTER": "1",
        "RT_TT_DCE": "0",
        "RT_TT_LEMMAS": "0",
        "RT_TT_THREADS": str(threads),
        "RT_TT_MB": "256",
        "RT_BENCH_SFEN": sfen,
        "RT_BENCH_DEADLINE_MS": str(dl_ms),
        "RT_BENCH_SOLVE_MODE": "proof_dag_only",
        "RT_BENCH_VISIT_BUDGET": "2000000000",
    })
    t0 = time.monotonic()
    res = subprocess.run([str(RT_RUNNER)], env=env, capture_output=True, text=True, timeout=(dl_ms // 1000) + 25)
    wall_ms = int((time.monotonic() - t0) * 1000)
    kv = {}
    for line in res.stdout.splitlines():
        if line.startswith("BENCH1\t"):
            kv = dict(p.split("=", 1) for p in line.split("\t")[1:])
            break
    proof_ms = int(kv.get("proof_ms", wall_ms))
    total_ms = int(kv.get("total_ms", wall_ms))
    visits = int(kv.get("visits", 0))
    return {
        "verdict": kv.get("verdict", "err"),
        "pvlen": kv.get("pvlen", "-1"),
        "proof_ms": proof_ms,
        "total_ms": total_ms,
        "nodes_or_visits": visits,
        "nps_or_vps": int(visits * 1000 / max(proof_ms, 1)),
        "dag_verified": kv.get("has_exact_dag", "0"),
    }

def run_kh(sfen: str, threads: int, dl_ms: int):
    cmds = (
        f"usi\n"
        f"setoption name USI_Hash value 256\n"
        f"setoption name Threads value {threads}\n"
        f"setoption name PostSearchLevel value None\n"
        f"isready\n"
        f"position sfen {sfen}\n"
        f"go mate {dl_ms}\n"
    )
    proc = subprocess.Popen(
        [str(KH_BIN)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
    )
    assert proc.stdin is not None and proc.stdout is not None
    # Wait for readyok first so startup overhead doesn't distort mate time
    proc.stdin.write(
        f"usi\nsetoption name USI_Hash value 256\nsetoption name Threads value {threads}\nsetoption name PostSearchLevel value None\nisready\n"
    )
    proc.stdin.flush()
    while True:
        line = proc.stdout.readline()
        if not line or line.strip() == "readyok":
            break

    proc.stdin.write(f"position sfen {sfen}\ngo mate {dl_ms}\n")
    proc.stdin.flush()
    t0 = time.monotonic()
    last_nodes = 0
    last_nps = 0
    verdict = "unknown"
    pvlen = -1
    deadline = t0 + (dl_ms / 1000.0) + 10.0
    while time.monotonic() < deadline:
        line = proc.stdout.readline()
        if not line:
            break
        s = line.strip()
        if s.startswith("info "):
            mn = re.search(r"\bnodes\s+(\d+)", s)
            mp = re.search(r"\bnps\s+(\d+)", s)
            if mn:
                last_nodes = int(mn.group(1))
            if mp:
                last_nps = int(mp.group(1))
        elif s.startswith("checkmate "):
            arg = s[len("checkmate "):].strip()
            if arg == "timeout" or arg == "notimplemented":
                verdict = "unknown"
            elif arg == "nomate":
                verdict = "nomate"
            else:
                verdict = "mate"
                pvlen = len(arg.split())
            break
    elapsed_ms = int((time.monotonic() - t0) * 1000)
    try:
        proc.stdin.write("quit\n")
        proc.stdin.flush()
        proc.wait(timeout=2)
    except Exception:
        proc.kill()
    if last_nps == 0 and last_nodes > 0 and elapsed_ms > 0:
        last_nps = int(last_nodes * 1000 / elapsed_ms)
    return {
        "verdict": verdict,
        "pvlen": str(pvlen),
        "proof_ms": elapsed_ms,
        "total_ms": elapsed_ms,
        "nodes_or_visits": last_nodes,
        "nps_or_vps": last_nps,
        "dag_verified": "0",
    }

rows = []
for suite_name, path, dl_ms in SUITES:
    for name, stated, sfen in load_suite(path):
        for solver_name, threads, fn in [
            ("rt_tt_1T", 1, run_rt),
            ("rt_tt_8T", 8, run_rt),
            ("kh_1T", 1, run_kh),
            ("kh_8T", 8, run_kh),
        ]:
            res = fn(sfen, threads, dl_ms)
            row = {
                "suite": suite_name,
                "problem": name,
                "stated": stated,
                "solver": solver_name,
                "threads": threads,
                "deadline_ms": dl_ms,
                **res,
            }
            rows.append(row)
            print(
                f"{suite_name:7s} {name:18s} {solver_name:8s} {res['verdict']:7s} "
                f"pv={res['pvlen']:>3s} proof_ms={res['proof_ms']:6d} tot_ms={res['total_ms']:6d} "
                f"n={res['nodes_or_visits']:10d}",
                flush=True,
            )

with OUT.open("w", newline="") as f:
    w = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
    w.writeheader()
    w.writerows(rows)
print(f"WROTE {OUT}", flush=True)
