import csv
import os
import re
import subprocess
import time
from pathlib import Path

ROOT = Path("/Users/ataka/.gemini/antigravity/scratch/rust-tsume")
RT_RUNNER = ROOT / "target/release/examples/bench_one"
KH_BIN = Path("/Users/ataka/.gemini/antigravity/scratch/KomoringHeights/source/KomoringHeights-by-gcc")
SH_BIN = Path("/Users/ataka/.gemini/antigravity/scratch/shtsume/shtsume")
OUT = ROOT / "bench/results/stage6_4_three_way.csv"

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


def run_rt(sfen: str, threads: int, dl_ms: int, mode: str):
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
        "RT_BENCH_SOLVE_MODE": mode,
        "RT_BENCH_VISIT_BUDGET": "2000000000",
    })
    t0 = time.monotonic()
    res = subprocess.run(
        [str(RT_RUNNER)],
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
    post_ms = int(kv.get("post_ms", 0))
    total_ms = int(kv.get("total_ms", wall_ms))
    visits = int(kv.get("visits", 0))
    return {
        "verdict": kv.get("verdict", "err"),
        "pvlen": kv.get("pvlen", "-1"),
        "strict_bound": kv.get("proven_bound", "-1"),
        "pv_minimal": kv.get("pv_minimal", "0"),
        "proof_ms": proof_ms,
        "post_ms": post_ms,
        "total_ms": total_ms,
        "nodes_or_visits": visits,
        "nps_or_vps": int(visits * 1000 / max(proof_ms, 1)),
        "verified": kv.get("has_exact_dag", "0"),
        "note": "",
    }


def run_kh(sfen: str, threads: int, dl_ms: int, post_level: str):
    proc = subprocess.Popen(
        [str(KH_BIN)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
    )
    assert proc.stdin is not None and proc.stdout is not None
    proc.stdin.write(
        f"usi\n"
        f"setoption name USI_Hash value 256\n"
        f"setoption name Threads value {threads}\n"
        f"setoption name RootIsAndNodeIfChecked value false\n"
        f"setoption name PostSearchLevel value {post_level}\n"
        f"isready\n"
    )
    proc.stdin.flush()
    while True:
        line = proc.stdout.readline()
        if not line or line.strip() == "readyok":
            break

    proc.stdin.write(f"position sfen {sfen}\ngo mate {dl_ms}\n")
    proc.stdin.flush()
    t0 = time.monotonic()
    first_mate_ms = None
    last_nodes = 0
    last_nps = 0
    verdict = "unknown"
    pvlen = -1
    deadline = t0 + (dl_ms / 1000.0) + 15.0
    while time.monotonic() < deadline:
        line = proc.stdout.readline()
        if not line:
            break
        s = line.strip()
        if s.startswith("info "):
            mn = re.search(r"\bnodes\s+(\d+)", s)
            mp = re.search(r"\bnps\s+(\d+)", s)
            mt = re.search(r"\btime\s+(\d+)", s)
            if mn:
                last_nodes = int(mn.group(1))
            if mp:
                last_nps = int(mp.group(1))
            if "1st result:" in s and mt and first_mate_ms is None:
                first_mate_ms = int(mt.group(1))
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
    proof_ms = first_mate_ms if (first_mate_ms is not None and post_level != "None") else elapsed_ms
    post_ms = max(0, elapsed_ms - proof_ms) if post_level != "None" else 0
    return {
        "verdict": verdict,
        "pvlen": str(pvlen),
        "strict_bound": str(pvlen) if verdict == "mate" else "-1",
        "pv_minimal": "1" if (verdict == "mate" and post_level == "MinLength") else "0",
        "proof_ms": proof_ms,
        "post_ms": post_ms,
        "total_ms": elapsed_ms,
        "nodes_or_visits": last_nodes,
        "nps_or_vps": last_nps,
        "verified": "0",
        "note": "",
    }


def run_shtsume(sfen: str, dl_ms: int, level: int):
    proc = subprocess.Popen(
        [str(SH_BIN)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
    )
    assert proc.stdin is not None and proc.stdout is not None
    proc.stdin.write(
        f"usi\n"
        f"setoption name USI_Hash value 256\n"
        f"setoption name search_level value {level}\n"
        f"isready\n"
    )
    proc.stdin.flush()
    while True:
        line = proc.stdout.readline()
        if not line or line.strip() == "readyok":
            break
    proc.stdin.write(f"usinewgame\nposition sfen {sfen}\ngo mate {dl_ms}\n")
    proc.stdin.flush()
    t0 = time.monotonic()
    last_nodes = 0
    last_nps = 0
    verdict = "unknown"
    pvlen = -1
    redundant = False
    perpetual_or_abort = False
    lv_notes = []
    deadline = t0 + (dl_ms / 1000.0) + 15.0
    while time.monotonic() < deadline:
        line = proc.stdout.readline()
        if not line:
            break
        s = line.strip()
        if not s:
            continue
        if s.startswith("info "):
            mn = re.search(r"\bnodes\s+(\d+)", s)
            mp = re.search(r"\bnps\s+(\d+)", s)
            if mn:
                last_nodes = int(mn.group(1))
            if mp:
                last_nps = int(mp.group(1))
            if "Checkmate with hand!" in s:
                redundant = True
            if "Perpetual check!" in s:
                perpetual_or_abort = True
            ml = re.match(r"info string (LV\d+ \d+steps .*)", s)
            if ml:
                lv_notes.append(ml.group(1))
        elif s.startswith("checkmate "):
            arg = s[len("checkmate "):].strip()
            if arg == "nomate":
                # In shtsume nusi.c:385-395, timeout (`g_suspend`) and loops both emit
                # "info string Perpetual check!." + "checkmate nomate" rather than "timeout".
                verdict = "unknown" if perpetual_or_abort else "nomate"
            elif arg in ("timeout", "notimplemented"):
                verdict = "unknown"
            else:
                verdict = "mate"
                pvlen = len(arg.split())
            break
    elapsed_ms = int((time.monotonic() - t0) * 1000)
    try:
        proc.kill()
        proc.wait(timeout=2)
    except Exception:
        pass
    if last_nps == 0 and last_nodes > 0 and elapsed_ms > 0:
        last_nps = int(last_nodes * 1000 / elapsed_ms)
    notes = []
    if redundant:
        notes.append("checkmate_with_hand")
    if perpetual_or_abort:
        notes.append("perpetual_or_timeout")
    if lv_notes:
        notes.append(f"lv_steps={len(lv_notes)}")
    return {
        "verdict": verdict,
        "pvlen": str(pvlen),
        "strict_bound": "-1",
        "pv_minimal": "0",
        "proof_ms": elapsed_ms,
        "post_ms": 0,
        "total_ms": elapsed_ms,
        "nodes_or_visits": last_nodes,
        "nps_or_vps": last_nps,
        "verified": "0",
        "note": ";".join(notes),
    }


def main():
    rows = []
    for suite_name, path, dl_ms in SUITES:
        for name, stated, sfen in load_suite(path):
            rt1 = run_rt(sfen, 1, dl_ms, "proof_dag_only")
            rt8 = run_rt(sfen, 8, dl_ms, "proof_dag_only")
            kh1 = run_kh(sfen, 1, dl_ms, "None")
            kh8 = run_kh(sfen, 8, dl_ms, "None")
            sh0 = run_shtsume(sfen, dl_ms, 0)

            configs = [
                ("rt_init_1T", 1, rt1),
                ("rt_init_8T", 8, rt8),
            ]
            if rt1["verdict"] == "mate":
                configs.append(("rt_full_1T", 1, run_rt(sfen, 1, dl_ms, "full")))
            if rt8["verdict"] == "mate":
                configs.append(("rt_full_8T", 8, run_rt(sfen, 8, dl_ms, "full")))
            configs.extend([
                ("kh_init_1T", 1, kh1),
                ("kh_init_8T", 8, kh8),
            ])
            if kh1["verdict"] == "mate":
                configs.append(("kh_min_1T", 1, run_kh(sfen, 1, dl_ms, "MinLength")))
            if kh8["verdict"] == "mate":
                configs.append(("kh_min_8T", 8, run_kh(sfen, 8, dl_ms, "MinLength")))
            configs.append(("shtsume_lv0_1T", 1, sh0))
            if sh0["verdict"] == "mate":
                configs.append(("shtsume_lv3_1T", 1, run_shtsume(sfen, dl_ms, 3)))

            for solver_name, threads, res in configs:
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
                    f"{suite_name:7s} {name:18s} {solver_name:14s} {res['verdict']:7s} "
                    f"pv={res['pvlen']:>3s} p_ms={res['proof_ms']:6d} post={res['post_ms']:5d} "
                    f"tot={res['total_ms']:6d} n={res['nodes_or_visits']:9d} {res['note']}",
                    flush=True,
                )

    with OUT.open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
        w.writeheader()
        w.writerows(rows)
    print(f"WROTE {OUT} ({len(rows)} rows)", flush=True)


if __name__ == "__main__":
    main()
