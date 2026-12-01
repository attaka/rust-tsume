#!/usr/bin/env python3
"""Reproducible measurement driver for rust-tsume df-pn configs (Phase 1-1 + Phase B).

Runs examples/bench_one.rs (one process per (problem, config, rep)) and
appends one CSV row per solve to the results file.

Key guarantees:
- Strict resume key: (git_sha, problem, sfen_hash, config, est_depth,
  est_budget, est_lazy, proof_only, dominance, cache_phase, rep) — unless
  --ignore-sha is explicitly passed.
- Incremental save: every row is flushed and fsynced immediately.
- Cross-platform host environment capture (<results>.env.json) supporting
  macOS sysctl and Linux /proc.
- Per-phase profiling alignment: stderr profile lines map strictly to phases
  that ran df-pn search (visits > 0), never duplicating cold stats into
  root cache-hit warm rows.
- Phase B post-processing breakdown: root_pp_ms, harvest_extract_ms,
  harvest_verify_ms, root_rebuild_ms, root_verify_ms, pv_extract_ms,
  refine_andor_ms, mudaai_filter_ms, pp_harvested, pp_root_rebuilt,
  proven_bound, pv_minimal, dom_hits.
"""
import argparse
import csv
import hashlib
import json
import os
import platform
import re
import resource
import socket
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
RUNNER = REPO / "target" / "release" / "examples" / "bench_one"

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
    "run_id", "git_sha", "problem", "sfen_hash", "stated", "config", "rep",
    "est_depth", "est_budget", "est_lazy", "proof_only", "dominance",
    "visit_budget", "cache_phase", "verdict", "pvlen", "proven_bound",
    "pv_minimal", "proof_ms", "post_ms", "total_ms", "wall_s",
    "root_pp_ms", "harvest_extract_ms", "harvest_verify_ms",
    "root_rebuild_ms", "root_verify_ms", "pv_extract_ms",
    "refine_andor_ms", "mudaai_filter_ms", "pp_harvested", "pp_root_rebuilt",
    "est_nodes", "est_calls", "est_time_s", "visits", "nodes",
    "max_depth", "dom_hits", "pp_hits", "peak_rss_mb", "timeout_s",
    "timed_out", "note",
]

PROFILE_RE = re.compile(
    r"profile: proof=([\d.]+)s estimate=([\d.]+)s \((\d+) calls\)"
)


def git_sha() -> str:
    return subprocess.run(
        ["git", "rev-parse", "HEAD"], cwd=REPO,
        capture_output=True, text=True, check=True,
    ).stdout.strip()


def short_sfen_hash(sfen: str) -> str:
    return hashlib.sha256(sfen.encode("utf-8")).hexdigest()[:12]


def sysctl_value(key: str) -> str:
    try:
        out = subprocess.run(
            ["sysctl", "-n", key],
            capture_output=True, text=True, check=True,
        ).stdout.strip()
        return out
    except (OSError, subprocess.CalledProcessError):
        return ""


def environment_record(args, sha: str) -> dict:
    cpu = "unknown"
    mem_mb = 0
    if sys.platform == "darwin":
        brand = sysctl_value("machdep.cpu.brand_string")
        if brand:
            cpu = brand
        hw_mem = sysctl_value("hw.memsize")
        if hw_mem.isdigit():
            mem_mb = int(hw_mem) // (1024 * 1024)
    else:
        try:
            for line in Path("/proc/cpuinfo").read_text().splitlines():
                if line.startswith("model name"):
                    cpu = line.split(":", 1)[1].strip()
                    break
            for line in Path("/proc/meminfo").read_text().splitlines():
                if line.startswith("MemTotal:"):
                    mem_mb = int(line.split()[1]) // 1024
                    break
        except OSError:
            pass
    return {
        "invoked_at": datetime.now(timezone.utc).isoformat(),
        "git_sha": sha,
        "host": socket.gethostname(),
        "os": platform.platform(),
        "kernel": platform.release(),
        "arch": platform.machine(),
        "cpu_model": cpu,
        "cpu_count": os.cpu_count(),
        "mem_total_mb": mem_mb,
        "python": platform.python_version(),
        "runner": str(RUNNER.relative_to(REPO)),
        "visit_budget": args.visit_budget,
        "dominance": args.dominance,
        "timeout_s_per_solve": args.timeout,
        "mem_limit_mb": args.mem_limit_mb,
        "reps": args.reps,
        "repeat_warm": bool(args.repeat),
        "proof_only": bool(args.proof_only),
        "configs": {k: CONFIGS[k] for k in args.configs.split(",")},
    }


def resume_key_from_row(row: dict, ignore_sha: bool) -> tuple:
    return (
        "" if ignore_sha else row.get("git_sha", ""),
        row.get("problem", ""),
        row.get("sfen_hash", ""),
        row.get("config", ""),
        row.get("est_depth", ""),
        row.get("est_budget", ""),
        row.get("est_lazy", ""),
        row.get("proof_only", ""),
        row.get("dominance", "1"),
        row.get("cache_phase", ""),
        row.get("rep", "1"),
    )


def load_done(path: Path, ignore_sha: bool) -> set:
    done = set()
    if path.exists():
        with path.open(newline="") as f:
            for row in csv.DictReader(f):
                done.add(resume_key_from_row(row, ignore_sha))
    return done


def parse_runner(stdout: str, stderr: str) -> tuple[list[dict], list[dict]]:
    rows = []
    for line in stdout.splitlines():
        if line.startswith("BENCH1\t"):
            kv = dict(p.split("=", 1) for p in line.split("\t")[1:])
            rows.append(kv)
    profs = []
    for m in PROFILE_RE.finditer(stderr):
        profs.append({"est_time_s": m.group(2), "est_calls": m.group(3)})
    return rows, profs


def make_preexec(mem_limit_mb: int | None):
    if mem_limit_mb is None or not sys.platform.startswith("linux"):
        return None
    limit_bytes = mem_limit_mb * 1024 * 1024

    def _apply():
        resource.setrlimit(resource.RLIMIT_AS, (limit_bytes, limit_bytes))

    return _apply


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
    ap.add_argument("--dominance", choices=["0", "1"], default="1")
    ap.add_argument("--visit-budget", type=int, default=100_000_000)
    ap.add_argument("--reps", type=int, default=1,
                    help="independent cold repetitions per (problem, config)")
    ap.add_argument("--mem-limit-mb", type=int, default=None,
                    help="optional virtual address cap (Linux RLIMIT_AS)")
    ap.add_argument("--ignore-sha", action="store_true",
                    help="skip git_sha check when resuming existing CSV")
    args = ap.parse_args()

    if not RUNNER.exists():
        sys.exit(f"runner not built: {RUNNER} (cargo build --release --examples)")

    sha = git_sha()
    out_path = Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)

    env_path = out_path.with_suffix(out_path.suffix + ".env.json")
    invocations = []
    if env_path.exists():
        invocations = json.loads(env_path.read_text())
    invocations.append(environment_record(args, sha))
    env_path.write_text(json.dumps(invocations, indent=2, ensure_ascii=False))

    done = load_done(out_path, args.ignore_sha)
    new_file = not out_path.exists()
    problems = []
    for line in Path(args.problems).read_text().splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        pid, stated, sfen = line.split("\t")[:3]
        problems.append((pid, stated, sfen, short_sfen_hash(sfen)))

    run_id = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    phases = ["cold", "warm"] if args.repeat else ["cold"]
    preexec = make_preexec(args.mem_limit_mb)
    with out_path.open("a", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=FIELDS)
        if new_file:
            writer.writeheader()
            f.flush()
            os.fsync(f.fileno())
        for pid, stated, sfen, shash in problems:
            for cfg_name in args.configs.split(","):
                cfg = CONFIGS[cfg_name]
                for rep in range(1, args.reps + 1):
                    rep_str = str(rep)
                    key_phases = [
                        p for p in phases
                        if (
                            "" if args.ignore_sha else sha,
                            pid,
                            shash,
                            cfg_name,
                            cfg["RT_EST_DEPTH"],
                            cfg["RT_EST_BUDGET"],
                            cfg["RT_EST_LAZY"],
                            str(int(args.proof_only)),
                            args.dominance,
                            p,
                            rep_str,
                        ) not in done
                    ]
                    if not key_phases:
                        print(f"skip {pid} {cfg_name} rep={rep} (already recorded)", flush=True)
                        continue
                    env = dict(os.environ)
                    env.update(cfg)
                    env["RT_BENCH_SFEN"] = sfen
                    env["RT_BENCH_DEADLINE_MS"] = str(max(1, args.timeout * 1000 - 2000))
                    env["RT_BENCH_PROOF_ONLY"] = "1" if args.proof_only else "0"
                    env["RT_BENCH_REPEAT"] = "1" if args.repeat else "0"
                    env["RT_BENCH_DOMINANCE"] = args.dominance
                    env["RT_BENCH_VISIT_BUDGET"] = str(args.visit_budget)
                    env["RT_DFPN_PROFILE"] = "1"
                    kill_after = args.timeout * len(phases) + 15
                    t0 = time.monotonic()
                    timed_out = 0
                    try:
                        proc = subprocess.run(
                            [str(RUNNER)], env=env, capture_output=True,
                            text=True, timeout=kill_after, preexec_fn=preexec,
                        )
                        stdout, stderr = proc.stdout, proc.stderr
                    except subprocess.TimeoutExpired as e:
                        timed_out = 1
                        stdout = (e.stdout or b"").decode() if isinstance(e.stdout, bytes) else (e.stdout or "")
                        stderr = (e.stderr or b"").decode() if isinstance(e.stderr, bytes) else (e.stderr or "")
                    wall_s = time.monotonic() - t0
                    rows, profs = parse_runner(stdout, stderr)
                    by_phase = {r["phase"]: r for r in rows}
                    prof_idx = 0
                    # Align stderr `profile:` lines with phases in execution order.
                    prof_by_phase: dict[str, dict] = {}
                    for phase in phases:
                        r = by_phase.get(phase)
                        if r is not None and r.get("visits", "0") != "0":
                            if prof_idx < len(profs):
                                prof_by_phase[phase] = profs[prof_idx]
                                prof_idx += 1
                    for phase in key_phases:
                        r = by_phase.get(phase)
                        prof = prof_by_phase.get(phase, {})
                        note = ""
                        if timed_out and phase == phases[-1]:
                            note = "driver timeout: process killed"
                        if r is not None and r.get("visits") == "0":
                            note = (note + "; " if note else "") + \
                                "proof-pieces reuse: proof_ms=0/visits=0 is not zero cost (verification+refinement in total_ms/post_ms)"
                        base = {
                            "run_id": run_id,
                            "git_sha": sha,
                            "problem": pid,
                            "sfen_hash": shash,
                            "stated": stated,
                            "config": cfg_name,
                            "rep": rep_str,
                            "est_depth": cfg["RT_EST_DEPTH"],
                            "est_budget": cfg["RT_EST_BUDGET"],
                            "est_lazy": cfg["RT_EST_LAZY"],
                            "proof_only": int(args.proof_only),
                            "dominance": args.dominance,
                            "visit_budget": args.visit_budget,
                            "cache_phase": phase,
                            "timeout_s": args.timeout,
                            "timed_out": timed_out,
                            "note": note,
                        }
                        if r is None:
                            base.update({
                                "verdict": "timeout" if timed_out else "error",
                                "wall_s": f"{wall_s:.1f}",
                            })
                        else:
                            base.update({
                                "verdict": r["verdict"],
                                "pvlen": r["pvlen"],
                                "proven_bound": r["proven_bound"],
                                "pv_minimal": r["pv_minimal"],
                                "proof_ms": r["proof_ms"],
                                "post_ms": r["post_ms"],
                                "total_ms": r["total_ms"],
                                "wall_s": f"{wall_s:.1f}",
                                "root_pp_ms": r["root_pp_ms"],
                                "harvest_extract_ms": r["harvest_extract_ms"],
                                "harvest_verify_ms": r["harvest_verify_ms"],
                                "root_rebuild_ms": r["root_rebuild_ms"],
                                "root_verify_ms": r["root_verify_ms"],
                                "pv_extract_ms": r["pv_extract_ms"],
                                "refine_andor_ms": r["refine_andor_ms"],
                                "mudaai_filter_ms": r["mudaai_filter_ms"],
                                "pp_harvested": r["pp_harvested"],
                                "pp_root_rebuilt": r["pp_root_rebuilt"],
                                "est_nodes": r["est_nodes"],
                                "est_calls": prof.get("est_calls", ""),
                                "est_time_s": prof.get("est_time_s", ""),
                                "visits": r["visits"],
                                "nodes": r["nodes"],
                                "max_depth": r["max_depth"],
                                "dom_hits": r["dom_hits"],
                                "pp_hits": r["pp_hits"],
                                "peak_rss_mb": round(int(r["peak_rss_kb"]) / 1024, 1),
                            })
                        writer.writerow(base)
                        f.flush()
                        os.fsync(f.fileno())
                        done.add(resume_key_from_row({k: str(v) for k, v in base.items()}, args.ignore_sha))
                        print(
                            f"done {pid} {cfg_name} rep={rep} {phase}: "
                            f"{base.get('verdict')} proof_ms={base.get('proof_ms', '-')} "
                            f"post_ms={base.get('post_ms', '-')} total_ms={base.get('total_ms', '-')}",
                            flush=True,
                        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
