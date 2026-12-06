#!/usr/bin/env python3
"""Formal Phase SH-6 multi-engine benchmark harness with ledger connection.

Compares:
  - sh-rust (proof_only, proof_dag_only, full)
  - sh-native (proof_only, proof_dag_only)
  - rt-native (proof_only, proof_dag_only, full)
  - shtsume (standalone upstream v1.2.7e USI binary)
  - kho (KomoringHeights USI binary when --kh-bin exists, plus corpus.csv kho_fork reference)

Records all 10 required metrics:
  1. Solve count & solve rate
  2. Nominal ply match rate (作意手数一致率)
  3. Sakui sequence match rate (作意手順一致率; when `sakui_usi` / KIF moves are available)
  4. Shortest-mate certification count (最短性認証数)
  5. False verdict count (誤判定数)
  6. Pure search time (純粋探索時間)
  7. Certified total time (認証込み総時間)
  8. Peak RSS (KiB)
  9. Timed-out works (タイムアウト作品)
 10. Head-to-head win/loss counts against each rival engine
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
DEFAULT_ENGINE_BIN = Path(os.environ.get("CARGO_TARGET_DIR", str(ROOT / "target"))) / "release/examples/bench_engine_one"
DEFAULT_SHTSUME_BIN = Path("/tmp/rt-target-sh/shtsume-upstream")
DEFAULT_KH_BIN = ROOT.parent / "KomoringHeights/source/KomoringHeights-by-gcc"


def parse_expected_verdict_and_plies(row: Dict[str, str]) -> Tuple[str, Optional[int]]:
    strict = (row.get("strict_plies_aux") or "").strip()
    nom = (row.get("nominal_plies_primary") or "").strip()
    if "不詰" in strict or "nomate" in strict.lower():
        return ("nomate", None)
    if nom.isdigit():
        return ("mate", int(nom))
    m = re.search(r"最短(\d+)手", strict)
    if m:
        return ("mate", int(m.group(1)))
    return ("mate", None)


def parse_kho_fork_ref(row: Dict[str, str]) -> Optional[Dict[str, object]]:
    s = (row.get("kho_fork") or "").strip()
    if not s or s.startswith("未検証"):
        return None
    if s.startswith("mate"):
        mp = re.search(r"発見(\d+)手", s)
        mt = re.search(r"([0-9.]+)秒", s)
        return {
            "verdict": "mate",
            "pvlen": int(mp.group(1)) if mp else -1,
            "total_ms": int(float(mt.group(1)) * 1000) if mt else -1,
        }
    if s.startswith("timeout"):
        return {"verdict": "unknown", "pvlen": -1, "total_ms": -1}
    return None


def load_ledger(path: Path, split_filter: str) -> List[Dict[str, object]]:
    items: List[Dict[str, object]] = []
    with path.open("r", encoding="utf-8", newline="") as f:
        reader = csv.DictReader(f)
        for row in reader:
            sfen = (row.get("sfen") or "").strip()
            if "/" not in sfen:
                continue
            sp = (row.get("split") or "").strip()
            if split_filter != "all" and sp != split_filter:
                continue
            exp_verdict, exp_plies = parse_expected_verdict_and_plies(row)
            sakui_usi = (row.get("sakui_usi") or "").strip()
            items.append(
                {
                    "id": (row.get("id") or "").strip(),
                    "split": sp,
                    "band": (row.get("band") or "").strip(),
                    "sfen": sfen,
                    "expected_verdict": exp_verdict,
                    "expected_plies": exp_plies,
                    "sakui_usi": sakui_usi,
                    "kho_fork_ref": parse_kho_fork_ref(row),
                }
            )
    return items


def run_rust_engine(
    engine_bin: Path,
    engine: str,
    mode: str,
    sfen: str,
    tt_mb: int,
    timeout_ms: int,
    visit_budget: int,
) -> Dict[str, object]:
    env = dict(os.environ)
    env.update(
        {
            "RT_ENGINE": engine,
            "RT_SOLVE_MODE": mode,
            "RT_SFEN": sfen,
            "RT_TT_MB": str(tt_mb),
            "RT_TIMEOUT_MS": str(timeout_ms),
            "RT_VISIT_BUDGET": str(visit_budget),
        }
    )
    t0 = time.monotonic()
    try:
        res = subprocess.run(
            [str(engine_bin)],
            env=env,
            capture_output=True,
            text=True,
            timeout=(timeout_ms / 1000.0) + 30.0,
        )
    except subprocess.TimeoutExpired:
        wall_us = int((time.monotonic() - t0) * 1_000_000)
        return {
            "verdict": "unknown",
            "raw_verdict": "unknown",
            "verified": 0,
            "pv_minimal": 0,
            "pvlen": -1,
            "proven_bound": -1,
            "nodes": 0,
            "tt_entries": 0,
            "search_us": wall_us,
            "elapsed_us": wall_us,
            "peak_rss_kb": 0,
            "has_exact_dag": 0,
            "pv": "",
            "note": "subprocess_timeout",
        }
    kv: Dict[str, str] = {}
    for line in res.stdout.splitlines():
        if line.startswith("ENGINE1\t"):
            for part in line.split("\t")[1:]:
                if "=" in part:
                    k, v = part.split("=", 1)
                    kv[k] = v
            break
    if not kv:
        wall_us = int((time.monotonic() - t0) * 1_000_000)
        return {
            "verdict": "unknown",
            "raw_verdict": "unknown",
            "verified": 0,
            "pv_minimal": 0,
            "pvlen": -1,
            "proven_bound": -1,
            "nodes": 0,
            "tt_entries": 0,
            "search_us": wall_us,
            "elapsed_us": wall_us,
            "peak_rss_kb": 0,
            "has_exact_dag": 0,
            "pv": "",
            "note": f"rc={res.returncode}",
        }
    return {
        "verdict": kv.get("verdict", "unknown"),
        "raw_verdict": kv.get("raw_verdict", "unknown"),
        "verified": int(kv.get("verified", "0")),
        "pv_minimal": int(kv.get("pv_minimal", "0")),
        "pvlen": int(kv.get("pvlen", "-1")),
        "proven_bound": int(kv.get("proven_bound", "-1")),
        "nodes": int(kv.get("nodes", "0")),
        "tt_entries": int(kv.get("tt_entries", "0")),
        "search_us": int(kv.get("search_us", "0")),
        "elapsed_us": int(kv.get("elapsed_us", "0")),
        "peak_rss_kb": int(kv.get("peak_rss_kb", "0")),
        "has_exact_dag": int(kv.get("has_exact_dag", "0")),
        "pv": kv.get("pv", ""),
        "note": "",
    }


def _measure_rss_wrapper(cmd: List[str]) -> List[str]:
    if platform.system() == "Darwin" and Path("/usr/bin/time").exists():
        return ["/usr/bin/time", "-l", *cmd]
    return cmd


def _parse_macos_rss_kb(stderr_text: str) -> int:
    m = re.search(r"(\d+)\s+maximum resident set size", stderr_text)
    if m:
        return int(m.group(1)) // 1024
    return 0


def run_shtsume_upstream(
    sh_bin: Path,
    sfen: str,
    tt_mb: int,
    timeout_ms: int,
    search_level: int = 0,
) -> Dict[str, object]:
    proc = subprocess.Popen(
        _measure_rss_wrapper([str(sh_bin)]),
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    assert proc.stdin is not None and proc.stdout is not None and proc.stderr is not None
    proc.stdin.write(
        f"usi\nsetoption name USI_Hash value {tt_mb}\nsetoption name search_level value {search_level}\nisready\n"
    )
    proc.stdin.flush()
    while True:
        line = proc.stdout.readline()
        if not line or line.strip() == "readyok":
            break
    proc.stdin.write(f"usinewgame\nposition sfen {sfen}\ngo mate {timeout_ms}\n")
    proc.stdin.flush()
    t0 = time.monotonic()
    verdict = "unknown"
    pv = ""
    pvlen = -1
    nodes = 0
    deadline = t0 + (timeout_ms / 1000.0) + 10.0
    while time.monotonic() < deadline:
        line = proc.stdout.readline()
        if not line:
            break
        s = line.strip()
        if s.startswith("info "):
            mn = re.search(r"\bnodes\s+(\d+)", s)
            if mn:
                nodes = int(mn.group(1))
        elif s.startswith("checkmate "):
            arg = s[len("checkmate ") :].strip()
            if arg == "nomate":
                verdict = "nomate"
            elif arg in ("timeout", "notimplemented"):
                verdict = "unknown"
            else:
                verdict = "mate"
                pv = arg
                pvlen = len(arg.split())
            break
    elapsed_us = int((time.monotonic() - t0) * 1_000_000)
    try:
        proc.stdin.write("quit\n")
        proc.stdin.flush()
        _, err = proc.communicate(timeout=3)
    except Exception:
        proc.kill()
        _, err = proc.communicate()
    rss_kb = _parse_macos_rss_kb(err or "")
    return {
        "verdict": verdict,
        "raw_verdict": verdict,
        "verified": 0,
        "pv_minimal": 0,
        "pvlen": pvlen,
        "proven_bound": -1,
        "nodes": nodes,
        "tt_entries": 0,
        "search_us": elapsed_us,
        "elapsed_us": elapsed_us,
        "peak_rss_kb": rss_kb,
        "has_exact_dag": 0,
        "pv": pv,
        "note": f"upstream_shtsume;level={search_level}",
    }


def run_kho(
    kh_bin: Path,
    sfen: str,
    tt_mb: int,
    timeout_ms: int,
    post_level: str = "None",
) -> Dict[str, object]:
    proc = subprocess.Popen(
        _measure_rss_wrapper([str(kh_bin)]),
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    assert proc.stdin is not None and proc.stdout is not None and proc.stderr is not None
    proc.stdin.write(
        f"usi\n"
        f"setoption name USI_Hash value {tt_mb}\n"
        f"setoption name Threads value 1\n"
        f"setoption name RootIsAndNodeIfChecked value false\n"
        f"setoption name PostSearchLevel value {post_level}\n"
        f"isready\n"
    )
    proc.stdin.flush()
    while True:
        line = proc.stdout.readline()
        if not line or line.strip() == "readyok":
            break
    proc.stdin.write(f"position sfen {sfen}\ngo mate {timeout_ms}\n")
    proc.stdin.flush()
    t0 = time.monotonic()
    first_ms: Optional[int] = None
    nodes = 0
    verdict = "unknown"
    pv = ""
    pvlen = -1
    deadline = t0 + (timeout_ms / 1000.0) + 15.0
    while time.monotonic() < deadline:
        line = proc.stdout.readline()
        if not line:
            break
        s = line.strip()
        if s.startswith("info "):
            mn = re.search(r"\bnodes\s+(\d+)", s)
            mt = re.search(r"\btime\s+(\d+)", s)
            if mn:
                nodes = int(mn.group(1))
            if "1st result:" in s and mt and first_ms is None:
                first_ms = int(mt.group(1))
        elif s.startswith("checkmate "):
            arg = s[len("checkmate ") :].strip()
            if arg == "nomate":
                verdict = "nomate"
            elif arg in ("timeout", "notimplemented"):
                verdict = "unknown"
            else:
                verdict = "mate"
                pv = arg
                pvlen = len(arg.split())
            break
    elapsed_us = int((time.monotonic() - t0) * 1_000_000)
    try:
        proc.stdin.write("quit\n")
        proc.stdin.flush()
        _, err = proc.communicate(timeout=3)
    except Exception:
        proc.kill()
        _, err = proc.communicate()
    rss_kb = _parse_macos_rss_kb(err or "")
    search_us = (first_ms * 1000) if (first_ms is not None and post_level != "None") else elapsed_us
    return {
        "verdict": verdict,
        "raw_verdict": verdict,
        "verified": 0,
        "pv_minimal": 1 if (verdict == "mate" and post_level == "MinLength") else 0,
        "pvlen": pvlen,
        "proven_bound": pvlen if verdict == "mate" else -1,
        "nodes": nodes,
        "tt_entries": 0,
        "search_us": search_us,
        "elapsed_us": elapsed_us,
        "peak_rss_kb": rss_kb,
        "has_exact_dag": 0,
        "pv": pv,
        "note": f"kho;PostSearchLevel={post_level}",
    }


def is_false_verdict(expected_verdict: str, got_verdict: str) -> bool:
    if got_verdict == "unknown":
        return False
    return expected_verdict != got_verdict


def main() -> int:
    ap = argparse.ArgumentParser(description="Formal Phase SH-6 multi-engine benchmark harness")
    ap.add_argument("--ledger", type=Path, default=ROOT / "bench/corpus/corpus.csv")
    ap.add_argument("--local-ledger", type=Path, default=None, help="Private corpus CSV with full 50/241 SFENs & optional sakui_usi")
    ap.add_argument("--split", default="all")
    ap.add_argument(
        "--configs",
        default="sh-rust:proof_only,sh-rust:proof_dag_only,sh-rust:full,sh-native:proof_only,sh-native:proof_dag_only,rt-native:proof_only,rt-native:proof_dag_only,rt-native:full,shtsume:proof_only",
        help="Comma-separated engine:mode specs (add kho:proof_only,kho:full when --kh-bin exists)",
    )
    ap.add_argument("--tt-mb", type=int, default=64)
    ap.add_argument("--timeout-ms", type=int, default=15000)
    ap.add_argument("--visit-budget", type=int, default=100_000_000)
    ap.add_argument("--engine-bin", type=Path, default=DEFAULT_ENGINE_BIN)
    ap.add_argument("--shtsume-bin", type=Path, default=DEFAULT_SHTSUME_BIN)
    ap.add_argument("--kh-bin", type=Path, default=DEFAULT_KH_BIN)
    ap.add_argument("--out-prefix", type=Path, default=ROOT / "bench/results/sh_phase6_corpus31")
    args = ap.parse_args()

    ledger_path = args.local_ledger or args.ledger
    problems = load_ledger(ledger_path, args.split)
    if not problems:
        print("No problems with SFENs found.", file=sys.stderr)
        return 1

    specs: List[Tuple[str, str]] = []
    for tok in args.configs.split(","):
        tok = tok.strip()
        if not tok:
            continue
        eng, mode = tok.split(":", 1)
        if eng == "kho" and not args.kh_bin.exists():
            print(f"[skip] {tok}: KHO binary not found at {args.kh_bin}", file=sys.stderr)
            continue
        if eng == "shtsume" and not args.shtsume_bin.exists():
            print(f"[skip] {tok}: shtsume binary not found at {args.shtsume_bin}", file=sys.stderr)
            continue
        specs.append((eng, mode))

    csv_path = args.out_prefix.with_suffix(".csv")
    md_path = args.out_prefix.with_suffix(".md")
    json_path = args.out_prefix.with_suffix(".summary.json")
    csv_path.parent.mkdir(parents=True, exist_ok=True)

    fieldnames = [
        "id",
        "split",
        "band",
        "expected_verdict",
        "expected_plies",
        "config",
        "engine",
        "mode",
        "verdict",
        "raw_verdict",
        "verified",
        "pv_minimal",
        "pvlen",
        "proven_bound",
        "plies_match",
        "sakui_match",
        "false_verdict",
        "nodes",
        "tt_entries",
        "search_ms",
        "total_ms",
        "peak_rss_kb",
        "has_exact_dag",
        "pv",
        "note",
    ]

    results_by_cfg: Dict[str, Dict[str, Dict[str, object]]] = {f"{e}:{m}": {} for e, m in specs}

    with csv_path.open("w", encoding="utf-8", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=fieldnames)
        writer.writeheader()
        for prob in problems:
            pid = str(prob["id"])
            sfen = str(prob["sfen"])
            exp_v = str(prob["expected_verdict"])
            exp_p = prob["expected_plies"]
            sakui_usi = str(prob["sakui_usi"])
            for eng, mode in specs:
                cfg_key = f"{eng}:{mode}"
                if eng == "shtsume":
                    r = run_shtsume_upstream(args.shtsume_bin, sfen, args.tt_mb, args.timeout_ms, 0)
                elif eng == "kho":
                    post = "MinLength" if mode == "full" else "None"
                    r = run_kho(args.kh_bin, sfen, args.tt_mb, args.timeout_ms, post)
                else:
                    r = run_rust_engine(
                        args.engine_bin, eng, mode, sfen, args.tt_mb, args.timeout_ms, args.visit_budget
                    )
                verdict = str(r["verdict"])
                pvlen = int(r["pvlen"])
                pv_str = str(r["pv"])
                plies_match = int(verdict == "mate" and exp_p is not None and pvlen == int(exp_p))
                sakui_match = -1 if not sakui_usi else int(verdict == "mate" and pv_str == sakui_usi)
                false_v = int(is_false_verdict(exp_v, verdict))
                search_ms = round(int(r["search_us"]) / 1000.0, 2)
                total_ms = round(int(r["elapsed_us"]) / 1000.0, 2)
                row = {
                    "id": pid,
                    "split": prob["split"],
                    "band": prob["band"],
                    "expected_verdict": exp_v,
                    "expected_plies": "" if exp_p is None else str(exp_p),
                    "config": cfg_key,
                    "engine": eng,
                    "mode": mode,
                    "verdict": verdict,
                    "raw_verdict": r["raw_verdict"],
                    "verified": r["verified"],
                    "pv_minimal": r["pv_minimal"],
                    "pvlen": pvlen,
                    "proven_bound": r["proven_bound"],
                    "plies_match": plies_match,
                    "sakui_match": sakui_match,
                    "false_verdict": false_v,
                    "nodes": r["nodes"],
                    "tt_entries": r["tt_entries"],
                    "search_ms": search_ms,
                    "total_ms": total_ms,
                    "peak_rss_kb": r["peak_rss_kb"],
                    "has_exact_dag": r["has_exact_dag"],
                    "pv": pv_str,
                    "note": r["note"],
                }
                writer.writerow(row)
                f.flush()
                results_by_cfg[cfg_key][pid] = row
                print(
                    f"[{cfg_key:24s}] {pid:16s} ver={verdict:7s} ply={pvlen:>3d} (exp={str(exp_p):>4s}) "
                    f"min={r['pv_minimal']} srch={search_ms:>7.1f}ms tot={total_ms:>7.1f}ms rss={r['peak_rss_kb']}KB"
                )

    # Aggregate 10 metrics per config
    total_n = len(problems)
    mate_with_exp_plies = sum(1 for p in problems if p["expected_verdict"] == "mate" and p["expected_plies"] is not None)
    has_sakui_n = sum(1 for p in problems if p["sakui_usi"])
    summary: Dict[str, Dict[str, object]] = {}
    for eng, mode in specs:
        cfg_key = f"{eng}:{mode}"
        rows = list(results_by_cfg[cfg_key].values())
        solved = [r for r in rows if r["verdict"] in ("mate", "nomate") and r["false_verdict"] == 0]
        mates = [r for r in rows if r["verdict"] == "mate" and r["false_verdict"] == 0]
        nomates = [r for r in rows if r["verdict"] == "nomate" and r["false_verdict"] == 0]
        plies_ok = sum(int(r["plies_match"]) for r in rows)
        sakui_ok = sum(int(r["sakui_match"]) for r in rows if int(r["sakui_match"]) >= 0)
        min_cert = sum(int(r["pv_minimal"]) for r in rows)
        false_cnt = sum(int(r["false_verdict"]) for r in rows)
        search_sum = round(sum(float(r["search_ms"]) for r in rows), 1)
        total_sum = round(sum(float(r["total_ms"]) for r in rows), 1)
        peak_rss = max((int(r["peak_rss_kb"]) for r in rows), default=0)
        timeouts = [str(r["id"]) for r in rows if r["verdict"] == "unknown"]
        summary[cfg_key] = {
            "total": total_n,
            "solved": len(solved),
            "solve_rate_pct": round(100.0 * len(solved) / max(total_n, 1), 1),
            "mates": len(mates),
            "nomates": len(nomates),
            "plies_match": plies_ok,
            "plies_denom": mate_with_exp_plies,
            "plies_match_pct": round(100.0 * plies_ok / max(mate_with_exp_plies, 1), 1),
            "sakui_match": sakui_ok if has_sakui_n > 0 else None,
            "sakui_denom": has_sakui_n,
            "shortest_certified": min_cert,
            "false_verdicts": false_cnt,
            "search_ms_sum": search_sum,
            "total_ms_sum": total_sum,
            "peak_rss_kb": peak_rss,
            "timeouts": timeouts,
        }

    # Head-to-head win/loss matrix (comparing sh-rust:* vs rivals on solve + total_ms)
    h2h: Dict[str, Dict[str, Dict[str, int]]] = {}
    cfg_keys = [f"{e}:{m}" for e, m in specs]
    for a in cfg_keys:
        h2h[a] = {}
        for b in cfg_keys:
            if a == b:
                continue
            win_solve = loss_solve = win_speed = loss_speed = tie = 0
            for p in problems:
                pid = str(p["id"])
                ra = results_by_cfg[a][pid]
                rb = results_by_cfg[b][pid]
                sa = ra["verdict"] in ("mate", "nomate") and ra["false_verdict"] == 0
                sb = rb["verdict"] in ("mate", "nomate") and rb["false_verdict"] == 0
                if sa and not sb:
                    win_solve += 1
                elif sb and not sa:
                    loss_solve += 1
                elif sa and sb:
                    ta = float(ra["total_ms"])
                    tb = float(rb["total_ms"])
                    if ta + 0.5 < tb:
                        win_speed += 1
                    elif tb + 0.5 < ta:
                        loss_speed += 1
                    else:
                        tie += 1
            h2h[a][b] = {
                "win_solve": win_solve,
                "loss_solve": loss_solve,
                "win_speed": win_speed,
                "loss_speed": loss_speed,
                "tie": tie,
            }

    git_sha = subprocess.check_output(["git", "rev-parse", "--short", "HEAD"], cwd=ROOT, text=True).strip()
    meta = {
        "git_sha": git_sha,
        "platform": platform.platform(),
        "machine": platform.machine(),
        "ledger": str(ledger_path),
        "tt_mb": args.tt_mb,
        "timeout_ms": args.timeout_ms,
        "total_problems": total_n,
        "summary": summary,
        "h2h": h2h,
    }
    json_path.write_text(json.dumps(meta, indent=2, ensure_ascii=False), encoding="utf-8")

    # Emit Markdown report
    lines = [
        f"# Phase SH-6 Formal Benchmark ({total_n} works, TT={args.tt_mb}MiB, Timeout={args.timeout_ms}ms, git={git_sha})",
        "",
        "| Config | Solved | Rate | Plies Match | Sakui Match | Min Cert | False | Search Sum (ms) | Total Sum (ms) | Peak RSS (MiB) | Timeouts |",
        "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|",
    ]
    for cfg_key in cfg_keys:
        st = summary[cfg_key]
        sakui_str = "N/A (private KIF)" if st["sakui_match"] is None else f"{st['sakui_match']}/{st['sakui_denom']}"
        rss_mib = f"{int(st['peak_rss_kb']) / 1024.0:.1f}"
        to_str = ", ".join(st["timeouts"]) if st["timeouts"] else "-"
        lines.append(
            f"| `{cfg_key}` | {st['solved']}/{st['total']} (M:{st['mates']}, N:{st['nomates']}) | {st['solve_rate_pct']}% | "
            f"{st['plies_match']}/{st['plies_denom']} ({st['plies_match_pct']}%) | {sakui_str} | "
            f"{st['shortest_certified']} | {st['false_verdicts']} | {st['search_ms_sum']:.1f} | {st['total_ms_sum']:.1f} | {rss_mib} | {to_str} |"
        )
    lines.append("")
    lines.append("## Head-to-Head (`sh-rust:proof_dag_only` and `sh-rust:proof_only` vs rivals)")
    lines.append("")
    lines.append("| Subject | Rival | Solve W-L | Speed W-L-T (both solved) |")
    lines.append("|---|---|---:|---:|")
    for subj in ("sh-rust:proof_only", "sh-rust:proof_dag_only", "sh-rust:full"):
        if subj not in h2h:
            continue
        for rival, rec in h2h[subj].items():
            lines.append(
                f"| `{subj}` | `{rival}` | {rec['win_solve']}-{rec['loss_solve']} | {rec['win_speed']}-{rec['loss_speed']}-{rec['tie']} |"
            )
    md_path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"\nWrote:\n  {csv_path}\n  {md_path}\n  {json_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
