#!/usr/bin/env python3
"""Unified, reproducible benchmark runner for rust-tsume, KomoringHeights, and shtsume.

Supports:
  - 241-problem official corpus ledger (`bench/corpus/corpus.csv`, running the 31
    problems with in-repo SFENs by default, or all 241 when `--local-ledger <csv>` is
    supplied).
  - Phase T core suite (`bench/problems_phase_t.tsv`).
  - Held-out Stage 5 suite (`bench/problems_heldout_stage5.tsv`).

Records all required integration metrics:
  proof_ms, verify_ms, shortest_ms, sakui_ms, total_ms, visits, nodes, peak_rss_kb,
  unknown_rate (summary), and 1T / parallel mode comparison.

Length columns (Issue #55, C2 two-tier output): `pvlen_line` is the length of
the line each engine returned, in that engine's own counting basis (rt Full
mode: modulo count of the filtered line; KHO: strict count; shtsume: nominal
count). It is one line's length, not a certified game value.
`proven_bound_strict` is a certified upper bound on the strict mate length
(-1 when the harness records none). `nominal_certified` is `uncertified` for
every engine here: this runner performs no two-sided nominal certification,
and no line length above may be read as a certified nominal value.
"""

from __future__ import annotations

import argparse
import csv
import json
import os
import platform
import re
import subprocess
import sys
import time
from pathlib import Path
from typing import Dict, List, Optional, Tuple


ROOT = Path(__file__).resolve().parent.parent
DEFAULT_RT_BIN = ROOT / "target/release/examples/bench_one"
DEFAULT_KH_BIN = ROOT.parent / "KomoringHeights/source/KomoringHeights-by-gcc"
DEFAULT_SHTSUME_BIN = ROOT.parent / "shtsume/shtsume"


def load_tsv_suite(path: Path) -> List[Dict[str, str]]:
    items: List[Dict[str, str]] = []
    for line in path.read_text(encoding="utf-8").splitlines():
        s = line.strip()
        if not s or s.startswith("#"):
            continue
        parts = s.split("\t")
        if len(parts) < 3:
            continue
        items.append(
            {
                "id": parts[0],
                "split": path.stem,
                "nominal_plies": parts[1],
                "sfen": parts[2],
            }
        )
    return items


def load_corpus_ledger(path: Path, split_filter: str) -> List[Dict[str, str]]:
    items: List[Dict[str, str]] = []
    with path.open("r", encoding="utf-8", newline="") as f:
        reader = csv.DictReader(f)
        for row in reader:
            sfen = (row.get("sfen") or "").strip()
            if "/" not in sfen:
                continue
            sp = (row.get("split") or "").strip()
            if split_filter != "all" and sp != split_filter:
                continue
            items.append(
                {
                    "id": row.get("id", ""),
                    "split": sp,
                    "nominal_plies": row.get("nominal_plies_primary", ""),
                    "sfen": sfen,
                }
            )
    return items


def _kv_f_ms(kv: Dict[str, str], key: str, default: float = 0.0) -> float:
    val = kv.get(key)
    if val is None or val == "":
        return default
    try:
        return float(val)
    except ValueError:
        return default


def run_rt_bench_one(
    rt_bin: Path,
    sfen: str,
    mode_tag: str,
    solve_mode: str,
    deadline_ms: int,
    threads: int,
    tt_mb: int,
    visit_budget: int,
    extra_env: Optional[Dict[str, str]] = None,
) -> Dict[str, str]:
    env = dict(os.environ)
    env.update(
        {
            "RT_BENCH_SFEN": sfen,
            "RT_BENCH_DEADLINE_MS": str(deadline_ms),
            "RT_BENCH_SOLVE_MODE": solve_mode,
            "RT_BENCH_VISIT_BUDGET": str(visit_budget),
        }
    )
    if mode_tag == "legacy":
        env["RT_TT_ENGINE"] = "0"
    elif mode_tag in ("tt_1t", "tt_mt", "tt_bounded"):
        env["RT_TT_ENGINE"] = "1"
        env["RT_DELAYED_INTER"] = "1"
        env["RT_TT_MB"] = str(tt_mb)
        env["RT_TT_THREADS"] = str(1 if mode_tag == "tt_1t" else threads)
        if mode_tag == "tt_bounded":
            env["RT_SHORTEST_ENGINE"] = "bounded_tt"
    if extra_env:
        env.update(extra_env)

    t0 = time.monotonic()
    try:
        res = subprocess.run(
            [str(rt_bin)],
            env=env,
            capture_output=True,
            text=True,
            timeout=(deadline_ms / 1000.0) + 30.0,
        )
        wall_ms = int((time.monotonic() - t0) * 1000)
    except subprocess.TimeoutExpired:
        wall_ms = int((time.monotonic() - t0) * 1000)
        return {
            "verdict": "timeout",
            "pvlen_line": "-1",
            "proven_bound_strict": "-1",
            "nominal_certified": "uncertified",
            "pv_minimal": "0",
            "proof_ms": str(wall_ms),
            "verify_ms": "0.00",
            "shortest_ms": "0.00",
            "sakui_ms": "0.00",
            "post_ms": "0",
            "total_ms": str(wall_ms),
            "visits": "0",
            "nodes": "0",
            "peak_rss_kb": "0",
            "has_exact_dag": "0",
            "note": "subprocess_timeout",
        }

    kv: Dict[str, str] = {}
    for line in res.stdout.splitlines():
        if line.startswith("BENCH1\t"):
            kv = dict(p.split("=", 1) for p in line.split("\t")[1:] if "=" in p)
            break

    if not kv:
        return {
            "verdict": "error",
            "pvlen_line": "-1",
            "proven_bound_strict": "-1",
            "nominal_certified": "uncertified",
            "pv_minimal": "0",
            "proof_ms": str(wall_ms),
            "verify_ms": "0.00",
            "shortest_ms": "0.00",
            "sakui_ms": "0.00",
            "post_ms": "0",
            "total_ms": str(wall_ms),
            "visits": "0",
            "nodes": "0",
            "peak_rss_kb": "0",
            "has_exact_dag": "0",
            "note": f"rc={res.returncode}",
        }

    # Verify time = TT cert/DAG extraction + disproof/DAG verification (`cert_verify_ms` or `pv_extract_ms`)
    verify_ms = _kv_f_ms(kv, "cert_verify_ms", 0.0) + _kv_f_ms(kv, "pv_extract_ms", 0.0)
    shortest_ms = _kv_f_ms(kv, "refine_andor_ms", 0.0)
    sakui_ms = _kv_f_ms(kv, "mudaai_filter_ms", 0.0)
    return {
        "verdict": kv.get("verdict", "unknown"),
        "pvlen_line": kv.get("pvlen_line", "-1"),
        "proven_bound_strict": kv.get("proven_bound_strict", "-1"),
        "nominal_certified": kv.get("nominal_certified", "uncertified"),
        "pv_minimal": kv.get("pv_minimal", "0"),
        "proof_ms": kv.get("proof_ms", str(wall_ms)),
        "verify_ms": f"{verify_ms:.2f}",
        "shortest_ms": f"{shortest_ms:.2f}",
        "sakui_ms": f"{sakui_ms:.2f}",
        "post_ms": kv.get("post_ms", "0"),
        "total_ms": kv.get("total_ms", str(wall_ms)),
        "visits": kv.get("visits", "0"),
        "nodes": kv.get("nodes", "0"),
        "peak_rss_kb": kv.get("peak_rss_kb", "0"),
        "has_exact_dag": kv.get("has_exact_dag", "0"),
        "note": "",
    }


def run_kh(kh_bin: Path, sfen: str, threads: int, tt_mb: int, dl_ms: int, post_level: str) -> Dict[str, str]:
    proc = subprocess.Popen(
        [str(kh_bin)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
    )
    assert proc.stdin is not None and proc.stdout is not None
    proc.stdin.write(
        f"usi\n"
        f"setoption name USI_Hash value {tt_mb}\n"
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
    first_mate_ms: Optional[int] = None
    last_nodes = 0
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
            mt = re.search(r"\btime\s+(\d+)", s)
            if mn:
                last_nodes = int(mn.group(1))
            if "1st result:" in s and mt and first_mate_ms is None:
                first_mate_ms = int(mt.group(1))
        elif s.startswith("checkmate "):
            arg = s[len("checkmate ") :].strip()
            if arg in ("timeout", "notimplemented"):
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
    proof_ms = first_mate_ms if (first_mate_ms is not None and post_level != "None") else elapsed_ms
    post_ms = max(0, elapsed_ms - proof_ms) if post_level != "None" else 0
    return {
        "verdict": verdict,
        "pvlen_line": str(pvlen),
        "proven_bound_strict": str(pvlen) if verdict == "mate" else "-1",
        "nominal_certified": "uncertified",
        "pv_minimal": "1" if (verdict == "mate" and post_level == "MinLength") else "0",
        "proof_ms": str(proof_ms),
        "verify_ms": "0.00",
        "shortest_ms": str(post_ms),
        "sakui_ms": "0.00",
        "post_ms": str(post_ms),
        "total_ms": str(elapsed_ms),
        "visits": str(last_nodes),
        "nodes": str(last_nodes),
        "peak_rss_kb": "0",
        "has_exact_dag": "0",
        "note": f"RootIsAndNodeIfChecked=false;PostSearchLevel={post_level}",
    }


def run_shtsume(sh_bin: Path, sfen: str, tt_mb: int, dl_ms: int, level: int) -> Dict[str, str]:
    proc = subprocess.Popen(
        [str(sh_bin)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
    )
    assert proc.stdin is not None and proc.stdout is not None
    proc.stdin.write(
        f"usi\n"
        f"setoption name USI_Hash value {tt_mb}\n"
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
    verdict = "unknown"
    pvlen = -1
    perpetual_or_abort = False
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
            if mn:
                last_nodes = int(mn.group(1))
            if "Perpetual check!" in s:
                perpetual_or_abort = True
        elif s.startswith("checkmate "):
            arg = s[len("checkmate ") :].strip()
            if arg == "nomate":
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
    return {
        "verdict": verdict,
        "pvlen_line": str(pvlen),
        "proven_bound_strict": "-1",
        "nominal_certified": "uncertified",
        "pv_minimal": "0",
        "proof_ms": str(elapsed_ms),
        "verify_ms": "0.00",
        "shortest_ms": "0.00",
        "sakui_ms": "0.00",
        "post_ms": "0",
        "total_ms": str(elapsed_ms),
        "visits": str(last_nodes),
        "nodes": str(last_nodes),
        "peak_rss_kb": "0",
        "has_exact_dag": "0",
        "note": f"search_level={level}",
    }


def main() -> int:
    ap = argparse.ArgumentParser(description="rust-tsume unified benchmark harness")
    ap.add_argument("--suite", choices=["corpus", "phase_t", "heldout"], default="phase_t")
    ap.add_argument("--local-ledger", type=Path, default=None, help="Optional private corpus CSV containing local SFENs")
    ap.add_argument("--split", default="all", help="Corpus split filter (all | dev | validation | holdout)")
    ap.add_argument("--modes", default="legacy", help="Comma-separated: legacy,tt_1t,tt_mt,tt_bounded,kh,shtsume")
    ap.add_argument("--solve-mode", choices=["proof_only", "proof_dag_only", "full"], default="proof_dag_only")
    ap.add_argument("--deadline-ms", type=int, default=15000)
    ap.add_argument("--threads", type=int, default=8)
    ap.add_argument("--tt-mb", type=int, default=256)
    ap.add_argument("--visit-budget", type=int, default=2_000_000_000)
    ap.add_argument("--limit", type=int, default=0, help="Optional max problems (0 = all)")
    ap.add_argument("--rt-bin", type=Path, default=DEFAULT_RT_BIN)
    ap.add_argument("--kh-bin", type=Path, default=DEFAULT_KH_BIN)
    ap.add_argument("--shtsume-bin", type=Path, default=DEFAULT_SHTSUME_BIN)
    ap.add_argument("--out", type=Path, default=ROOT / "bench/results/corpus_bench.csv")
    args = ap.parse_args()

    if args.suite == "corpus":
        ledger_path = args.local_ledger or (ROOT / "bench/corpus/corpus.csv")
        problems = load_corpus_ledger(ledger_path, args.split)
    elif args.suite == "phase_t":
        problems = load_tsv_suite(ROOT / "bench/problems_phase_t.tsv")
    else:
        problems = load_tsv_suite(ROOT / "bench/problems_heldout_stage5.tsv")

    if args.limit > 0:
        problems = problems[: args.limit]
    if not problems:
        print("No problems with SFENs matched selection.", file=sys.stderr)
        return 1

    modes = [m.strip() for m in args.modes.split(",") if m.strip()]
    args.out.parent.mkdir(parents=True, exist_ok=True)
    fieldnames = [
        "suite",
        "id",
        "split",
        "expected_nominal",
        "engine_mode",
        "solve_mode",
        "threads",
        "verdict",
        "pvlen_line",
        "proven_bound_strict",
        "nominal_certified",
        "pv_minimal",
        "proof_ms",
        "verify_ms",
        "shortest_ms",
        "sakui_ms",
        "post_ms",
        "total_ms",
        "visits",
        "nodes",
        "peak_rss_kb",
        "has_exact_dag",
        "note",
    ]

    git_sha = subprocess.check_output(["git", "rev-parse", "--short", "HEAD"], cwd=ROOT, text=True).strip()
    summary: Dict[str, Dict[str, int]] = {m: {"total": 0, "mate": 0, "nomate": 0, "unknown": 0} for m in modes}

    with args.out.open("w", encoding="utf-8", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=fieldnames)
        writer.writeheader()
        for prob in problems:
            for mode in modes:
                if mode == "kh":
                    if not args.kh_bin.exists():
                        continue
                    post = "MinLength" if args.solve_mode == "full" else "None"
                    r = run_kh(args.kh_bin, prob["sfen"], 1, args.tt_mb, args.deadline_ms, post)
                    eff_threads = 1
                elif mode == "shtsume":
                    if not args.shtsume_bin.exists():
                        continue
                    lvl = 3 if args.solve_mode == "full" else 2
                    r = run_shtsume(args.shtsume_bin, prob["sfen"], args.tt_mb, args.deadline_ms, lvl)
                    eff_threads = 1
                else:
                    r = run_rt_bench_one(
                        args.rt_bin,
                        prob["sfen"],
                        mode,
                        args.solve_mode,
                        args.deadline_ms,
                        args.threads,
                        args.tt_mb,
                        args.visit_budget,
                    )
                    eff_threads = args.threads if mode == "tt_mt" else 1

                summary[mode]["total"] += 1
                v = r["verdict"]
                if v in ("mate", "nomate"):
                    summary[mode][v] += 1
                else:
                    summary[mode]["unknown"] += 1

                row = {
                    "suite": args.suite,
                    "id": prob["id"],
                    "split": prob["split"],
                    "expected_nominal": prob["nominal_plies"],
                    "engine_mode": mode,
                    "solve_mode": args.solve_mode,
                    "threads": str(eff_threads),
                    **r,
                }
                writer.writerow(row)
                f.flush()
                print(
                    f"[{mode:10s}] {prob['id']:22s} verdict={v:7s} pv={r['pvlen_line']:>3s} "
                    f"proof={r['proof_ms']:>6s}ms verify={r['verify_ms']:>6s}ms post={r['post_ms']:>6s}ms "
                    f"tot={r['total_ms']:>6s}ms rss={r['peak_rss_kb']}KB"
                )

    env_meta = {
        "git_sha": git_sha,
        "platform": platform.platform(),
        "machine": platform.machine(),
        "suite": args.suite,
        "solve_mode": args.solve_mode,
        "deadline_ms": args.deadline_ms,
        "threads": args.threads,
        "tt_mb": args.tt_mb,
        "summary": summary,
    }
    args.out.with_suffix(".csv.env.json").write_text(json.dumps(env_meta, indent=2), encoding="utf-8")
    print("\n=== SUMMARY ===")
    for m, st in summary.items():
        tot = max(st["total"], 1)
        unk_pct = 100.0 * st["unknown"] / tot
        print(f"  {m:10s}: total={st['total']} mate={st['mate']} nomate={st['nomate']} unknown={st['unknown']} ({unk_pct:.1f}%)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
