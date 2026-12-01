#!/usr/bin/env python3
"""Phase 1-1 measurement driver for rust-tsume df-pn estimation configs.

Runs examples/bench_one.rs (one process per (problem, config)) and
appends one CSV row per solve to the results file. Design points
(see bench/README.md for the full contract):

- Resume: rows already present in the results file (same problem,
  config, cache phase, proof_only) are skipped, so an interrupted
  run continues where it stopped.
- Incremental save: every row is flushed and fsynced immediately.
- Every row records the git SHA, the full estimation config, the
  per-solve timeout and whether the driver had to kill the process.
- Environment (CPU model, memory, OS, host, git SHA, config table)
  is recorded per invocation in <results>.env.json.
- Cold/warm: with --repeat the runner solves twice in one process;
  the second solve (phase=warm) reuses the solver's proof-pieces
  cache. visits=0 / proof_ms=0 on such a row does NOT mean zero
  cost: proof-tree verification and line refinement still run and
  are visible in total_ms / post_ms. Such rows are flagged in the
  note column.
"""
import argparse
import csv
import json
import os
import platform
import re
import socket
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
RUNNER = REPO / "target" / "release" / "examples" / "bench_one"

# Estimation schemes A-G: only combinations of the existing knobs
# (RT_EST_DEPTH / RT_EST_BUDGET / RT_EST_LAZY). Definitions are
# canonical in bench/README.md. Budget 0 disables estimation:
# estimate() returns the frontier pair (1, 1) immediately.
CONFIGS = {
    "A": {"RT_EST_DEPTH": "3", "RT_EST_BUDGET": "0", "RT_EST_LAZY": "0"},
    "B": {"RT_EST_DEPTH": "1", "RT_EST_BUDGET": "300", "RT_EST_LAZY": "0"},
    "C": {"RT_EST_DEPTH": "2", "RT_EST_BUDGET": "300", "RT_EST_LAZY": "0"},
    "D": {"RT_EST_DEPTH": "2", "RT_EST_BUDGET": "1200", "RT_EST_LAZY": "0"},
    "E": {"RT_EST_DEPTH": "3", "RT_EST_BUDGET": "300", "RT_EST_LAZY": "0"},
    "F": {"RT_EST_DEPTH": "3", "RT_EST_BUDGET": "1200", "RT_EST_LAZY": "0"},
    "G": {"RT_EST_DEPTH": "3", "RT_EST_BUDGET": "1200", "RT_EST_LAZY": "1"},
}

FIELDS = [
    "run_id", "git_sha", "problem", "stated", "config",
    "est_depth", "est_budget", "est_lazy", "proof_only", "cache_phase",
    "verdict", "pvlen", "proof_ms", "post_ms", "total_ms", "wall_s",
    "est_nodes", "est_calls", "est_time_s", "visits", "nodes",
    "max_depth", "pp_hits", "peak_rss_mb", "timeout_s", "timed_out",
    "note",
]

PROFILE_RE = re.compile(
    r"profile: proof=([\d.]+)s estimate=([\d.]+)s \((\d+) calls\)"
)


def git_sha() -> str:
    return subprocess.run(
        ["git", "rev-parse", "HEAD"], cwd=REPO,
        capture_output=True, text=True, check=True,
    ).stdout.strip()


def environment_record(args, sha: str) -> dict:
    cpu = "unknown"
    mem_kb = 0
    try:
        for line in Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("model name"):
                cpu = line.split(":", 1)[1].strip()
                break
        for line in Path("/proc/meminfo").read_text().splitlines():
            if line.startswith("MemTotal:"):
                mem_kb = int(line.split()[1])
                break
    except OSError:
        pass
    return {
        "invoked_at": datetime.now(timezone.utc).isoformat(),
        "git_sha": sha,
        "host": socket.gethostname(),
        "os": platform.platform(),
        "kernel": platform.release(),
        "cpu_model": cpu,
        "cpu_count": os.cpu_count(),
        "mem_total_mb": mem_kb // 1024,
        "python": platform.python_version(),
        "runner": str(RUNNER.relative_to(REPO)),
        "visit_budget": 100_000_000,
        "timeout_s_per_solve": args.timeout,
        "repeat_warm": bool(args.repeat),
        "proof_only": bool(args.proof_only),
        "configs": {k: CONFIGS[k] for k in args.configs.split(",")},
    }


def load_done(path: Path) -> set:
    done = set()
    if path.exists():
        with path.open(newline="") as f:
            for row in csv.DictReader(f):
                done.add((row["problem"], row["config"],
                          row["cache_phase"], row["proof_only"]))
    return done


def parse_runner(stdout: str, stderr: str) -> tuple[list[dict], dict]:
    rows = []
    for line in stdout.splitlines():
        if line.startswith("BENCH1\t"):
            kv = dict(p.split("=", 1) for p in line.split("\t")[1:])
            rows.append(kv)
    prof = {}
    m = PROFILE_RE.search(stderr)
    if m:
        prof = {"est_time_s": m.group(2), "est_calls": m.group(3)}
    return rows, prof


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--problems", required=True,
                    help="TSV: id <tab> stated plies <tab> SFEN")
    ap.add_argument("--configs", default="A,B,C,D,E,F,G")
    ap.add_argument("--out", required=True, help="results CSV path")
    ap.add_argument("--timeout", type=int, default=120,
                    help="per-solve timeout seconds (default 120)")
    ap.add_argument("--repeat", action="store_true",
                    help="also record the warm (proof-pieces reuse) solve")
    ap.add_argument("--proof-only", action="store_true")
    args = ap.parse_args()

    if not RUNNER.exists():
        sys.exit(f"runner not built: {RUNNER} (cargo build --release --examples)")

    sha = git_sha()
    out_path = Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)

    # Per-invocation environment record, appended to <out>.env.json.
    env_path = out_path.with_suffix(out_path.suffix + ".env.json")
    invocations = []
    if env_path.exists():
        invocations = json.loads(env_path.read_text())
    invocations.append(environment_record(args, sha))
    env_path.write_text(json.dumps(invocations, indent=2, ensure_ascii=False))

    done = load_done(out_path)
    new_file = not out_path.exists()
    problems = []
    for line in Path(args.problems).read_text().splitlines():
        if not line.strip():
            continue
        pid, stated, sfen = line.split("\t")[:3]
        problems.append((pid, stated, sfen))

    run_id = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    phases = ["cold", "warm"] if args.repeat else ["cold"]
    with out_path.open("a", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=FIELDS)
        if new_file:
            writer.writeheader()
            f.flush()
            os.fsync(f.fileno())
        for pid, stated, sfen in problems:
            for cfg_name in args.configs.split(","):
                cfg = CONFIGS[cfg_name]
                key_phases = [p for p in phases
                              if (pid, cfg_name, p, str(int(args.proof_only))) not in done]
                if not key_phases:
                    print(f"skip {pid} {cfg_name} (already recorded)", flush=True)
                    continue
                env = dict(os.environ)
                env.update(cfg)
                env["RT_BENCH_SFEN"] = sfen
                # Solver deadline slightly inside the driver timeout so
                # a graceful Unknown usually beats the kill.
                env["RT_BENCH_DEADLINE_MS"] = str(max(1, args.timeout * 1000 - 2000))
                env["RT_BENCH_PROOF_ONLY"] = "1" if args.proof_only else "0"
                env["RT_BENCH_REPEAT"] = "1" if args.repeat else "0"
                env["RT_DFPN_PROFILE"] = "1"
                kill_after = args.timeout * len(phases) + 15
                t0 = time.monotonic()
                timed_out = 0
                try:
                    proc = subprocess.run(
                        [str(RUNNER)], env=env, capture_output=True,
                        text=True, timeout=kill_after,
                    )
                    stdout, stderr = proc.stdout, proc.stderr
                except subprocess.TimeoutExpired as e:
                    timed_out = 1
                    stdout = (e.stdout or b"").decode() if isinstance(e.stdout, bytes) else (e.stdout or "")
                    stderr = (e.stderr or b"").decode() if isinstance(e.stderr, bytes) else (e.stderr or "")
                wall_s = time.monotonic() - t0
                rows, prof = parse_runner(stdout, stderr)
                by_phase = {r["phase"]: r for r in rows}
                for phase in key_phases:
                    r = by_phase.get(phase)
                    note = ""
                    if timed_out and phase == phases[-1]:
                        note = "driver timeout: process killed"
                    if r is not None and r.get("visits") == "0":
                        note = (note + "; " if note else "") + \
                            "proof-pieces reuse: proof_ms=0/visits=0 is not zero cost (verification+refinement in total_ms/post_ms)"
                    base = {
                        "run_id": run_id, "git_sha": sha, "problem": pid,
                        "stated": stated, "config": cfg_name,
                        "est_depth": cfg["RT_EST_DEPTH"],
                        "est_budget": cfg["RT_EST_BUDGET"],
                        "est_lazy": cfg["RT_EST_LAZY"],
                        "proof_only": int(args.proof_only),
                        "cache_phase": phase,
                        "timeout_s": args.timeout,
                        "timed_out": timed_out,
                        "note": note,
                    }
                    if r is None:
                        base.update({"verdict": "timeout" if timed_out else "error",
                                     "wall_s": f"{wall_s:.1f}"})
                    else:
                        base.update({
                            "verdict": r["verdict"], "pvlen": r["pvlen"],
                            "proof_ms": r["proof_ms"], "post_ms": r["post_ms"],
                            "total_ms": r["total_ms"],
                            "wall_s": f"{wall_s:.1f}",
                            "est_nodes": r["est_nodes"],
                            "est_calls": prof.get("est_calls", ""),
                            "est_time_s": prof.get("est_time_s", ""),
                            "visits": r["visits"], "nodes": r["nodes"],
                            "max_depth": r["max_depth"],
                            "pp_hits": r["pp_hits"],
                            "peak_rss_mb": round(int(r["peak_rss_kb"]) / 1024, 1),
                        })
                    writer.writerow(base)
                    f.flush()
                    os.fsync(f.fileno())
                    print(f"done {pid} {cfg_name} {phase}: "
                          f"{base.get('verdict')} total_ms={base.get('total_ms', '-')}",
                          flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
